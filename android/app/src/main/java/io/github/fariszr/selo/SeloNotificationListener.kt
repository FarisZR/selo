package io.github.fariszr.selo

import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.content.pm.ApplicationInfo
import android.os.Bundle
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.os.BundleCompat
import io.github.fariszr.selo.engine.CallAlert
import io.github.fariszr.selo.engine.CallPhase
import io.github.fariszr.selo.engine.RemoteNotification
import java.util.concurrent.ConcurrentHashMap

private const val TAG = "SeloNotifications"
private const val SKIPPED_FLAGS = Notification.FLAG_ONGOING_EVENT or
    Notification.FLAG_GROUP_SUMMARY or
    Notification.FLAG_LOCAL_ONLY
// Set by Notification.Builder but not part of the SDK.
private const val EXTRA_APP_INFO = "android.appInfo"

private const val CALL_STYLE_TEMPLATE = "android.app.Notification\$CallStyle"

/**
 * Shares this phone's notifications and calls. The system binds it once the user grants
 * notification access, and it does nothing until a notification changes.
 */
class SeloNotificationListener : NotificationListenerService() {
    /** Notification key to the active call id and last phase sent. */
    private val activeCalls = ConcurrentHashMap<String, Pair<String, CallPhase>>()
    /** Notification key to the title and text that were last shared. */
    private val mirroredNotifications = ConcurrentHashMap<String, Pair<String, String>>()

    override fun onListenerConnected() {
        instance = this
    }

    override fun onListenerDisconnected() {
        if (instance === this) instance = null
    }

    override fun onDestroy() {
        if (instance === this) instance = null
        super.onDestroy()
    }

    override fun onNotificationPosted(sbn: StatusBarNotification) {
        if (sbn.packageName == packageName) return
        val core = seloCore
        val features = core.features.value
        if (!features.notifications && !features.calls) return
        if (core.cachedDevices().isEmpty()) return

        // Before the checks below, because calls are ongoing.
        val isCall = sbn.notification.category == Notification.CATEGORY_CALL ||
            sbn.notification.extras.getString(Notification.EXTRA_TEMPLATE) == CALL_STYLE_TEMPLATE
        if (isCall) {
            if (features.calls) onCallNotification(core, sbn)
        } else if (features.notifications) {
            mirror(core, sbn)
        }
    }

    override fun onNotificationRemoved(sbn: StatusBarNotification) {
        if (activeCalls.containsKey(sbn.key)) {
            endCall(sbn.key)
        } else if (mirroredNotifications.remove(sbn.key) != null) {
            seloCore.dismissNotificationFromPhone(sbn.key)
        }
    }

    private fun onCallNotification(core: Core, sbn: StatusBarNotification) {
        val extras = sbn.notification.extras
        val phase = callPhase(extras)
        val existing = activeCalls[sbn.key]
        // Dialers use one key for every call, and a device that saw a call end ignores its id.
        val callId = existing?.first ?: "${sbn.key}|${sbn.postTime}"
        if (existing?.second == phase) return
        activeCalls[sbn.key] = callId to phase
        val caller = extras.text(Notification.EXTRA_TITLE)
            .ifBlank { extras.text(Notification.EXTRA_CONVERSATION_TITLE) }
            .ifBlank { extras.text(Notification.EXTRA_TEXT) }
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
        // A progress bar would send an update for every step.
        if (extras.getInt(Notification.EXTRA_PROGRESS_MAX) > 0) return
        if (isMinimised(sbn.key)) return

        val title = extras.text(Notification.EXTRA_TITLE)
        val text = extras.text(Notification.EXTRA_BIG_TEXT)
            .ifBlank { extras.text(Notification.EXTRA_TEXT) }
        if (title.isBlank() && text.isBlank()) return
        val content = title to text
        if (mirroredNotifications.put(sbn.key, content) == content) return
        core.pushNotification(
            RemoteNotification(sbn.key, appLabel(sbn), title, text, sbn.postTime.toULong()),
        )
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
            NotificationManagerCompat.getEnabledListenerPackages(context)
                .contains(context.packageName)

        fun isConnected(): Boolean = instance != null

        /** Removes one of this phone's notifications after it was dismissed elsewhere. */
        fun cancelRemoteKey(key: String) {
            val listener = instance ?: return
            // Forgotten first, so that its removal is not reported back.
            listener.mirroredNotifications.remove(key)
            runCatching { listener.cancelNotification(key) }
                .onFailure { Log.w(TAG, "Could not dismiss a notification", it) }
        }
    }
}

private fun Bundle.text(key: String): String = getCharSequence(key)?.toString()?.trim().orEmpty()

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
