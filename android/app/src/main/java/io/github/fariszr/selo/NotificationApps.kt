package io.github.fariszr.selo

import android.content.Context
import android.content.Intent
import androidx.core.content.edit

/** Also used by inline pushes, which need to respect filters without starting the engine. */
class NotificationApps(context: Context, deviceId: String, private val sending: Boolean) {
    private val direction = if (sending) "send" else "receive"
    private val prefs = context.getSharedPreferences("notification_${direction}_$deviceId", Context.MODE_PRIVATE)

    fun allows(id: String): Boolean = prefs.getBoolean("allow:$id", allowsNew())

    fun allowsNew(): Boolean = prefs.getBoolean("default", true)

    fun setAllowed(id: String, allowed: Boolean) {
        prefs.edit { putBoolean("allow:$id", allowed) }
    }

    fun setAll(allowed: Boolean) {
        prefs.edit {
            putBoolean("default", allowed)
            prefs.all.keys.filter { it.startsWith("allow:") }.forEach { remove(it) }
        }
    }

    fun remember(id: String, label: String) {
        if (id.isBlank()) return
        val key = "name:$id"
        val previous = prefs.getString(key, null)
        if (previous == label || previous == null && prefs.all.size >= 4096) return
        prefs.edit { putString(key, label) }
    }

    /** Launcher apps can be selected before their first notification. System apps
     * without a launcher appear as soon as they post one. */
    fun names(context: Context): Map<String, String> {
        val result = mutableMapOf<String, String>()
        for ((key, value) in prefs.all) {
            if (key.startsWith("name:") && value is String) {
                val id = key.removePrefix("name:")
                result[id] = value.ifBlank { id }
            }
        }
        if (sending) {
            val intent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
            val pm = context.packageManager
            for (activity in pm.queryIntentActivities(intent, 0)) {
                val app = activity.activityInfo.applicationInfo
                if (app.packageName != context.packageName) {
                    result[app.packageName] = app.loadLabel(pm).toString()
                }
            }
        }
        return result
    }
}
