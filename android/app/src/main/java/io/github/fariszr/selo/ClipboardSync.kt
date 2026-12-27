package io.github.fariszr.selo

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.util.Base64
import android.util.Log
import androidx.core.content.edit
import java.security.MessageDigest

private const val TAG = "ClipboardSync"
private const val PREFS = "selo_clipboard"
private const val KEY_HASH = "last_hash"
private const val KEY_TIMESTAMP = "last_timestamp"
private const val KEY_SELECTION = "last_selection"
private const val MAX_BYTES = 256 * 1024
// ClipDescription.EXTRA_IS_SENSITIVE. Password managers set it before Android 13 as well.
internal const val EXTRA_IS_SENSITIVE = "android.content.extra.IS_SENSITIVE"

object ClipboardSync {
    enum class ReadStatus { Sent, Empty, Sensitive, TooLarge }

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
        val appContext = context.applicationContext
        val writeClip = Runnable {
            try {
                appContext.getSystemService(ClipboardManager::class.java)
                    ?.setPrimaryClip(ClipData.newPlainText("Selo", text))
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
        if (!appInForeground) {
            Notifications.showClipboardReceived(appContext, fromName, text)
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
        val text = when (val result = readShareable(context, explicit, recentOnly)) {
            is ReadResult.Text -> result.value
            ReadResult.Empty -> return ReadStatus.Empty
            ReadResult.Sensitive -> return ReadStatus.Sensitive
            ReadResult.TooLarge -> return ReadStatus.TooLarge
        }
        if (!explicit && (text.startsWith("selo://receive/") || text.startsWith("selo://pair/"))) {
            return ReadStatus.Sensitive
        }
        val hash = hash(text)
        if (!explicit && (hash == last(context).hash || hash == pendingHash)) return ReadStatus.Empty
        pendingHash = hash
        val appContext = context.applicationContext
        core.pushClipboard(
            text,
            explicit,
            deviceIds,
            keepAliveService = keepAliveService,
        ) { delivered ->
            synchronized(this@ClipboardSync) {
                if (pendingHash == hash) pendingHash = null
                if (delivered) {
                    remember(appContext, hash, System.currentTimeMillis())
                }
            }
            onDelivered?.invoke(delivered)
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
        if (text.isBlank()) return ReadStatus.Empty
        if (text.toByteArray().size > MAX_BYTES) return ReadStatus.TooLarge
        prefs(context).edit { putLong(KEY_SELECTION, System.currentTimeMillis()) }
        core.pushClipboard(text, explicit = true, keepAliveService = true, onResult = onDelivered)
        return ReadStatus.Sent
    }

    private sealed class ReadResult {
        class Text(val value: String) : ReadResult()
        object Empty : ReadResult()
        object Sensitive : ReadResult()
        object TooLarge : ReadResult()
    }

    private fun readShareable(context: Context, explicit: Boolean, recentOnly: Boolean): ReadResult = try {
        val manager = context.getSystemService(ClipboardManager::class.java)
        // The description comes first: reading the content shows a system message.
        val description = manager.primaryClipDescription
        if (description == null) {
            ReadResult.Empty
        } else if (recentOnly && System.currentTimeMillis() - description.timestamp !in 0L..1800L) {
            ReadResult.Empty
        } else if (!explicit && description.timestamp in 1L..prefs(context).getLong(KEY_SELECTION, 0L)) {
            ReadResult.Empty
        } else if (isSensitive(description)) {
            ReadResult.Sensitive
        } else if (isBinaryOnly(description)) {
            ReadResult.Empty
        } else {
            val text = manager.primaryClip
                ?.takeIf {
                    it.itemCount > 0 && !isSensitive(it.description) &&
                        it.description.timestamp == description.timestamp
                }
                ?.getItemAt(0)
                ?.coerceToText(context)
                ?.toString()
            when {
                text.isNullOrBlank() -> ReadResult.Empty
                text.toByteArray().size > MAX_BYTES -> ReadResult.TooLarge
                else -> ReadResult.Text(text)
            }
        }
    } catch (e: RuntimeException) {
        Log.w(TAG, "Could not read the clipboard", e)
        ReadResult.Empty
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
