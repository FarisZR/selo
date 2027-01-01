package com.fariszr.selo.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LargeFlexibleTopAppBar
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationItemIconPosition
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.ShortNavigationBar
import androidx.compose.material3.ShortNavigationBarArrangement
import androidx.compose.material3.ShortNavigationBarItem
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.fariszr.selo.R
import com.fariszr.selo.SharedItems
import com.fariszr.selo.Shortcuts
import com.fariszr.selo.engine.Device
import com.fariszr.selo.engine.Features
import com.fariszr.selo.engine.MediaAction
import com.fariszr.selo.engine.Phase
import com.fariszr.selo.engine.Transfer
import com.fariszr.selo.heading
import com.fariszr.selo.isFinal
import com.fariszr.selo.seloCore
import java.text.DateFormat
import java.util.Date
import kotlinx.coroutines.delay

@OptIn(ExperimentalMaterial3Api::class, ExperimentalMaterial3ExpressiveApi::class)
@Composable
internal fun MainScreen(
    receiveLink: String?,
    pendingShare: SharedItems?,
    onLinkHandled: () -> Unit,
    shortcutDeviceId: String?,
    onShortcutHandled: () -> Unit,
    devices: List<Device>,
    transfers: List<Transfer>,
    missingPermissionsSummary: String? = null,
    onOpenSetup: () -> Unit = {},
    onDismissSetupBanner: () -> Unit = {},
    onDeviceClick: (Device) -> Unit,
    onSendText: (Device, String) -> Unit,
    onSendClipboard: (Device) -> Unit,
    onSendClipboardToAll: () -> Unit,
    onRing: (Device, Boolean) -> Unit,
    onMedia: (Device, MediaAction) -> Unit,
    onDeviceFeaturesChange: (Device, Features) -> Unit,
    onRemoveDevice: (Device) -> Unit,
    onCancelTransfer: (Transfer) -> Unit,
    onClearFinished: () -> Unit,
    onAddDevice: () -> Unit,
    onOpenSettings: () -> Unit,
) {
    val context = LocalContext.current
    val resources = LocalResources.current
    val window = LocalWindowInfo.current.containerDpSize
    val wide = window.width >= 720.dp
    val short = window.height < 480.dp
    val typing = WindowInsets.isImeVisible
    val scrollBehavior = TopAppBarDefaults.exitUntilCollapsedScrollBehavior()

    var once by rememberSaveable { mutableStateOf(receiveLink != null) }
    RequestLocalNetwork(once || devices.isNotEmpty())
    val core = context.seloCore
    val warning by core.relayWarning.collectAsState()
    LaunchedEffect(receiveLink) { if (receiveLink != null) once = true }
    LaunchedEffect(warning) {
        if (warning != null) {
            delay(60_000)
            core.relayWarning.compareAndSet(warning, null)
        }
    }
    var sendTextTarget by remember { mutableStateOf<Device?>(null) }
    // A Direct Share target is also a launcher shortcut.
    LaunchedEffect(shortcutDeviceId, devices) {
        val id = shortcutDeviceId ?: return@LaunchedEffect
        val device = devices.firstOrNull { it.id == id } ?: return@LaunchedEffect
        onShortcutHandled()
        when (Shortcuts.target(device.receives)) {
            Shortcuts.Target.File -> onDeviceClick(device)
            Shortcuts.Target.Text -> sendTextTarget = device
            null -> Unit
        }
    }
    var appTargetId by rememberSaveable { mutableStateOf<String?>(null) }
    var sharingTargetId by remember { mutableStateOf<String?>(null) }
    var removeTarget by remember { mutableStateOf<Device?>(null) }
    var receivedFiles by remember { mutableStateOf<Transfer?>(null) }

    @Composable
    fun Actions() {
        if (wide && !once && devices.isNotEmpty()) {
            TextButton(onClick = onAddDevice) {
                Icon(painterResource(R.drawable.ic_add), null)
                Text(stringResource(R.string.add_device), Modifier.padding(start = 8.dp))
            }
        }
        IconButton(onClick = onOpenSettings) {
            Icon(painterResource(R.drawable.ic_settings), stringResource(R.string.settings))
        }
    }

    Scaffold(
        modifier = Modifier.nestedScroll(scrollBehavior.nestedScrollConnection).imePadding(),
        topBar = {
            Column(if (short && once) Modifier.statusBarsPadding() else Modifier) {
                if (!wide && !short && !once) {
                    LargeFlexibleTopAppBar(
                        title = { Text("Selo") },
                        scrollBehavior = scrollBehavior,
                        actions = { Actions() },
                    )
                } else if (!short || !once) {
                    TopAppBar(
                        title = { Text(if (once) stringResource(R.string.one_time_transfer) else "Selo") },
                        actions = { Actions() },
                    )
                }
                warning?.let { message ->
                    Surface(color = MaterialTheme.colorScheme.errorContainer, modifier = Modifier.fillMaxWidth()) {
                        Row(Modifier.padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                            Text(message, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                            IconButton(onClick = { core.relayWarning.value = null }) {
                                Icon(painterResource(R.drawable.ic_close), stringResource(R.string.dismiss))
                            }
                        }
                    }
                }
            }
        },
        bottomBar = {
            if (!typing) ShortNavigationBar(
                arrangement = if (wide) ShortNavigationBarArrangement.Centered else ShortNavigationBarArrangement.EqualWeight,
            ) {
                val position = if (wide) NavigationItemIconPosition.Start else NavigationItemIconPosition.Top
                ShortNavigationBarItem(
                    iconPosition = position,
                    selected = !once,
                    onClick = { once = false },
                    icon = { Icon(painterResource(R.drawable.ic_device_laptop), null) },
                    label = { Text(stringResource(R.string.my_devices)) },
                )
                ShortNavigationBarItem(
                    iconPosition = position,
                    selected = once,
                    onClick = { once = true },
                    icon = { Icon(painterResource(R.drawable.ic_qr_scanner), null) },
                    label = { Text(stringResource(R.string.one_time_transfer)) },
                )
            }
        },
        floatingActionButton = {
            if (!wide && !once && (devices.isNotEmpty() || transfers.isNotEmpty())) {
                ExtendedFloatingActionButton(
                    onClick = onAddDevice,
                    icon = {
                        Icon(
                            painter = painterResource(R.drawable.ic_add),
                            contentDescription = null,
                        )
                    },
                    text = { Text(stringResource(R.string.add_device)) },
                )
            }
        },
    ) { innerPadding ->
        if (once) {
            OneTimeTab(
                initialLink = receiveLink,
                initialItems = pendingShare,
                onLinkHandled = onLinkHandled,
                transfers = transfers,
                modifier = Modifier.padding(innerPadding),
                compactHeight = short,
                onOpenSettings = onOpenSettings,
                onFinish = { once = false },
            )
        } else if (devices.isEmpty() && transfers.isEmpty()) {
            Box(Modifier.fillMaxSize().padding(innerPadding), contentAlignment = Alignment.Center) {
                EmptyDevicesState(onAddDevice, Modifier.verticalScroll(rememberScrollState()))
            }
        } else {
            fun LazyListScope.deviceItems() {
                if (devices.isEmpty()) {
                    if (wide) item(key = "add") { EmptyDevicesState(onAddDevice, Modifier.fillMaxWidth()) }
                    return
                }
                if (!missingPermissionsSummary.isNullOrBlank()) {
                    item(key = "setup-banner") {
                        SetupBannerCard(missingPermissionsSummary, onOpenSetup, onDismissSetupBanner)
                        Spacer(Modifier.height(12.dp))
                    }
                }
                item(key = "devices-header") {
                    val clipboardDevices = devices.count { it.takesClipboard }
                    DevicesHeader(
                        clipboardLabel = stringResource(
                            if (clipboardDevices > 1) R.string.send_clipboard_all else R.string.tile_clipboard,
                        ),
                        onSendClipboard = onSendClipboardToAll.takeIf { clipboardDevices > 0 },
                    )
                    Spacer(Modifier.height(8.dp))
                }
                items(devices, key = { it.id }) { device ->
                    DeviceTile(
                        device = device,
                        onClick = if ("file" in device.receives) ({ onDeviceClick(device) }) else null,
                        onClickLabel = stringResource(R.string.send_files_to, device.name),
                        onSendTextClick = { sendTextTarget = device },
                        onSendClipboardClick = { onSendClipboard(device) },
                        onRingClick = { on -> onRing(device, on) },
                        onMediaClick = { action -> onMedia(device, action) },
                        onSharingClick = { sharingTargetId = device.id },
                        onRemoveClick = { removeTarget = device },
                    )
                    Spacer(Modifier.height(10.dp))
                }
            }

            fun LazyListScope.recentItems() {
                if (!wide && transfers.isEmpty()) return
                item(key = "recent-header") {
                    if (!wide && devices.isNotEmpty()) Spacer(Modifier.height(14.dp))
                    RecentHeader(transfers.any { it.phase.isFinal() }, onClearFinished)
                    Spacer(Modifier.height(8.dp))
                }
                if (transfers.isEmpty()) {
                    item(key = "no-transfers") {
                        Surface(
                            shape = MaterialTheme.shapes.large,
                            color = MaterialTheme.colorScheme.surfaceContainerLow,
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text(
                                stringResource(R.string.recent_transfers_will_appear_here),
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(20.dp),
                            )
                        }
                    }
                }
                itemsIndexed(transfers, key = { _, t -> t.id }) { index, transfer ->
                    TransferRow(
                        transfer = transfer,
                        shape = segmentedItemShape(index, transfers.size),
                        onClick = { openReceivedTransfer(context, transfer) { receivedFiles = transfer } },
                        onCancel = { onCancelTransfer(transfer) },
                    )
                    if (index < transfers.lastIndex) Spacer(Modifier.height(2.dp))
                }
            }

            Box(Modifier.fillMaxSize().padding(innerPadding), contentAlignment = Alignment.TopCenter) {
                if (wide) {
                    Row(
                        modifier = Modifier.widthIn(max = 1200.dp).fillMaxSize().padding(horizontal = 24.dp),
                        horizontalArrangement = Arrangement.spacedBy(24.dp),
                    ) {
                        val padding = PaddingValues(top = 12.dp, bottom = 24.dp)
                        LazyColumn(Modifier.weight(1f), contentPadding = padding) { deviceItems() }
                        LazyColumn(Modifier.weight(1f), contentPadding = padding) { recentItems() }
                    }
                } else {
                    LazyColumn(
                        modifier = Modifier.widthIn(max = 600.dp).fillMaxSize(),
                        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 96.dp),
                    ) {
                        deviceItems()
                        recentItems()
                    }
                }
            }
        }
    }

    receivedFiles?.let { transfer ->
        ReceivedFilesDialog(transfer, onClose = { receivedFiles = null })
    }

    sendTextTarget?.let { target ->
        var text by remember(target.id) { mutableStateOf("") }
        AlertDialog(
            onDismissRequest = { sendTextTarget = null },
            title = { Text(stringResource(R.string.send_text_to, target.name)) },
            text = {
                OutlinedTextField(
                    value = text,
                    onValueChange = { text = it },
                    placeholder = { Text(stringResource(R.string.message_or_link)) },
                    minLines = 2,
                    maxLines = 6,
                    modifier = Modifier.fillMaxWidth(),
                )
            },
            confirmButton = {
                TextButton(
                    enabled = text.isNotBlank(),
                    onClick = {
                        val content = text
                        sendTextTarget = null
                        onSendText(target, content)
                    },
                ) {
                    Text(stringResource(R.string.send))
                }
            },
            dismissButton = {
                TextButton(onClick = { sendTextTarget = null }) {
                    Text(stringResource(R.string.cancel))
                }
            },
        )
    }

    devices.firstOrNull { it.id == appTargetId }?.let { target ->
        NotificationAppsSheet(target) { appTargetId = null }
    }

    sharingTargetId?.let { id ->
        val target = devices.firstOrNull { it.id == id }
        if (target == null) {
            sharingTargetId = null
        } else {
            val share = target.share
            val unavailable = resources.getString(R.string.device_unavailable, target.name)
            AlertDialog(
                onDismissRequest = { sharingTargetId = null },
                title = { Text(stringResource(R.string.share_with, target.name)) },
                text = {
                    Column(
                        modifier = Modifier.verticalScroll(rememberScrollState()),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        SharingSwitchRow(
                            title = stringResource(R.string.shared_clipboard),
                            note = unavailable.takeUnless { target.takesClipboard },
                            checked = share.clipboard,
                            onCheckedChange = {
                                onDeviceFeaturesChange(target, share.copy(clipboard = it))
                            },
                        )
                        SharingSwitchRow(
                            title = stringResource(R.string.send_notifications),
                            note = unavailable.takeUnless { "notification" in target.receives },
                            checked = share.notifications,
                            onCheckedChange = {
                                onDeviceFeaturesChange(target, share.copy(notifications = it))
                            },
                        )
                        TextButton(onClick = {
                            sharingTargetId = null
                            appTargetId = target.id
                        }) { Text(stringResource(R.string.choose_notification_apps)) }
                        SharingSwitchRow(
                            title = stringResource(R.string.call_alerts),
                            note = unavailable.takeUnless { "call" in target.receives },
                            checked = share.calls,
                            onCheckedChange = {
                                onDeviceFeaturesChange(target, share.copy(calls = it))
                            },
                        )
                        SharingSwitchRow(
                            title = stringResource(R.string.media_controls),
                            note = unavailable.takeUnless { "media" in target.receives },
                            checked = share.media,
                            onCheckedChange = {
                                onDeviceFeaturesChange(target, share.copy(media = it))
                            },
                        )
                    }
                },
                confirmButton = {
                    TextButton(onClick = { sharingTargetId = null }) {
                        Text(stringResource(R.string.done))
                    }
                },
            )
        }
    }

    removeTarget?.let { target ->
        AlertDialog(
            onDismissRequest = { removeTarget = null },
            title = { Text(stringResource(R.string.confirm_remove, target.name)) },
            text = { Text(stringResource(R.string.removing_disconnects_it_from_all_of, target.name)) },
            confirmButton = {
                TextButton(
                    onClick = {
                        val device = target
                        removeTarget = null
                        onRemoveDevice(device)
                    },
                ) {
                    Text(stringResource(R.string.remove))
                }
            },
            dismissButton = {
                TextButton(onClick = { removeTarget = null }) {
                    Text(stringResource(R.string.cancel))
                }
            },
        )
    }
}

