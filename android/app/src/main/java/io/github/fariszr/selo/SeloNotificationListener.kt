package io.github.fariszr.selo

import android.Manifest
import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.content.pm.ApplicationInfo
import android.content.pm.PackageManager
import android.telecom.TelecomManager
import android.os.Bundle
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.os.BundleCompat
import io.github.fariszr.selo.engine.CallAlert
import io.github.fariszr.selo.engine.CallPhase
import io.github.fariszr.selo.engine.NotificationAction
import io.github.fariszr.selo.engine.RemoteNotification
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

private const val TAG = "SeloNotifications"
private const val SKIPPED_FLAGS = Notification.FLAG_ONGOING_EVENT or
    Notification.FLAG_GROUP_SUMMARY or
    Notification.FLAG_LOCAL_ONLY
// Set by Notification.Builder but not part of the SDK.
private const val EXTRA_APP_INFO = "android.appInfo"

// For someone who is still answering when the next messages arrive.
private const val EARLIER_VERSIONS = 4
private val NOTIFICATION_GONE = R.string.the_notification_is_no_longer_available

private const val CALL_STYLE_TEMPLATE = "android.app.Notification\$CallStyle"

/**
 * Shares this phone's notifications and calls. The system binds it once the user grants
 * notification access, and it does nothing until a notification changes.
 */
class SeloNotificationListener : NotificationListenerService() {
    /** Notification key to the active call id and last phase sent. */
    private val activeCalls = ConcurrentHashMap<String, Pair<String, CallPhase>>()
    private data class Mirrored(
        val appId: String,
        val title: String,
        val text: String,
        val devices: List<String>,
        val buttons: List<PhoneButton>,
        val earlier: List<Mirrored> = emptyList(),
        val dismissId: String = UUID.randomUUID().toString(),
    ) {
        fun offered() = buttons.mapIndexed { i, button -> button.describe(i.toString()) }
    }
    private val mirroredNotifications = ConcurrentHashMap<String, Mirrored>()

    override fun onListenerConnected() {
        instance = this
        seloCore.notificationAccessChanged(Sharing.NOTIFICATIONS.allowed(this))
    }

    override fun onListenerDisconnected() {
        if (instance === this) instance = null
        // Withdrawn access: the setting itself changes a moment later.
        seloCore.notificationAccessChanged(false)
    }

    override fun onDestroy() {
        if (instance === this) instance = null
        super.onDestroy()
    }

    override fun onNotificationPosted(sbn: StatusBarNotification) {
        if (sbn.packageName == packageName || !Sharing.NOTIFICATIONS.allowed(this)) return
        val core = seloCore
        val features = core.features.value
        if (!features.notifications && !features.calls) return
        if (core.cachedDevices().isEmpty()) return

        // Before the checks below, because calls are ongoing.
        val isCall = sbn.notification.category == Notification.CATEGORY_CALL ||
            sbn.notification.extras.getString(Notification.EXTRA_TEMPLATE) == CALL_STYLE_TEMPLATE
        if (isCall) {
            if (core.isWanted("call") { it.calls }) onCallNotification(core, sbn)
        } else if (features.notifications) {
            mirror(core, sbn)
        }
    }

    override fun onNotificationRemoved(sbn: StatusBarNotification) {
        if (activeCalls.containsKey(sbn.key)) {
            endCall(sbn.key)
        } else {
            val sent = mirroredNotifications.remove(sbn.key) ?: return
            if (sent.devices.isNotEmpty()) {
                seloCore.dismissNotificationFromPhone(sbn.key, sent.devices)
            }
        }
    }

