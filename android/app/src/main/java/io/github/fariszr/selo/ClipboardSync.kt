package io.github.fariszr.selo

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.util.Base64
import android.util.Log
import java.security.MessageDigest

private const val TAG = "ClipboardSync"
private const val PREFS = "selo_clipboard"
private const val KEY_HASH = "last_hash"
private const val KEY_TIMESTAMP = "last_timestamp"
private const val MAX_BYTES = 256 * 1024
// ClipDescription.EXTRA_IS_SENSITIVE. Password managers set it before Android 13 as well.
private const val EXTRA_IS_SENSITIVE = "android.content.extra.IS_SENSITIVE"

object ClipboardSync {
    enum class ReadStatus { Sent, Empty, Sensitive, TooLarge }

    private class Last(val hash: String?, val timestampMs: Long)

    // Kept on disk too, because a push often starts a fresh process.
    private var last: Last? = null

    /** Puts text copied on another device on the clipboard. */
    @Synchronized
    fun applyRemote(
        context: Context,
        fromName: String,
        text: String,
        appInForeground: Boolean,
        timestampMs: Long = System.currentTimeMillis(),
    ) {
        if (text.isEmpty()) return
        val hash = hash(text)
        val previous = last(context)
        // Devices greet each other with their last copy, which may predate ours.
        if (hash == previous.hash || timestampMs < previous.timestampMs) return
        remember(context, hash, timestampMs)
        try {
            context.getSystemService(ClipboardManager::class.java)
                .setPrimaryClip(ClipData.newPlainText("Selo", text))
        } catch (e: RuntimeException) {
            Log.w(TAG, "Could not set the clipboard", e)
        }
        if (!appInForeground) {
            Notifications.showClipboardReceived(context, fromName, text)
        }
    }

    /**
     * Shares the clipboard with every device. Only works while the app has window focus.
     * Returns whether there was anything to send.
     */
    @Synchronized
    fun readAndPush(context: Context, core: Core, explicit: Boolean): Boolean =
        readAndPushStatus(context, core, explicit) == ReadStatus.Sent

    /** Like [readAndPush], distinguishing sensitive and oversized clips for user feedback. */
    @Synchronized
    fun readAndPushStatus(context: Context, core: Core, explicit: Boolean): ReadStatus {
        val text = when (val result = readShareable(context)) {
            is ReadResult.Text -> result.value
            ReadResult.Empty -> return ReadStatus.Empty
            ReadResult.Sensitive -> return ReadStatus.Sensitive
            ReadResult.TooLarge -> return ReadStatus.TooLarge
        }
        val hash = hash(text)
        if (!explicit && hash == last(context).hash) return ReadStatus.Empty
        remember(context, hash, System.currentTimeMillis())
        core.pushClipboard(text, explicit)
        return ReadStatus.Sent
    }

    private sealed class ReadResult {
        class Text(val value: String) : ReadResult()
        object Empty : ReadResult()
        object Sensitive : ReadResult()
        object TooLarge : ReadResult()
    }

    private fun readShareable(context: Context): ReadResult = try {
        val manager = context.getSystemService(ClipboardManager::class.java)
        // The description comes first: reading the content shows a system message.
        val description = manager.primaryClipDescription
        if (description == null) {
            ReadResult.Empty
        } else if (isSensitive(description)) {
            ReadResult.Sensitive
        } else if (!description.hasMimeType("text/*")) {
            ReadResult.Empty
        } else {
            val text = manager.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString()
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

    private fun isSensitive(description: ClipDescription): Boolean =
        description.extras?.getBoolean(EXTRA_IS_SENSITIVE, false) == true

    private fun last(context: Context): Last = last ?: prefs(context).let {
        Last(it.getString(KEY_HASH, null), it.getLong(KEY_TIMESTAMP, 0L))
    }.also { last = it }

    private fun remember(context: Context, hash: String, timestampMs: Long) {
        last = Last(hash, timestampMs)
        prefs(context).edit()
            .putString(KEY_HASH, hash)
            .putLong(KEY_TIMESTAMP, timestampMs)
            .apply()
    }

    private fun prefs(context: Context) =
        context.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    private fun hash(text: String): String = Base64.encodeToString(
        MessageDigest.getInstance("SHA-256").digest(text.toByteArray()),
        Base64.NO_WRAP,
    )
}
