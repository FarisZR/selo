package io.github.fariszr.selo.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.widget.Toast
import androidx.annotation.DrawableRes
import io.github.fariszr.selo.Notifications
import io.github.fariszr.selo.R
import io.github.fariszr.selo.engine.DeviceKind
import io.github.fariszr.selo.engine.Phase
import io.github.fariszr.selo.engine.Transfer
import java.io.File

@DrawableRes
internal fun deviceIconRes(kind: DeviceKind): Int = when (kind) {
    DeviceKind.PHONE -> R.drawable.ic_device_phone
    DeviceKind.TABLET -> R.drawable.ic_device_tablet
    DeviceKind.LAPTOP -> R.drawable.ic_device_laptop
    DeviceKind.DESKTOP -> R.drawable.ic_device_desktop
}

internal fun deviceKindLabel(kind: DeviceKind): Int = when (kind) {
    DeviceKind.PHONE -> R.string.phone
    DeviceKind.TABLET -> R.string.tablet
    DeviceKind.LAPTOP -> R.string.laptop
    DeviceKind.DESKTOP -> R.string.desktop
}

internal fun transferTitle(context: Context, transfer: Transfer): String {
    val text = transfer.text
    if (text != null && transfer.fileCount == 0u) {
        return text.trim().lineSequence().firstOrNull()?.take(80).orEmpty().ifEmpty { context.getString(R.string.text_item) }
    }
    return Notifications.itemSummary(context, transfer)
}

internal fun transferSubtitle(context: Context, transfer: Transfer): String {
    val peer = if (transfer.incoming) context.getString(R.string.from_device, transfer.deviceName) else context.getString(R.string.to_device, transfer.deviceName)
    return when (transfer.phase) {
        Phase.CONNECTING -> context.getString(R.string.peer_connecting, peer)
        Phase.WAITING -> context.getString(R.string.waiting_for, transfer.deviceName)
        Phase.ACTIVE -> {
            if (transfer.bytesTotal > 0uL) {
                val done = Notifications.formatBytes(context, transfer.bytesDone)
                val total = Notifications.formatBytes(context, transfer.bytesTotal)
                context.getString(R.string.transfer_progress, peer, done, total)
            } else {
                peer
            }
        }
        Phase.DONE -> {
            val size = if (transfer.bytesTotal > 0uL) {
                " · ${Notifications.formatBytes(context, transfer.bytesTotal)}"
            } else {
                ""
            }
            "$peer$size"
        }
        Phase.FAILED -> transfer.error?.takeIf { it.isNotBlank() } ?: context.getString(R.string.peer_failed, peer)
        Phase.CANCELLED -> context.getString(R.string.peer_cancelled, peer)
    }
}

internal fun openReceivedTransfer(context: Context, transfer: Transfer) {
    if (!transfer.incoming || transfer.phase != Phase.DONE) return
    val text = transfer.text
    if (text != null && transfer.saved.isEmpty()) {
        val url = Notifications.extractUrl(text)
        if (url != null) {
            runCatching {
                context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
            }.onFailure {
                copyToClipboard(context, text)
            }
        } else {
            copyToClipboard(context, text)
        }
        return
    }
    val file = transfer.saved.firstOrNull()?.let(::File)?.takeIf { it.isFile } ?: return
    val uri = runCatching { Notifications.fileUri(context, file) }.getOrNull() ?: return
    val mime = Notifications.mimeTypeFor(file)
    val intent = Intent(Intent.ACTION_VIEW).apply {
        setDataAndType(uri, mime)
        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    }
    runCatching {
        context.startActivity(intent)
    }.onFailure {
        Toast.makeText(context, context.getString(R.string.no_app_can_open, file.name), Toast.LENGTH_SHORT).show()
    }
}

internal fun copyToClipboard(context: Context, text: String) {
    val cm = context.getSystemService(ClipboardManager::class.java)
    cm.setPrimaryClip(ClipData.newPlainText("Selo", text))
    Toast.makeText(context, context.getString(R.string.copied), Toast.LENGTH_SHORT).show()
}

internal fun readClipboardText(context: Context): String? {
    val cm = context.getSystemService(ClipboardManager::class.java)
    val clip = cm.primaryClip ?: return null
    if (clip.itemCount == 0) return null
    return clip.getItemAt(0).coerceToText(context)?.toString()?.takeIf { it.isNotBlank() }
}
