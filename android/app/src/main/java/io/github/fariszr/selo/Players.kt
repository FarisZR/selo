package io.github.fariszr.selo

import android.content.ComponentName
import android.content.Context
import android.media.MediaMetadata
import android.media.session.MediaController
import android.media.session.MediaSessionManager
import android.media.session.PlaybackState
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import io.github.fariszr.selo.engine.Media
import io.github.fariszr.selo.engine.MediaAction

private const val TAG = "SeloPlayers"
// A new track changes several things, one after the other.
private const val SETTLE_MS = 100L

/** They show the players of other devices too. Passing those on would send them in circles. */
private val STAND_INS = setOf("org.kde.kdeconnect_tp")

/**
 * What the other apps on this device play. Android tells only apps with notification access.
 * Everything happens on the main thread.
 */
class Players(private val context: Context, private val report: (Media?) -> Unit) {
    private val main = Handler(Looper.getMainLooper())
    private val manager = context.getSystemService(MediaSessionManager::class.java)
    private val access = ComponentName(context, SeloNotificationListener::class.java)
    private var following = false
    private var followed = emptyList<MediaController>()

    private val sessionsChanged = MediaSessionManager.OnActiveSessionsChangedListener { update() }
    private val playerChanged = object : MediaController.Callback() {
        override fun onPlaybackStateChanged(state: PlaybackState?) = updateSoon()
        override fun onMetadataChanged(metadata: MediaMetadata?) = updateSoon()
    }
    private val update = Runnable { update() }

    /** Only while another device shows it. */
    fun follow(wanted: Boolean) {
        main.post {
            val on = wanted && SeloNotificationListener.isAccessGranted(context)
            if (on == following) return@post
            if (on) {
                try {
                    manager.addOnActiveSessionsChangedListener(sessionsChanged, access, main)
                } catch (e: SecurityException) {
                    Log.w(TAG, "Android does not say what plays", e)
                    return@post
                }
            } else {
                manager.removeOnActiveSessionsChangedListener(sessionsChanged)
                main.removeCallbacks(update)
            }
            following = on
            update()
        }
    }

    fun press(player: String, action: MediaAction) {
        main.post {
            val controls = current()?.takeIf { it.packageName == player }?.transportControls ?: return@post
            when (action) {
                MediaAction.Play -> controls.play()
                MediaAction.Pause -> controls.pause()
                MediaAction.Next -> controls.skipToNext()
                MediaAction.Previous -> controls.skipToPrevious()
                is MediaAction.Seek -> controls.seekTo(action.positionMs.toLong())
            }
        }
    }

    private fun updateSoon() {
        main.removeCallbacks(update)
        main.postDelayed(update, SETTLE_MS)
    }

    private fun update() {
        val sessions = if (following) sessions() else emptyList()
        if (sessions.map { it.sessionToken } != followed.map { it.sessionToken }) {
            followed.forEach { it.unregisterCallback(playerChanged) }
            sessions.forEach { it.registerCallback(playerChanged, main) }
            followed = sessions
        }
        report(current()?.describe())
    }

    /** Android lists the one that played last first. */
    private fun sessions(): List<MediaController> = try {
        manager.getActiveSessions(access)
            .filter { it.packageName != context.packageName && it.packageName !in STAND_INS }
    } catch (e: SecurityException) {
        Log.w(TAG, "Android does not say what plays", e)
        emptyList()
    }

    private fun current(): MediaController? {
        if (!following) return null
        val sessions = sessions()
        return sessions.firstOrNull { it.playbackState.isPlaying }
            ?: sessions.firstOrNull { it.playbackState?.state == PlaybackState.STATE_PAUSED }
    }

    private fun MediaController.describe(): Media? {
        val state = playbackState ?: return null
        val playing = state.isPlaying
        fun can(vararg actions: Long) = actions.any { state.actions and it != 0L }
        fun text(vararg keys: String) =
            keys.firstNotNullOfOrNull { metadata?.getText(it)?.toString()?.ifBlank { null } }.orEmpty()
        val length = metadata?.getLong(MediaMetadata.METADATA_KEY_DURATION) ?: 0
        // It is from the last change, and has moved on since.
        val passed = if (playing && state.lastPositionUpdateTime > 0) {
            (SystemClock.elapsedRealtime() - state.lastPositionUpdateTime) * state.playbackSpeed
        } else {
            0f
        }
        return Media(
            player = packageName,
            app = with(context.packageManager) {
                runCatching { getApplicationLabel(getApplicationInfo(packageName, 0)).toString() }.getOrDefault("")
            },
            title = text(MediaMetadata.METADATA_KEY_TITLE, MediaMetadata.METADATA_KEY_DISPLAY_TITLE),
            artist = text(
                MediaMetadata.METADATA_KEY_ARTIST,
                MediaMetadata.METADATA_KEY_ALBUM_ARTIST,
                MediaMetadata.METADATA_KEY_DISPLAY_SUBTITLE,
            ),
            playing = playing,
            positionMs = state.position.takeIf { it >= 0 }?.let { (it + passed.toLong()).coerceAtLeast(0).toULong() },
            durationMs = length.takeIf { it > 0 }?.toULong(),
            rate = state.playbackSpeed.toDouble(),
            canToggle = can(
                PlaybackState.ACTION_PLAY_PAUSE,
                if (playing) PlaybackState.ACTION_PAUSE else PlaybackState.ACTION_PLAY,
            ),
            canNext = can(PlaybackState.ACTION_SKIP_TO_NEXT),
            canPrevious = can(PlaybackState.ACTION_SKIP_TO_PREVIOUS),
            canSeek = can(PlaybackState.ACTION_SEEK_TO),
        )
    }
}

private val PlaybackState?.isPlaying
    get() = when (this?.state) {
        PlaybackState.STATE_PLAYING,
        PlaybackState.STATE_BUFFERING,
        PlaybackState.STATE_CONNECTING,
        PlaybackState.STATE_FAST_FORWARDING,
        PlaybackState.STATE_REWINDING,
        PlaybackState.STATE_SKIPPING_TO_NEXT,
        PlaybackState.STATE_SKIPPING_TO_PREVIOUS,
        PlaybackState.STATE_SKIPPING_TO_QUEUE_ITEM -> true
        else -> false
    }
