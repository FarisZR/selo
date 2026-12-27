package io.github.fariszr.selo

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.telephony.TelephonyManager
import io.github.fariszr.selo.engine.CallAlert
import io.github.fariszr.selo.engine.CallPhase

private const val PREFS = "selo_phone_call_state"
private const val KEY_CALL_ID = "active_call_id"
private const val KEY_STATE = "last_state"

/**
 * Reports incoming, answered, and outgoing cellular calls without keeping a service running.
 * Incoming ringing falls back to this receiver only when notification access is not connected.
 */
class PhoneCallReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != TelephonyManager.ACTION_PHONE_STATE_CHANGED) return
        val core = context.seloCore
        if (!core.features.value.calls || core.cachedDevices().isEmpty()) return

        val state = intent.getStringExtra(TelephonyManager.EXTRA_STATE) ?: return
        val prefs = context.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val previousState = prefs.getString(KEY_STATE, TelephonyManager.EXTRA_STATE_IDLE)
        val activeCallId = prefs.getString(KEY_CALL_ID, null)
        if (state == previousState) return

        val now = System.currentTimeMillis()
        when (state) {
            TelephonyManager.EXTRA_STATE_RINGING -> {
                val callId = "gsm:$now"
                prefs.edit()
                    .putString(KEY_STATE, state)
                    .putString(KEY_CALL_ID, callId)
                    .apply()
                if (!SeloNotificationListener.isConnected()) {
                    val pending = goAsync()
                    core.pushCall(CallAlert(callId, "", "Phone", CallPhase.RINGING, now.toULong())) {
                        pending.finish()
                    }
                }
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
