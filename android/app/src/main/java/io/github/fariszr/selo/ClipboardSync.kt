package io.github.fariszr.selo

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.ContentResolver
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.util.Base64
import android.util.Log
import androidx.core.content.FileProvider
import androidx.core.content.edit
import java.io.File
import java.nio.channels.Channels
import java.security.MessageDigest

private const val TAG = "ClipboardSync"
private const val PREFS = "selo_clipboard"
private const val KEY_HASH = "last_hash"
private const val KEY_TIMESTAMP = "last_timestamp"
private const val KEY_SELECTION = "last_selection"
private const val MAX_BYTES = 256 * 1024
// The engine takes no more either.
private const val MAX_IMAGE_BYTES = 64 * 1024 * 1024L
// Converting takes 4 bytes of memory for each of these.
private const val MAX_CONVERTED_PIXELS = 16_000_000L
private const val IMAGE = "clipboard_image"
// ClipDescription.EXTRA_IS_SENSITIVE. Password managers set it before Android 13 as well.
internal const val EXTRA_IS_SENSITIVE = "android.content.extra.IS_SENSITIVE"

internal fun clipboardTextProblem(text: String, takesText: Boolean): ClipboardSync.ReadStatus? = when {
    text.isBlank() -> ClipboardSync.ReadStatus.Empty
    !takesText -> ClipboardSync.ReadStatus.NotTaken
    text.toByteArray().size > MAX_BYTES -> ClipboardSync.ReadStatus.TooLarge
    else -> null
}

object ClipboardSync {
    enum class ReadStatus(val message: Int) {
        Sent(R.string.sending_clipboard),
        Empty(R.string.clipboard_is_empty),
        Sensitive(R.string.private_clipboard_not_sent),
        TooLarge(R.string.clipboard_text_is_too_long),
        ImageNotTaken(R.string.cant_send_a_copied_image_there),
        NotTaken(R.string.could_not_send_clipboard),
    }

    private class Last(val hash: String?, val timestampMs: Long)

    private val mainHandler = Handler(Looper.getMainLooper())

    // Kept on disk too, because a push often starts a fresh process.
    private var last: Last? = null
    // Tracks an in-flight auto-sync so rapid focus callbacks do not send the same clip twice.
    private var pendingHash: String? = null

    /** Puts text copied on another device on the clipboard. */
    @Synchronized
    fun applyRemote(
        context: Context,
        fromName: String,
        text: String,
        appInForeground: Boolean,
        timestampMs: Long = System.currentTimeMillis(),
        fromGreeting: Boolean = false,
    ) {
        if (text.isEmpty()) return
        val hash = hash(text)
        val previous = last(context)
        if (hash == previous.hash) return
        // Greetings may carry an older copy than what we already have. Live updates
        // should still apply even when the sender's clock is behind ours.
        if (fromGreeting && timestampMs < previous.timestampMs) return
        remember(context, hash, maxOf(timestampMs, previous.timestampMs))
        setClip(context.applicationContext, ClipData.newPlainText("Selo", text))
        if (!appInForeground) {
            Notifications.showClipboardReceived(context.applicationContext, fromName, text)
        }
    }

    /** The clipboard only refers to the file. The engine removes it once something newer arrives. */
    @Synchronized
    fun applyRemoteImage(context: Context, fromName: String, file: File, appInForeground: Boolean) {
        remember(context, IMAGE, maxOf(System.currentTimeMillis(), last(context).timestampMs))
        val uri = FileProvider.getUriForFile(context, providerAuthority(context), file)
        setClip(context, ClipData.newUri(context.contentResolver, "Selo", uri))
        if (!appInForeground) Notifications.showClipboardReceived(context, fromName, null)
    }

    private fun setClip(context: Context, clip: ClipData) {
        val writeClip = Runnable {
            try {
                context.getSystemService(ClipboardManager::class.java)?.setPrimaryClip(clip)
            } catch (e: RuntimeException) {
                Log.w(TAG, "Could not set the clipboard", e)
            }
        }
        // Push callbacks run on a worker thread, where ClipboardManager may reject calls.
        if (Looper.myLooper() == Looper.getMainLooper()) {
            writeClip.run()
        } else {
            mainHandler.post(writeClip)
        }
    }

    /**
     * Shares the clipboard with every device. Only works while the app has window focus.
     * Returns whether a send was started.
     */
    @Synchronized
    fun readAndPush(
        context: Context,
        core: Core,
        explicit: Boolean,
        deviceIds: List<String>? = null,
        keepAliveService: Boolean = false,
        onDelivered: ((Boolean) -> Unit)? = null,
    ): Boolean = readAndPushStatus(
        context,
        core,
        explicit,
        deviceIds,
        keepAliveService,
        onDelivered,
    ) == ReadStatus.Sent

