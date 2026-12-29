package io.github.fariszr.selo

import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.ServiceInfo
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.VibrationEffect
import android.os.Vibrator
import android.util.Log
import androidx.core.content.ContextCompat
import androidx.core.content.edit
import io.github.fariszr.selo.engine.RingEvent
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlin.math.PI
import kotlin.math.min
import kotlin.math.sin

private const val TAG = "SeloRinger"
// Long enough to search a home. The engine of whoever asked counts on it too.
private const val LIMIT_MS = 5 * 60 * 1000L
private const val PUSH_WAIT_MS = 10_000L
private const val SAMPLE_RATE = 44_100

/**
 * Makes this device ring so that someone can find it, until they stop it here or on a device
 * that asked. Everything happens on the main thread.
 */
object Ringer {
    private const val KEY_ENABLED = "enabled"
    private const val KEY_VOLUME = "volume"
    private const val KEY_ASKERS = "askers"
    private val BLOCKED = R.string.android_blocked_it_allow_background_activity

    private val main = Handler(Looper.getMainLooper())

    private val _asker = MutableStateFlow<String?>(null)
    /** The device that asked first, while this one rings. */
    val asker: StateFlow<String?> = _asker.asStateFlow()

    /** Request ids by device. Each hears when it is over. */
    private val askers = LinkedHashMap<String, String>()
    private val stoppedIds = ArrayDeque<String>()
    private var track: AudioTrack? = null
    private var lease: Core.Lease? = null

    private fun rememberStopped(id: String) {
        if (id in stoppedIds) return
        if (stoppedIds.size >= 32) stoppedIds.removeFirst()
        stoppedIds.addLast(id)
    }

    private fun prefs(context: Context): SharedPreferences =
        context.applicationContext.getSharedPreferences("ring", Context.MODE_PRIVATE)

    fun enabled(context: Context) = prefs(context).getBoolean(KEY_ENABLED, true)

    fun setEnabled(context: Context, enabled: Boolean) {
        prefs(context).edit { putBoolean(KEY_ENABLED, enabled) }
        if (!enabled) stop(context)
    }

    fun handle(context: Context, event: RingEvent) {
        // Right away for a push: Android allows starting a service only while it handles one.
        if (Looper.myLooper() == Looper.getMainLooper()) {
            onRing(context, event)
        } else {
            main.post { onRing(context, event) }
        }
    }

    private fun onRing(context: Context, event: RingEvent) {
        if (!event.on) {
            rememberStopped(event.id)
            if (askers[event.deviceId] == event.id) {
                stop(context)
            } else {
                report(context, event.deviceId, event.id, on = false)
            }
            return
        }
        // A push can be slower than the request to stop that came after it.
        if (event.id in stoppedIds) return
        if (!enabled(context)) {
            report(context, event.deviceId, event.id, on = false, context.getString(R.string.this_device_doesnt_ring_right_now))
            return
        }
        // A duplicate of the same request (link plus push) must not extend the deadline.
        if (askers[event.deviceId] == event.id) {
            report(context, event.deviceId, event.id, on = true)
            return
        }
        val problem = if (askers.isEmpty()) start(context, event.deviceName) else null
        if (problem == context.getString(BLOCKED)) {
            // The same request also comes as a push, which Android may let through.
            val waiting = context.seloCore.acquire("ring-wait")
            main.postDelayed({
                if (askers[event.deviceId] != event.id && event.id !in stoppedIds) {
                    report(context, event.deviceId, event.id, on = false, problem)
                }
                waiting.close()
            }, PUSH_WAIT_MS)
            return
        }
        if (problem == null) {
            askers[event.deviceId] = event.id
            prefs(context).edit { putStringSet(KEY_ASKERS, askers.map { "${it.key} ${it.value}" }.toSet()) }
            main.removeCallbacksAndMessages(this)
            main.postDelayed({ stop(context) }, this, LIMIT_MS)
        }
        report(context, event.deviceId, event.id, problem == null, problem)
    }

    /** Returns why it cannot ring, if so. */
    private fun start(context: Context, deviceName: String): String? {
        if (silenced(context)) return context.getString(R.string.do_not_disturb_keeps_it_silent)
        _asker.value = deviceName
        try {
            ContextCompat.startForegroundService(context, Intent(context, RingService::class.java))
        } catch (e: RuntimeException) {
            Log.w(TAG, "Android refused the ring service", e)
            // The connection service keeps the process running and audible just as well.
            if (!context.seloCore.keepingConnections) {
                _asker.value = null
                return context.getString(BLOCKED)
            }
            Notifications.showRinging(context, deviceName)
            makeNoise(context)
        }
        lease = context.seloCore.acquire("ring")
        return null
    }