@Composable
private fun EmptyDevicesState(
    onAddDevice: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Box(
        modifier = modifier.padding(24.dp),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(16.dp),
            modifier = Modifier.widthIn(max = 400.dp),
        ) {
            Surface(shape = CircleShape, color = MaterialTheme.colorScheme.primaryContainer) {
                Icon(painterResource(R.drawable.ic_device_laptop), null, Modifier.padding(20.dp).size(40.dp))
            }
            Text(stringResource(R.string.pair_your_devices), style = MaterialTheme.typography.headlineSmall)
            Text(
                text = stringResource(R.string.add_a_phone_tablet_or_computer),
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
            Button(
                onClick = onAddDevice,
                modifier = Modifier.height(52.dp),
            ) {
                Icon(
                    painter = painterResource(R.drawable.ic_add),
                    contentDescription = null,
                    modifier = Modifier.size(20.dp),
                )
                Spacer(Modifier.width(8.dp))
                Text(stringResource(R.string.add_device))
            }
        }
    }
}

@Composable
private fun SetupBannerCard(
    missingSummary: String,
    onOpenSetup: () -> Unit,
    onDismiss: () -> Unit,
) {
    Surface(
        shape = RoundedCornerShape(20.dp),
        color = MaterialTheme.colorScheme.secondaryContainer,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 18.dp, vertical = 14.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = stringResource(R.string.finish_setup),
                style = MaterialTheme.typography.titleMedium,
                color = MaterialTheme.colorScheme.onSecondaryContainer,
            )
            Text(
                text = stringResource(R.string.missing_permissions, missingSummary),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSecondaryContainer,
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(onClick = onOpenSetup) {
                    Text(stringResource(R.string.set_up))
                }
                TextButton(onClick = onDismiss) {
                    Text(stringResource(R.string.later))
                }
            }
        }
    }
}