    /** Like [readAndPush], distinguishing sensitive and oversized clips for user feedback. */
    @Synchronized
    fun readAndPushStatus(
        context: Context,
        core: Core,
        explicit: Boolean,
        deviceIds: List<String>? = null,
        keepAliveService: Boolean = false,
        onDelivered: ((Boolean) -> Unit)? = null,
        recentOnly: Boolean = false,
    ): ReadStatus {
        if (!explicit && !Sharing.CLIPBOARD_ON_OPEN.allowed(context)) return ReadStatus.Empty
        val targets = core.cachedDevices().filter {
            (explicit || it.share.clipboard) && (deviceIds == null || it.id in deviceIds)
        }
        val takesImages = targets.any { IMAGE in it.receives }
        val takesText = targets.any { "clipboard" in it.receives }
        if (!takesText && !takesImages) return ReadStatus.NotTaken
        val result = readShareable(context, explicit, recentOnly, takesImages, takesText)
        val hash = when (result) {
            is ReadResult.Text -> {
                val text = result.value
                if (!explicit && (text.startsWith("selo://receive/") || text.startsWith("selo://pair/"))) {
                    return ReadStatus.Sensitive
                }
                hash(text)
            }
            is ReadResult.Image -> {
                // It came from another device.
                if (!explicit && result.uri.authority == providerAuthority(context)) return ReadStatus.Empty
                "$IMAGE ${result.copiedAt}"
            }
            is ReadResult.Blocked -> return result.status
        }
        if (!explicit && (hash == last(context).hash || hash == pendingHash)) return ReadStatus.Empty
        pendingHash = hash
        val appContext = context.applicationContext
        val onResult = { delivered: Boolean ->
            synchronized(this@ClipboardSync) {
                if (pendingHash == hash) pendingHash = null
                // An image gets one try. Reading it again each time the app gets
                // the focus would cost too much.
                if (delivered || result is ReadResult.Image) {
                    remember(appContext, hash, System.currentTimeMillis())
                }
            }
            onDelivered?.invoke(delivered)
            Unit
        }
        core.pushClipboard(explicit, keepAliveService, onResult) { selo ->
            if (result is ReadResult.Image) {
                withImageFile(appContext, result.uri) { selo.pushClipboardImageNow(it.path, deviceIds, explicit) }
            } else {
                selo.pushClipboardNow((result as ReadResult.Text).value, deviceIds, explicit)
            }
        }
        return ReadStatus.Sent
    }

    /** Sending a selection leaves Android's clipboard unchanged. Don't send
     * the old clip right back over the selection when Selo regains focus. */
    fun sendSelection(
        context: Context,
        core: Core,
        text: String,
        onDelivered: (Boolean) -> Unit,
    ): ReadStatus {
        val takesText = core.cachedDevices().any { "clipboard" in it.receives }
        clipboardTextProblem(text, takesText)?.let { return it }
        prefs(context).edit { putLong(KEY_SELECTION, System.currentTimeMillis()) }
        core.pushClipboard(explicit = true, keepAliveService = true, onDelivered) {
            it.pushClipboardNow(text, null, explicit = true)
        }
        return ReadStatus.Sent
    }

    private sealed class ReadResult {
        class Text(val value: String) : ReadResult()
        class Image(val uri: Uri, val copiedAt: Long) : ReadResult()
        class Blocked(val status: ReadStatus) : ReadResult()
    }

