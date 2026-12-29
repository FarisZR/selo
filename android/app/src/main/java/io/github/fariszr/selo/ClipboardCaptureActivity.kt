package io.github.fariszr.selo

import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import java.util.concurrent.atomic.AtomicBoolean

private const val FOCUS_TIMEOUT_MS = 1_500L

/** Invisible. Takes window focus for as long as it takes to read the clipboard. */
class ClipboardCaptureActivity : ComponentActivity() {
    private val captured = AtomicBoolean(false)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        lifecycleScope.launch {
            delay(FOCUS_TIMEOUT_MS)
            finish()
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus || !captured.compareAndSet(false, true)) return
        val appContext = applicationContext
        // Wait one frame so Android finishes settling window focus before reading the clipboard.
        window.decorView.post {
            val status = ClipboardSync.readAndPushStatus(
                this,
                seloCore,
                explicit = true,
                keepAliveService = true,
                onDelivered = { ok ->
                    Handler(Looper.getMainLooper()).post {
                        Toast.makeText(
                            appContext,
                            if (ok) getString(R.string.clipboard_sent) else getString(R.string.could_not_send_clipboard),
                            Toast.LENGTH_SHORT,
                        ).show()
                    }
                },
            )
            Toast.makeText(this, status.message, Toast.LENGTH_SHORT).show()
            finish()
        }
    }
}