@Composable
private fun DevicesHeader(
    clipboardLabel: String = stringResource(R.string.tile_clipboard),
    onSendClipboard: (() -> Unit)?,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 40.dp)
            .padding(horizontal = 4.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = stringResource(R.string.devices),
            style = MaterialTheme.typography.labelLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        if (onSendClipboard != null) {
            TextButton(onClick = onSendClipboard) {
                Text(clipboardLabel)
            }
        }
    }
}

@Composable
private fun RecentHeader(
    hasFinished: Boolean,
    onClear: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 40.dp)
            .padding(horizontal = 4.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = stringResource(R.string.recent),
            style = MaterialTheme.typography.labelLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        if (hasFinished) {
            TextButton(onClick = onClear) {
                Text(stringResource(R.string.clear))
            }
        }
    }
}

private val Device.takesClipboard: Boolean
    get() = "clipboard" in receives || "clipboard_image" in receives

@Composable
internal fun DeviceTile(
    device: Device,
    onClick: (() -> Unit)?,
    onClickLabel: String = stringResource(R.string.send),
    onSendTextClick: (() -> Unit)? = null,
    onSendClipboardClick: (() -> Unit)? = null,
    onRingClick: ((Boolean) -> Unit)? = null,
    onMediaClick: ((MediaAction) -> Unit)? = null,
    onSharingClick: (() -> Unit)? = null,
    onRemoveClick: (() -> Unit)? = null,
) {
    var menuOpen by remember { mutableStateOf(false) }
    val shape = RoundedCornerShape(24.dp)

    Surface(
        shape = shape,
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        modifier = Modifier
            .fillMaxWidth()
            .clip(shape)
            .clickable(
                enabled = onClick != null,
                role = Role.Button,
                onClickLabel = onClickLabel,
                onClick = { onClick?.invoke() },
            ),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 80.dp)
                .padding(start = 18.dp, end = 8.dp, top = 14.dp, bottom = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Surface(
                shape = RoundedCornerShape(16.dp),
                color = if (device.connected) {
                    MaterialTheme.colorScheme.primaryContainer
                } else {
                    MaterialTheme.colorScheme.secondaryContainer
                },
                modifier = Modifier.size(48.dp),
            ) {
                Box(contentAlignment = Alignment.Center) {
                    Icon(
                        painter = painterResource(deviceIconRes(device.kind)),
                        contentDescription = stringResource(deviceKindLabel(device.kind)),
                        tint = if (device.connected) {
                            MaterialTheme.colorScheme.onPrimaryContainer
                        } else {
                            MaterialTheme.colorScheme.onSecondaryContainer
                        },
                        modifier = Modifier.size(24.dp),
                    )
                }
            }

            Spacer(Modifier.width(16.dp))

            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = device.name,
                    style = MaterialTheme.typography.titleMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (device.connected) {
                    Spacer(Modifier.height(2.dp))
                    val battery = device.battery?.let {
                        if (it.charging) stringResource(R.string.connected_battery_charging, it.percent.toInt())
                        else stringResource(R.string.connected_battery, it.percent.toInt())
                    }
                    Text(
                        text = battery ?: stringResource(R.string.connected),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.primary,
                    )
                } else {
                    device.lastSeenMs?.let { millis ->
                        val seen = remember(millis) {
                            DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(millis.toLong()))
                        }
                        Text(
                            text = stringResource(R.string.last_seen, seen),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
                device.media?.let { media ->
                    Text(
                        text = listOf(media.heading(), media.artist).filter { it.isNotBlank() }.joinToString(" · "),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                device.ring?.let { ring ->
                    Text(
                        text = ring.note,
                        style = MaterialTheme.typography.bodySmall,
                        color = if (ring.failed) {
                            MaterialTheme.colorScheme.error
                        } else {
                            MaterialTheme.colorScheme.primary
                        },
                    )
                }
                if (device.versionNote.isNotEmpty()) {
                    Text(
                        text = device.versionNote,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }

            val media = device.media
            if (onMediaClick != null && media?.canToggle == true) {
                IconButton(onClick = { onMediaClick(if (media.playing) MediaAction.Pause else MediaAction.Play) }) {
                    Icon(
                        painter = painterResource(if (media.playing) R.drawable.ic_pause else R.drawable.ic_play),
                        contentDescription = stringResource(if (media.playing) R.string.pause else R.string.play),
                    )
                }
            }

            if (onSendTextClick != null && onSendClipboardClick != null && onRemoveClick != null) {
                Box {
                    IconButton(onClick = { menuOpen = true }) {
                        Icon(
                            painter = painterResource(R.drawable.ic_more_vert),
                            contentDescription = stringResource(R.string.more_options_for, device.name),
                        )
                    }
                    DropdownMenu(
                        expanded = menuOpen,
                        onDismissRequest = { menuOpen = false },
                    ) {
                        DropdownMenuItem(
                            text = { Text(stringResource(R.string.send_text)) },
                            enabled = "text" in device.receives,
                            onClick = {
                                menuOpen = false
                                onSendTextClick()
                            },
                        )
                        DropdownMenuItem(
                            text = { Text(stringResource(R.string.tile_clipboard)) },
                            enabled = device.takesClipboard,
                            onClick = {
                                menuOpen = false
                                onSendClipboardClick()
                            },
                        )
                        val ringing = device.ring?.on == true
                        if (onRingClick != null && "ring" in device.receives) {
                            DropdownMenuItem(
                                text = { Text(if (ringing) stringResource(R.string.stop_ringing) else stringResource(R.string.ring)) },
                                onClick = {
                                    menuOpen = false
                                    onRingClick(!ringing)
                                },
                            )
                        }
                        if (onSharingClick != null) {
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.sharing)) },
                                onClick = {
                                    menuOpen = false
                                    onSharingClick()
                                },
                            )
                        }
                        DropdownMenuItem(
                            text = { Text(stringResource(R.string.remove)) },
                            onClick = {
                                menuOpen = false
                                onRemoveClick()
                            },
                        )
                    }
                }
            }
        }
    }
}

