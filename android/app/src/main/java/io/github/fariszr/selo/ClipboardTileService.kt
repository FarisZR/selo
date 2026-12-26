package io.github.fariszr.selo

import android.annotation.SuppressLint
import android.app.PendingIntent
import android.content.Intent
import android.os.Build
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService

class ClipboardTileService : TileService() {
    override fun onStartListening() {
        val tile = qsTile ?: return
        tile.state = if (seloCore.cachedDevices().isEmpty()) {
            Tile.STATE_UNAVAILABLE
        } else {
            Tile.STATE_INACTIVE
        }
        tile.updateTile()
    }

    // The Intent variant is the only one before Android 14.
    @SuppressLint("StartActivityAndCollapseDeprecated")
    override fun onClick() {
        // Only an app with window focus may read the clipboard, so an activity does it.
        val intent = Intent(this, ClipboardCaptureActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            startActivityAndCollapse(
                PendingIntent.getActivity(this, 0, intent, PendingIntent.FLAG_IMMUTABLE),
            )
        } else {
            @Suppress("DEPRECATION")
            startActivityAndCollapse(intent)
        }
    }
}
