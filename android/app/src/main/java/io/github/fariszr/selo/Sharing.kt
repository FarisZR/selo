package io.github.fariszr.selo

import android.content.Context
import androidx.core.content.edit

// Android grants can predate an update from the direct APK. On Play, wait for
// the user to also choose what to send. Receiving and manual sends are separate.
internal enum class Sharing {
    CLIPBOARD_ON_OPEN, NOTIFICATIONS, PHONE_STATE;

    private fun prefs(context: Context) =
        context.getSharedPreferences("selo_sharing", Context.MODE_PRIVATE)

    fun allowed(context: Context) = !BuildConfig.IS_PLAY || prefs(context).getBoolean(name, false)

    fun setAllowed(context: Context, enabled: Boolean) {
        prefs(context).edit { putBoolean(name, enabled) }
    }
}