    /**
     * Android 17 ignores apps that do this without a foreground service. One that targets it also
     * needs the permission for exact alarms, if a push started the service.
     */
    internal fun makeNoise(context: Context) {
        if (track != null) return
        val attributes = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_ALARM)
            .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
            .build()
        val audio = context.getSystemService(AudioManager::class.java)
        val prefs = prefs(context)
        // Saved before it changes, in case the process does not live to put it back.
        val saved = prefs.contains(KEY_VOLUME) ||
            prefs.edit().putInt(KEY_VOLUME, audio.getStreamVolume(AudioManager.STREAM_ALARM)).commit()
        if (saved) setAlarmVolume(audio, audio.getStreamMaxVolume(AudioManager.STREAM_ALARM))
        runCatching { track = play(audio, attributes) }.onFailure { Log.e(TAG, "No sound", it) }
        @Suppress("DEPRECATION") // The replacement needs Android 13.
        context.getSystemService(Vibrator::class.java)
            ?.vibrate(VibrationEffect.createWaveform(longArrayOf(0, 600, 400), 0), attributes)
    }

    fun stop(context: Context, onDone: () -> Unit = {}) {
        if (askers.isEmpty()) {
            onDone()
            return
        }
        main.removeCallbacksAndMessages(this)
        track?.release()
        track = null
        context.getSystemService(Vibrator::class.java)?.cancel()
        // While the service still allows it.
        restoreVolume(context)
        _asker.value = null
        RingService.running?.stopSelf()
        Notifications.cancelRinging(context)
        askers.values.forEach(::rememberStopped)
        reportStopped(context, askers.toMap(), onDone)
        askers.clear()
        lease?.close()
        lease = null
    }

    /** After the process was killed: the sound is gone, but not the volume that it needed. */
    fun recover(context: Context) {
        if (askers.isNotEmpty()) return
        restoreVolume(context)
        val told = prefs(context).getStringSet(KEY_ASKERS, null) ?: return
        reportStopped(context, told.associate { it.substringBefore(' ') to it.substringAfter(' ') }) {}
    }

    private fun restoreVolume(context: Context) {
        val prefs = prefs(context)
        if (!prefs.contains(KEY_VOLUME)) return
        val audio = context.getSystemService(AudioManager::class.java)
        val volume = prefs.getInt(KEY_VOLUME, 0)
        setAlarmVolume(audio, volume)
        // Android 17 may have ignored it. Then the next chance has to do.
        if (audio.getStreamVolume(AudioManager.STREAM_ALARM) == volume) prefs.edit { remove(KEY_VOLUME) }
    }

    private fun setAlarmVolume(audio: AudioManager, volume: Int) {
        runCatching { audio.setStreamVolume(AudioManager.STREAM_ALARM, volume, 0) }
            .onFailure { Log.w(TAG, "Could not set the alarm volume", it) }
    }

    private fun reportStopped(context: Context, askers: Map<String, String>, onDone: () -> Unit) {
        prefs(context).edit { remove(KEY_ASKERS) }
        context.seloCore.sendEventBurst("ring-report", onDone = onDone) { selo ->
            askers.forEach { (device, id) -> selo.reportRing(device, id, false, null) }
        }
    }

    private fun report(context: Context, device: String, id: String, on: Boolean, problem: String? = null) {
        context.seloCore.sendEventBurst("ring-report") { it.reportRing(device, id, on, problem) }
    }

    /** Do Not Disturb usually lets alarms through. Saying that it rings would be wrong if not. */
    private fun silenced(context: Context): Boolean {
        val manager = context.getSystemService(NotificationManager::class.java)
        return when (manager.currentInterruptionFilter) {
            NotificationManager.INTERRUPTION_FILTER_NONE -> true
            NotificationManager.INTERRUPTION_FILTER_PRIORITY ->
                manager.consolidatedNotificationPolicy.priorityCategories and
                    NotificationManager.Policy.PRIORITY_CATEGORY_ALARMS == 0
            else -> false
        }
    }

    /**
     * Four short beeps and a pause, repeated by the system. The alarm sound of the user may be
     * soft, silent or gone, and these pitches carry well from a small speaker.
     */
    private fun play(audio: AudioManager, attributes: AudioAttributes): AudioTrack {
        val beep = SAMPLE_RATE / 8
        val samples = ShortArray(SAMPLE_RATE)
        for (i in 0 until 4 * beep) {
            val pitch = if (i / beep % 2 == 0) 2_000 else 2_600
            // Fades each beep in and out, which would otherwise click.
            val edge = min(i % beep, beep - 1 - i % beep)
            val level = min(1.0, edge / 300.0)
            samples[i] = (sin(2 * PI * pitch * i / SAMPLE_RATE) * level * Short.MAX_VALUE).toInt().toShort()
        }
        val built = AudioTrack.Builder()
            .setAudioAttributes(attributes)
            .setAudioFormat(
                AudioFormat.Builder()
                    .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                    .setSampleRate(SAMPLE_RATE)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                    .build(),
            )
            .setBufferSizeInBytes(samples.size * 2)
            .setTransferMode(AudioTrack.MODE_STATIC)
            .build()
        return try {
            built.apply {
                write(samples, 0, samples.size)
                setLoopPoints(0, samples.size, -1)
                // Not in someone's ears, or in earbuds that are in another room.
                preferredDevice = audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS)
                    .firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER }
                play()
            }
        } catch (t: Throwable) {
            built.release()
            throw t
        }
    }
}

/** Keeps the process running and audible in the background, which Android requires a service for. */
class RingService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val asker = Ringer.asker.value
        val notification = if (asker != null) {
            Notifications.buildRinging(this, asker)
        } else {
            Notifications.buildConnection(this, getString(R.string.stopped_ringing))
        }
        try {
            // Android insists on this for every start, even if the ringing is over by now.
            startForeground(Notifications.RING_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
        } catch (e: RuntimeException) {
            Log.w(TAG, "Android refused the ring service", e)
        }
        if (asker == null) {
            Ringer.recover(this)
            stopSelf()
            return START_NOT_STICKY
        }
        running = this
        Ringer.makeNoise(this)
        // If the process gets killed, Android starts this again and the volume is put back.
        return START_STICKY
    }

    override fun onDestroy() {
        running = null
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onDestroy()
    }

    companion object {
        /** Set once it may be stopped. Before that, Android would treat it as a crash. */
        var running: RingService? = null
            private set
    }
}
