package io.github.fariszr.selo

import android.content.ClipboardManager
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.core.content.IntentCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import io.github.fariszr.selo.engine.Device
import io.github.fariszr.selo.ui.MainScreen
import io.github.fariszr.selo.ui.RequestLocalNetwork
import io.github.fariszr.selo.ui.PairingScreen
import io.github.fariszr.selo.ui.SettingsSheet
import io.github.fariszr.selo.ui.SeloTheme
import io.github.fariszr.selo.ui.SetupSheet
import io.github.fariszr.selo.ui.inspectSetupState
import io.github.fariszr.selo.ui.isSetupShown
import io.github.fariszr.selo.ui.markSetupShown
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

class MainActivity : ComponentActivity() {
    private var lease: Core.Lease? = null
    private val clipChangedListener = ClipboardManager.OnPrimaryClipChangedListener {
        if (hasWindowFocus() && seloCore.features.value.clipboard && seloCore.cachedDevices().isNotEmpty()) {
            ClipboardSync.readAndPush(this, seloCore, explicit = false)
        }
    }

    private data class PendingShare(
        val uris: List<Uri>,
        val text: String?,
    )

    private var showPairing by mutableStateOf(false)
    private var showSettings by mutableStateOf(false)
    private var showSetup by mutableStateOf(false)
    private var receiveLink by mutableStateOf<String?>(null)
    private var pendingDeepLink by mutableStateOf<String?>(null)
    private var pendingShortcutDeviceId by mutableStateOf<String?>(null)
    private var pendingShare by mutableStateOf<PendingShare?>(null)