    private fun readShareable(
        context: Context,
        explicit: Boolean,
        recentOnly: Boolean,
        takesImages: Boolean,
        takesText: Boolean,
    ): ReadResult = try {
        val manager = context.getSystemService(ClipboardManager::class.java)
        // The description comes first: reading the content shows a system message.
        val description = manager.primaryClipDescription
        if (description == null) {
            ReadResult.Blocked(ReadStatus.Empty)
        } else if (recentOnly && System.currentTimeMillis() - description.timestamp !in 0L..1800L) {
            ReadResult.Blocked(ReadStatus.Empty)
        } else if (!explicit && description.timestamp in 1L..prefs(context).getLong(KEY_SELECTION, 0L)) {
            ReadResult.Blocked(ReadStatus.Empty)
        } else if (isSensitive(description)) {
            ReadResult.Blocked(ReadStatus.Sensitive)
        } else if (isBinaryOnly(description) && !(takesImages && description.hasMimeType("image/*"))) {
            ReadResult.Blocked(if (description.hasMimeType("image/*")) ReadStatus.ImageNotTaken else ReadStatus.Empty)
        } else if (!explicit && !takesText && !description.hasMimeType("image/*")) {
            // Avoid Android's clipboard access notice for an automatic send that cannot work.
            ReadResult.Blocked(ReadStatus.NotTaken)
        } else {
            val item = manager.primaryClip
                ?.takeIf {
                    it.itemCount > 0 && !isSensitive(it.description) &&
                        it.description.timestamp == description.timestamp
                }
                ?.getItemAt(0)
            val image = item?.uri?.takeIf {
                takesImages && item.text.isNullOrBlank() && description.hasMimeType("image/*") &&
                    it.scheme == ContentResolver.SCHEME_CONTENT
            }
            if (image != null) {
                ReadResult.Image(image, description.timestamp)
            } else {
                // For image-only peers, distinguish blank text without opening a URI.
                val value = if (takesText) item?.coerceToText(context) else item?.text
                val text = value?.toString().orEmpty()
                val problem = clipboardTextProblem(text, takesText)
                if (problem == null) ReadResult.Text(text) else ReadResult.Blocked(problem)
            }
        }
    } catch (e: RuntimeException) {
        Log.w(TAG, "Could not read the clipboard", e)
        ReadResult.Blocked(ReadStatus.Empty)
    }

    private fun isBinaryOnly(description: ClipDescription): Boolean {
        val hasText = description.hasMimeType("text/*") ||
            description.hasMimeType(ClipDescription.MIMETYPE_TEXT_PLAIN) ||
            description.hasMimeType(ClipDescription.MIMETYPE_TEXT_HTML) ||
            description.hasMimeType(ClipDescription.MIMETYPE_TEXT_URILIST) ||
            description.hasMimeType(ClipDescription.MIMETYPE_TEXT_INTENT)
        if (hasText) return false
        for (i in 0 until description.mimeTypeCount) {
            val mime = description.getMimeType(i)
            if (mime.startsWith("image/") || mime.startsWith("video/") || mime.startsWith("audio/")) {
                return true
            }
        }
        return false
    }

    /** Copies an image to a file for the engine, which takes PNG and JPEG. */
    private fun <T> withImageFile(context: Context, uri: Uri, block: (File) -> T): T {
        val file = File.createTempFile("clipboard", null, context.cacheDir)
        try {
            context.contentResolver.openInputStream(uri)?.use { input ->
                file.outputStream().channel.use { output ->
                    // One byte too many is enough for the engine to say that it is too large.
                    output.transferFrom(Channels.newChannel(input), 0, MAX_IMAGE_BYTES + 1)
                }
            }
            val image = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(file.path, image)
            val type = image.outMimeType
            if (type != "image/png" && type != "image/jpeg" && file.length() <= MAX_IMAGE_BYTES) {
                // These are photos, and would be many times larger as PNG.
                val isPhoto = type == "image/heif" || type == "image/heic" || type == "image/avif"
                convert(file, if (isPhoto) Bitmap.CompressFormat.JPEG else Bitmap.CompressFormat.PNG)
            }
            return block(file)
        } finally {
            file.delete()
        }
    }

    private fun convert(file: File, format: Bitmap.CompressFormat) {
        val bitmap = ImageDecoder.decodeBitmap(ImageDecoder.createSource(file)) { decoder, info, _ ->
            decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            val pixels = info.size.width.toLong() * info.size.height
            var sample = 1
            while (pixels / (sample * sample) > MAX_CONVERTED_PIXELS) sample++
            decoder.setTargetSampleSize(sample)
        }
        file.outputStream().use { bitmap.compress(format, 92, it) }
        bitmap.recycle()
    }

    private fun providerAuthority(context: Context) = "${context.packageName}.fileprovider"

    private fun isSensitive(description: ClipDescription): Boolean =
        description.extras?.getBoolean(EXTRA_IS_SENSITIVE, false) == true

    private fun last(context: Context): Last = last ?: prefs(context).let {
        Last(it.getString(KEY_HASH, null), it.getLong(KEY_TIMESTAMP, 0L))
    }.also { last = it }

    private fun remember(context: Context, hash: String, timestampMs: Long) {
        last = Last(hash, timestampMs)
        prefs(context).edit {
            putString(KEY_HASH, hash)
            putLong(KEY_TIMESTAMP, timestampMs)
        }
    }

    private fun prefs(context: Context) =
        context.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    private fun hash(text: String): String = Base64.encodeToString(
        MessageDigest.getInstance("SHA-256").digest(text.toByteArray()),
        Base64.NO_WRAP,
    )
}
