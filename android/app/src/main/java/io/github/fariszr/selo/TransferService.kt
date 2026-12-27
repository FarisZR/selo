package io.github.fariszr.selo

import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.IBinder
import android.os.PowerManager
import android.util.Log
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import io.github.fariszr.selo.engine.needsSync
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

private const val TAG = "TransferService"
private const val WAKELOCK_TIMEOUT_MS = 10 * 60 * 1000L
private const val POLL_INTERVAL_MS = 1_000L
private const val NOTIFY_MIN_INTERVAL_MS = 350L

class TransferService : Service() {
    private val serviceScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private var lease: Core.Lease? = null
    private var wakeLock: PowerManager.WakeLock? = null
    private var monitorJob: Job? = null
    private var notifyJob: Job? = null
    private var lastNotifyAt = 0L
    // Main-thread owned so onStartCommand and stopSelfResult never interleave.
    private var latestStartId = 0
    @Volatile
    private var burstOnly = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        latestStartId = startId
        activeInstance = this

        val core = seloCore
        startForeground(
            Notifications.ONGOING_ID,
            Notifications.buildOngoing(this, core.transfers.value),
            ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
        )

        acquireWakeLock()
        if (lease == null) {
            lease = core.acquire("TransferService")
        }

        if (intent?.action == ACTION_BURST) {
            if (activeInstance === this && !core.hasPendingWork) {
                burstOnly = true
            } else if (core.transfers.value.none { !it.phase.isFinal() }) {
                burstOnly = true
            }
        } else {
            burstOnly = false
        }

        if (intent?.action == ACTION_WAKE) {
            val body = intent.getByteArrayExtra(EXTRA_WAKE_BODY)
            if (body != null) {
                core.handleWakeAsync(body)
            }
        }

        ensureObserversRunning(core)
        return START_NOT_STICKY
    }

    override fun onTimeout(startId: Int, fgsType: Int) {
        Log.w(TAG, "Foreground service timeout reached; parking and scheduling SyncWorker")
        if (activeInstance === this) activeInstance = null
        notifyJob?.cancel()
        monitorJob?.cancel()
        val core = seloCore
        runBlocking {
            withTimeoutOrNull(2_000L) {
                handleUnfinishedBeforeStop(core)
            }
        }
        releaseResources()
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    override fun onDestroy() {
        if (activeInstance === this) activeInstance = null
        releaseResources()
        stopForeground(STOP_FOREGROUND_REMOVE)
        serviceScope.cancel()
        super.onDestroy()
    }

    private fun ensureObserversRunning(core: Core) {
        if (notifyJob?.isActive != true) {
            notifyJob = serviceScope.launch {
                core.transfers.collect { list ->
                    val now = System.currentTimeMillis()
                    val force = list.any { it.phase.isFinal() } || now - lastNotifyAt >= NOTIFY_MIN_INTERVAL_MS
                    if (force && activeInstance === this@TransferService) {
                        lastNotifyAt = now
                        updateOngoingNotification(list)
                    }
                }
            }
        }

        if (monitorJob?.isActive != true) {
            monitorJob = serviceScope.launch {
                // Give engine startup and pending commands a moment before first idle check.
                delay(POLL_INTERVAL_MS)
                while (isActive) {
                    refreshWakeLock()
                    val busy = if (burstOnly) {
                        core.hasPendingWork || core.isPendingNow()
                    } else {
                        core.hasPendingWork || core.isBusyNow()
                    }
                    if (!busy) {
                        val candidateStartId = withContext(Dispatchers.Main) { latestStartId }
                        handleUnfinishedBeforeStop(core)
                        // Re-check busy and call stopSelfResult on Main so onStartCommand cannot race.
                        val stillBusy = if (burstOnly) {
                            core.hasPendingWork || core.isPendingNow()
                        } else {
                            core.hasPendingWork || core.isBusyNow()
                        }
                        val stopped = if (stillBusy) {
                            false
                        } else {
                            withContext(Dispatchers.Main) {
                                if (latestStartId != candidateStartId || core.hasPendingWork) {
                                    Log.d(TAG, "Stop aborted: newer startId ($latestStartId != $candidateStartId)")
                                    false
                                } else if (stopSelfResult(candidateStartId)) {
                                    Log.d(TAG, "Stopped cleanly for startId=$candidateStartId")
                                    if (activeInstance === this@TransferService) activeInstance = null
                                    true
                                } else {
                                    Log.d(TAG, "stopSelfResult($candidateStartId) returned false; staying alive")
                                    false
                                }
                            }
                        }
                        if (stopped) {
                            // Leave resource release to onDestroy(); never cancel monitorJob while alive.
                            return@launch
                        }
                    }
                    delay(POLL_INTERVAL_MS)
                }
            }
        }
    }

    private suspend fun handleUnfinishedBeforeStop(core: Core) {
        val unfinishedOutgoing = core.transfers.value.filter {
            !it.incoming && !it.phase.isFinal()
        }
        if (unfinishedOutgoing.isNotEmpty()) {
            core.parkNow()
            SyncWorker.enqueue(this)
            for (transfer in unfinishedOutgoing) {
                Notifications.showWaiting(this, transfer)
            }
        } else if (needsSync(Core.dataDir(this).absolutePath)) {
            SyncWorker.enqueue(this)
        }
    }

    private fun updateOngoingNotification(transfers: List<io.github.fariszr.selo.engine.Transfer>) {
        if (!Notifications.canPost(this)) return
        try {
            NotificationManagerCompat.from(this)
                .notify(Notifications.ONGOING_ID, Notifications.buildOngoing(this, transfers))
        } catch (_: SecurityException) {
            // Permission may have been revoked.
        }
    }

    private fun acquireWakeLock() {
        val existing = wakeLock
        if (existing != null && existing.isHeld) return
        val pm = getSystemService(PowerManager::class.java) ?: return
        wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "selo:transfer").apply {
            setReferenceCounted(false)
            acquire(WAKELOCK_TIMEOUT_MS)
        }
    }

    private fun refreshWakeLock() {
        val wl = wakeLock ?: return
        try {
            wl.acquire(WAKELOCK_TIMEOUT_MS)
        } catch (_: Throwable) {
        }
    }

    private fun releaseResources() {
        lease?.close()
        lease = null
        try {
            wakeLock?.let { if (it.isHeld) it.release() }
        } catch (_: Throwable) {
        }
        wakeLock = null
    }

    companion object {
        private const val ACTION_START = "io.github.fariszr.selo.action.START_TRANSFER"
        private const val ACTION_WAKE = "io.github.fariszr.selo.action.WAKE_TRANSFER"
        private const val ACTION_BURST = "io.github.fariszr.selo.action.BURST"
        private const val EXTRA_WAKE_BODY = "wake_body"

        @Volatile
        private var activeInstance: TransferService? = null

        val isRunning: Boolean
            get() = activeInstance != null

        fun start(context: Context) {
            val intent = Intent(context.applicationContext, TransferService::class.java).apply {
                action = ACTION_START
            }
            ContextCompat.startForegroundService(context.applicationContext, intent)
        }

        fun startForWake(context: Context, body: ByteArray) {
            val intent = Intent(context.applicationContext, TransferService::class.java).apply {
                action = ACTION_WAKE
                putExtra(EXTRA_WAKE_BODY, body)
            }
            ContextCompat.startForegroundService(context.applicationContext, intent)
        }

        fun startForBurst(context: Context) {
            val intent = Intent(context.applicationContext, TransferService::class.java).apply {
                action = ACTION_BURST
            }
            ContextCompat.startForegroundService(context.applicationContext, intent)
        }
    }
}
