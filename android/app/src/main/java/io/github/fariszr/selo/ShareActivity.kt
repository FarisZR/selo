package io.github.fariszr.selo

import android.content.ClipData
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
import io.github.fariszr.selo.engine.Device
import io.github.fariszr.selo.ui.AllDevicesTile
import io.github.fariszr.selo.ui.DeviceTile
import io.github.fariszr.selo.ui.SeloTheme
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private const val SHARE_TAG = "ShareActivity"

class ShareActivity : ComponentActivity() {
    private val sendStarted = AtomicBoolean(false)

    private data class Payload(
        val uris: List<Uri>,
        val text: String?,
        val rejectedUnsafeUri: Boolean,
    ) {
    fun summary(context: android.content.Context): String = when {
            uris.size == 1 -> uris.first().lastPathSegment?.substringAfterLast('/') ?: context.getString(R.string.one_file)
            uris.size > 1 -> context.getString(R.string.file_count, uris.size)
            !text.isNullOrBlank() -> text.trim().lineSequence().firstOrNull()?.take(60).orEmpty()
            else -> ""
            }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val payload = extractPayload(intent)
        if (payload == null) {
            finish()
            return
        }
        if (payload.rejectedUnsafeUri && payload.uris.isEmpty()) {
            Toast.makeText(this, getString(R.string.cannot_share_this_file), Toast.LENGTH_SHORT).show()
            Notifications.showSendFailed(this, null, getString(R.string.cannot_share_files_from_this_location))
            finish()
            return
        }
        if (payload.uris.isEmpty() && payload.text.isNullOrEmpty()) {
            finish()
            return
        }

        // Read the persisted device list immediately without starting the engine.
        val paired = seloCore.cachedDevices()
        val content = if (payload.uris.isEmpty()) "text" else "file"
        val devices = paired.filter { content in it.receives }
        val shortcutId = intent.getStringExtra(Intent.EXTRA_SHORTCUT_ID)
        if (!shortcutId.isNullOrBlank()) {
            val target = devices.firstOrNull { it.id == shortcutId }
            if (target == null) {
                val message = getString(R.string.device_unavailable, seloCore.cachedDeviceName(shortcutId))
                Toast.makeText(this, message, Toast.LENGTH_SHORT).show()
                finish()
            } else {
                send(listOf(target.id), target.name, payload)
            }
            return
        }

        when {
            paired.size == 1 && devices.size == 1 -> {
                val only = devices.first()
                send(listOf(only.id), only.name, payload)
            }
            paired.isEmpty() -> {
                launchPairingWithPayload(payload)
                finish()
            }
            devices.isEmpty() -> {
                val message = paired.singleOrNull()?.let { getString(R.string.device_unavailable, it.name) }
                    ?: getString(R.string.send_failed)
                Toast.makeText(this, message, Toast.LENGTH_SHORT).show()
                finish()
            }
            else -> {
                showPickerSheet(devices, payload)
            }
        }
    }

    /** [deviceName] is null when it goes to all devices. */
    private fun send(deviceIds: List<String>, deviceName: String?, payload: Payload) {
        if (!sendStarted.compareAndSet(false, true)) return
        val sending = getString(R.string.sending_to, deviceName ?: getString(R.string.all_devices_lower))
        if (payload.uris.isEmpty()) {
            val text = payload.text
            if (!text.isNullOrEmpty()) {
                if (deviceName != null) {
                    seloCore.sendText(deviceIds.single(), text, deviceName)
                } else {
                    seloCore.sendTextMany(deviceIds, text)
                }
                Toast.makeText(this, sending, Toast.LENGTH_SHORT).show()
            }
            finish()
            return
        }

        // Open streams off the main thread while keeping this activity alive so temporary
        // URI permissions stay granted until descriptors are detached.
        lifecycleScope.launch {
            val result = withContext(Dispatchers.IO) {
                runCatching { Core.openFilesFromUris(this@ShareActivity, payload.uris) }
            }
            result.onSuccess { opened ->
                if (opened.isEmpty()) {
                    val msg = getString(R.string.could_not_read_shared_files)
                    Notifications.showSendFailed(this@ShareActivity, deviceName, msg)
                    Toast.makeText(this@ShareActivity, msg, Toast.LENGTH_SHORT).show()
                } else {
                    if (deviceName != null) {
                        seloCore.sendFiles(deviceIds.single(), opened, deviceName)
                    } else {
                        seloCore.sendFilesMany(deviceIds, opened)
                    }
                    Toast.makeText(this@ShareActivity, sending, Toast.LENGTH_SHORT).show()
                }
            }.onFailure { err ->
                Log.w(SHARE_TAG, "Failed to open shared files", err)
                val msg = Core.readableError(this@ShareActivity, err)
                Notifications.showSendFailed(this@ShareActivity, deviceName, msg)
                Toast.makeText(this@ShareActivity, msg, Toast.LENGTH_SHORT).show()
            }
            finish()
        }
    }

    private fun launchPairingWithPayload(payload: Payload) {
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

    private fun showPickerSheet(devices: List<Device>, payload: Payload) {
        enableEdgeToEdge()
        setContent {
            SeloTheme {
                ShareDevicePickerSheet(
                    devices = devices,
                    subtitle = payload.summary(this@ShareActivity),
                    onSelect = { device -> send(listOf(device.id), device.name, payload) },
                    onSelectAll = { send(devices.map { it.id }, null, payload) },
                    onDismiss = {
                        if (!sendStarted.get()) finish()
                    },
                )
            }
        }
    }

    private fun extractPayload(intent: Intent?): Payload? {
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
        intent.clipData?.let { clip ->
            for (i in 0 until clip.itemCount) {
                clip.getItemAt(i).uri?.let(rawUris::add)
            }
        }

        val allowedUris = ArrayList<Uri>(rawUris.size)
        var rejectedUnsafe = false
        for (uri in rawUris) {
            if (Core.isAllowedExternalUri(this, uri)) {
                allowedUris.add(uri)
            } else {
                rejectedUnsafe = true
                Log.w(SHARE_TAG, "Rejected unsafe URI: scheme=${uri.scheme} authority=${uri.authority}")
            }
        }

        val text = intent.getStringExtra(Intent.EXTRA_TEXT)
        if (allowedUris.isEmpty() && text.isNullOrEmpty() && !rejectedUnsafe) return null
        return Payload(
            uris = allowedUris,
            text = text,
            rejectedUnsafeUri = rejectedUnsafe,
        )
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
