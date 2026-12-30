package io.github.fariszr.selo

import android.app.NotificationManager
import android.content.Context
import android.media.MediaMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import io.github.fariszr.selo.engine.Device
import io.github.fariszr.selo.engine.Media
import io.github.fariszr.selo.engine.MediaAction
import kotlin.math.abs

private const val JUMP_MS = 2_000L

/**
 * Shows what plays on other devices like something that plays here, with the media controls of
 * Android. Everything happens on the main thread.
 */
class RemotePlayers(private val context: Context) {
    private class Shown(val session: MediaSession, var device: String, var media: Media, var since: Long)

    private val main = Handler(Looper.getMainLooper())
    private val shown = HashMap<String, Shown>()
    private var cleaned = false

    fun show(devices: List<Device>) {
        main.post {
            if (!cleaned) {
                cleaned = true
                removeLeftovers()
            }
            val playing = devices.filter { it.media != null }
            (shown.keys - playing.map { it.id }.toSet()).forEach(::remove)
            playing.forEach { show(it, it.media!!) }
        }
    }

    /** Of a process that Android ended while something played. */
    private fun removeLeftovers() {
        val manager = context.getSystemService(NotificationManager::class.java)
        manager.activeNotifications.filter { it.id == Notifications.MEDIA_ID }
            .forEach { manager.cancel(it.tag, it.id) }
    }

    private fun remove(deviceId: String) {
        shown.remove(deviceId)?.session?.release()
        Notifications.cancelMedia(context, deviceId)
    }

    private fun show(device: Device, media: Media) {
        val known = shown[device.id]
        // The user may have swiped it away since. Only news brings it back.
        if (known != null && known.device == device.name && !media.differsFrom(known)) return
        val current = known ?: Shown(newSession(device.id), device.name, media, 0).also { shown[device.id] = it }
        current.device = device.name
        current.media = media
        current.since = SystemClock.elapsedRealtime()
        current.session.setMetadata(media.metadata(device.name))
        current.session.setPlaybackState(media.state())
        Notifications.showMedia(context, device, media, current.session.sessionToken)
    }

    private fun newSession(deviceId: String) = MediaSession(context, "Selo").apply {
        fun press(action: MediaAction) = context.seloCore.controlMedia(deviceId, action)
        setCallback(object : MediaSession.Callback() {
            override fun onPlay() = press(MediaAction.Play)
            override fun onPause() = press(MediaAction.Pause)
            override fun onStop() = press(MediaAction.Pause)
            override fun onSkipToNext() = press(MediaAction.Next)
            override fun onSkipToPrevious() = press(MediaAction.Previous)
            override fun onSeekTo(pos: Long) = press(MediaAction.Seek(pos.coerceAtLeast(0).toULong()))
        }, main)
        isActive = true
    }

    private fun Media.differsFrom(known: Shown): Boolean {
        if (copy(positionMs = null) != known.media.copy(positionMs = null)) return true
        val before = known.media.positionMs?.toLong() ?: return positionMs != null
        val now = positionMs?.toLong() ?: return true
        val passed = if (playing) ((SystemClock.elapsedRealtime() - known.since) * rate).toLong() else 0
        val expected = (before + passed).coerceAtMost(durationMs?.toLong() ?: Long.MAX_VALUE)
        return abs(now - expected) >= JUMP_MS
    }

    private fun Media.metadata(device: String) = MediaMetadata.Builder()
        .putString(MediaMetadata.METADATA_KEY_TITLE, heading())
        // The only other line on the lock screen, so it also says where this plays.
        .putString(MediaMetadata.METADATA_KEY_ARTIST, "${artist.ifBlank { app }} · $device".removePrefix(" · "))
        .apply { durationMs?.let { putLong(MediaMetadata.METADATA_KEY_DURATION, it.toLong()) } }
        .build()

    private fun Media.state(): PlaybackState {
        var actions = 0L
        if (canToggle) {
            actions = PlaybackState.ACTION_PLAY_PAUSE or PlaybackState.ACTION_PLAY or PlaybackState.ACTION_PAUSE
        }
        if (canNext) actions = actions or PlaybackState.ACTION_SKIP_TO_NEXT
        if (canPrevious) actions = actions or PlaybackState.ACTION_SKIP_TO_PREVIOUS
        if (canSeek) actions = actions or PlaybackState.ACTION_SEEK_TO
        return PlaybackState.Builder()
            .setActions(actions)
            .setState(
                if (playing) PlaybackState.STATE_PLAYING else PlaybackState.STATE_PAUSED,
                positionMs?.toLong() ?: PlaybackState.PLAYBACK_POSITION_UNKNOWN,
                if (playing) rate.toFloat() else 0f,
            )
            .build()
    }
}

fun Media.heading() = title.ifBlank { app }
