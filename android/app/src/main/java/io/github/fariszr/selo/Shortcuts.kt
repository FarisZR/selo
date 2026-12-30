package io.github.fariszr.selo

import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.util.Log
import androidx.core.app.Person
import androidx.core.content.ContextCompat
import androidx.core.content.pm.ShortcutInfoCompat
import androidx.core.content.pm.ShortcutManagerCompat
import androidx.core.graphics.drawable.IconCompat
import io.github.fariszr.selo.engine.Device
import io.github.fariszr.selo.engine.DeviceKind
import io.github.fariszr.selo.engine.Features

private const val SHORTCUTS_TAG = "SeloShortcuts"

object Shortcuts {
    internal enum class Target(val category: String) {
        File("io.github.fariszr.selo.category.SHARE_TARGET"),
        Text("io.github.fariszr.selo.category.SHARE_TEXT"),
    }

    internal fun target(receives: List<String>): Target? = when {
        "file" in receives -> Target.File
        "text" in receives -> Target.Text
        else -> null
    }

    const val ACTION_SEND_TO_DEVICE = "io.github.fariszr.selo.action.SEND_TO_DEVICE"
    const val EXTRA_DEVICE_ID = "io.github.fariszr.selo.extra.DEVICE_ID"

    private data class DeviceKey(
        val id: String,
        val name: String,
        val kind: DeviceKind,
        val target: Target,
    )

    private val lock = Any()
    private var lastSynced: List<DeviceKey>? = null

    fun update(context: Context, devices: List<Device>) {
        val app = context.applicationContext
        val max = ShortcutManagerCompat.getMaxShortcutCountPerActivity(app).coerceAtLeast(4)
        fun keys(devices: List<Device>) = devices.mapNotNull { device ->
            val target = target(device.receives) ?: return@mapNotNull null
            val label = device.name.ifBlank { app.getString(R.string.device_fallback) }
            DeviceKey(device.id, label, device.kind, target)
        }.take(max)
        val nextKeys = keys(devices)

        synchronized(lock) {
            // Connecting and disconnecting alone leave the shortcuts unchanged.
            if (nextKeys == lastSynced) return

            val existing = ShortcutManagerCompat.getDynamicShortcuts(app)
            if (lastSynced == null) {
                val current = existing.size == nextKeys.size && existing.zip(nextKeys).all { (shortcut, key) ->
                    shortcut.id == key.id && shortcut.shortLabel.toString() == key.name &&
                        key.target.category in shortcut.categories.orEmpty()
                }
                if (current && keys(Core.readDeviceCache(app)) == nextKeys) {
                    lastSynced = nextKeys
                    return
                }
            }

            val keepIds = nextKeys.mapTo(HashSet()) { it.id }
            val removed = existing.map { it.id }.filterNot { it in keepIds }
            if (removed.isNotEmpty()) {
                ShortcutManagerCompat.removeDynamicShortcuts(app, removed)
                ShortcutManagerCompat.removeLongLivedShortcuts(app, removed)
            }

            val shortcuts = nextKeys.mapIndexed { index, device ->
                val label = device.name
                val intent = Intent(app, MainActivity::class.java).apply {
                    action = ACTION_SEND_TO_DEVICE
                    putExtra(EXTRA_DEVICE_ID, device.id)
                }
                ShortcutInfoCompat.Builder(app, device.id)
                    .setShortLabel(label)
                    .setLongLabel(label)
                    .setCategories(setOf(device.target.category))
                    .setLongLived(true)
                    .setRank(index)
                    .setPerson(
                        Person.Builder()
                            .setName(label)
                            .setKey(device.id)
                            .build()
                    )
                    .setIcon(deviceIcon(app, device.kind))
                    .setIntent(intent)
                    .build()
            }
            if (ShortcutManagerCompat.setDynamicShortcuts(app, shortcuts)) {
                lastSynced = nextKeys
                Log.d(SHORTCUTS_TAG, "Updated ${shortcuts.size} dynamic shortcuts")
            }
        }
    }

    fun reportUsed(context: Context, deviceId: String) {
        ShortcutManagerCompat.reportShortcutUsed(context.applicationContext, deviceId)
    }

    fun cachedDeviceName(context: Context, deviceId: String): String? {
        return ShortcutManagerCompat.getDynamicShortcuts(context.applicationContext)
            .firstOrNull { it.id == deviceId }
            ?.shortLabel
            ?.toString()
    }

    fun cachedDevices(context: Context): List<Device> {
        return ShortcutManagerCompat.getDynamicShortcuts(context.applicationContext).map { sc ->
            Device(
                id = sc.id,
                name = sc.shortLabel.toString(),
                kind = DeviceKind.PHONE,
                connected = false,
                versionNote = "",
                share = Features(clipboard = true, notifications = true, calls = true, media = true),
                receives = emptyList(),
            )
        }
    }

    private fun deviceIcon(context: Context, kind: DeviceKind): IconCompat {
        val (drawableRes, bgColor, fgColor) = when (kind) {
            DeviceKind.PHONE -> Triple(R.drawable.ic_device_phone, 0xFFDCE4FF.toInt(), 0xFF00174B.toInt())
            DeviceKind.TABLET -> Triple(R.drawable.ic_device_tablet, 0xFFD3F3E4.toInt(), 0xFF002116.toInt())
            DeviceKind.LAPTOP -> Triple(R.drawable.ic_device_laptop, 0xFFE8DEF8.toInt(), 0xFF1D192B.toInt())
            DeviceKind.DESKTOP -> Triple(R.drawable.ic_device_desktop, 0xFFFCE2D0.toInt(), 0xFF311300.toInt())
        }
        val size = 108
        val bitmap = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        canvas.drawColor(bgColor)
        val drawable = ContextCompat.getDrawable(context, drawableRes)?.mutate()
        if (drawable != null) {
            drawable.setTint(fgColor)
            val inset = 30
            drawable.setBounds(inset, inset, size - inset, size - inset)
            drawable.draw(canvas)
        } else {
            val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = fgColor }
            canvas.drawCircle(size / 2f, size / 2f, 20f, paint)
        }
        return IconCompat.createWithAdaptiveBitmap(bitmap)
    }
}