@Composable
internal fun AllDevicesTile(onClick: () -> Unit) {
    val shape = RoundedCornerShape(24.dp)
    Surface(
        shape = shape,
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        modifier = Modifier
            .fillMaxWidth()
            .clip(shape)
            .clickable(role = Role.Button, onClick = onClick),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 80.dp)
                .padding(horizontal = 18.dp, vertical = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Surface(
                shape = RoundedCornerShape(16.dp),
                color = MaterialTheme.colorScheme.tertiaryContainer,
                modifier = Modifier.size(48.dp),
            ) {
                Box(contentAlignment = Alignment.Center) {
                    Icon(
                        painter = painterResource(R.drawable.ic_arrow_up),
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.onTertiaryContainer,
                        modifier = Modifier.size(24.dp),
                    )
                }
            }
            Spacer(Modifier.width(16.dp))
            Text(
                text = stringResource(R.string.all_devices),
                style = MaterialTheme.typography.titleMedium,
            )
        }
    }
}

@Composable
private fun TransferRow(
    transfer: Transfer,
    shape: RoundedCornerShape,
    onClick: () -> Unit,
    onCancel: () -> Unit,
) {
    val context = LocalContext.current
    val canOpen = transfer.incoming && transfer.phase == Phase.DONE &&
        (transfer.saved.isNotEmpty() || transfer.text != null)

    Surface(
        shape = shape,
        color = MaterialTheme.colorScheme.surfaceContainer,
        modifier = Modifier
            .fillMaxWidth()
            .clip(shape)
            .then(
                if (canOpen) {
                    Modifier.clickable(
                        role = Role.Button,
                        onClickLabel = stringResource(R.string.open_received_item),
                        onClick = onClick,
                    )
                } else {
                    Modifier
                }
            ),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                val isFailed = transfer.phase == Phase.FAILED
                Surface(
                    shape = CircleShape,
                    color = if (isFailed) {
                        MaterialTheme.colorScheme.errorContainer
                    } else {
                        MaterialTheme.colorScheme.surfaceContainerHighest
                    },
                    modifier = Modifier.size(40.dp),
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        val iconRes = when {
                            isFailed -> R.drawable.ic_error
                            transfer.incoming -> R.drawable.ic_arrow_down
                            else -> R.drawable.ic_arrow_up
                        }
                        Icon(
                            painter = painterResource(iconRes),
                            contentDescription = if (transfer.incoming) stringResource(R.string.incoming) else stringResource(R.string.outgoing),
                            tint = if (isFailed) {
                                MaterialTheme.colorScheme.onErrorContainer
                            } else {
                                MaterialTheme.colorScheme.onSurfaceVariant
                            },
                            modifier = Modifier.size(20.dp),
                        )
                    }
                }

                Spacer(Modifier.width(14.dp))

                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = transferTitle(context, transfer),
                        style = MaterialTheme.typography.titleSmall,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Spacer(Modifier.height(2.dp))
                    Text(
                        text = transferSubtitle(context, transfer),
                        style = MaterialTheme.typography.bodySmall,
                        color = if (isFailed) {
                            MaterialTheme.colorScheme.error
                        } else {
                            MaterialTheme.colorScheme.onSurfaceVariant
                        },
                        maxLines = if (transfer.phase.isFinal()) 2 else Int.MAX_VALUE,
                        overflow = TextOverflow.Ellipsis,
                    )
                }

                if (!transfer.phase.isFinal()) {
                    IconButton(onClick = onCancel) {
                        Icon(
                            painter = painterResource(R.drawable.ic_close),
                            contentDescription = stringResource(R.string.cancel_transfer),
                        )
                    }
                }
            }

            if (transfer.phase == Phase.ACTIVE && transfer.bytesTotal > 0uL) {
                val fraction = (transfer.bytesDone.toDouble() / transfer.bytesTotal.toDouble())
                    .toFloat()
                    .coerceIn(0f, 1f)
                LinearProgressIndicator(
                    progress = { fraction },
                    modifier = Modifier.fillMaxWidth(),
                )
            } else if (transfer.phase == Phase.CONNECTING) {
                LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
            }
        }
    }
}

private fun segmentedItemShape(index: Int, count: Int): RoundedCornerShape {
    if (count <= 1) return RoundedCornerShape(20.dp)
    return when (index) {
        0 -> RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp, bottomStart = 6.dp, bottomEnd = 6.dp)
        count - 1 -> RoundedCornerShape(topStart = 6.dp, topEnd = 6.dp, bottomStart = 20.dp, bottomEnd = 20.dp)
        else -> RoundedCornerShape(6.dp)
    }
}

@Composable
private fun SharingSwitchRow(
    title: String,
    note: String?,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(role = Role.Switch) { onCheckedChange(!checked) }
            .padding(vertical = 4.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            if (note != null) Text(note, style = MaterialTheme.typography.bodySmall)
        }
        Switch(
            checked = checked,
            onCheckedChange = onCheckedChange,
        )
    }
}