    private fun onCallNotification(core: Core, sbn: StatusBarNotification) {
        // Use one call id from ringing to hangup. The dialer can replace or
        // remove its notification as soon as the user answers.
        if (Sharing.PHONE_STATE.allowed(this) &&
            checkSelfPermission(Manifest.permission.READ_PHONE_STATE) == PackageManager.PERMISSION_GRANTED &&
            sbn.packageName == getSystemService(TelecomManager::class.java)?.defaultDialerPackage
        ) return
        val extras = sbn.notification.extras
        val phase = callPhase(extras)
        val existing = activeCalls[sbn.key]
        // Dialers use one key for every call, and a device that saw a call end ignores its id.
        val callId = existing?.first ?: "${sbn.key}|${sbn.postTime}"
        if (existing?.second == phase) return
        activeCalls[sbn.key] = callId to phase
        val caller = extras.caller()
        core.pushCall(
            CallAlert(callId, caller, appLabel(sbn), phase, sbn.postTime.toULong()),
        )
    }

    private fun endCall(key: String) {
        val callId = activeCalls.remove(key)?.first ?: return
        seloCore.pushCall(
            CallAlert(callId, "", "", CallPhase.ENDED, System.currentTimeMillis().toULong()),
        )
    }

    private fun mirror(core: Core, sbn: StatusBarNotification) {
        val notification = sbn.notification
        val extras = notification.extras
        if (notification.flags and SKIPPED_FLAGS != 0) return
        // Media controls share these, with a switch of their own.
        if (notification.category == Notification.CATEGORY_TRANSPORT ||
            extras.containsKey(Notification.EXTRA_MEDIA_SESSION)
        ) return
        // A progress bar would send an update for every step.
        if (extras.getInt(Notification.EXTRA_PROGRESS_MAX) > 0) return
        if (isMinimised(sbn.key)) return

        val title = extras.text(Notification.EXTRA_TITLE)
        val text = extras.text(Notification.EXTRA_BIG_TEXT)
            .ifBlank { extras.text(Notification.EXTRA_TEXT) }
        if (title.isBlank() && text.isBlank()) return
        val appId = sbn.packageName
        val label = appLabel(sbn)
        val devices = core.cachedDevices().filter { device ->
            val apps = NotificationApps(this, device.id, sending = true)
            apps.remember(appId, label)
            device.share.notifications && "notification" in device.receives && apps.allows(appId)
        }.map { it.id }
        if (devices.isEmpty()) return
        val buttons = PhoneButton.of(notification)
        val previous = mirroredNotifications[sbn.key]
        val content = Mirrored(
            appId, title, text, devices, buttons,
            earlier = previous?.let { listOf(it.copy(earlier = emptyList())) + it.earlier }
                .orEmpty().take(EARLIER_VERSIONS),
        )
        val unchanged = previous?.title == title && previous.text == text
        if (previous != null && previous.devices == devices && (unchanged || endsWithOwnMessage(notification))) {
            // Nothing new to show, but the app may have renewed what the buttons do.
            if (previous.offered() == content.offered()) {
                mirroredNotifications[sbn.key] = previous.copy(buttons = buttons)
            }
            return
        }
        mirroredNotifications[sbn.key] = content
        core.pushNotification(
            RemoteNotification(
                sbn.key, content.dismissId, appId, label, title, text, sbn.postTime.toULong(),
                content.offered(),
            ),
            devices,
        )
    }

    /** Apps add the user's reply to the conversation. That is no news on other devices. */
    private fun endsWithOwnMessage(notification: Notification): Boolean {
        val style = NotificationCompat.MessagingStyle
            .extractMessagingStyleFromNotification(notification) ?: return false
        val last = style.messages.lastOrNull() ?: return false
        return last.person == null || last.person?.name == style.user.name
    }

    private fun press(deviceId: String, action: NotificationAction): String? {
        val sent = mirroredNotifications.values.asSequence().flatMap { listOf(it) + it.earlier }
            .firstOrNull { it.dismissId == action.notification } ?: return getString(NOTIFICATION_GONE)
        // The user may have stopped sharing this app since.
        if (deviceId !in sent.devices ||
            !NotificationApps(this, deviceId, sending = true).allows(sent.appId)
        ) return getString(NOTIFICATION_GONE)
        val button = action.button.toIntOrNull()?.let(sent.buttons::getOrNull) ?: return getString(NOTIFICATION_GONE)
        return button.press(this, action.text)
    }

