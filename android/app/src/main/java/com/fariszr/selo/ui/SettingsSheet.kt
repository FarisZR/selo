package com.fariszr.selo.ui

import android.app.ActivityManager
import android.content.ActivityNotFoundException
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import android.widget.Toast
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
import androidx.compose.runtime.collectAsState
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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import com.fariszr.selo.BuildConfig
import com.fariszr.selo.ConnectionMode
import com.fariszr.selo.ConnectionService
import com.fariszr.selo.Core
import com.fariszr.selo.CrashReports
import com.fariszr.selo.R
import com.fariszr.selo.Ringer
import com.fariszr.selo.Sharing
import com.fariszr.selo.engine.Features
import com.fariszr.selo.seloCore
import kotlinx.coroutines.launch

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
    var setup by remember(context) { mutableStateOf(inspectSetupState(context)) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
        batteryStatus = inspectBatteryStatus(context)
        setup = inspectSetupState(context)
    }

    val reviewPermissions = {
        onDismiss()
        onOpenSetup()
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
                text = stringResource(R.string.settings),
                style = MaterialTheme.typography.headlineSmall,
                modifier = Modifier.padding(horizontal = 4.dp, vertical = 4.dp),
            )

            SettingsRow(
                title = stringResource(R.string.device_name),
                subtitle = deviceName,
                onClick = { showRenameDialog = true },
            )

            ConnectionSettings()
            RelaySettings()
            SettingsRow(
                title = stringResource(R.string.setup_guide),
                subtitle = stringResource(R.string.review_permissions_and_clipboard_sharing),
                onClick = reviewPermissions,
            )

            if (!setup.notificationsGranted) {
                SettingsRow(
                    title = stringResource(R.string.allow_notifications),
                    subtitle = stringResource(R.string.turn_on_notifications_to_see_received),
                    onClick = { openAppNotificationSettings(context) },
                )
            }

            SettingsRow(
                title = stringResource(R.string.background_activity),
                subtitle = stringResource(batteryStatus.description),
                onClick = { openBatterySettings(context, batteryStatus) },
            )

            if (vendorAutostart != null) {
                SettingsRow(
                    title = stringResource(R.string.autostart),
                    subtitle = stringResource(R.string.allow_selo_to_reconnect_after_a),
                    onClick = {
                        try {
                            context.startActivity(vendorAutostart)
                        } catch (_: Throwable) {
                        }
                    },
                )
            }

            SectionLabel(stringResource(R.string.continuity))

            SwitchRow(
                title = stringResource(R.string.shared_clipboard),
                subtitle = stringResource(R.string.share_copied_text_with_your_paired),
                checked = features.clipboard,
                onCheckedChange = { onFeaturesChange(features.copy(clipboard = it)) },
            )
            if (features.clipboard && BuildConfig.IS_PLAY) {
                SendOnOpenRow()
            } else if (features.clipboard && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                SettingsRow(
                    title = stringResource(R.string.automatic_clipboard_title),
                    subtitle = if (setup.automaticClipboard) stringResource(R.string.automatic_clipboard_on)
                    else stringResource(R.string.enable_selo_automatic_clipboard_in_accessibility),
                    onClick = { openClipboardAccess(context) },
                )
            }
            NotificationAccessRow(
                title = stringResource(
                    if (setup.notificationAccessGranted) R.string.mirror_notifications else R.string.show_notifications,
                ),
                subtitle = stringResource(R.string.choose_apps_under_sharing_for_each),
                accessGranted = setup.notificationAccessGranted,
                reviewPermissions = reviewPermissions,
                checked = features.notifications,
                onCheckedChange = { onFeaturesChange(features.copy(notifications = it)) },
            )
            val canShareCalls = setup.notificationAccessGranted || setup.phoneStateGranted
            NotificationAccessRow(
                title = stringResource(if (canShareCalls) R.string.call_alerts else R.string.show_calls),
                subtitle = stringResource(R.string.notify_and_mute_computers_during_incoming),
                accessGranted = canShareCalls,
                reviewPermissions = reviewPermissions,
                checked = features.calls,
                onCheckedChange = { onFeaturesChange(features.copy(calls = it)) },
            )
            NotificationAccessRow(
                title = stringResource(R.string.media_controls),
                subtitle = stringResource(R.string.media_controls_description),
                accessGranted = setup.notificationAccessGranted,
                reviewPermissions = reviewPermissions,
                checked = features.media,
                onCheckedChange = { onFeaturesChange(features.copy(media = it)) },
                missingAccess = stringResource(R.string.grant_notification_access_to_control_media),
            )
            if (!setup.phoneStateGranted) {
                SettingsRow(
                    title = stringResource(R.string.phone_call_detection),
                    subtitle = stringResource(R.string.allow_phone_state_access_to_mute),
                    onClick = reviewPermissions,
                )
            }
            SwitchRow(
                title = stringResource(R.string.channel_ring),
                subtitle = stringResource(R.string.let_your_paired_devices_make_it),
                checked = ringable,
                onCheckedChange = {
                    ringable = it
                    context.seloCore.setRingable(it)
                },
            )
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                SettingsRow(
                    title = stringResource(R.string.quick_settings_clipboard_tile),
                    subtitle = stringResource(R.string.tile_description),
                    onClick = { requestClipboardTileTracked(context) },
                )
            }

            LeaveNetwork()

            SectionLabel(stringResource(R.string.about))

            if (BuildConfig.SENTRY_DSN.isNotEmpty()) {
                var sharing by remember { mutableStateOf(CrashReports.enabled(context)) }
                SwitchRow(
                    title = stringResource(R.string.share_crash_reports),
                    subtitle = stringResource(R.string.share_crash_reports_detail),
                    checked = sharing,
                    onCheckedChange = {
                        CrashReports.setEnabled(context, it)
                        sharing = it
                    },
                )
            }
            SettingsRow(
                title = stringResource(R.string.privacy_policy),
                subtitle = "getselo.app/privacy",
                onClick = { openPolicy(context) },
            )
            SettingsRow(
                title = stringResource(R.string.contact_support),
                subtitle = "apps@remal.org",
                onClick = { openPolicy(context, "#contact") },
            )
            SettingsRow(
                title = stringResource(R.string.open_source_licences),
                subtitle = stringResource(R.string.version_label, BuildConfig.VERSION_NAME),
                onClick = { showLicencesDialog = true },
            )
        }
    }

    if (showRenameDialog) {
        var draft by remember(deviceName) { mutableStateOf(deviceName) }
        AlertDialog(
            onDismissRequest = { showRenameDialog = false },
            title = { Text(stringResource(R.string.device_name)) },
            text = {
                OutlinedTextField(
                    value = draft,
                    onValueChange = { draft = it.take(60) },
                    singleLine = true,
                    label = { Text(stringResource(R.string.name)) },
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
                    Text(stringResource(R.string.save))
                }
            },
            dismissButton = {
                TextButton(onClick = { showRenameDialog = false }) {
                    Text(stringResource(R.string.cancel))
                }
            },
        )
    }

    if (showLicencesDialog) {
        AlertDialog(
            onDismissRequest = { showLicencesDialog = false },
            title = { Text(stringResource(R.string.open_source_licences)) },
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
                    HorizontalDivider()
                    LicenceItem("Sentry Java SDK", "MIT")
                }
            },
            confirmButton = {
                TextButton(onClick = { showLicencesDialog = false }) {
                    Text(stringResource(R.string.close))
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
    reviewPermissions: () -> Unit,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
    missingAccess: String = stringResource(R.string.grant_notification_access_to_send_from),
) {
    fun change(value: Boolean) {
        if (value != checked) onCheckedChange(value)
        if (value && !accessGranted) reviewPermissions()
    }
    SwitchRow(
        title = title,
        subtitle = if (accessGranted) {
            subtitle
        } else {
            missingAccess
        },
        checked = checked,
        onCheckedChange = ::change,
        onClick = { change(if (accessGranted) !checked else true) },
    )
}

@Composable
internal fun SendOnOpenRow() {
    val context = LocalContext.current
    var enabled by remember { mutableStateOf(Sharing.CLIPBOARD_ON_OPEN.allowed(context)) }
    SwitchRow(
        title = stringResource(R.string.send_on_open),
        subtitle = stringResource(R.string.clipboard_on_open_description),
        checked = enabled,
        onCheckedChange = {
            enabled = it
            Sharing.CLIPBOARD_ON_OPEN.setAllowed(context, it)
        },
    )
}

private fun openPolicy(context: Context, fragment: String = "") {
    val url = Uri.parse("https://getselo.app/privacy/$fragment")
    try {
        context.startActivity(Intent(Intent.ACTION_VIEW, url))
    } catch (_: ActivityNotFoundException) {
        Toast.makeText(context, url.toString(), Toast.LENGTH_LONG).show()
    }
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

private enum class BatteryStatus(val description: Int) {
    RESTRICTED(R.string.android_may_stop_selo_when_you),
    OPTIMIZED(R.string.check_battery_settings),
    UNRESTRICTED(R.string.allowed),
}

private fun inspectBatteryStatus(context: Context): BatteryStatus {
    val am = context.getSystemService(ActivityManager::class.java)
    val pm = context.getSystemService(PowerManager::class.java)
    return when {
        am?.isBackgroundRestricted == true -> BatteryStatus.RESTRICTED
        pm?.isIgnoringBatteryOptimizations(context.packageName) == true -> BatteryStatus.UNRESTRICTED
        else -> BatteryStatus.OPTIMIZED
    }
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

private fun openBatterySettings(context: Context, status: BatteryStatus) {
    if (status != BatteryStatus.RESTRICTED) {
        try {
            context.startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
            return
        } catch (_: RuntimeException) {
            // Some phones only offer battery controls on the app info screen.
        }
    }
    openAppDetailsSettings(context)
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
        title = stringResource(R.string.background_connection),
        subtitle = stringResource(mode.label),
        onClick = { show = true },
    )
    if (!show) return
    AlertDialog(
        onDismissRequest = { show = false },
        title = { Text(stringResource(R.string.background_connection)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                Text(
                    stringResource(R.string.push_lets_paired_devices_wake_selo),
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
                                Text(stringResource(option.label), style = MaterialTheme.typography.titleMedium)
                                Text(stringResource(option.description), style = MaterialTheme.typography.bodyMedium)
                            }
                        }
                    }
                }
            }
        },
        confirmButton = {
            TextButton(onClick = { show = false }) { Text(stringResource(R.string.cancel)) }
        },
    )
}

