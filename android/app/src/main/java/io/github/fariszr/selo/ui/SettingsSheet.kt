package io.github.fariszr.selo.ui

import android.Manifest
import android.app.ActivityManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.ContextCompat
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import io.github.fariszr.selo.BuildConfig
import io.github.fariszr.selo.ConnectionMode
import io.github.fariszr.selo.ConnectionService
import io.github.fariszr.selo.Core
import io.github.fariszr.selo.seloCore
import kotlinx.coroutines.launch
import io.github.fariszr.selo.ClipboardAccess
import io.github.fariszr.selo.Notifications
import io.github.fariszr.selo.Ringer
import io.github.fariszr.selo.SeloNotificationListener
import io.github.fariszr.selo.engine.Features

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsSheet(
    deviceName: String,
    features: Features,
    onFeaturesChange: (Features) -> Unit,
    onRename: (String) -> Unit,
    onOpenSetup: () -> Unit,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    val sheetState = rememberBottomSheetState(
        initialValue = SheetValue.Hidden,
        enabledValues = setOf(SheetValue.Expanded, SheetValue.Hidden),
    )
    var showRenameDialog by remember { mutableStateOf(false) }
    var showLicencesDialog by remember { mutableStateOf(false) }

    var batteryStatus by remember(context) { mutableStateOf(inspectBatteryStatus(context)) }
    val vendorAutostart = remember(context) { resolveVendorAutostartIntent(context) }

    var ringable by remember { mutableStateOf(Ringer.enabled(context)) }
    var automaticClipboard by remember { mutableStateOf(ClipboardAccess.enabled(context)) }
    var canReadNotifications by remember {
        mutableStateOf(SeloNotificationListener.isAccessGranted(context))
    }
    var canPostNotifications by remember {
        mutableStateOf(Notifications.canPost(context))
    }
    var canReadPhoneState by remember {
        mutableStateOf(
            ContextCompat.checkSelfPermission(context, Manifest.permission.READ_PHONE_STATE) ==
                PackageManager.PERMISSION_GRANTED,
        )
    }
    val phonePermissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { granted -> canReadPhoneState = granted }
    // The user may be coming back from granting permissions.
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
        batteryStatus = inspectBatteryStatus(context)
        automaticClipboard = ClipboardAccess.enabled(context)
        canReadNotifications = SeloNotificationListener.isAccessGranted(context)
        canPostNotifications = Notifications.canPost(context)
        canReadPhoneState = ContextCompat.checkSelfPermission(
            context,
            Manifest.permission.READ_PHONE_STATE,
        ) == PackageManager.PERMISSION_GRANTED
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .navigationBarsPadding()
                .padding(horizontal = 20.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = "Settings",
                style = MaterialTheme.typography.headlineSmall,
                modifier = Modifier.padding(horizontal = 4.dp, vertical = 4.dp),
            )

            SettingsRow(
                title = "Device name",
                subtitle = deviceName,
                onClick = { showRenameDialog = true },
            )

            ConnectionSettings()
            RelaySettings()
            SettingsRow(
                title = "Setup guide",
                subtitle = "Review permissions and clipboard sharing",
                onClick = {
                    onDismiss()
                    onOpenSetup()
                },
            )

            if (!canPostNotifications) {
                SettingsRow(
                    title = "Allow notifications",
                    subtitle = "Turn on notifications to see received files and alerts",
                    onClick = { openAppNotificationSettings(context) },
                )
            }

            if (batteryStatus.needsAttention) {
                SettingsRow(
                    title = "Allow background activity",
                    subtitle = if (batteryStatus.backgroundRestricted) {
                        "Android may stop Selo when you leave the app."
                    } else {
                        "Allow unrestricted use to stay reachable when the screen is off."
                    },
                    onClick = { openBatterySettings(context, batteryStatus.backgroundRestricted) },
                )
            } else {
                SettingsRow(
                    title = "Background activity",
                    subtitle = "Allowed",
                    onClick = { openBatterySettings(context, false) },
                )
            }

            if (vendorAutostart != null) {
                SettingsRow(
                    title = "Autostart",
                    subtitle = "Allow Selo to reconnect after a restart",
                    onClick = {
                        try {
                            context.startActivity(vendorAutostart)
                        } catch (_: Throwable) {
                        }
                    },
                )
            }

            SectionLabel("Continuity")

            SwitchRow(
                title = "Shared clipboard",
                subtitle = "Share copied text with your paired devices. Text marked sensitive stays here.",
                checked = features.clipboard,
                onCheckedChange = { onFeaturesChange(features.copy(clipboard = it)) },
            )
            if (features.clipboard && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                SettingsRow(
                    title = "Automatic clipboard",
                    subtitle = if (automaticClipboard) "On · Send when Android shows a copy preview"
                    else "Enable Selo automatic clipboard in Accessibility to send what you copy in other apps",
                    onClick = { openClipboardAccess(context) },
                )
            }
            NotificationAccessRow(
                title = "Mirror notifications",
                subtitle = "Choose apps under Sharing for each device",
                accessGranted = canReadNotifications,
                checked = features.notifications,
                onCheckedChange = { onFeaturesChange(features.copy(notifications = it)) },
            )
            NotificationAccessRow(
                title = "Call alerts",
                subtitle = "Notify and mute computers during incoming and outgoing calls",
                accessGranted = canReadNotifications || canReadPhoneState,
                checked = features.calls,
                onCheckedChange = { onFeaturesChange(features.copy(calls = it)) },
            )
            if (!canReadPhoneState) {
                SettingsRow(
                    title = "Phone call detection",
                    subtitle = "Allow phone state access to mute computers during outgoing and incoming calls",
                    onClick = { phonePermissionLauncher.launch(Manifest.permission.READ_PHONE_STATE) },
                )
            }
            SwitchRow(
                title = "Find this device",
                subtitle = "Let your paired devices make it ring loudly, even on silent",
                checked = ringable,
                onCheckedChange = {
                    ringable = it
                    context.seloCore.setRingable(it)
                },
            )
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                SettingsRow(
                    title = "Quick Settings clipboard tile",
                    subtitle = "Optional fallback if a copy doesn’t sync",
                    onClick = { requestClipboardTileTracked(context) },
                )
            }

            SectionLabel("About")

            SettingsRow(
                title = "Open-source licences",
                subtitle = "Version ${BuildConfig.VERSION_NAME}",
                onClick = { showLicencesDialog = true },
            )
        }
    }

    if (showRenameDialog) {
        var draft by remember(deviceName) { mutableStateOf(deviceName) }
        AlertDialog(
            onDismissRequest = { showRenameDialog = false },
            title = { Text("Device name") },
            text = {
                OutlinedTextField(
                    value = draft,
                    onValueChange = { draft = it.take(60) },
                    singleLine = true,
                    label = { Text("Name") },
                    modifier = Modifier.fillMaxWidth(),
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        onRename(draft.trim())
                        showRenameDialog = false
                    },
                ) {
                    Text("Save")
                }
            },
            dismissButton = {
                TextButton(onClick = { showRenameDialog = false }) {
                    Text("Cancel")
                }
            },
        )
    }

    if (showLicencesDialog) {
        AlertDialog(
            onDismissRequest = { showLicencesDialog = false },
            title = { Text("Open-source licences") },
            text = {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .verticalScroll(rememberScrollState()),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    LicenceItem("iroh", "Apache-2.0 / MIT")
                    HorizontalDivider()
                    LicenceItem("UniFFI", "MPL-2.0")
                    HorizontalDivider()
                    LicenceItem("Java Native Access (JNA)", "Apache-2.0 / LGPL-2.1")
                    HorizontalDivider()
                    LicenceItem("UnifiedPush Android Connector & Embedded FCM Distributor", "Apache-2.0")
                    HorizontalDivider()
                    LicenceItem("ZXing", "Apache-2.0")
                    HorizontalDivider()
                    LicenceItem("AndroidX, Jetpack Compose & CameraX", "Apache-2.0")
                    HorizontalDivider()
                    LicenceItem("Kotlin & Kotlinx Coroutines", "Apache-2.0")
                }
            },
            confirmButton = {
                TextButton(onClick = { showLicencesDialog = false }) {
                    Text("Close")
                }
            },
        )
    }
}