    private fun isMinimised(key: String): Boolean {
        val ranking = Ranking()
        return currentRanking?.getRanking(key, ranking) == true &&
            ranking.importance <= NotificationManager.IMPORTANCE_MIN
    }

    private fun appLabel(sbn: StatusBarNotification): String {
        val info = runCatching { packageManager.getApplicationInfo(sbn.packageName, 0) }.getOrNull()
            ?: BundleCompat.getParcelable(
                sbn.notification.extras,
                EXTRA_APP_INFO,
                ApplicationInfo::class.java,
            )
        return info?.let { packageManager.getApplicationLabel(it).toString() } ?: sbn.packageName
    }

    companion object {
        @Volatile
        private var instance: SeloNotificationListener? = null

        fun isAccessGranted(context: Context): Boolean =
            Sharing.NOTIFICATIONS.allowed(context) &&
                context.packageName in NotificationManagerCompat.getEnabledListenerPackages(context)

        fun isConnected(): Boolean = instance?.let { Sharing.NOTIFICATIONS.allowed(it) } == true

        fun ringingCaller(): String {
            val listener = instance ?: return ""
            if (!Sharing.NOTIFICATIONS.allowed(listener)) return ""
            val dialer = listener.getSystemService(TelecomManager::class.java)?.defaultDialerPackage
            return runCatching {
                listener.activeNotifications.firstOrNull {
                    it.packageName == dialer && it.notification.category == Notification.CATEGORY_CALL
                }?.notification?.extras?.caller()
            }.getOrNull().orEmpty()
        }

        /** Presses a button for another device. Returns what went wrong, for the user there. */
        fun press(context: Context, deviceId: String, action: NotificationAction): String? {
            val listener = instance ?: return context.getString(NOTIFICATION_GONE)
            return runCatching { listener.press(deviceId, action) }.getOrElse {
                Log.w(TAG, "Could not press a button", it)
                context.getString(R.string.the_app_did_not_accept_it)
            }
        }

        /** Removes one of this phone's notifications after it was dismissed elsewhere. */
        fun cancelRemoteKey(deviceId: String, id: String) {
            val listener = instance ?: return
            // Older clients return the Android key. New ones identify the exact message they saw.
            val (key, sent) = listener.mirroredNotifications.entries.firstOrNull {
                it.value.dismissId == id || it.key == id
            } ?: return
            if (deviceId !in sent.devices) return
            // Android reports the removal back to us. Clear copies on the
            // remaining devices without echoing it to the one that dismissed it.
            val remaining = sent.copy(devices = sent.devices - deviceId)
            if (!listener.mirroredNotifications.replace(key, sent, remaining)) return
            runCatching { listener.cancelNotification(key) }
                .onFailure {
                    listener.mirroredNotifications.replace(key, remaining, sent)
                    Log.w(TAG, "Could not dismiss a notification", it)
                }
        }
    }
}

private fun Bundle.text(key: String): String = getCharSequence(key)?.toString()?.trim().orEmpty()

private fun Bundle.caller(): String = text(Notification.EXTRA_TITLE)
    .ifBlank { text(Notification.EXTRA_CONVERSATION_TITLE) }
    .ifBlank { text(Notification.EXTRA_TEXT) }

/** Apps that do not say are taken to be ringing, unless they already count the seconds. */
private fun callPhase(extras: Bundle): CallPhase =
    when (extras.getInt(NotificationCompat.EXTRA_CALL_TYPE)) {
        NotificationCompat.CallStyle.CALL_TYPE_INCOMING,
        NotificationCompat.CallStyle.CALL_TYPE_SCREENING -> CallPhase.RINGING
        NotificationCompat.CallStyle.CALL_TYPE_ONGOING -> CallPhase.TALKING
        else -> if (extras.getBoolean(Notification.EXTRA_SHOW_CHRONOMETER)) {
            CallPhase.TALKING
        } else {
            CallPhase.RINGING
        }
    }
