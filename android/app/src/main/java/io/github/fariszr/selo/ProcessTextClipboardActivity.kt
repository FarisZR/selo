package io.github.fariszr.selo

import android.content.Intent
import android.os.Bundle
import android.widget.Toast
import androidx.activity.ComponentActivity

/** Invisible. Appears in the text selection menu to copy selected text straight to paired devices. */
class ProcessTextClipboardActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val text = intent.getCharSequenceExtra(Intent.EXTRA_PROCESS_TEXT)?.toString().orEmpty()
        val message = if (seloCore.cachedDevices().isEmpty()) {
            "No paired devices"
        } else {
            when (ClipboardSync.pushText(this, seloCore, text, explicit = true)) {
                ClipboardSync.ReadStatus.Sent -> "Clipboard sent"
                ClipboardSync.ReadStatus.Empty -> "Clipboard is empty"
                ClipboardSync.ReadStatus.Sensitive -> "Private clipboard not sent"
                ClipboardSync.ReadStatus.TooLarge -> "Clipboard text is too long"
            }
        }
        Toast.makeText(this, message, Toast.LENGTH_SHORT).show()
        finish()
    }
}
