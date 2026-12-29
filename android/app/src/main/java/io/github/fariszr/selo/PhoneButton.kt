package io.github.fariszr.selo

import android.app.KeyguardManager
import android.app.Notification
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Bundle
import androidx.core.app.NotificationCompat
import androidx.core.app.RemoteInput
import io.github.fariszr.selo.engine.NotificationButton

/** A button of one of this phone's notifications, kept so that other devices can press it. */
class PhoneButton private constructor(
    private val title: String,
    private val intent: PendingIntent,
    /** Set if the button takes a text. */
    private val input: RemoteInput?,
    private val needsUnlock: Boolean,
) {
    fun describe(id: String) = NotificationButton(id, title, input != null)

    /** Presses it. Returns what went wrong, for the user of the other device. */
    fun press(context: Context, text: String?): String? {
        if (needsUnlock && context.getSystemService(KeyguardManager::class.java).isDeviceLocked) {
            return context.getString(R.string.the_device_has_to_be_unlocked)
        }
        // What the system does when the user replies in the notification itself.
        val filled = Intent().addFlags(Intent.FLAG_RECEIVER_FOREGROUND)
        if (input != null) {
            if (text.isNullOrBlank()) return context.getString(R.string.there_is_no_text_to_send)
            val results = Bundle().apply { putCharSequence(input.resultKey, text) }
            RemoteInput.addResultsToIntent(arrayOf(input), filled, results)
            RemoteInput.setResultsSource(filled, RemoteInput.SOURCE_FREE_FORM_INPUT)
        }
        return try {
            intent.send(context, 0, filled)
            null
        } catch (_: PendingIntent.CanceledException) {
            context.getString(R.string.the_app_no_longer_accepts_it)
        }
    }

    companion object {
        /** The buttons that also make sense on another device, a reply first. */
        fun of(notification: Notification): List<PhoneButton> {
            val visible = (0 until NotificationCompat.getActionCount(notification))
                .mapNotNull { NotificationCompat.getAction(notification, it) }
            // Some apps only offer a reply to watches and cars.
            val hidden = NotificationCompat.WearableExtender(notification).actions +
                NotificationCompat.getInvisibleActions(notification)
            val reply = (visible + hidden).firstNotNullOfOrNull(::reply)
            val others = visible.filter { it.remoteInputs.isNullOrEmpty() }.mapNotNull(::plain)
            return listOfNotNull(reply) + others
        }

        private fun reply(action: NotificationCompat.Action): PhoneButton? {
            val input = action.remoteInputs?.firstOrNull { it.allowFreeFormInput } ?: return null
            val button = plain(action, input) ?: return null
            // The text would get lost without a word.
            if (Build.VERSION.SDK_INT >= 31 && button.intent.isImmutable) return null
            return button
        }

        private fun plain(action: NotificationCompat.Action, input: RemoteInput? = null): PhoneButton? {
            val title = action.title?.toString()?.trim().orEmpty()
            val intent = action.actionIntent
            if (title.isEmpty() || intent == null) return null
            if (action.isContextual ||
                action.semanticAction == NotificationCompat.Action.SEMANTIC_ACTION_CALL
            ) return null
            // It would open something on a screen that nobody looks at.
            val opensApp = if (Build.VERSION.SDK_INT >= 31) {
                intent.isActivity
            } else {
                input == null && action.showsUserInterface
            }
            return if (opensApp) null else PhoneButton(title, intent, input, action.isAuthenticationRequired)
        }
    }
}
