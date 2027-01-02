package com.fariszr.selo.ui

import android.content.Context
import android.text.format.DateUtils
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.core.content.edit
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import com.fariszr.selo.Core
import com.fariszr.selo.R
import com.fariszr.selo.engine.Device
import com.fariszr.selo.engine.DeviceKind

/**
 * Offers to remove what this phone left behind on the other devices when Selo was deleted.
 * Keep this composed while something else is on screen, and pass no devices instead.
 */
@Composable
internal fun OldEntryPrompt(devices: List<Device>, onRemove: (Device) -> Unit) {
    val context = LocalContext.current
    val kept = remember { context.getSharedPreferences("kept_entries", Context.MODE_PRIVATE) }
    var hidden by remember { mutableStateOf(emptySet<String>()) }
    // Closing it is no answer, so it comes back the next time the app opens.
    LifecycleEventEffect(Lifecycle.Event.ON_STOP) { hidden = emptySet() }

    // What is connected is in use, so it cannot be a leftover.
    val old = devices.firstOrNull {
        it.sameHardware && !it.connected && it.id !in hidden && !kept.getBoolean(it.id, false)
    } ?: return
    val tablet = remember { Core.deviceKind(context) == DeviceKind.TABLET }
    val seen = old.lastSeenMs?.let {
        DateUtils.formatDateTime(context, it.toLong(), DateUtils.FORMAT_SHOW_DATE)
    }
    AlertDialog(
        onDismissRequest = { hidden += old.id },
        title = {
            Text(stringResource(if (tablet) R.string.remove_old_tablet_entry else R.string.remove_old_phone_entry))
        },
        text = {
            Text(
                if (seen == null) {
                    stringResource(if (tablet) R.string.old_tablet_entry else R.string.old_phone_entry, old.name)
                } else {
                    stringResource(
                        if (tablet) R.string.old_tablet_entry_seen else R.string.old_phone_entry_seen,
                        old.name,
                        seen,
                    )
                },
            )
        },
        confirmButton = {
            TextButton(
                onClick = {
                    hidden += old.id
                    onRemove(old)
                },
            ) {
                Text(stringResource(R.string.remove_old_entry))
            }
        },
        dismissButton = {
            TextButton(
                onClick = {
                    kept.edit { putBoolean(old.id, true) }
                    hidden += old.id
                },
            ) {
                Text(stringResource(R.string.keep_both))
            }
        },
    )
}
