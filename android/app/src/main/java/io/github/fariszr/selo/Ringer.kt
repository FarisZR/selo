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
private const val SAMPLE_RATE = 44_100

/**
 * Makes this device ring so that someone can find it, until they stop it here or on a device
 * that asked. Everything happens on the main thread.
 */
object Ringer {
    private const val KEY_ENABLED = "enabled"
    private const val KEY_VOLUME = "volume"
    private const val KEY_ASKERS = "askers"

    private val main = Handler(Looper.getMainLooper())

    private val _asker = MutableStateFlow<String?>(null)
    /** The device that asked first, while this one rings. */
    val asker: StateFlow<String?> = _asker.asStateFlow()

    /** Request ids by device. Each hears when it is over. */
    private val askers = LinkedHashMap<String, String>()
    private var stoppedId: String? = null
    private var track: AudioTrack? = null
    private var lease: Core.Lease? = null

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
            stoppedId = event.id
            if (askers[event.deviceId] == event.id) {
                stop(context)
            } else {
                report(context, event.deviceId, event.id, on = false)
            }
            return
        }
        // A push can be slower than the request to stop that came after it.
        if (event.id == stoppedId) return
        val problem = when {
            !enabled(context) -> "Ringing is turned off there"
            askers.isEmpty() -> start(context, event.deviceName)
            else -> null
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
        if (silenced(context)) return "Do Not Disturb keeps it silent"
        _asker.value = deviceName
        try {
            ContextCompat.startForegroundService(context, Intent(context, RingService::class.java))
        } catch (e: RuntimeException) {
            Log.w(TAG, "Android refused the ring service", e)
            // The connection service keeps the process running just as well.
            if (!context.seloCore.keepingConnections) {
                _asker.value = null
                return "Android blocked it. Allow background activity for Selo there."
            }
            Notifications.showRinging(context, deviceName)
        }
        lease = context.seloCore.acquire("ring")
        val attributes = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_ALARM)
            .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
            .build()
        raiseVolume(context)
        runCatching { track = play(context, attributes) }.onFailure { Log.e(TAG, "No sound", it) }
        @Suppress("DEPRECATION") // The replacement needs Android 13.
        context.getSystemService(Vibrator::class.java)
            ?.vibrate(VibrationEffect.createWaveform(longArrayOf(0, 600, 400), 0), attributes)
        return null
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
        _asker.value = null
        RingService.running?.stopSelf()
        Notifications.cancelRinging(context)
        val told = askers.toMap()
        askers.clear()
        stoppedId = told.values.last()
        settle(context, told, onDone)
        lease?.close()
        lease = null
    }

    /** After the process was killed: the sound is gone, but not the volume that it needed. */
    fun recover(context: Context) {
        val prefs = prefs(context)
        if (!prefs.contains(KEY_VOLUME) && !prefs.contains(KEY_ASKERS)) return
        val told = prefs.getStringSet(KEY_ASKERS, null).orEmpty()
            .associate { it.substringBefore(' ') to it.substringAfter(' ') }
        settle(context, told) {}
    }

    private fun settle(context: Context, told: Map<String, String>, onDone: () -> Unit) {
        val prefs = prefs(context)
        if (prefs.contains(KEY_VOLUME)) {
            setAlarmVolume(context, prefs.getInt(KEY_VOLUME, 0))
        }
        prefs.edit { remove(KEY_VOLUME).remove(KEY_ASKERS) }
        if (told.isEmpty()) return onDone()
        context.seloCore.sendEventBurst("ring-report", onDone = onDone) { selo ->
            told.forEach { (device, id) -> selo.reportRing(device, id, false, null) }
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

    private fun raiseVolume(context: Context) {
        val audio = context.getSystemService(AudioManager::class.java)
        val volume = audio.getStreamVolume(AudioManager.STREAM_ALARM)
        // Saved before it changes, in case the process does not live to put it back.
        prefs(context).edit(commit = true) { putInt(KEY_VOLUME, volume) }
        setAlarmVolume(context, audio.getStreamMaxVolume(AudioManager.STREAM_ALARM))
    }

    private fun setAlarmVolume(context: Context, volume: Int) {
        runCatching {
            context.getSystemService(AudioManager::class.java)
                .setStreamVolume(AudioManager.STREAM_ALARM, volume, 0)
        }.onFailure { Log.w(TAG, "Could not set the alarm volume", it) }
    }

    /**
     * Four short beeps and a pause, repeated by the system. The alarm sound of the user may be
     * soft, silent or gone, and these pitches carry well from a small speaker.
     */
    private fun play(context: Context, attributes: AudioAttributes): AudioTrack {
        val beep = SAMPLE_RATE / 8
        val samples = ShortArray(SAMPLE_RATE)
        for (i in 0 until 4 * beep) {
            val pitch = if (i / beep % 2 == 0) 2_000 else 2_600
            // Fades each beep in and out, which would otherwise click.
            val edge = min(i % beep, beep - 1 - i % beep)
            val level = min(1.0, edge / 300.0)
            samples[i] = (sin(2 * PI * pitch * i / SAMPLE_RATE) * level * Short.MAX_VALUE).toInt().toShort()
        }
        return AudioTrack.Builder()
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
            .apply {
                write(samples, 0, samples.size)
                setLoopPoints(0, samples.size, -1)
                // Not in someone's ears, or in earbuds that are in another room.
                preferredDevice = context.getSystemService(AudioManager::class.java)
                    .getDevices(AudioManager.GET_DEVICES_OUTPUTS)
                    .firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER }
                play()
            }
    }
}

/** Keeps the process running and audible in the background, which Android requires a service for. */
class RingService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val asker = Ringer.asker.value
        // Android insists on this for every start, even if the ringing is over by now.
        if (intent != null) {
            startForeground(
                Notifications.RING_ID,
                Notifications.buildRinging(this, asker.orEmpty()),
                ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK,
            )
        }
        if (asker == null) {
            stopSelf()
            return START_NOT_STICKY
        }
        running = this
        // If the process gets killed, the next one puts the volume back.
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