    @OptIn(ExperimentalMaterial3ExpressiveApi::class)
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        if (savedInstanceState == null) {
            handleIntent(intent)
        }
        // The notification may be blocked, and this is where people look next.
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                Ringer.asker.filterNotNull().collect {
                    startActivity(Intent(this@MainActivity, RingActivity::class.java))
                }
            }
        }

        setContent {
            SeloTheme {
                val core = seloCore
                val devices by core.devices.collectAsState()
                val transfers by core.transfers.collectAsState()
                val deviceName by core.name.collectAsState()
                val features by core.features.collectAsState()
                val scope = rememberCoroutineScope()

                var pickTargetDevice by remember { mutableStateOf<Device?>(null) }
                var deepLinkPairing by remember { mutableStateOf(false) }
                var deepLinkError by remember { mutableStateOf<String?>(null) }
                var setupDismissed by remember { mutableStateOf(false) }
                var setupState by remember { mutableStateOf(inspectSetupState(this@MainActivity)) }

                LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
                    setupState = inspectSetupState(this@MainActivity)
                }

                fun maybeShowSetup() {
                    val current = inspectSetupState(this@MainActivity)
                    setupState = current
                    if (current.needsAttention(features)) {
                        showSetup = true
                    }
                }

                fun sendPendingShareIfAny(device: Device) {
                    val share = pendingShare ?: return
                    pendingShare = null
                    val content = if (share.uris.isNotEmpty()) "file" else "text"
                    if (content !in device.receives) {
                        val msg = getString(R.string.device_unavailable, device.name)
                        Notifications.showSendFailed(this@MainActivity, device.name, msg)
                        Toast.makeText(this@MainActivity, msg, Toast.LENGTH_SHORT).show()
                        return
                    }
                    scope.launch {
                        val result = withContext(Dispatchers.IO) {
                            runCatching {
                                if (share.uris.isNotEmpty()) {
                                    val safeUris = share.uris.filter {
                                        Core.isAllowedExternalUri(this@MainActivity, it)
                                    }
                                    val files = Core.openFilesFromUris(this@MainActivity, safeUris)
                                    if (files.isEmpty()) error(getString(R.string.could_not_read_shared_files))
                                    core.sendFiles(device.id, files, device.name)
                                } else if (!share.text.isNullOrEmpty()) {
                                    core.sendText(device.id, share.text, device.name)
                                }
                            }
                        }
                        result.onSuccess {
                            Toast.makeText(
                                this@MainActivity,
                                getString(R.string.sending_to, device.name),
                                Toast.LENGTH_SHORT,
                            ).show()
                        }.onFailure { err ->
                            val msg = Core.readableError(this@MainActivity, err)
                            Notifications.showSendFailed(this@MainActivity, device.name, msg)
                            Toast.makeText(this@MainActivity, msg, Toast.LENGTH_SHORT).show()
                        }
                    }
                }

                val filePicker = rememberLauncherForActivityResult(
                    ActivityResultContracts.GetMultipleContents(),
                ) { uris ->
                    val target = pickTargetDevice
                    pickTargetDevice = null
                    if (target == null || uris.isEmpty()) return@rememberLauncherForActivityResult
                    scope.launch {
                        val result = withContext(Dispatchers.IO) {
                            runCatching {
                                val files = Core.openFilesFromUris(this@MainActivity, uris)
                                if (files.isEmpty()) error(getString(R.string.could_not_read_selected_files))
                                core.sendFiles(target.id, files, target.name)
                            }
                        }
                        result.onSuccess {
                            Toast.makeText(
                                this@MainActivity,
                                getString(R.string.sending_to, target.name),
                                Toast.LENGTH_SHORT,
                            ).show()
                        }.onFailure { err ->
                            val msg = Core.readableError(this@MainActivity, err)
                            Notifications.showSendFailed(this@MainActivity, target.name, msg)
                            Toast.makeText(this@MainActivity, msg, Toast.LENGTH_SHORT).show()
                        }
                    }
                }

                // Register for push when the app is opened with at least one paired device.
                LaunchedEffect(devices.isNotEmpty()) {
                    if (devices.isNotEmpty()) {
                        if (!isSetupShown(this@MainActivity)) {
                            maybeShowSetup()
                        }
                        Push.ensureRegistered(this@MainActivity, this@MainActivity, core)
                    }
                }

                // Launcher long-press on a device shortcut opens the file picker for that device.
                LaunchedEffect(pendingShortcutDeviceId, devices) {
                    val id = pendingShortcutDeviceId ?: return@LaunchedEffect
                    val device = devices.firstOrNull { it.id == id } ?: return@LaunchedEffect
                    pendingShortcutDeviceId = null
                    if ("file" !in device.receives) return@LaunchedEffect
                    pickTargetDevice = device
                    filePicker.launch("*/*")
                }

                RequestLocalNetwork(showPairing || pendingDeepLink != null)
                if (showPairing) {
                    PairingScreen(
                        core = core,
                        activity = this@MainActivity,
                        onPairedDone = { device ->
                            val wasFirst = devices.size <= 1
                            showPairing = false
                            sendPendingShareIfAny(device)
                            if (wasFirst) {
                                maybeShowSetup()
                            }
                        },
                        onClose = {
                            showPairing = false
                            pendingShare = null
                        },
                    )
                } else {
                    val missingItems = setupState.missingItems(features)
                    MainScreen(
                        receiveLink = receiveLink,
                        onLinkHandled = { receiveLink = null },
                        devices = devices,
                        transfers = transfers,
                        missingPermissionsSummary = if (!setupDismissed && missingItems.isNotEmpty()) {
                            missingItems.joinToString(", ") { getString(it) }
                        } else {
                            null
                        },
                        onOpenSetup = { showSetup = true },
                        onDismissSetupBanner = {
                            setupDismissed = true
                            markSetupShown(this@MainActivity)
                        },
                        onDeviceClick = { device ->
                            pickTargetDevice = device
                            filePicker.launch("*/*")
                        },
                        onSendText = { device, text ->
                            core.sendText(device.id, text, device.name)
                            Toast.makeText(
                                this@MainActivity,
                                getString(R.string.sending_to, device.name),
                                Toast.LENGTH_SHORT,
                            ).show()
                        },
                        onSendClipboard = { device ->
                            val status = ClipboardSync.readAndPushStatus(
                                this@MainActivity,
                                core,
                                explicit = true,
                                deviceIds = listOf(device.id),
                                keepAliveService = true,
                                onDelivered = { ok ->
                                    runOnUiThread {
                                        Toast.makeText(
                                            this@MainActivity,
                                            if (ok) getString(R.string.clipboard_sent_to, device.name) else getString(R.string.could_not_send_clipboard),
                                            Toast.LENGTH_SHORT,
                                        ).show()
                                    }
                                },
                            )
                            val msg = if (status == ClipboardSync.ReadStatus.Sent) {
                                getString(R.string.sending_clipboard_to, device.name)
                            } else {
                                getString(status.message)
                            }
                            Toast.makeText(this@MainActivity, msg, Toast.LENGTH_SHORT).show()
                        },
                        onSendClipboardToAll = {
                            val status = ClipboardSync.readAndPushStatus(
                                this@MainActivity,
                                core,
                                explicit = true,
                                keepAliveService = true,
                                onDelivered = { ok ->
                                    runOnUiThread {
                                        Toast.makeText(
                                            this@MainActivity,
                                            if (ok) getString(R.string.clipboard_sent) else getString(R.string.could_not_send_clipboard),
                                            Toast.LENGTH_SHORT,
                                        ).show()
                                    }
                                },
                            )
                            Toast.makeText(this@MainActivity, status.message, Toast.LENGTH_SHORT).show()
                        },
                        onRing = { device, on ->
                            core.ring(device.id, on) { message ->
                                runOnUiThread {
                                    Toast.makeText(this@MainActivity, message, Toast.LENGTH_SHORT).show()
                                }
                            }
                        },
                        onDeviceFeaturesChange = { device, updated ->
                            scope.launch {
                                runCatching { core.setDeviceFeatures(device.id, updated) }
                                    .onFailure {
                                        Toast.makeText(
                                            this@MainActivity,
                                            it.message ?: getString(R.string.could_not_update_sharing_settings),
                                            Toast.LENGTH_SHORT,
                                        ).show()
                                    }
                            }
                        },
                        onRemoveDevice = { device ->
                            scope.launch {
                                runCatching { core.unpair(device.id) }
                                    .onFailure {
                                        Toast.makeText(
                                            this@MainActivity,
                                            it.message ?: getString(R.string.could_not_remove_device),
                                            Toast.LENGTH_SHORT,
                                        ).show()
                                    }
                            }
                        },
                        onCancelTransfer = { transfer ->
                            core.cancelTransfer(transfer.id)
                        },
                        onClearFinished = {
                            core.clearFinished()
                        },
                        onAddDevice = {
                            showPairing = true
                        },
                        onOpenSettings = {
                            showSettings = true
                        },
                    )
                }

                if (showSettings) {
                    SettingsSheet(
                        deviceName = deviceName,
                        features = features,
                        onFeaturesChange = core::setFeatures,
                        onRename = { newName ->
                            scope.launch {
                                try {
                                    core.setDeviceName(newName)
                                } catch (_: Throwable) {
                                }
                            }
                        },
                        onOpenSetup = { showSetup = true },
                        onDismiss = { showSettings = false },
                    )
                }

                if (showSetup) {
                    SetupSheet(
                        features = features,
                        onDismiss = {
                            showSetup = false
                            setupState = inspectSetupState(this@MainActivity)
                        },
                    )
                }

                pendingDeepLink?.let { link ->
                    AlertDialog(
                        onDismissRequest = {
                            if (!deepLinkPairing) {
                                pendingDeepLink = null
                                deepLinkError = null
                            }
                        },
                        title = { Text(getString(R.string.pair_with_this_device)) },
                        text = {
                            when {
                                deepLinkPairing -> LoadingIndicator()
                                deepLinkError != null -> Text(deepLinkError.orEmpty())
                                else -> Text(getString(R.string.it_joins_your_network_and_files))
                            }
                        },
                        confirmButton = {
                            if (!deepLinkPairing) {
                                TextButton(
                                    onClick = {
                                        deepLinkPairing = true
                                        deepLinkError = null
                                        val hadNone = devices.isEmpty()
                                        scope.launch {
                                            Push.ensureRegistered(
                                                this@MainActivity,
                                                this@MainActivity,
                                                core,
                                                waitTimeoutMs = 3_500L,
                                            )
                                            runCatching { core.pair(link) }
                                                .onSuccess { paired ->
                                                    deepLinkPairing = false
                                                    pendingDeepLink = null
                                                    Toast.makeText(
                                                        this@MainActivity,
                                                        getString(R.string.paired_with, paired.name),
                                                        Toast.LENGTH_SHORT,
                                                    ).show()
                                                    if (hadNone) {
                                                        maybeShowSetup()
                                                    }
                                                }
                                                .onFailure { err ->
                                                    deepLinkPairing = false
                                                    deepLinkError = err.message ?: getString(R.string.could_not_pair)
                                                }
                                        }
                                    },
                                ) {
                                    Text(getString(R.string.pair))
                                }
                            }
                        },
                        dismissButton = {
                            if (!deepLinkPairing) {
                                TextButton(
                                    onClick = {
                                        pendingDeepLink = null
                                        deepLinkError = null
                                    },
                                ) {
                                    Text(getString(R.string.cancel))
                                }
                            }
                        },
                    )
                }
            }
        }
    }

    override fun onStart() {
        super.onStart()
        seloCore.setForeground(true)
        lease = seloCore.acquire("MainActivity")
        ConnectionService.refresh(this)
        Ringer.recover(this)
        try {
            getSystemService(ClipboardManager::class.java)
                ?.addPrimaryClipChangedListener(clipChangedListener)
        } catch (_: Throwable) {
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        // Wait one frame so Android 15/16 finishes granting focus before reading the clipboard.
        if (hasFocus && seloCore.features.value.clipboard && seloCore.cachedDevices().isNotEmpty()) {
            window.decorView.post {
                if (hasWindowFocus() && seloCore.features.value.clipboard && seloCore.cachedDevices().isNotEmpty()) {
                    ClipboardSync.readAndPush(this, seloCore, explicit = false)
                }
            }
        }
    }

    override fun onStop() {
        try {
            getSystemService(ClipboardManager::class.java)
                ?.removePrimaryClipChangedListener(clipChangedListener)
        } catch (_: Throwable) {
        }
        seloCore.setForeground(false)
        lease?.close()
        lease = null
        super.onStop()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIntent(intent)
    }

    private fun handleIntent(intent: Intent?) {
        if (intent == null) return
        when (intent.action) {
            Intent.ACTION_VIEW -> {
                val data = intent.data
                if (data?.scheme == "selo" && data.host == "receive") {
                    showPairing = false
                    showSetup = false
                    showSettings = false
                    receiveLink = data.toString()
                } else if (data?.scheme == "selo" && data.host == "pair") {
                    pendingDeepLink = data.toString()
                }
            }
            Shortcuts.ACTION_SEND_TO_DEVICE -> {
                val deviceId = intent.getStringExtra(Shortcuts.EXTRA_DEVICE_ID)
                if (!deviceId.isNullOrBlank()) {
                    pendingShortcutDeviceId = deviceId
                }
            }
            ACTION_PAIR_AND_SHARE -> {
                val uris = IntentCompat.getParcelableArrayListExtra(
                    intent,
                    EXTRA_SHARE_URIS,
                    Uri::class.java,
                ).orEmpty()
                val text = intent.getStringExtra(EXTRA_SHARE_TEXT)
                if (uris.isNotEmpty() || !text.isNullOrEmpty()) {
                    pendingShare = PendingShare(uris = uris, text = text)
                    showPairing = true
                }
            }
        }
    }

    companion object {
        const val ACTION_PAIR_AND_SHARE = "io.github.fariszr.selo.action.PAIR_AND_SHARE"
        const val EXTRA_SHARE_URIS = "io.github.fariszr.selo.extra.SHARE_URIS"
        const val EXTRA_SHARE_TEXT = "io.github.fariszr.selo.extra.SHARE_TEXT"
    }
}
