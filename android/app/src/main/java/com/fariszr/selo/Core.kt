package com.fariszr.selo

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.MediaScannerConnection
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.BatteryManager
import android.os.Build
import android.os.Environment
import android.os.ParcelFileDescriptor
import android.os.PowerManager
import android.os.SystemClock
import android.provider.OpenableColumns
import android.provider.Settings
import android.util.Log
import android.webkit.MimeTypeMap
import android.widget.Toast
import com.fariszr.selo.engine.Battery
import com.fariszr.selo.engine.CallAlert
import com.fariszr.selo.engine.CallEvent
import com.fariszr.selo.engine.ClipboardEvent
import com.fariszr.selo.engine.ClipboardImageEvent
import com.fariszr.selo.engine.Device
import com.fariszr.selo.engine.DeviceKind
import com.fariszr.selo.engine.Features
import com.fariszr.selo.engine.Listener
import com.fariszr.selo.engine.MediaAction
import com.fariszr.selo.engine.NotificationAction
import com.fariszr.selo.engine.NotificationEvent
import com.fariszr.selo.engine.OpenFile
import com.fariszr.selo.engine.Phase
import com.fariszr.selo.engine.RemoteNotification
import com.fariszr.selo.engine.RingEvent
import com.fariszr.selo.engine.Transfer
import com.fariszr.selo.engine.Selo
import com.fariszr.selo.engine.SeloException
import com.fariszr.selo.engine.dispatchInline
import com.fariszr.selo.engine.needsSync
import com.fariszr.selo.engine.setFiles
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.Collections
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference

private const val TAG = "SeloCore"
private const val STOP_GRACE_MS = 1_500L
private const val BURST_POLL_MS = 250L
// Finish goAsync receivers promptly. The engine lease still waits for pending deliveries.
private const val BURST_SETTLE_MS = 4_000L
// Long enough for one dial attempt to finish (LINK_TIMEOUT is 20s) without cutting it short.
private const val BURST_MAX_MS = 25_000L
private const val FEATURE_CACHE_PREFS = "selo_feature_cache"
private const val KEY_CLIPBOARD = "clipboard"
private const val KEY_NOTIFICATIONS = "notifications"
private const val KEY_CALLS = "calls"
private const val KEY_MEDIA = "media"
private const val DEVICE_CACHE_PREFS = "selo_device_cache"
private const val KEY_DEVICES_JSON = "devices_json"
// Both reach into other apps, which takes notification access.
private val WITH_ACCESS = listOf("notification_action", "media_control")