@Composable
private fun LeaveNetwork() {
    val context = LocalContext.current
    val core = context.seloCore
    val devices by core.devices.collectAsState()
    val scope = rememberCoroutineScope()
    var show by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var unreachable by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    if (devices.isNotEmpty()) {
        SettingsRow(
            title = stringResource(R.string.leave_network),
            subtitle = stringResource(R.string.leave_network_detail),
            onClick = {
                unreachable = false
                error = null
                show = true
            },
        )
    }
    if (!show) return
    AlertDialog(
        onDismissRequest = { if (!busy) show = false },
        title = { Text(stringResource(if (unreachable) R.string.no_device_reached else R.string.confirm_leave)) },
        text = {
            Text(
                error ?: stringResource(
                    when {
                        busy -> R.string.telling_your_devices
                        unreachable -> R.string.no_device_reached_detail
                        else -> R.string.confirm_leave_detail
                    },
                ),
            )
        },
        confirmButton = {
            TextButton(
                enabled = !busy,
                onClick = {
                    busy = true
                    error = null
                    scope.launch {
                        runCatching { core.leave(anyway = unreachable) }
                            .onSuccess { left ->
                                unreachable = !left
                                show = !left
                            }.onFailure { error = Core.readableError(context, it) }
                        busy = false
                    }
                },
            ) { Text(stringResource(if (unreachable) R.string.leave_anyway else R.string.leave)) }
        },
        dismissButton = {
            TextButton(onClick = { show = false }, enabled = !busy) { Text(stringResource(R.string.cancel)) }
        },
    )
}

