package io.github.fariszr.selo.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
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
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.fariszr.selo.R
import io.github.fariszr.selo.engine.Device
import io.github.fariszr.selo.engine.Features
import io.github.fariszr.selo.engine.Phase
import io.github.fariszr.selo.engine.Transfer
import io.github.fariszr.selo.isFinal

@OptIn(ExperimentalMaterial3Api::class, ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun MainScreen(
    devices: List<Device>,
    transfers: List<Transfer>,
    missingPermissionsSummary: String? = null,
    onOpenSetup: () -> Unit = {},
    onDismissSetupBanner: () -> Unit = {},
    onDeviceClick: (Device) -> Unit,
    onSendText: (Device, String) -> Unit,
    onSendClipboard: (Device) -> Unit,
    onSendClipboardToAll: () -> Unit,
    onDeviceFeaturesChange: (Device, Features) -> Unit,
    onRemoveDevice: (Device) -> Unit,
    onCancelTransfer: (Transfer) -> Unit,
    onClearFinished: () -> Unit,
    onAddDevice: () -> Unit,
    onOpenSettings: () -> Unit,
) {
    val context = LocalContext.current
    val scrollBehavior = TopAppBarDefaults.exitUntilCollapsedScrollBehavior()

    var sendTextTarget by remember { mutableStateOf<Device?>(null) }
    var sharingTargetId by remember { mutableStateOf<String?>(null) }
    var removeTarget by remember { mutableStateOf<Device?>(null) }

    Scaffold(
        modifier = Modifier.nestedScroll(scrollBehavior.nestedScrollConnection),
        topBar = {
            LargeFlexibleTopAppBar(
                title = { Text("Selo") },
                scrollBehavior = scrollBehavior,
                actions = {
                    IconButton(onClick = onOpenSettings) {
                        Icon(
                            painter = painterResource(R.drawable.ic_settings),
                            contentDescription = "Settings",
                        )
                    }
                },
            )
        },
        floatingActionButton = {
            if (devices.isNotEmpty()) {
                ExtendedFloatingActionButton(
                    onClick = onAddDevice,
                    icon = {
                        Icon(
                            painter = painterResource(R.drawable.ic_add),
                            contentDescription = null,
                        )
                    },
                    text = { Text("Add device") },
                )
            }
        },
    ) { innerPadding ->
        if (devices.isEmpty() && transfers.isEmpty()) {
            EmptyDevicesState(
                onAddDevice = onAddDevice,
                modifier = Modifier
                    .fillMaxSize()
                    .padding(innerPadding),
            )
        } else {
            BoxWithConstraints(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(innerPadding),
            ) {
                val twoColumns = maxWidth >= 600.dp
                if (twoColumns) {
                    Row(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(horizontal = 24.dp),
                        horizontalArrangement = Arrangement.spacedBy(24.dp),
                    ) {
                        LazyColumn(
                            modifier = Modifier.weight(1f),
                            contentPadding = PaddingValues(top = 12.dp, bottom = 96.dp),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            if (devices.isNotEmpty() && !missingPermissionsSummary.isNullOrBlank()) {
                                item(key = "setup-banner") {
                                    SetupBannerCard(
                                        missingSummary = missingPermissionsSummary,
                                        onOpenSetup = onOpenSetup,
                                        onDismiss = onDismissSetupBanner,
                                    )
                                }
                            }
                            item(key = "devices-header") {
                                DevicesHeader(
                                    clipboardLabel = if (devices.size > 1) {
                                        "Send clipboard to all"
                                    } else {
                                        "Send clipboard"
                                    },
                                    onSendClipboard = onSendClipboardToAll.takeIf { devices.isNotEmpty() },
                                )
                            }
                            items(devices, key = { it.id }) { device ->
                                DeviceTile(
                                    device = device,
                                    onClick = { onDeviceClick(device) },
                                    onSendTextClick = { sendTextTarget = device },
                                    onSendClipboardClick = { onSendClipboard(device) },
                                    onSharingClick = { sharingTargetId = device.id },
                                    onRemoveClick = { removeTarget = device },
                                )
                            }
                        }

                        LazyColumn(
                            modifier = Modifier.weight(1f),
                            contentPadding = PaddingValues(top = 12.dp, bottom = 96.dp),
                            verticalArrangement = Arrangement.spacedBy(2.dp),
                        ) {
                            item(key = "recent-header") {
                                RecentHeader(
                                    hasFinished = transfers.any { it.phase.isFinal() },
                                    onClear = onClearFinished,
                                )
                            }
                            if (transfers.isEmpty()) {
                                item(key = "recent-empty") {
                                    Surface(
                                        shape = RoundedCornerShape(20.dp),
                                        color = MaterialTheme.colorScheme.surfaceContainerLow,
                                        modifier = Modifier.fillMaxWidth(),
                                    ) {
                                        Text(
                                            text = "Recent transfers will appear here.",
                                            style = MaterialTheme.typography.bodyMedium,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            modifier = Modifier.padding(20.dp),
                                        )
                                    }
                                }
                            } else {
                                itemsIndexed(transfers, key = { _, t -> t.id }) { index, transfer ->
                                    TransferRow(
                                        transfer = transfer,
                                        shape = segmentedItemShape(index, transfers.size),
                                        onClick = { openReceivedTransfer(context, transfer) },
                                        onCancel = { onCancelTransfer(transfer) },
                                    )
                                }
                            }
                        }
                    }
                } else {
                    LazyColumn(
                        modifier = Modifier.fillMaxSize(),
                        contentPadding = PaddingValues(
                            start = 16.dp,
                            end = 16.dp,
                            top = 12.dp,
                            bottom = 96.dp,
                        ),
                    ) {
                        if (devices.isNotEmpty()) {
                            if (!missingPermissionsSummary.isNullOrBlank()) {
                                item(key = "setup-banner") {
                                    SetupBannerCard(
                                        missingSummary = missingPermissionsSummary,
                                        onOpenSetup = onOpenSetup,
                                        onDismiss = onDismissSetupBanner,
                                    )
                                    Spacer(Modifier.height(12.dp))
                                }
                            }
                            item(key = "devices-header") {
                                DevicesHeader(
                                    clipboardLabel = if (devices.size > 1) {
                                        "Send clipboard to all"
                                    } else {
                                        "Send clipboard"
                                    },
                                    onSendClipboard = onSendClipboardToAll,
                                )
                                Spacer(Modifier.height(8.dp))
                            }
                            items(devices, key = { it.id }) { device ->
                                DeviceTile(
                                    device = device,
                                    onClick = { onDeviceClick(device) },
                                    onSendTextClick = { sendTextTarget = device },
                                    onSendClipboardClick = { onSendClipboard(device) },
                                    onSharingClick = { sharingTargetId = device.id },
                                    onRemoveClick = { removeTarget = device },
                                )
                                Spacer(Modifier.height(10.dp))
                            }
                        }

                        if (transfers.isNotEmpty()) {
                            item(key = "recent-spacer") {
                                Spacer(Modifier.height(14.dp))
                                RecentHeader(
                                    hasFinished = transfers.any { it.phase.isFinal() },
                                    onClear = onClearFinished,
                                )
                                Spacer(Modifier.height(8.dp))
                            }
                            itemsIndexed(transfers, key = { _, t -> t.id }) { index, transfer ->
                                TransferRow(
                                    transfer = transfer,
                                    shape = segmentedItemShape(index, transfers.size),
                                    onClick = { openReceivedTransfer(context, transfer) },
                                    onCancel = { onCancelTransfer(transfer) },
                                )
                                if (index < transfers.lastIndex) {
                                    Spacer(Modifier.height(2.dp))
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    sendTextTarget?.let { target ->
        var text by remember(target.id) { mutableStateOf("") }
        AlertDialog(
            onDismissRequest = { sendTextTarget = null },
            title = { Text("Send text to ${target.name}") },
            text = {
                OutlinedTextField(
                    value = text,
                    onValueChange = { text = it },
                    placeholder = { Text("Message or link") },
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
                    Text("Send")
                }
            },
            dismissButton = {
                TextButton(onClick = { sendTextTarget = null }) {
                    Text("Cancel")
                }
            },
        )
    }

    sharingTargetId?.let { id ->
        val target = devices.firstOrNull { it.id == id }
        if (target == null) {
            sharingTargetId = null
        } else {
            val share = target.share
            AlertDialog(
                onDismissRequest = { sharingTargetId = null },
                title = { Text("Share with ${target.name}") },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        SharingSwitchRow(
                            title = "Shared clipboard",
                            checked = share.clipboard,
                            onCheckedChange = {
                                onDeviceFeaturesChange(target, share.copy(clipboard = it))
                            },
                        )
                        SharingSwitchRow(
                            title = "Mirror notifications",
                            checked = share.notifications,
                            onCheckedChange = {
                                onDeviceFeaturesChange(target, share.copy(notifications = it))
                            },
                        )
                        SharingSwitchRow(
                            title = "Call alerts",
                            checked = share.calls,
                            onCheckedChange = {
                                onDeviceFeaturesChange(target, share.copy(calls = it))
                            },
                        )
                    }
                },
                confirmButton = {
                    TextButton(onClick = { sharingTargetId = null }) {
                        Text("Done")
                    }
                },
            )
        }
    }

    removeTarget?.let { target ->
        AlertDialog(
            onDismissRequest = { removeTarget = null },
            title = { Text("Remove ${target.name}?") },
            text = { Text("Removing ${target.name} disconnects it from all of your devices.") },
            confirmButton = {
                TextButton(
                    onClick = {
                        val device = target
                        removeTarget = null
                        onRemoveDevice(device)
                    },
                ) {
                    Text("Remove")
                }
            },
            dismissButton = {
                TextButton(onClick = { removeTarget = null }) {
                    Text("Cancel")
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
        modifier = modifier.padding(32.dp),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(20.dp),
        ) {
            Text(
                text = "Pair any of your devices to join your network.",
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
                Text("Add device")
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
                text = "Finish setup",
                style = MaterialTheme.typography.titleMedium,
                color = MaterialTheme.colorScheme.onSecondaryContainer,
            )
            Text(
                text = "Missing: $missingSummary",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSecondaryContainer,
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(onClick = onOpenSetup) {
                    Text("Set up")
                }
                TextButton(onClick = onDismiss) {
                    Text("Later")
                }
            }
        }
    }
}

@Composable
private fun DevicesHeader(
    clipboardLabel: String = "Send clipboard",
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
            text = "Devices",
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
            text = "Recent",
            style = MaterialTheme.typography.labelLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        if (hasFinished) {
            TextButton(onClick = onClear) {
                Text("Clear")
            }
        }
    }
}

@Composable
internal fun DeviceTile(
    device: Device,
    onClick: () -> Unit,
    onSendTextClick: (() -> Unit)? = null,
    onSendClipboardClick: (() -> Unit)? = null,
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
                role = Role.Button,
                onClickLabel = "Send files to ${device.name}",
                onClick = onClick,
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
                        contentDescription = deviceKindLabel(device.kind),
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
                    Text(
                        text = "Connected",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.primary,
                    )
                }
            }

            if (onSendTextClick != null && onSendClipboardClick != null && onRemoveClick != null) {
                Box {
                    IconButton(onClick = { menuOpen = true }) {
                        Icon(
                            painter = painterResource(R.drawable.ic_more_vert),
                            contentDescription = "More options for ${device.name}",
                        )
                    }
                    DropdownMenu(
                        expanded = menuOpen,
                        onDismissRequest = { menuOpen = false },
                    ) {
                        DropdownMenuItem(
                            text = { Text("Send text") },
                            onClick = {
                                menuOpen = false
                                onSendTextClick()
                            },
                        )
                        DropdownMenuItem(
                            text = { Text("Send clipboard") },
                            onClick = {
                                menuOpen = false
                                onSendClipboardClick()
                            },
                        )
                        if (onSharingClick != null) {
                            DropdownMenuItem(
                                text = { Text("Sharing") },
                                onClick = {
                                    menuOpen = false
                                    onSharingClick()
                                },
                            )
                        }
                        DropdownMenuItem(
                            text = { Text("Remove") },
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
                text = "All devices",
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
                        onClickLabel = "Open received item",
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
                            contentDescription = if (transfer.incoming) "Incoming" else "Outgoing",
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
                        text = transferTitle(transfer),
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
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }

                if (!transfer.phase.isFinal()) {
                    IconButton(onClick = onCancel) {
                        Icon(
                            painter = painterResource(R.drawable.ic_close),
                            contentDescription = "Cancel transfer",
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
        Text(
            text = title,
            style = MaterialTheme.typography.bodyLarge,
            modifier = Modifier.weight(1f),
        )
        Switch(
            checked = checked,
            onCheckedChange = onCheckedChange,
        )
    }
}