@Composable
private fun SettingsRow(
    title: String,
    subtitle: String,
    onClick: () -> Unit,
    trailing: @Composable () -> Unit = {},
) {
    Surface(
        shape = RoundedCornerShape(20.dp),
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(20.dp))
            .clickable(role = Role.Button, onClick = onClick),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 64.dp)
                .padding(horizontal = 18.dp, vertical = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleMedium,
                )
                Spacer(modifier = Modifier.height(2.dp))
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            trailing()
        }
    }
}

@Composable
private fun SectionLabel(title: String) {
    Text(
        text = title,
        style = MaterialTheme.typography.labelLarge,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(start = 4.dp, end = 4.dp, top = 12.dp, bottom = 4.dp),
    )
}

@Composable
private fun SwitchRow(
    title: String,
    subtitle: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
    onClick: () -> Unit = { onCheckedChange(!checked) },
) {
    SettingsRow(
        title = title,
        subtitle = subtitle,
        onClick = onClick,
        trailing = {
            Switch(
                checked = checked,
                onCheckedChange = onCheckedChange,
                modifier = Modifier
                    .padding(start = 16.dp)
                    .semantics { contentDescription = title },
            )
        },
    )
}

/**
 * A feature that receives without any permission but needs notification access to send.
 * Until that is granted the row leads to it, and the switch still works by itself.
 */
