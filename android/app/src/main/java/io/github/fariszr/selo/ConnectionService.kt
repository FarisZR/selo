package io.github.fariszr.selo

import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.Handler
import android.os.IBinder
import android.util.Log
import androidx.core.content.ContextCompat
import androidx.core.content.edit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

enum class ConnectionMode(val label: String, val description: String) {
    AUTO(
        "Auto",
        "Keep connections open on Wi-Fi. On mobile data, use push for incoming transfers.",
    ),
    ALWAYS(
        "Always connected",
        "Keep connections open on Wi-Fi and mobile data for faster delivery. May use more battery.",
    ),
    SAVER(
        "Battery saver",
        "Disconnect when idle. Reconnect when you open Selo, send something or get a push.",
    );

    fun save(context: Context) {
        context.getSharedPreferences("connection", Context.MODE_PRIVATE)
            .edit { putString("mode", name) }
    }

    companion object {
        fun read(context: Context): ConnectionMode {
            val saved = context.getSharedPreferences("connection", Context.MODE_PRIVATE)
                .getString("mode", null)
            // The previous Wi-Fi only setting used the key WIFI.
            return entries.find { it.name == saved } ?: AUTO
        }
    }
}

class ConnectionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action == Intent.ACTION_BOOT_COMPLETED ||
            intent.action == Intent.ACTION_MY_PACKAGE_REPLACED
        ) {
            ConnectionService.refresh(context)
        }
    }
}

class ConnectionService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val connectivity by lazy { getSystemService(ConnectivityManager::class.java) }
    private var watching = false
    private var network: Network? = null
    private var wifi = false
    private var lastStatus: String? = null
    private val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
            this@ConnectionService.network = network
            wifi = capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
            update()
        }

        override fun onLost(network: Network) {
            if (this@ConnectionService.network != network) return
            this@ConnectionService.network = null
            update()
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (!wanted(this)) {
            stopSelfResult(startId)
            return START_NOT_STICKY
        }
        if (!watching) {
            try {
                showStatus("Checking connection")
                connectivity.registerDefaultNetworkCallback(callback, Handler(mainLooper))
            } catch (e: RuntimeException) {
                Log.w(TAG, "Could not keep connections open", e)
                stopSelfResult(startId)
                return START_NOT_STICKY
            }
            watching = true
            scope.launch { seloCore.devices.collect { update() } }
        }
        update()
        return START_STICKY
    }

    private fun update() {
        if (!watching) return
        val devices = seloCore.devices.value
        val mode = ConnectionMode.read(this)
        if (devices.isEmpty() || mode == ConnectionMode.SAVER) {
            stopSelf()
            return
        }
        // Keep the callback registered even off Wi-Fi. Android can refuse a
        // new foreground service start when Wi-Fi returns with the app closed.
        val active = network != null && (wifi || mode == ConnectionMode.ALWAYS)
        seloCore.setPersistent(active)
        val connected = devices.filter { it.connected }
        showStatus(when {
            network == null -> "Waiting for a network"
            !active -> "Waiting for Wi-Fi"
            connected.isEmpty() -> "Waiting for paired devices"
            connected.size == 1 -> "Connected to ${connected.first().name}"
            else -> "Connected to ${connected.size} devices"
        })
    }

    private fun showStatus(status: String) {
        if (lastStatus == status) return
        startForeground(
            Notifications.CONNECTION_ID,
            Notifications.buildConnection(this, status),
            ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE,
        )
        lastStatus = status
    }

    override fun onDestroy() {
        scope.cancel()
        if (watching) {
            watching = false
            connectivity.unregisterNetworkCallback(callback)
        }
        seloCore.setPersistent(false)
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onDestroy()
    }

    companion object {
        private const val TAG = "SeloConnection"

        private fun wanted(context: Context) =
            ConnectionMode.read(context) != ConnectionMode.SAVER &&
                context.seloCore.devices.value.isNotEmpty()

        fun refresh(context: Context) {
            val intent = Intent(context, ConnectionService::class.java)
            try {
                if (wanted(context)) {
                    ContextCompat.startForegroundService(context, intent)
                } else {
                    context.stopService(intent)
                }
            } catch (e: RuntimeException) {
                // A restricted app can try again the next time it is visible.
                Log.w(TAG, "Android blocked background connections", e)
            }
        }
    }
}
