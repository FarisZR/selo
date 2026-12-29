package io.github.fariszr.selo.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.SearchBarDefaults
import androidx.compose.material3.SegmentedListItem
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberBottomSheetState
import androidx.compose.material3.rememberSearchBarState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.core.graphics.drawable.toBitmap
import io.github.fariszr.selo.NotificationApps
import io.github.fariszr.selo.R
import io.github.fariszr.selo.engine.Device
import io.github.fariszr.selo.seloCore
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

@OptIn(ExperimentalMaterial3Api::class, ExperimentalMaterial3ExpressiveApi::class)
@Composable
internal fun NotificationAppsSheet(device: Device, onDismiss: () -> Unit) {
    val context = LocalContext.current
    val features by context.seloCore.features.collectAsState()
    var sending by rememberSaveable { mutableStateOf(true) }
    val sheetState = rememberBottomSheetState(
        initialValue = SheetValue.Hidden,
        enabledValues = setOf(SheetValue.Expanded, SheetValue.Hidden),
    )
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = sheetState) {
        Column(
            Modifier.fillMaxHeight(0.92f).navigationBarsPadding().padding(horizontal = 20.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(stringResource(R.string.notification_apps), style = MaterialTheme.typography.headlineSmall)
                    Text(
                        device.name,
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                TextButton(onClick = onDismiss) { Text(stringResource(R.string.done)) }
            }
            SendReceiveSwitch(sending, onSelect = { sending = it })
            val disabled = when {
                !features.notifications -> stringResource(R.string.notification_sync_is_off_in_settings)
                sending && !device.share.notifications -> stringResource(R.string.sending_notifications_off)
                else -> null
            }
            key(device.id, sending) {
                AppSelection(device.id, sending, disabled)
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun AppSelection(deviceId: String, sending: Boolean, disabled: String?) {
    val context = LocalContext.current
    val focus = LocalFocusManager.current
    val apps = remember { NotificationApps(context, deviceId, sending) }
    var names by remember { mutableStateOf<Map<String, String>?>(null) }
    var selected by remember { mutableStateOf(emptySet<String>()) }
    var allowNew by remember { mutableStateOf(apps.allowsNew()) }
    val searchField = rememberTextFieldState()
    val query = searchField.text.toString()
    LaunchedEffect(apps) {
        val loaded = withContext(Dispatchers.IO) { apps.names(context) }
        selected = loaded.keys.filter(apps::allows).toSet()
        names = loaded
    }
    val all = names.orEmpty()
    val visible = remember(names, query) {
        val search = query.trim()
        all.entries.filter { (id, label) ->
            id.contains(search, ignoreCase = true) || label.contains(search, ignoreCase = true)
        }.sortedBy { it.value.lowercase() }
    }
    fun setAll(enabled: Boolean) {
        apps.setAll(enabled)
        allowNew = enabled
        selected = if (enabled) all.keys else emptySet()
    }

    SearchBarDefaults.InputField(
        textFieldState = searchField,
        searchBarState = rememberSearchBarState(),
        onSearch = { focus.clearFocus() },
        modifier = Modifier.fillMaxWidth().background(
            MaterialTheme.colorScheme.surfaceContainerHigh,
            SearchBarDefaults.inputFieldShape,
        ),
        leadingIcon = { Icon(painterResource(R.drawable.ic_search), contentDescription = null) },
        placeholder = { Text(stringResource(R.string.search_apps)) },
        trailingIcon = {
            if (query.isNotEmpty()) {
                IconButton(onClick = { searchField.clearText() }) {
                    Icon(painterResource(R.drawable.ic_close), contentDescription = stringResource(R.string.clear_search))
                }
            }
        },
    )
    Row(verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(stringResource(R.string.apps_allowed, selected.size, all.size), style = MaterialTheme.typography.labelLarge)
            Text(
                disabled ?: if (allowNew) stringResource(R.string.new_apps_allowed) else stringResource(R.string.new_apps_blocked),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        TextButton(enabled = names != null, onClick = { setAll(true) }) { Text(stringResource(R.string.allow_all)) }
        TextButton(enabled = names != null, onClick = { setAll(false) }) { Text(stringResource(R.string.block_all)) }
    }
    when {
        names == null -> LoadingIndicator()
        visible.isEmpty() -> Text(
            when {
                query.isNotBlank() -> stringResource(R.string.no_matching_apps)
                sending -> stringResource(R.string.apps_appear_here_when_they_send)
                else -> stringResource(R.string.apps_appear_here_when_this_device)
            },
            style = MaterialTheme.typography.bodyMedium,
        )
        else -> LazyColumn(verticalArrangement = Arrangement.spacedBy(ListItemDefaults.SegmentedGap)) {
            itemsIndexed(visible, key = { _, app -> app.key }) { index, (id, label) ->
                val checked = id in selected
                SegmentedListItem(
                    checked = checked,
                    onCheckedChange = { enabled ->
                        apps.setAllowed(id, enabled)
                        selected = if (enabled) selected + id else selected - id
                    },
                    shapes = ListItemDefaults.segmentedShapes(index, visible.size),
                    leadingContent = if (sending) { { AppIcon(id) } } else null,
                    supportingContent = { Text(id) },
                    trailingContent = { Switch(checked = checked, onCheckedChange = null) },
                ) { Text(label) }
            }
        }
    }
}

@Composable
private fun AppIcon(id: String) {
    val context = LocalContext.current
    val icon by produceState<ImageBitmap?>(null, id) {
        value = withContext(Dispatchers.IO) {
            runCatching { context.packageManager.getApplicationIcon(id).toBitmap(120, 120).asImageBitmap() }
                .getOrNull()
        }
    }
    icon?.let { Image(it, contentDescription = null, modifier = Modifier.size(40.dp)) }
}