@Composable
private fun NotificationAccessRow(
    title: String,
    subtitle: String,
    accessGranted: Boolean,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    val context = LocalContext.current
    fun change(value: Boolean) {
        if (value != checked) onCheckedChange(value)
        if (value && !accessGranted) openNotificationAccess(context)
    }
    SwitchRow(
        title = title,
        subtitle = if (accessGranted) {
            subtitle
        } else {
            "Grant notification access to send from this device"
        },
        checked = checked,
        onCheckedChange = ::change,
        onClick = { change(if (accessGranted) !checked else true) },
    )
}

@Composable
private fun LicenceItem(name: String, licence: String) {
    Column {
        Text(text = name, style = MaterialTheme.typography.titleSmall)
        Text(
            text = licence,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

internal data class BatteryStatus(
    val backgroundRestricted: Boolean,
    val ignoringOptimizations: Boolean,
) {
    val needsAttention: Boolean get() = backgroundRestricted || !ignoringOptimizations
}

internal fun inspectBatteryStatus(context: Context): BatteryStatus {
    val am = context.getSystemService(ActivityManager::class.java)
    val pm = context.getSystemService(PowerManager::class.java)
    val restricted = am?.isBackgroundRestricted == true
    val ignoring = pm?.isIgnoringBatteryOptimizations(context.packageName) == true
    return BatteryStatus(restricted, ignoring)
}

internal fun openNotificationAccess(context: Context) {
    try {
        context.startActivity(Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS))
    } catch (_: Throwable) {
    }
}

internal fun openAppNotificationSettings(context: Context) {
    try {
        context.startActivity(
            Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).apply {
                putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
            },
        )
    } catch (_: Throwable) {
    }
}

internal fun openBatterySettings(context: Context, restricted: Boolean) {
    val appDetails = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS).apply {
        data = Uri.fromParts("package", context.packageName, null)
    }
    if (restricted) {
        try {
            context.startActivity(appDetails)
        } catch (_: Throwable) {
        }
        return
    }
    val batteryList = Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)
    if (batteryList.resolveActivity(context.packageManager) != null) {
        try {
            context.startActivity(batteryList)
        } catch (_: Throwable) {
        }
    } else {
        try {
            context.startActivity(appDetails)
        } catch (_: Throwable) {
        }
    }
}