class Core(context: Context) {
    private val appContext = context.applicationContext
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    private val lifecycleDispatcher = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "selo-engine-lifecycle").apply { isDaemon = true }
    }.asCoroutineDispatcher()
    private val lifecycleMutex = Mutex()

    private val leasesLock = Any()
    private val leases = LinkedHashSet<Lease>()
    private var pendingStopJob: Job? = null

    @Volatile
    private var engine: Selo? = null
    private var multicastLock: WifiManager.MulticastLock? = null
    private var multicastReleaseJob: Job? = null
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private var networkNotifyJob: Job? = null
    private var batteryReceiver: BroadcastReceiver? = null
    private val players by lazy {
        Players(appContext) { media ->
            scope.launch(lifecycleDispatcher) { engine?.setMedia(media) }
        }
    }
    private val remotePlayers by lazy { RemotePlayers(appContext) }
    private var reconnectJob: Job? = null
    private var restartJob: Job? = null
    @Volatile
    private var connectionLease: Lease? = null
    private var ringLease: Lease? = null

    private val foreground = AtomicBoolean(false)

    @Volatile
    private var lastBurstAt: Long? = null
    private var burstReleaseJob: Job? = null
    private val burstWakeLock by lazy {
        appContext.getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "selo:burst")
            .apply { setReferenceCounted(false) }
    }

    private val pendingWork = AtomicInteger(0)
    private val notifiedFinals = Collections.synchronizedSet(HashSet<String>())

    private val _devices = MutableStateFlow(readDeviceCache(appContext))
    val devices: StateFlow<List<Device>> = _devices.asStateFlow()

    private val _transfers = MutableStateFlow<List<Transfer>>(emptyList())
    val transfers: StateFlow<List<Transfer>> = _transfers.asStateFlow()

    private val _name = MutableStateFlow(defaultDeviceName(appContext))
    val name: StateFlow<String> = _name.asStateFlow()

    private val _features = MutableStateFlow(readFeatureCache(appContext))
    val features: StateFlow<Features> = _features.asStateFlow()
    private val featuresMutex = Mutex()
    /** What the user just chose, until the engine knows it too. */
    private val chosenFeatures = AtomicReference<Features?>(null)

    val relayWarning = MutableStateFlow<String?>(null)

    private val _pairedEvents = MutableSharedFlow<Device>(extraBufferCapacity = 8)
    val pairedEvents: SharedFlow<Device> = _pairedEvents.asSharedFlow()

    val hasPendingWork: Boolean
        get() = pendingWork.get() > 0

    val keepingConnections: Boolean
        get() = connectionLease != null

    fun isForeground(): Boolean = foreground.get()

    // The service owns one lease. Keep UI visibility independent so incoming
    // clipboard and notification events still follow the background rules.
    fun setPersistent(active: Boolean) {
        if ((connectionLease != null) == active) return
        if (active) {
            connectionLease = acquire("ConnectionService")
        } else {
            val lease = connectionLease
            connectionLease = null
            lease?.close()
        }
        scope.launch(lifecycleDispatcher) {
            if (!keepingConnections) {
                restartJob?.cancel()
            } else if (engine == null) {
                // A previous attempt may have failed before the service got its lease.
                runCatching { ensureStartedLocked() }.onFailure { retryStartup(it) }
            }
            updatePeerWatch()
            scheduleReconnect()
        }
    }

    private fun updatePeerWatch() {
        val persistent = keepingConnections
        engine?.setPeerWatch(isForeground() || persistent, persistent)
    }

    fun setForeground(value: Boolean) {
        foreground.set(value)
        scope.launch(lifecycleDispatcher) {
            updatePeerWatch()
            if (value) {
                if (keepingConnections && devices.value.any { !it.connected }) {
                    acquireMulticastLock()
                    engine?.probe()
                }
                scheduleReconnect()
            } else if (!keepingConnections) {
                reconnectJob?.cancel()
            }
        }
    }

    // After sleep or a network handover, the old sockets can stay unusable
    // even after Android reports connectivity. Give normal dialing a full
    // attempt, then reopen once if there are no transfers or other users.
    private fun scheduleReconnect() {
        reconnectJob?.cancel()
        if (!isForeground() && !keepingConnections) return
        reconnectJob = scope.launch(lifecycleDispatcher) {
            delay(25_000L)
            val current = engine ?: return@launch
            if (!isForeground() && !keepingConnections) return@launch
            if (hasPendingWork || current.isBusy()) return@launch
            val otherWork = synchronized(leasesLock) {
                leases.any { it.tag != "MainActivity" && it !== connectionLease }
            }
            if (otherWork) return@launch
            if (appContext.getSystemService(ConnectivityManager::class.java)?.activeNetwork == null) return@launch
            val peers = current.devices()
            if (peers.any { it.connected } ||
                peers.none { it.kind == DeviceKind.LAPTOP || it.kind == DeviceKind.DESKTOP } ||
                current.transfers().any { !it.phase.isFinal() }
            ) return@launch
            Log.i(TAG, "Reopening network connections after a stalled connection")
            val recent = _transfers.value
            stopLocked()
            runCatching {
                ensureStartedLocked()
                _transfers.value = (_transfers.value + recent).distinctBy { it.id }
            }.onFailure { retryStartup(it) }
        }
    }

    private fun retryStartup(error: Throwable) {
        Log.e(TAG, "Failed to start engine", error)
        if (!keepingConnections || restartJob?.isActive == true) return
        restartJob = scope.launch(lifecycleDispatcher) {
            var pause = 5_000L
            while (keepingConnections && engine == null) {
                delay(pause)
                if (!keepingConnections || engine != null) return@launch
                if (runCatching { ensureStartedLocked() }.isSuccess) return@launch
                pause = (pause * 2).coerceAtMost(600_000L)
            }
        }
    }

    inner class Lease internal constructor(val tag: String) : AutoCloseable {
        private val closed = AtomicBoolean(false)

        override fun close() {
            if (closed.compareAndSet(false, true)) {
                release(this)
            }
        }
    }

    fun acquire(tag: String): Lease {
        val lease = Lease(tag)
        val shouldStart: Boolean
        synchronized(leasesLock) {
            pendingStopJob?.cancel()
            pendingStopJob = null
            leases.add(lease)
            shouldStart = leases.size == 1
        }
        if (shouldStart) {
            scope.launch(lifecycleDispatcher) {
                runCatching { ensureStartedLocked() }
                    .onFailure { retryStartup(it) }
            }
        }
        return lease
    }

    private fun release(lease: Lease) {
        synchronized(leasesLock) {
            leases.remove(lease)
            if (leases.isEmpty()) {
                pendingStopJob?.cancel()
                pendingStopJob = scope.launch {
                    delay(STOP_GRACE_MS)
                    awaitBurstDelivery()
                    stopIfUnused()
                }
            }
        }
    }

    /**
     * No service watches over a burst, so the engine stays until its delivery finishes.
     * STOP_GRACE_MS keeps the link briefly warm for back-to-back events without the full linger.
     */
    private suspend fun awaitBurstDelivery() {
        while (true) {
            val startedAt = lastBurstAt ?: return
            if (SystemClock.elapsedRealtime() - startedAt >= BURST_MAX_MS || !isEnginePending()) return
            delay(BURST_POLL_MS)
        }
    }

    private suspend fun stopIfUnused() {
        withContext(lifecycleDispatcher) {
            lifecycleMutex.withLock {
                val empty = synchronized(leasesLock) { leases.isEmpty() }
                if (!empty) return@withLock
                stopLocked()
            }
        }
    }

    suspend fun <T> withEngine(tag: String = "op", block: (Selo) -> T): T {
        val lease = acquire(tag)
        return try {
            val selo = withContext(lifecycleDispatcher) { ensureStartedLocked() }
            withContext(Dispatchers.IO) { block(selo) }
        } finally {
            lease.close()
        }
    }

    private suspend fun ensureStartedLocked(): Selo = lifecycleMutex.withLock {
        engine?.let { return it }

        ensureNativeInit(appContext)
        val data = dataDir(appContext).apply { mkdirs() }
        val downloads = downloadDir().apply { mkdirs() }

        acquireMulticastLock()
        registerNetworkCallback()

        val instance = try {
            Selo.start(
                dataDir = data.absolutePath,
                downloadDir = downloads.absolutePath,
                defaultName = defaultDeviceName(appContext),
                kind = deviceKind(appContext),
                receives = if (SeloNotificationListener.isAccessGranted(appContext)) {
                    receivable() + WITH_ACCESS
                } else {
                    receivable()
                },
                listener = engineListener,
            )
        } catch (t: Throwable) {
            unregisterNetworkCallback()
            releaseMulticastLock()
            throw t
        }
        engine = instance
        updatePeerWatch()

        val currentDevices = runCatching { instance.devices() }.getOrDefault(emptyList())
        val currentTransfers = runCatching { instance.transfers().reversed() }.getOrDefault(emptyList())
        val currentName = runCatching { instance.name() }.getOrElse { defaultDeviceName(appContext) }

        publishDevices(currentDevices)
        _transfers.value = currentTransfers
        _name.value = currentName
        runCatching { instance.features() }.onSuccess(::publishFeatures)
        prunePartialMediaStore()
        instance
    }

    private fun stopLocked() {
        lastBurstAt = null
        val current = engine
        if (current == null) {
            releaseBurstWakeLock()
            return
        }
        engine = null
        followBattery(false)
        players.follow(false)
        networkNotifyJob?.cancel()
        networkNotifyJob = null
        unregisterNetworkCallback()
        releaseMulticastLock()

        runCatching { current.park() }
            .onFailure { Log.w(TAG, "park failed", it) }
        runCatching {
            current.stop()
            _devices.value = current.devices()
            writeDeviceCacheIfChanged(appContext, _devices.value)
        }.onFailure { Log.w(TAG, "stop failed", it) }
        runCatching { current.close() }
            .onFailure { Log.w(TAG, "close failed", it) }
        releaseBurstWakeLock()

        _devices.value = _devices.value.map { it.copy(connected = false, battery = null, media = null, ring = null) }
        remotePlayers.show(emptyList())
    }

    /** Only while a connected device shows it: Android reports every change of the voltage, too. */
    private fun followBattery(wanted: Boolean) {
        if (wanted == (batteryReceiver != null)) return
        batteryReceiver?.let(appContext::unregisterReceiver)
        batteryReceiver = null
        if (!wanted) {
            engine?.setBattery(null)
            return
        }
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                val level = intent.getIntExtra(BatteryManager.EXTRA_LEVEL, -1)
                val scale = intent.getIntExtra(BatteryManager.EXTRA_SCALE, 0)
                if (level < 0 || scale <= 0 || !intent.getBooleanExtra(BatteryManager.EXTRA_PRESENT, true)) return
                val status = intent.getIntExtra(BatteryManager.EXTRA_STATUS, -1)
                val battery = Battery(
                    percent = (level * 100 / scale).coerceIn(0, 100).toUByte(),
                    charging = status == BatteryManager.BATTERY_STATUS_CHARGING,
                )
                val self = this
                scope.launch(lifecycleDispatcher) {
                    if (batteryReceiver === self) engine?.setBattery(battery)
                }
            }
        }
        batteryReceiver = receiver
        // The current level comes at once.
        appContext.registerReceiver(receiver, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
    }

    private fun publishDevices(list: List<Device>) {
        val firstPair = _devices.value.isEmpty() && list.isNotEmpty()
        _devices.value = list
        Shortcuts.update(appContext, list)
        writeDeviceCacheIfChanged(appContext, list)
        remotePlayers.show(list)
        keepWhileRinging(list.any { it.ring?.on == true })
        if (firstPair && isForeground()) ConnectionService.refresh(appContext)
    }

    /** Hears how it goes, and can still stop it, after the app was closed. */
    @Synchronized
    private fun keepWhileRinging(ringing: Boolean) {
        if (ringing && ringLease == null) {
            ringLease = acquire("ring-other")
        } else if (!ringing) {
            ringLease?.close()
            ringLease = null
        }
    }

    private fun publishFeatures(features: Features) {
        if (chosenFeatures.get() != null) return
        _features.value = features
        writeFeatureCache(appContext, features)
    }

    // Inline pushes use the same callbacks even when the engine is asleep.
    fun dispatchPush(body: ByteArray): Boolean =
        dispatchInline(body, cachedDevices().map { it.id }, receivable(), features.value, engineListener)

    private fun receivable() = if (Ringer.enabled(appContext)) CONTENT + "ring" else CONTENT

    private val engineListener = object : Listener {
        override fun onRelayWarning(message: String) {
            relayWarning.value = message
            if (!isForeground()) Notifications.showRelayWarning(appContext, message)
        }

        override fun onDevicesChanged() {
            scope.launch(lifecycleDispatcher) {
                val selo = engine ?: return@launch
                val list = runCatching { selo.devices() }.getOrNull() ?: return@launch
                publishDevices(list)
                followBattery(selo.batteryWanted())
                players.follow(selo.mediaWanted())
            }
        }

        override fun onPaired(device: Device) {
            scope.launch(lifecycleDispatcher) {
                val selo = engine
                if (selo != null) {
                    val list = runCatching { selo.devices() }.getOrNull()
                    if (list != null) {
                        publishDevices(list)
                    }
                }
                _pairedEvents.tryEmit(device)
            }
        }

        override fun onWakeKeyChanged() {
            scope.launch {
                Push.reregisterAfterKeyChange(appContext, this@Core)
            }
        }

        override fun onTransfer(transfer: Transfer) {
            upsertTransfer(transfer)
            handleTransferSideEffects(transfer)
        }

        override fun onClipboard(event: ClipboardEvent) {
            ClipboardSync.applyRemote(
                appContext,
                event.deviceName,
                event.text,
                appInForeground = isForeground(),
                timestampMs = event.timestampMs.toLong(),
            )
        }

        override fun onClipboardImage(event: ClipboardImageEvent) {
            ClipboardSync.applyRemoteImage(
                appContext,
                event.deviceName,
                File(event.path),
                appInForeground = isForeground(),
            )
        }

        override fun onNotification(event: NotificationEvent) {
            Notifications.showMirroredNotification(
                appContext,
                event.deviceId,
                event.deviceName,
                event.notification,
            )
        }

        override fun onNotificationDismissed(deviceId: String, id: String) {
            // The same message says that ours was dismissed there, or that theirs is gone.
            SeloNotificationListener.cancelRemoteKey(deviceId, id)
            Notifications.cancelMirroredNotification(appContext, deviceId, id)
        }

        override fun onNotificationAction(deviceId: String, action: NotificationAction): String? =
            SeloNotificationListener.press(appContext, deviceId, action)

        override fun onCall(event: CallEvent) {
            Notifications.handleCallAlert(appContext, event.deviceId, event.deviceName, event.call)
        }

        override fun onRing(event: RingEvent) {
            Ringer.handle(appContext, event)
        }

        override fun onMediaControl(player: String, action: MediaAction) = players.press(player, action)

        override fun onFeaturesChanged(features: Features) {
            publishFeatures(features)
        }
    }

    private fun upsertTransfer(transfer: Transfer) {
        val list = _transfers.value.toMutableList()
        val index = list.indexOfFirst { it.id == transfer.id }
        if (index >= 0) {
            list[index] = transfer
        } else {
            list.add(0, transfer)
        }
        _transfers.value = list
    }

    private fun handleTransferSideEffects(transfer: Transfer) {
        if (transfer.phase == Phase.ACTIVE && !TransferService.isRunning) {
            try {
                TransferService.start(appContext)
            } catch (_: Throwable) {
                // Foreground service start may not be permitted in background.
            }
        }
        when (transfer.phase) {
            Phase.DONE -> {
                if (!notifiedFinals.add("${transfer.id}:DONE")) return
                if (transfer.incoming) {
                    if (transfer.saved.isNotEmpty()) {
                        scanSavedPaths(transfer.saved)
                    }
                    Notifications.showReceived(appContext, transfer)
                } else {
                    Notifications.showSent(appContext, transfer)
                }
            }
            Phase.FAILED -> {
                if (!notifiedFinals.add("${transfer.id}:FAILED")) return
                Notifications.showFailed(appContext, transfer)
            }
            Phase.CANCELLED -> {
                Notifications.cancelWaiting(appContext, transfer.id)
                if (transfer.incoming) {
                    prunePartialMediaStore()
                }
            }
            else -> Unit
        }
    }

    private fun scanSavedPaths(saved: List<String>) {
        val paths = ArrayList<String>()
        fun collect(file: File) {
            if (file.isDirectory) {
                file.listFiles()?.forEach(::collect)
            } else if (file.exists()) {
                paths.add(file.absolutePath)
            }
        }
        saved.forEach { collect(File(it)) }
        val partialDir = File(downloadDir(), ".selo-partial")
        if (!partialDir.exists()) {
            paths.add(partialDir.absolutePath)
        }
        if (paths.isNotEmpty()) {
            MediaScannerConnection.scanFile(appContext, paths.toTypedArray(), null, null)
        }
    }

    private fun prunePartialMediaStore() {
        val partialDir = File(downloadDir(), ".selo-partial")
        if (!partialDir.exists()) {
            MediaScannerConnection.scanFile(
                appContext,
                arrayOf(partialDir.absolutePath),
                null,
                null,
            )
        }
    }

    fun sendOnce(code: String, files: List<OpenFile>, text: String?) {
        var handedOff = false
        sendTransfers("sendOnce", emptyList(), appContext.getString(R.string.guest), onFailure = {
            if (!handedOff) closeOpenFiles(files)
        }) { selo ->
            handedOff = true
            selo.sendOnce(code, files, text)
        }
    }

    fun sendFiles(devices: List<Device>, files: List<OpenFile>) {
        val deviceIds = devices.map { it.id }
        if (files.isEmpty()) return
        if (deviceIds.isEmpty()) {
            closeOpenFiles(files)
            return
        }
        var handedOff = false
        sendTransfers("sendFiles", deviceIds, devices.singleOrNull()?.name, onFailure = {
            if (!handedOff) closeOpenFiles(files)
        }) { selo ->
            handedOff = true
            selo.sendFilesMany(deviceIds, files)
        }
    }

    fun sendText(devices: List<Device>, text: String) {
        if (text.isEmpty() || devices.isEmpty()) return
        val deviceIds = devices.map { it.id }
        sendTransfers("sendText", deviceIds, devices.singleOrNull()?.name) { selo ->
            selo.sendTextMany(deviceIds, text)
        }
    }

    private fun sendTransfers(
        tag: String,
        deviceIds: List<String>,
        targetName: String?,
        onFailure: () -> Unit = {},
        block: (Selo) -> Unit,
    ) {
        deviceIds.forEach { Shortcuts.reportUsed(appContext, it) }
        pendingWork.incrementAndGet()
        runCatching { TransferService.start(appContext) }
            .onFailure { Log.w(TAG, "Could not start TransferService for $tag", it) }

        scope.launch {
            try {
                withEngine(tag) { selo ->
                    block(selo)
                    _transfers.value = runCatching { selo.transfers().reversed() }
                        .getOrDefault(_transfers.value)
                }
            } catch (t: Throwable) {
                Log.e(TAG, "$tag failed", t)
                onFailure()
                Notifications.showSendFailed(appContext, targetName, readableError(appContext, t))
            } finally {
                pendingWork.decrementAndGet()
            }
        }
    }

    /**
     * Runs a small delivery without flashing a transfer notification, unless [keepAliveService]
     * asks [TransferService] to hold the process alive while the engine starts and dials.
     */
    fun sendEventBurst(
        tag: String,
        keepAliveService: Boolean = false,
        onFailure: (Throwable) -> Unit = {},
        onDone: () -> Unit = {},
        block: (Selo) -> Unit,
    ) {
        pendingWork.incrementAndGet()
        if (keepAliveService && !keepingConnections) {
            runCatching { TransferService.startForBurst(appContext) }
                .onFailure { Log.w(TAG, "Could not start TransferService for $tag", it) }
        }
        markBurst()
        val lease = acquire(tag)
        scope.launch {
            try {
                withEngine(tag) { selo ->
                    // Again, as an engine that was just stopping has cleared it.
                    markBurst()
                    block(selo)
                }
                val settleBy = SystemClock.elapsedRealtime() + BURST_SETTLE_MS
                while (SystemClock.elapsedRealtime() < settleBy && isEnginePending()) {
                    delay(BURST_POLL_MS)
                }
            } catch (t: Throwable) {
                Log.w(TAG, "$tag failed", t)
                onFailure(t)
            } finally {
                pendingWork.decrementAndGet()
                lease.close()
                onDone()
            }
        }
    }

    @Synchronized
    private fun markBurst() {
        lastBurstAt = SystemClock.elapsedRealtime()
        // A persistent connection outlives the event. Release the CPU as soon
        // as the burst settles even when nobody closes the engine.
        burstWakeLock.acquire(BURST_MAX_MS + STOP_GRACE_MS)
        burstReleaseJob?.cancel()
        burstReleaseJob = scope.launch {
            delay(STOP_GRACE_MS)
            awaitBurstDelivery()
            synchronized(this@Core) {
                if (burstReleaseJob === coroutineContext[Job]) releaseBurstWakeLock()
            }
        }
    }

    /** [send] returns how many devices received it. Reports whether at least one did. */
    fun pushClipboard(
        explicit: Boolean,
        keepAliveService: Boolean,
        onResult: (Boolean) -> Unit,
        send: (Selo) -> UInt,
    ) {
        pendingWork.incrementAndGet()
        if (keepAliveService && !keepingConnections) {
            runCatching { TransferService.startForBurst(appContext) }
                .onFailure { Log.w(TAG, "Could not start TransferService for clipboard", it) }
        }
        markBurst()
        val lease = acquire("clipboard")
        scope.launch {
            var delivered = false
            try {
                withEngine("clipboard") { selo ->
                    markBurst()
                    delivered = send(selo) > 0u
                }
                if (explicit && !delivered) {
                    Notifications.showSendFailed(appContext, null, appContext.getString(R.string.could_not_reach_your_devices))
                }
            } catch (t: Throwable) {
                Log.w(TAG, "clipboard failed", t)
                if (explicit) Notifications.showSendFailed(appContext, null, readableError(appContext, t))
            } finally {
                pendingWork.decrementAndGet()
                lease.close()
                onResult(delivered)
            }
        }
    }

    fun pushNotification(notification: RemoteNotification, deviceIds: List<String>) {
        sendEventBurst("notification") { it.pushNotification(notification, deviceIds) }
    }

    fun dismissNotificationFromPhone(id: String, deviceIds: List<String>) {
        val targets = cachedDevices().filter { it.id in deviceIds && "notification_dismiss" in it.receives }
        if (targets.isEmpty()) return
        sendEventBurst("dismiss") { selo ->
            targets.forEach { selo.dismissNotification(it.id, id) }
        }
    }

    /** Dismisses a notification on the device it came from. */
    fun dismissRemoteNotification(deviceId: String, id: String, onDone: () -> Unit = {}) {
        if (cachedDevices().none { it.id == deviceId && "notification_dismiss" in it.receives }) return onDone()
        sendEventBurst("dismiss-remote", onDone = onDone) { it.dismissNotification(deviceId, id) }
    }

    /** For when the user grants or withdraws notification access. */
    fun notificationAccessChanged(on: Boolean) {
        scope.launch(lifecycleDispatcher) {
            val selo = engine ?: return@launch
            selo.setReceivable(WITH_ACCESS, on)
            players.follow(on && selo.mediaWanted())
        }
    }

    /** Presses a button of what plays on another device. */
    fun controlMedia(deviceId: String, action: MediaAction, onDone: () -> Unit = {}) {
        sendEventBurst(
            "media",
            onFailure = { error ->
                scope.launch(Dispatchers.Main) {
                    Toast.makeText(appContext, readableError(appContext, error), Toast.LENGTH_SHORT).show()
                }
            },
            onDone = onDone,
        ) { it.controlMedia(deviceId, action) }
    }

    /** Presses a button of a notification on the device it came from. */
    fun actOnNotification(deviceId: String, action: NotificationAction, onResult: (String?) -> Unit) {
        sendEventBurst(
            "notification-action",
            keepAliveService = !isForeground(),
            onFailure = { onResult(readableError(appContext, it)) },
        ) {
            it.actOnNotification(deviceId, action)
            onResult(null)
        }
    }

    fun pushCall(call: CallAlert, onDone: () -> Unit = {}) {
        sendEventBurst("call", keepAliveService = !isForeground(), onDone = onDone) {
            it.pushCall(call)
        }
    }

    /** Makes a device ring, or stop. [Device.ring] tells how it goes. */
    fun ring(deviceId: String, on: Boolean, onFailure: (String) -> Unit) {
        sendEventBurst("ring", onFailure = { onFailure(readableError(appContext, it)) }) { it.ring(deviceId, on) }
    }

    /** Whether the others can make this device ring. */
    fun setRingable(enabled: Boolean) {
        Ringer.setEnabled(appContext, enabled)
        // A stopped engine will read the preference in receivable() on startup.
        scope.launch(lifecycleDispatcher) {
            engine?.setReceivable(listOf("ring"), Ringer.enabled(appContext))
        }
    }

    fun setFeatures(newFeatures: Features) {
        chosenFeatures.set(newFeatures)
        _features.value = newFeatures
        writeFeatureCache(appContext, newFeatures)
        scope.launch {
            // One at a time and always the latest choice, so quick taps cannot swap places.
            featuresMutex.withLock {
                val chosen = chosenFeatures.get() ?: return@withLock
                try {
                    withEngine("set-features") { it.setFeatures(chosen) }
                } catch (t: Throwable) {
                    Log.e(TAG, "setFeatures failed", t)
                } finally {
                    chosenFeatures.compareAndSet(chosen, null)
                }
            }
        }
    }

    fun handleWakeAsync(body: ByteArray) {
        pendingWork.incrementAndGet()
        scope.launch {
            try {
                withEngine("wake") { selo ->
                    selo.handleWake(body)
                }
            } catch (t: Throwable) {
                Log.w(TAG, "handleWake failed", t)
            } finally {
                pendingWork.decrementAndGet()
            }
        }
    }

    suspend fun handleWakeNow(body: ByteArray) {
        pendingWork.incrementAndGet()
        try {
            withEngine("wake-worker") { selo ->
                selo.handleWake(body)
            }
        } finally {
            pendingWork.decrementAndGet()
        }
    }

    fun setWakeTargetFromPush(url: String, p256dh: String, auth: String) {
        scope.launch {
            try {
                withEngine("wake-target") { selo ->
                    selo.setWakeTarget(url, p256dh.trimEnd('='), auth.trimEnd('='))
                }
                Push.notifyEndpointReady(true)
                val idle = synchronized(leasesLock) { leases.isEmpty() }
                if (idle && needsSync(dataDir(appContext).absolutePath)) {
                    SyncWorker.enqueue(appContext)
                }
            } catch (t: Throwable) {
                Log.e(TAG, "setWakeTarget failed", t)
                Push.notifyEndpointReady(false)
            }
        }
    }

    suspend fun setDeviceName(newName: String) {
        val updated = withEngine("setName") { selo ->
            selo.setName(newName)
            selo.name()
        }
        _name.value = updated
    }

    suspend fun syncNow() {
        withEngine("sync") { it.sync() }
    }

    suspend fun startPairing(): String = withEngine("startPairing") { it.startPairing() }

    fun stopPairingAsync() {
        scope.launch(Dispatchers.IO) {
            try {
                engine?.stopPairing()
            } catch (_: Throwable) {
            }
        }
    }

    suspend fun pair(link: String): Device = withEngine("pair") { it.pair(link) }

    suspend fun unpair(deviceId: String) {
        withEngine("unpair") { selo ->
            selo.unpair(deviceId)
            publishDevices(selo.devices())
        }
    }

    suspend fun setDeviceFeatures(deviceId: String, features: Features) {
        withEngine("set-device-features") { selo ->
            selo.setDeviceFeatures(deviceId, features)
            publishDevices(selo.devices())
        }
    }

    fun cancelTransfer(transferId: String) {
        scope.launch(Dispatchers.IO) {
            try {
                engine?.cancel(transferId)
            } catch (_: Throwable) {
            }
        }
    }

    fun cancelFromNotification(transferId: String, onDone: () -> Unit) {
        scope.launch {
            try {
                if (transferId.isEmpty()) {
                    val selo = engine
                    if (selo != null) {
                        withContext(Dispatchers.IO) {
                            selo.transfers()
                                .filter { !it.phase.isFinal() }
                                .forEach { selo.cancel(it.id) }
                        }
                    }
                } else {
                    Notifications.cancelWaiting(appContext, transferId)
                    val running = engine
                    if (running != null) {
                        withContext(Dispatchers.IO) { running.cancel(transferId) }
                    } else {
                        // Start briefly so queued transfer is removed from state.json and spool.
                        withEngine("cancel-queued") { selo ->
                            selo.cancel(transferId)
                            val deadline = System.currentTimeMillis() + 1_500L
                            while (System.currentTimeMillis() < deadline) {
                                val t = selo.transfers().firstOrNull { it.id == transferId }
                                if (t == null || t.phase.isFinal()) break
                                Thread.sleep(100)
                            }
                        }
                    }
                }
            } catch (t: Throwable) {
                Log.w(TAG, "cancelFromNotification failed", t)
            } finally {
                onDone()
            }
        }
    }

    fun clearFinished() {
        scope.launch(Dispatchers.IO) {
            val selo = engine ?: return@launch
            try {
                selo.clearFinished()
                _transfers.value = selo.transfers().reversed()
            } catch (_: Throwable) {
            }
        }
    }

    suspend fun isBusyNow(): Boolean {
        return pendingWork.get() > 0 || isEngineBusy()
    }

    suspend fun isPendingNow(): Boolean {
        return pendingWork.get() > 0 || isEnginePending()
    }

    private suspend fun isEngineBusy(): Boolean {
        val current = engine ?: return false
        return withContext(Dispatchers.IO) {
            runCatching { current.isBusy() }.getOrDefault(false)
        }
    }

    private suspend fun isEnginePending(): Boolean {
        val current = engine ?: return false
        return withContext(Dispatchers.IO) {
            runCatching { current.isPending() }.getOrDefault(false)
        }
    }

    suspend fun parkNow() {
        val current = engine ?: return
        withContext(Dispatchers.IO) {
            runCatching { current.park() }
                .onFailure { Log.w(TAG, "parkNow failed", it) }
        }
    }

    fun cachedDevices(): List<Device> {
        val live = _devices.value
        if (live.isNotEmpty() || engine != null) return live
        return readDeviceCache(appContext)
    }

    /** Whether anyone wants our calls or clipboard, without starting the engine to find out. */
    fun isWanted(content: String, shared: (Features) -> Boolean): Boolean =
        shared(features.value) && cachedDevices().any { shared(it.share) && content in it.receives }

    fun cachedDeviceName(deviceId: String): String {
        _devices.value.firstOrNull { it.id == deviceId }?.name?.let { return it }
        readDeviceCache(appContext).firstOrNull { it.id == deviceId }?.name?.let { return it }
        Shortcuts.cachedDeviceName(appContext, deviceId)?.let { return it }
        return appContext.getString(R.string.device)
    }

    private fun acquireMulticastLock() {
        // Only disable Wi-Fi multicast filtering during initial LAN discovery
        // and network handovers. Established links are unicast.
        multicastReleaseJob?.cancel()
        multicastReleaseJob = scope.launch(lifecycleDispatcher) {
            delay(25_000L)
            releaseMulticastLock()
        }
        if (multicastLock != null) return
        runCatching {
            val wifi = appContext.getSystemService(WifiManager::class.java) ?: return
            multicastLock = wifi.createMulticastLock("selo-mdns").apply {
                setReferenceCounted(false)
                acquire()
            }
        }.onFailure { Log.w(TAG, "Could not acquire MulticastLock", it) }
    }

    private fun releaseMulticastLock() {
        multicastReleaseJob?.cancel()
        multicastReleaseJob = null
        try {
            multicastLock?.let { if (it.isHeld) it.release() }
        } catch (_: Throwable) {
        }
        multicastLock = null
    }

    private fun releaseBurstWakeLock() {
        if (burstWakeLock.isHeld) burstWakeLock.release()
    }

    private fun registerNetworkCallback() {
        runCatching {
            val cm = appContext.getSystemService(ConnectivityManager::class.java) ?: return
            val stateLock = Any()
            // Ignore the callback's initial snapshot, but do notify the engine
            // when a network appears after a period without one.
            var currentNetwork: Network? = cm.activeNetwork
            var currentLinks: List<String>? = null
            val callback = object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) {
                    val notify = synchronized(stateLock) {
                        if (currentNetwork != network) {
                            currentNetwork = network
                            currentLinks = null
                            true
                        } else {
                            false
                        }
                    }
                    if (notify) scheduleNetworkChanged()
                }

                override fun onLinkPropertiesChanged(network: Network, linkProperties: LinkProperties) {
                    val snapshot = listOfNotNull(linkProperties.interfaceName) +
                        linkProperties.linkAddresses.map { it.toString() }.sorted()
                    val notify = synchronized(stateLock) {
                        if (currentNetwork != network) return
                        if (currentLinks == null) {
                            currentLinks = snapshot
                            false
                        } else if (snapshot != currentLinks) {
                            currentLinks = snapshot
                            true
                        } else {
                            false
                        }
                    }
                    if (notify) scheduleNetworkChanged()
                }

                override fun onLost(network: Network) {
                    val notify = synchronized(stateLock) {
                        if (currentNetwork == network) {
                            currentNetwork = null
                            currentLinks = null
                            true
                        } else {
                            false
                        }
                    }
                    if (notify) scheduleNetworkChanged()
                }
            }
            cm.registerDefaultNetworkCallback(callback)
            networkCallback = callback
        }.onFailure { Log.w(TAG, "Could not register NetworkCallback", it) }
    }

    private fun unregisterNetworkCallback() {
        val cb = networkCallback ?: return
        networkCallback = null
        try {
            val cm = appContext.getSystemService(ConnectivityManager::class.java)
            cm?.unregisterNetworkCallback(cb)
        } catch (_: Throwable) {
        }
    }

    private fun scheduleNetworkChanged() {
        networkNotifyJob?.cancel()
        networkNotifyJob = scope.launch(lifecycleDispatcher) {
            delay(250L)
            val current = engine ?: return@launch
            acquireMulticastLock()
            runCatching { current.networkChanged() }
                .onFailure { Log.w(TAG, "networkChanged failed", it) }
            scheduleReconnect()
        }
    }

    companion object {
        val CONTENT = listOf(
            "file", "text", "clipboard", "clipboard_image", "notification",
            "notification_dismiss", "call", "battery", "ringing", "media",
        )

        private val nativeInitialized = AtomicBoolean(false)

        fun ensureNativeInit(context: Context) {
            if (nativeInitialized.compareAndSet(false, true)) {
                Native.init(context.applicationContext)
                setFiles(PickedFiles(context.applicationContext.contentResolver))
            }
        }

        fun dataDir(context: Context): File = File(context.applicationContext.filesDir, "selo")

        fun downloadDir(): File =
            Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS)

        fun defaultDeviceName(context: Context): String {
            val global = runCatching {
                Settings.Global.getString(context.contentResolver, Settings.Global.DEVICE_NAME)
            }.getOrNull()
            return global?.takeIf { it.isNotBlank() } ?: Build.MODEL
        }

        fun deviceKind(context: Context): DeviceKind {
            return if (context.resources.configuration.smallestScreenWidthDp >= 600) {
                DeviceKind.TABLET
            } else {
                DeviceKind.PHONE
            }
        }

        /**
         * Rejects file:// URIs and content URIs belonging to this app so an external caller
         * cannot make our exported ShareActivity read private app files such as identity.key.
         */
        fun isAllowedExternalUri(context: Context, uri: Uri): Boolean {
            if (!"content".equals(uri.scheme, ignoreCase = true)) return false
            val authority = uri.authority?.takeIf { it.isNotBlank() } ?: return false
            val ownPackage = context.applicationContext.packageName
            if (authority.equals("$ownPackage.fileprovider", ignoreCase = true)) return false
            val provider = runCatching {
                context.packageManager.resolveContentProvider(authority, 0)
            }.getOrNull()
            if (provider?.packageName == ownPackage) return false
            return true
        }

        fun readDeviceCache(context: Context): List<Device> {
            val prefs = context.applicationContext
                .getSharedPreferences(DEVICE_CACHE_PREFS, Context.MODE_PRIVATE)
            val raw = prefs.getString(KEY_DEVICES_JSON, null)
            if (raw == null) {
                // Fallback for existing installs before the cache preference was written.
                return Shortcuts.cachedDevices(context)
            }
            return runCatching {
                val arr = JSONArray(raw)
                buildList(arr.length()) {
                    for (i in 0 until arr.length()) {
                        val obj = arr.getJSONObject(i)
                        val kind = runCatching { DeviceKind.valueOf(obj.getString("kind")) }
                            .getOrDefault(DeviceKind.PHONE)
                        add(
                            Device(
                                id = obj.getString("id"),
                                name = obj.getString("name"),
                                kind = kind,
                                connected = false,
                                versionNote = obj.optString("versionNote"),
                                lastSeenMs = obj.optLong("lastSeenMs").takeIf { it > 0 }?.toULong(),
                                share = Features(
                                    clipboard = obj.optBoolean("shareClipboard", true),
                                    notifications = obj.optBoolean("shareNotifications", true),
                                    calls = obj.optBoolean("shareCalls", true),
                                    media = obj.optBoolean("shareMedia", true),
                                ),
                                receives = obj.optString("receives", "").split(' ').filter { it.isNotEmpty() },
                            )
                        )
                    }
                }
            }.getOrDefault(emptyList())
        }

        private fun writeDeviceCacheIfChanged(context: Context, devices: List<Device>) {
            val arr = JSONArray()
            for (device in devices) {
                arr.put(
                    JSONObject().apply {
                        put("id", device.id)
                        put("name", device.name)
                        put("kind", device.kind.name)
                        put("versionNote", device.versionNote)
                        put("lastSeenMs", device.lastSeenMs?.toLong())
                        put("shareClipboard", device.share.clipboard)
                        put("shareNotifications", device.share.notifications)
                        put("shareCalls", device.share.calls)
                        put("shareMedia", device.share.media)
                        put("receives", device.receives.joinToString(" "))
                    }
                )
            }
            val encoded = arr.toString()
            val prefs = context.applicationContext
                .getSharedPreferences(DEVICE_CACHE_PREFS, Context.MODE_PRIVATE)
            if (prefs.getString(KEY_DEVICES_JSON, null) != encoded) {
                prefs.edit().putString(KEY_DEVICES_JSON, encoded).apply()
            }
        }

        private fun readFeatureCache(context: Context): Features {
            val prefs = context.getSharedPreferences(FEATURE_CACHE_PREFS, Context.MODE_PRIVATE)
            return Features(
                clipboard = prefs.getBoolean(KEY_CLIPBOARD, true),
                notifications = prefs.getBoolean(KEY_NOTIFICATIONS, true),
                calls = prefs.getBoolean(KEY_CALLS, true),
                media = prefs.getBoolean(KEY_MEDIA, true),
            )
        }

        private fun writeFeatureCache(context: Context, features: Features) {
            context.getSharedPreferences(FEATURE_CACHE_PREFS, Context.MODE_PRIVATE).edit()
                .putBoolean(KEY_CLIPBOARD, features.clipboard)
                .putBoolean(KEY_NOTIFICATIONS, features.notifications)
                .putBoolean(KEY_CALLS, features.calls)
                .putBoolean(KEY_MEDIA, features.media)
                .apply()
        }

        /** Files that were [picked] here stay readable after a restart, so the engine need not copy them. */
        fun openFilesFromUris(context: Context, uris: List<Uri>, picked: Boolean = false): List<OpenFile> {
            val resolver = context.contentResolver
            val opened = ArrayList<OpenFile>(uris.size)
            val regular = HashSet<Uri>()
            try {
                for (uri in uris) {
                    val pfd = resolver.openFileDescriptor(uri, "r") ?: throw java.io.IOException()
                    // A pipe has no length until it was read, so the engine has to copy it.
                    if (pfd.statSize >= 0) regular.add(uri)
                    val name = queryDisplayName(context, uri)
                    opened.add(OpenFile(fd = pfd.detachFd(), name = name))
                }
                if (!picked) return opened
                // Only now, so that a file that does not open leaves no access behind.
                val files = PickedFiles(resolver)
                val kept = files.keep(regular)
                return opened.zip(uris) { file, uri ->
                    if (uri !in kept) return@zip file
                    file.copy(uri = uri.toString(), modifiedMs = files.modified(uri))
                }
            } catch (t: Throwable) {
                closeOpenFiles(opened)
                throw t
            }
        }

        fun closeOpenFiles(files: List<OpenFile>) {
            for (file in files) {
                try {
                    ParcelFileDescriptor.adoptFd(file.fd).close()
                } catch (_: Throwable) {
                }
            }
        }

        fun readableError(appContext: Context, t: Throwable): String = when (t) {
            is SeloException -> t.message?.takeIf { it.isNotBlank() } ?: appContext.getString(R.string.transfer_failed)
            is SecurityException, is java.io.IOException -> appContext.getString(R.string.could_not_read_the_selected_file)
            else -> appContext.getString(R.string.could_not_start_transfer)
        }

        internal fun queryDisplayName(context: Context, uri: Uri): String {
            val resolver = context.contentResolver
            try {
                resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
                    ?.use { cursor ->
                        if (cursor.moveToFirst()) {
                            val idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                            if (idx >= 0) {
                                val value = cursor.getString(idx)
                                if (!value.isNullOrBlank()) return value
                            }
                        }
                    }
            } catch (_: Throwable) {
            }
            val segment = uri.lastPathSegment?.substringAfterLast('/')?.takeIf { it.isNotBlank() }
            if (segment != null && '.' in segment) return segment
            val mime = runCatching { resolver.getType(uri) }.getOrNull()
            val ext = mime?.let { MimeTypeMap.getSingleton().getExtensionFromMimeType(it) }
            val base = segment ?: "file"
            return if (!ext.isNullOrBlank()) "$base.$ext" else base
        }
    }
}

fun Phase.isFinal(): Boolean =
    this == Phase.DONE || this == Phase.FAILED || this == Phase.CANCELLED
