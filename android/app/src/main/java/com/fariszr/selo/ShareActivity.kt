package com.fariszr.selo

import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.util.Log
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Text
import androidx.compose.material3.rememberBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.content.IntentCompat
import androidx.lifecycle.lifecycleScope
import com.fariszr.selo.engine.Device
import com.fariszr.selo.ui.AllDevicesTile
import com.fariszr.selo.ui.DeviceTile
import com.fariszr.selo.ui.SeloTheme
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private const val SHARE_TAG = "ShareActivity"

internal class SharedItems(val uris: List<Uri> = emptyList(), val text: String? = null) {
    val capability = if (uris.isEmpty()) "text" else "file"

    fun summary(context: Context): String = when {
        uris.size == 1 -> uris.first().lastPathSegment?.substringAfterLast('/') ?: context.getString(R.string.one_file)
        uris.size > 1 -> context.getString(R.string.file_count, uris.size)
        else -> text.orEmpty().trim().lineSequence().first().take(60)
    }

    suspend fun send(context: Context, devices: List<Device>, fromPicker: Boolean = false) {
        if (devices.isEmpty()) return
        val name = devices.singleOrNull()?.name
        val core = context.seloCore
        val unsupported = devices.firstOrNull { capability !in it.receives }
        val failure = when {
            unsupported != null -> context.getString(R.string.device_unavailable, unsupported.name)
            uris.isEmpty() -> {
                core.sendText(devices, text.orEmpty())
                null
            }
            else -> withContext(Dispatchers.IO) {
                // Hand off the open descriptors before the activity loses its temporary URI grants.
                try {
                    val files = Core.openFilesFromUris(context, uris, picked = fromPicker)
                    if (files.isEmpty()) {
                        context.getString(
                            if (fromPicker) R.string.could_not_read_selected_files else R.string.could_not_read_shared_files,
                        )
                    } else {
                        core.sendFiles(devices, files)
                        null
                    }
                } catch (e: Exception) {
                    Log.w(SHARE_TAG, "Failed to open shared files", e)
                    Core.readableError(context, e)
                }
            }
        }
        if (failure != null) Notifications.showSendFailed(context, name, failure)
        val message = failure ?: context.getString(R.string.sending_to, name ?: context.getString(R.string.all_devices_lower))
        Toast.makeText(context, message, Toast.LENGTH_SHORT).show()
    }
}

// Both the share sheet and the pairing activity can receive intents from other apps.
internal fun Context.incomingShare(uris: Collection<Uri>, text: String?): SharedItems? {
    val allowed = uris.filter { Core.isAllowedExternalUri(this, it) }
    if (uris.isNotEmpty() && allowed.isEmpty()) {
        Toast.makeText(this, R.string.cannot_share_this_file, Toast.LENGTH_SHORT).show()
        Notifications.showSendFailed(this, null, getString(R.string.cannot_share_files_from_this_location))
        return null
    }
    if (allowed.isEmpty() && text.isNullOrEmpty()) return null
    return SharedItems(allowed, text)
}

class ShareActivity : ComponentActivity() {
    private val sendStarted = AtomicBoolean(false)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val payload = extractPayload(intent) ?: return finish()
        // A stale Direct Share shortcut must never redirect a share to another device.
        val paired = seloCore.cachedDevices()
        val devices = paired.filter { payload.capability in it.receives }
        val shortcut = intent.getStringExtra(Intent.EXTRA_SHORTCUT_ID)?.takeIf { it.isNotBlank() }
        val targetId = shortcut ?: paired.singleOrNull()?.id
        if (targetId != null) {
            val device = devices.firstOrNull { it.id == targetId }
            if (device != null) return send(listOf(device), payload)
            val message = getString(R.string.device_unavailable, seloCore.cachedDeviceName(targetId))
            Toast.makeText(this, message, Toast.LENGTH_SHORT).show()
        } else if (paired.isEmpty()) {
            launchPairingWithPayload(payload)
        } else if (devices.isEmpty()) {
            Toast.makeText(this, R.string.send_failed, Toast.LENGTH_SHORT).show()
        } else {
            return showPickerSheet(devices, payload)
        }
        finish()
    }

    private fun send(devices: List<Device>, payload: SharedItems) {
        if (!sendStarted.compareAndSet(false, true)) return
        lifecycleScope.launch {
            payload.send(this@ShareActivity, devices)
            finish()
        }
    }

    private fun launchPairingWithPayload(payload: SharedItems) {
        val pairIntent = Intent(this, MainActivity::class.java).apply {
            action = MainActivity.ACTION_PAIR_AND_SHARE
            addFlags(
                Intent.FLAG_ACTIVITY_NEW_TASK or
                    Intent.FLAG_ACTIVITY_CLEAR_TOP or
                    Intent.FLAG_GRANT_READ_URI_PERMISSION,
            )
            if (payload.uris.isNotEmpty()) {
                putParcelableArrayListExtra(MainActivity.EXTRA_SHARE_URIS, ArrayList(payload.uris))
                val clip = ClipData.newUri(contentResolver, getString(R.string.shared_files), payload.uris.first())
                for (i in 1 until payload.uris.size) {
                    clip.addItem(ClipData.Item(payload.uris[i]))
                }
                clipData = clip
            }
            if (!payload.text.isNullOrEmpty()) {
                putExtra(MainActivity.EXTRA_SHARE_TEXT, payload.text)
            }
        }
        startActivity(pairIntent)
    }

    private fun showPickerSheet(devices: List<Device>, payload: SharedItems) {
        enableEdgeToEdge()
        setContent {
            SeloTheme {
                ShareDevicePickerSheet(
                    devices = devices,
                    subtitle = payload.summary(this@ShareActivity),
                    onSelect = { device -> send(listOf(device), payload) },
                    onSelectAll = { send(devices, payload) },
                    onDismiss = {
                        if (!sendStarted.get()) finish()
                    },
                )
            }
        }
    }

    private fun extractPayload(intent: Intent?): SharedItems? {
        if (intent == null) return null
        val rawUris = LinkedHashSet<Uri>()
        when (intent.action) {
            Intent.ACTION_SEND -> {
                IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java)
                    ?.let(rawUris::add)
            }
            Intent.ACTION_SEND_MULTIPLE -> {
                IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java)
                    ?.forEach(rawUris::add)
            }
            else -> return null
        }
        val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)
        primaryShareText(intent.action, intent.type, text, hasStream = rawUris.isNotEmpty())?.let {
            return incomingShare(emptyList(), it)
        }
        intent.clipData?.let { clip ->
            for (i in 0 until clip.itemCount) {
                clip.getItemAt(i).uri?.let(rawUris::add)
            }
        }

        return incomingShare(rawUris, text?.toString())
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ShareDevicePickerSheet(
    devices: List<Device>,
    subtitle: String,
    onSelect: (Device) -> Unit,
    onSelectAll: () -> Unit,
    onDismiss: () -> Unit,
) {
    val sheetState = rememberBottomSheetState(
        initialValue = SheetValue.Hidden,
        enabledValues = setOf(SheetValue.Expanded, SheetValue.Hidden),
    )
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
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(
                text = stringResource(R.string.send_to),
                style = MaterialTheme.typography.headlineSmall,
                modifier = Modifier.padding(horizontal = 4.dp),
            )
            if (subtitle.isNotBlank()) {
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(horizontal = 4.dp),
                )
            }
            devices.forEach { device ->
                DeviceTile(
                    device = device,
                    onClick = { onSelect(device) },
                )
            }
            if (devices.size > 1) {
                AllDevicesTile(onClick = onSelectAll)
            }
        }
    }
}