private fun resolveVendorAutostartIntent(context: Context): Intent? {
    val brand = Build.MANUFACTURER.lowercase()
    val candidates = when {
        "xiaomi" in brand || "redmi" in brand || "poco" in brand -> listOf(
            ComponentName(
                "com.miui.securitycenter",
                "com.miui.permcenter.autostart.AutoStartManagementActivity",
            ),
        )
        "oppo" in brand || "realme" in brand || "oneplus" in brand -> listOf(
            ComponentName(
                "com.coloros.safecenter",
                "com.coloros.safecenter.permission.startup.StartupAppListActivity",
            ),
            ComponentName(
                "com.oplus.safecenter",
                "com.oplus.safecenter.startupapp.StartupAppListActivity",
            ),
            ComponentName(
                "com.oppo.safe",
                "com.oppo.safe.permission.startup.StartupAppListActivity",
            ),
        )
        "vivo" in brand || "iqoo" in brand -> listOf(
            ComponentName(
                "com.vivo.permissionmanager",
                "com.vivo.permissionmanager.activity.BgStartUpManagerActivity",
            ),
            ComponentName(
                "com.iqoo.secure",
                "com.iqoo.secure.ui.phoneoptimize.BgStartUpManager",
            ),
        )
        "huawei" in brand || "honor" in brand -> listOf(
            ComponentName(
                "com.huawei.systemmanager",
                "com.huawei.systemmanager.startupmgr.ui.StartupNormalAppListActivity",
            ),
            ComponentName(
                "com.huawei.systemmanager",
                "com.huawei.systemmanager.optimize.process.ProtectActivity",
            ),
            ComponentName(
                "com.hihonor.systemmanager",
                "com.hihonor.systemmanager.startupmgr.ui.StartupNormalAppListActivity",
            ),
        )
        else -> emptyList()
    }
    val pm = context.packageManager
    for (component in candidates) {
        val intent = Intent().setComponent(component)
        if (pm.resolveActivity(intent, 0) != null) {
            return intent
        }
    }
    return null
}

@Composable
private fun ConnectionSettings() {
    val context = LocalContext.current
    var mode by remember { mutableStateOf(ConnectionMode.read(context)) }
    var show by remember { mutableStateOf(false) }
    SettingsRow(
        title = "Background connection",
        subtitle = mode.label,
        onClick = { show = true },
    )
    if (!show) return
    AlertDialog(
        onDismissRequest = { show = false },
        title = { Text("Background connection") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                Text(
                    "Push lets paired devices wake Selo over the internet with an encrypted message. " +
                        "Files transfer separately.",
                )
                Column(Modifier.selectableGroup().padding(top = 12.dp)) {
                    for (option in ConnectionMode.entries) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .selectable(
                                    selected = mode == option,
                                    role = Role.RadioButton,
                                    onClick = {
                                        option.save(context)
                                        mode = option
                                        ConnectionService.refresh(context)
                                        show = false
                                    },
                                )
                                .padding(vertical = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(16.dp),
                        ) {
                            RadioButton(selected = mode == option, onClick = null)
                            Column {
                                Text(option.label, style = MaterialTheme.typography.titleMedium)
                                Text(option.description, style = MaterialTheme.typography.bodyMedium)
                            }
                        }
                    }
                }
            }
        },
        confirmButton = {
            TextButton(onClick = { show = false }) { Text("Cancel") }
        },
    )
}

@Composable
private fun RelaySettings() {
    val core = LocalContext.current.seloCore
    val scope = rememberCoroutineScope()
    var saved by remember { mutableStateOf<String?>(null) }
    var input by remember { mutableStateOf("") }
    var show by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(core) {
        runCatching { core.withEngine { it.relayUrl() } }
            .onSuccess { saved = it }
            .onFailure { error = Core.readableError(it) }
    }
    SettingsRow(
        title = "Relay server",
        subtitle = saved?.ifEmpty { "Public relays" } ?: error ?: "Loading…",
        onClick = {
            input = saved.orEmpty()
            error = null
            show = true
        },
    )
    if (!show) return
    AlertDialog(
        onDismissRequest = { if (!busy) show = false },
        title = { Text("Relay server") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text("Selo connects directly when possible. Use your own iroh relay or leave this blank for the public relays.")
                OutlinedTextField(
                    value = input,
                    onValueChange = { input = it; error = null },
                    label = { Text("Relay address") },
                    placeholder = { Text("https://relay.example.org") },
                    isError = error != null,
                    enabled = !busy,
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                if (input.isNotEmpty()) {
                    TextButton(onClick = { input = ""; error = null }, enabled = !busy) {
                        Text("Use public relays")
                    }
                }
            }
        },
        confirmButton = {
            TextButton(
                enabled = !busy,
                onClick = {
                    busy = true
                    scope.launch {
                        runCatching {
                            core.withEngine {
                                it.setRelayUrl(input.trim())
                                it.relayUrl()
                            }
                        }.onSuccess {
                            saved = it
                            core.relayWarning.value = null
                            show = false
                        }.onFailure { error = Core.readableError(it) }
                        busy = false
                    }
                },
            ) { Text("Save") }
        },
        dismissButton = {
            TextButton(onClick = { show = false }, enabled = !busy) { Text("Cancel") }
        },
    )
}
