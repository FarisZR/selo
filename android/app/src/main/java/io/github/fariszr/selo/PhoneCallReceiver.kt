package io.github.fariszr.selo

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Handler
import android.os.Looper
import android.telephony.TelephonyManager
import io.github.fariszr.selo.engine.CallAlert
import io.github.fariszr.selo.engine.CallPhase

private const val PREFS = "selo_phone_call_state"
private const val KEY_CALL_ID = "active_call_id"
private const val KEY_STATE = "last_state"

/**
 * Reports incoming, answered, and outgoing cellular calls without keeping a service running.
 */
class PhoneCallReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != TelephonyManager.ACTION_PHONE_STATE_CHANGED) return
        if (!Sharing.PHONE_STATE.allowed(context)) return
        val core = context.seloCore
        val state = intent.getStringExtra(TelephonyManager.EXTRA_STATE) ?: return
        val prefs = context.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val previousState = prefs.getString(KEY_STATE, TelephonyManager.EXTRA_STATE_IDLE)
        val activeCallId = prefs.getString(KEY_CALL_ID, null)
        if (state == previousState) return
        // A call that was announced also has to end.
        if (activeCallId == null && !core.isWanted("call") { it.calls }) return

        val now = System.currentTimeMillis()
        when (state) {
            TelephonyManager.EXTRA_STATE_RINGING -> {
                val callId = "gsm:$now"
                prefs.edit()
                    .putString(KEY_STATE, state)
                    .putString(KEY_CALL_ID, callId)
                    .apply()
                val pending = goAsync()
                // Give the dialer a moment to post the caller name. A missing
                // or hidden notification should never prevent call muting.
                val delay = if (SeloNotificationListener.isConnected()) 500L else 0L
                Handler(Looper.getMainLooper()).postDelayed({
                    if (prefs.getString(KEY_CALL_ID, null) != callId ||
                        prefs.getString(KEY_STATE, null) != TelephonyManager.EXTRA_STATE_RINGING
                    ) {
                        pending.finish()
                        return@postDelayed
                    }
                    val caller = SeloNotificationListener.ringingCaller()
                    core.pushCall(CallAlert(callId, caller, "Phone", CallPhase.RINGING, now.toULong())) {
                        pending.finish()
                    }
                }, delay)
            }
            TelephonyManager.EXTRA_STATE_OFFHOOK -> {
                val callId = activeCallId ?: "gsm:$now"
                prefs.edit()
                    .putString(KEY_STATE, state)
                    .putString(KEY_CALL_ID, callId)
                    .apply()
                val pending = goAsync()
                core.pushCall(CallAlert(callId, "", "Phone", CallPhase.TALKING, now.toULong())) {
                    pending.finish()
                }
            }
            TelephonyManager.EXTRA_STATE_IDLE -> {
                prefs.edit()
                    .putString(KEY_STATE, state)
                    .remove(KEY_CALL_ID)
                    .apply()
                if (activeCallId != null) {
                    val pending = goAsync()
                    core.pushCall(CallAlert(activeCallId, "", "Phone", CallPhase.ENDED, now.toULong())) {
                        pending.finish()
                    }
                }
            }
        }
    }
}
