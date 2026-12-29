package io.github.fariszr.selo

import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import androidx.activity.ComponentActivity

/** Invisible. Appears in the text selection menu to copy selected text straight to paired devices. */
class ProcessTextClipboardActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val text = intent.getCharSequenceExtra(Intent.EXTRA_PROCESS_TEXT)?.toString().orEmpty()
        val appContext = applicationContext
        val message = if (seloCore.cachedDevices().isEmpty()) {
            R.string.no_paired_devices
        } else {
            ClipboardSync.sendSelection(
                this,
                seloCore,
                text,
                onDelivered = { ok ->
                    Handler(Looper.getMainLooper()).post {
                        Toast.makeText(
                            appContext,
                            if (ok) getString(R.string.clipboard_sent) else getString(R.string.could_not_send_clipboard),
                            Toast.LENGTH_SHORT,
                        ).show()
                    }
                },
            ).message
        }
        Toast.makeText(this, message, Toast.LENGTH_SHORT).show()
        finish()
    }
}
