package io.github.fariszr.selo

import android.Manifest
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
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
import androidx.core.content.ContextCompat
import androidx.core.content.IntentCompat
import androidx.lifecycle.lifecycleScope
import io.github.fariszr.selo.engine.Device
import io.github.fariszr.selo.ui.MainScreen
import io.github.fariszr.selo.ui.PairingScreen
import io.github.fariszr.selo.ui.SettingsSheet
import io.github.fariszr.selo.ui.SeloTheme
import kotlinx.coroutines.Dispatchers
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
    private var pendingDeepLink by mutableStateOf<String?>(null)
    private var pendingShortcutDeviceId by mutableStateOf<String?>(null)
    private var pendingShare by mutableStateOf<PendingShare?>(null)
    private var pickingFilesForDevice = false

    @OptIn(ExperimentalMaterial3ExpressiveApi::class)
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        if (savedInstanceState == null) {
            handleIntent(intent)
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

                val notificationPermissionLauncher = rememberLauncherForActivityResult(
                    ActivityResultContracts.RequestPermission(),
                ) { /* User choice respected */ }

                fun maybeAskNotificationsAfterPairing() {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                        val prefs = getSharedPreferences("selo_prompts", Context.MODE_PRIVATE)
                        if (prefs.getBoolean("notifications_asked", false)) return
                        val granted = ContextCompat.checkSelfPermission(
                            this@MainActivity,
                            Manifest.permission.POST_NOTIFICATIONS,
                        ) == PackageManager.PERMISSION_GRANTED
                        if (!granted) {
                            prefs.edit().putBoolean("notifications_asked", true).apply()
                            notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                        }
                    }
                }

                fun sendPendingShareIfAny(device: Device) {
                    val share = pendingShare ?: return
                    pendingShare = null
                    scope.launch {
                        val result = withContext(Dispatchers.IO) {
                            runCatching {
                                if (share.uris.isNotEmpty()) {
                                    val safeUris = share.uris.filter {
                                        Core.isAllowedExternalUri(this@MainActivity, it)
                                    }
                                    val files = Core.openFilesFromUris(this@MainActivity, safeUris)
                                    if (files.isEmpty()) error("Could not read shared files")
                                    core.sendFiles(device.id, files, device.name)
                                } else if (!share.text.isNullOrEmpty()) {
                                    core.sendText(device.id, share.text, device.name)
                                }
                            }
                        }
                        result.onSuccess {
                            Toast.makeText(
                                this@MainActivity,
                                "Sending to ${device.name}",
                                Toast.LENGTH_SHORT,
                            ).show()
                        }.onFailure { err ->
                            val msg = Core.readableError(err)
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
                    pickingFilesForDevice = false
                    if (target == null || uris.isEmpty()) return@rememberLauncherForActivityResult
                    scope.launch {
                        val result = withContext(Dispatchers.IO) {
                            runCatching {
                                val files = Core.openFilesFromUris(this@MainActivity, uris)
                                if (files.isEmpty()) error("Could not read selected files")
                                core.sendFiles(target.id, files, target.name)
                            }
                        }
                        result.onSuccess {
                            Toast.makeText(
                                this@MainActivity,
                                "Sending to ${target.name}",
                                Toast.LENGTH_SHORT,
                            ).show()
                        }.onFailure { err ->
                            val msg = Core.readableError(err)
                            Notifications.showSendFailed(this@MainActivity, target.name, msg)
                            Toast.makeText(this@MainActivity, msg, Toast.LENGTH_SHORT).show()
                        }
                    }
                }

                // Register for push when the app is opened with at least one paired device.
                LaunchedEffect(devices.isNotEmpty()) {
                    if (devices.isNotEmpty()) {
                        maybeAskNotificationsAfterPairing()
                        Push.ensureRegistered(this@MainActivity, this@MainActivity, core)
                        core.probe()
                    }
                }

                // Launcher long-press on a device shortcut opens the file picker for that device.
                LaunchedEffect(pendingShortcutDeviceId, devices) {
                    val id = pendingShortcutDeviceId ?: return@LaunchedEffect
                    val device = devices.firstOrNull { it.id == id } ?: return@LaunchedEffect
                    pendingShortcutDeviceId = null
                    pickTargetDevice = device
                    pickingFilesForDevice = true
                    filePicker.launch("*/*")
                }

                if (showPairing) {
                    PairingScreen(
                        core = core,
                        activity = this@MainActivity,
                        onPairedDone = { device ->
                            val wasFirst = devices.size <= 1
                            showPairing = false
                            sendPendingShareIfAny(device)
                            if (wasFirst) {
                                maybeAskNotificationsAfterPairing()
                            }
                        },
                        onClose = {
                            showPairing = false
                            pendingShare = null
                        },
                    )
                } else {
                    MainScreen(
                        devices = devices,
                        transfers = transfers,
                        onDeviceClick = { device ->
                            pickTargetDevice = device
                            pickingFilesForDevice = true
                            filePicker.launch("*/*")
                        },
                        onSendText = { device, text ->
                            core.sendText(device.id, text, device.name)
                            Toast.makeText(
                                this@MainActivity,
                                "Sending to ${device.name}",
                                Toast.LENGTH_SHORT,
                            ).show()
                        },
                        onSendClipboard = { device ->
                            val status = ClipboardSync.readAndPushStatus(
                                this@MainActivity,
                                core,
                                explicit = true,
                                deviceIds = listOf(device.id),
                            )
                            val msg = when (status) {
                                ClipboardSync.ReadStatus.Sent -> "Clipboard sent to ${device.name}"
                                ClipboardSync.ReadStatus.Empty -> "Clipboard is empty"
                                ClipboardSync.ReadStatus.Sensitive -> "Private clipboard not sent"
                                ClipboardSync.ReadStatus.TooLarge -> "Clipboard text is too long"
                            }
                            Toast.makeText(this@MainActivity, msg, Toast.LENGTH_SHORT).show()
                        },
                        onSendClipboardToAll = {
                            val status = ClipboardSync.readAndPushStatus(
                                this@MainActivity,
                                core,
                                explicit = true,
                            )
                            val msg = when (status) {
                                ClipboardSync.ReadStatus.Sent -> "Clipboard sent"
                                ClipboardSync.ReadStatus.Empty -> "Clipboard is empty"
                                ClipboardSync.ReadStatus.Sensitive -> "Private clipboard not sent"
                                ClipboardSync.ReadStatus.TooLarge -> "Clipboard text is too long"
                            }
                            Toast.makeText(this@MainActivity, msg, Toast.LENGTH_SHORT).show()
                        },
                        onDeviceFeaturesChange = { device, updated ->
                            scope.launch {
                                runCatching { core.setDeviceFeatures(device.id, updated) }
                                    .onFailure {
                                        Toast.makeText(
                                            this@MainActivity,
                                            it.message ?: "Could not update sharing settings",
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
                                            it.message ?: "Could not remove device",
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
                        onDismiss = { showSettings = false },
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
                        title = { Text("Pair with this device?") },
                        text = {
                            when {
                                deepLinkPairing -> LoadingIndicator()
                                deepLinkError != null -> Text(deepLinkError.orEmpty())
                                else -> Text("It joins your network, and files between your devices arrive without asking.")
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
                                                        "Paired with ${paired.name}",
                                                        Toast.LENGTH_SHORT,
                                                    ).show()
                                                    if (hadNone) {
                                                        maybeAskNotificationsAfterPairing()
                                                    }
                                                }
                                                .onFailure { err ->
                                                    deepLinkPairing = false
                                                    deepLinkError = err.message ?: "Could not pair"
                                                }
                                        }
                                    },
                                ) {
                                    Text("Pair")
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
                                    Text("Cancel")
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
        runCatching {
            getSystemService(ClipboardManager::class.java)
                ?.addPrimaryClipChangedListener(clipChangedListener)
        }
        if (!pickingFilesForDevice) {
            lifecycleScope.launch {
                try {
                    seloCore.probe()
                } catch (_: Throwable) {
                }
            }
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
        runCatching {
            getSystemService(ClipboardManager::class.java)
                ?.removePrimaryClipChangedListener(clipChangedListener)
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
                if (data?.scheme == "selo" && data.host == "pair") {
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
