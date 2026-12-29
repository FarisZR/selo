package io.github.fariszr.selo

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.AccessibilityServiceInfo
import android.app.KeyguardManager
import android.content.Context
import android.graphics.PixelFormat
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.view.Gravity
import android.view.WindowManager
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityManager
import android.widget.TextView

/** Optional, system-bound. No polling, window inspection or persistent network connection. */
class ClipboardAccess : AccessibilityService() {
    private var indicator: TextView? = null

    override fun onAccessibilityEvent(event: AccessibilityEvent) {
        // System UI shows its copy preview in a FrameLayout. It can be empty
        // while the keyboard is open. Never use event text as clipboard data.
        if (Build.VERSION.SDK_INT < 33 || event.packageName != "com.android.systemui") return
        if (event.className != "android.widget.FrameLayout" &&
            event.className != "com.android.systemui.clipboardoverlay.ClipboardOverlayView"
        ) return
        if (indicator != null || getSystemService(KeyguardManager::class.java).isDeviceLocked) return
        val core = seloCore
        val wanted = core.isWanted("clipboard") { it.clipboard } ||
            core.isWanted("clipboard_image") { it.clipboard }
        if (core.isForeground() || !wanted) return

        val wm = getSystemService(WindowManager::class.java)
        val density = resources.displayMetrics.density
        val pad = (12 * density).toInt()
        val params = WindowManager.LayoutParams(
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE or
                WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL or
                WindowManager.LayoutParams.FLAG_ALT_FOCUSABLE_IM,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.CENTER_HORIZONTAL
            y = pad
            title = getString(R.string.selo_clipboard)
        }
        val view = object : TextView(this) {
            override fun onWindowFocusChanged(focused: Boolean) {
                super.onWindowFocusChanged(focused)
                if (!focused) return
                post {
                    if (indicator !== this) return@post
                    if (core.features.value.clipboard && !getSystemService(KeyguardManager::class.java).isDeviceLocked) {
                        ClipboardSync.readAndPushStatus(
                            this@ClipboardAccess, core, explicit = false, recentOnly = true,
                        )
                    }
                    closeIndicator()
                }
            }
        }.apply {
            setText(R.string.shared_clipboard_indicator)
            setPadding(pad * 2, pad, pad * 2, pad)
            setTextColor(getColor(android.R.color.system_neutral1_50))
            background = GradientDrawable().apply {
                setColor(getColor(android.R.color.system_neutral1_800))
                cornerRadius = 32 * density
            }
        }
        indicator = view
        try {
            wm.addView(view, params)
            view.postDelayed({ if (indicator === view) closeIndicator() }, 700)
        } catch (_: WindowManager.BadTokenException) {
            indicator = null
        }
    }

    private fun closeIndicator() {
        val view = indicator ?: return
        indicator = null
        getSystemService(WindowManager::class.java).removeView(view)
    }

    override fun onInterrupt() = closeIndicator()

    override fun onDestroy() {
        closeIndicator()
        super.onDestroy()
    }

    companion object {
        fun enabled(context: Context): Boolean =
            context.getSystemService(AccessibilityManager::class.java)
                .getEnabledAccessibilityServiceList(AccessibilityServiceInfo.FEEDBACK_ALL_MASK)
                .any { it.resolveInfo.serviceInfo.name == ClipboardAccess::class.java.name }
    }
}