@Composable
private fun RelaySettings() {
    val context = LocalContext.current
    val core = context.seloCore
    val scope = rememberCoroutineScope()
    var saved by remember { mutableStateOf<String?>(null) }
    var input by remember { mutableStateOf("") }
    var show by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(core) {
        runCatching { core.withEngine { it.relayUrl() } }
            .onSuccess { saved = it }
            .onFailure { error = Core.readableError(context, it) }
    }
    SettingsRow(
        title = stringResource(R.string.relay_server),
        subtitle = saved?.ifEmpty { stringResource(R.string.public_relays) } ?: error ?: stringResource(R.string.loading),
        onClick = {
            input = saved.orEmpty()
            error = null
            show = true
        },
    )
    if (!show) return
    AlertDialog(
        onDismissRequest = { if (!busy) show = false },
        title = { Text(stringResource(R.string.relay_server)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(stringResource(R.string.selo_connects_directly_when_possible_use))
                OutlinedTextField(
                    value = input,
                    onValueChange = { input = it; error = null },
                    label = { Text(stringResource(R.string.relay_address)) },
                    placeholder = { Text("https://relay.example.org") },
                    isError = error != null,
                    enabled = !busy,
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                if (input.isNotEmpty()) {
                    TextButton(onClick = { input = ""; error = null }, enabled = !busy) {
                        Text(stringResource(R.string.use_public_relays))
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
                        }.onFailure { error = Core.readableError(context, it) }
                        busy = false
                    }
                },
            ) { Text(stringResource(R.string.save)) }
        },
        dismissButton = {
            TextButton(onClick = { show = false }, enabled = !busy) { Text(stringResource(R.string.cancel)) }
        },
    )
}
