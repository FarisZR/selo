package io.github.fariszr.selo.ui

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.app.StatusBarManager
import android.content.ComponentName
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.drawable.Icon
import android.net.Uri
import android.os.Build
import android.provider.Settings
import android.widget.Toast
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.annotation.RequiresApi
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.rememberBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import io.github.fariszr.selo.ClipboardTileService
import io.github.fariszr.selo.Notifications
import io.github.fariszr.selo.R
import io.github.fariszr.selo.SeloNotificationListener
import io.github.fariszr.selo.engine.Features

private const val SETUP_PREFS = "selo_setup"
private const val KEY_SETUP_SHOWN = "setup_shown"
private const val KEY_TILE_ADDED = "tile_added"
private const val KEY_NOTIF_REQUESTED = "notif_requested"
private const val KEY_PHONE_REQUESTED = "phone_requested"

internal data class SetupState(
    val notificationsGranted: Boolean,
    val phoneStateGranted: Boolean,
    val notificationAccessGranted: Boolean,
    val batteryAllowed: Boolean,
    val clipboardTileAdded: Boolean,
) {
    fun missingItems(features: Features): List<String> = buildList {
        if (!notificationsGranted) add("notifications")
        if (features.calls && !phoneStateGranted) add("phone calls")
        if (features.notifications && !notificationAccessGranted) add("notification access")
        if (!batteryAllowed) add("background activity")
        if (features.clipboard && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && !clipboardTileAdded) {
            add("clipboard tile")
        }
    }

    fun needsAttention(features: Features): Boolean = missingItems(features).isNotEmpty()
}

internal fun inspectSetupState(context: Context): SetupState {
    val prefs = setupPrefs(context)
    val tileAdded = Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
        prefs.getBoolean(KEY_TILE_ADDED, false)
    return SetupState(
        notificationsGranted = Notifications.canPost(context),
        phoneStateGranted = ContextCompat.checkSelfPermission(
            context,
            Manifest.permission.READ_PHONE_STATE,
        ) == PackageManager.PERMISSION_GRANTED,
        notificationAccessGranted = SeloNotificationListener.isAccessGranted(context),
        batteryAllowed = !inspectBatteryStatus(context).needsAttention,
        clipboardTileAdded = tileAdded,
    )
}

internal fun isSetupShown(context: Context): Boolean =
    setupPrefs(context).getBoolean(KEY_SETUP_SHOWN, false)

internal fun markSetupShown(context: Context) {
    setupPrefs(context).edit().putBoolean(KEY_SETUP_SHOWN, true).apply()
}

private fun markTileAdded(context: Context) {
    setupPrefs(context).edit().putBoolean(KEY_TILE_ADDED, true).apply()
}

private fun setupPrefs(context: Context) =
    context.applicationContext.getSharedPreferences(SETUP_PREFS, Context.MODE_PRIVATE)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SetupSheet(
    features: Features,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    val activity = remember(context) { context.findActivity() }
    val prefs = remember(context) { setupPrefs(context) }
    val sheetState = rememberBottomSheetState(
        initialValue = SheetValue.Expanded,
        enabledValues = setOf(SheetValue.Expanded, SheetValue.Hidden),
    )

    var state by remember(context) { mutableStateOf(inspectSetupState(context)) }
    val refresh = { state = inspectSetupState(context) }

    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
        refresh()
    }

    val notificationLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { refresh() }
    val phoneLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { refresh() }

    val finishSetup = {
        markSetupShown(context)
        onDismiss()
    }

    ModalBottomSheet(
        onDismissRequest = finishSetup,
        sheetState = sheetState,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .navigationBarsPadding()
                .padding(horizontal = 20.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Column(modifier = Modifier.padding(horizontal = 4.dp)) {
                Text(
                    text = "Set up Selo",
                    style = MaterialTheme.typography.headlineSmall,
                )
                Spacer(Modifier.height(4.dp))
                Text(
                    text = "Allow these permissions so files, clipboard, notifications, and call muting work smoothly.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }

            SetupPermissionCard(
                title = "Notifications",
                subtitle = "Show received files, copied text, and alerts from other devices",
                done = state.notificationsGranted,
                doneLabel = "Allowed",
                actionLabel = "Allow",
                onAction = {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                        val asked = prefs.getBoolean(KEY_NOTIF_REQUESTED, false)
                        val canPrompt = !asked || (
                            activity != null && ActivityCompat.shouldShowRequestPermissionRationale(
                                activity,
                                Manifest.permission.POST_NOTIFICATIONS,
                            )
                        )
                        if (canPrompt) {
                            prefs.edit().putBoolean(KEY_NOTIF_REQUESTED, true).apply()
                            notificationLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                        } else {
                            openAppNotificationSettings(context)
                        }
                    } else {
                        openAppNotificationSettings(context)
                    }
                },
            )

            SetupPermissionCard(
                title = "Phone calls",
                subtitle = "Mute computers and pause media during incoming and outgoing calls",
                done = state.phoneStateGranted,
                doneLabel = "Allowed",
                actionLabel = "Allow",
                onAction = {
                    val asked = prefs.getBoolean(KEY_PHONE_REQUESTED, false)
                    val canPrompt = !asked || (
                        activity != null && ActivityCompat.shouldShowRequestPermissionRationale(
                            activity,
                            Manifest.permission.READ_PHONE_STATE,
                        )
                    )
                    if (canPrompt) {
                        prefs.edit().putBoolean(KEY_PHONE_REQUESTED, true).apply()
                        phoneLauncher.launch(Manifest.permission.READ_PHONE_STATE)
                    } else {
                        openAppDetailsSettings(context)
                    }
                },
            )

            SetupPermissionCard(
                title = "Notification access",
                subtitle = "Mirror phone notifications and VoIP calls from apps like WhatsApp or Signal",
                done = state.notificationAccessGranted,
                doneLabel = "Allowed",
                actionLabel = "Allow",
                onAction = { openNotificationAccess(context) },
            )

            SetupPermissionCard(
                title = "Background activity",
                subtitle = "Let paired devices wake this phone reliably without battery restrictions",
                done = state.batteryAllowed,
                doneLabel = "Allowed",
                actionLabel = "Allow",
                onAction = { requestIgnoreBatteryOptimizations(context) },
            )

            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                SetupPermissionCard(
                    title = "Send clipboard tile",
                    subtitle = "Android blocks background clipboard reads. Tap this tile from any app to send your clipboard.",
                    done = state.clipboardTileAdded,
                    doneLabel = "Added",
                    actionLabel = "Add tile",
                    onAction = {
                        requestClipboardTileTracked(context) { refresh() }
                    },
                )
            }

            Spacer(Modifier.height(4.dp))
            Button(
                onClick = finishSetup,
                modifier = Modifier
                    .fillMaxWidth()
                    .height(50.dp),
            ) {
                Text(if (state.needsAttention(features)) "Continue" else "Done")
            }
        }
    }
}

@Composable
private fun SetupPermissionCard(
    title: String,
    subtitle: String,
    done: Boolean,
    doneLabel: String,
    actionLabel: String,
    onAction: () -> Unit,
) {
    Surface(
        shape = RoundedCornerShape(20.dp),
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleMedium,
                )
                Spacer(Modifier.height(2.dp))
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (done) {
                Text(
                    text = doneLabel,
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.primary,
                )
            } else {
                FilledTonalButton(onClick = onAction) {
                    Text(actionLabel)
                }
            }
        }
    }
}

@SuppressLint("BatteryLife")
private fun requestIgnoreBatteryOptimizations(context: Context) {
    val battery = inspectBatteryStatus(context)
    if (!battery.backgroundRestricted) {
        val intent = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS).apply {
            data = Uri.parse("package:${context.packageName}")
        }
        if (intent.resolveActivity(context.packageManager) != null) {
            try {
                context.startActivity(intent)
                return
            } catch (_: Throwable) {
            }
        }
    }
    openBatterySettings(context, battery.backgroundRestricted)
}

@RequiresApi(Build.VERSION_CODES.TIRAMISU)
internal fun requestClipboardTileTracked(context: Context, onUpdated: () -> Unit = {}) {
    val statusBar = context.getSystemService(StatusBarManager::class.java) ?: return
    statusBar.requestAddTileService(
        ComponentName(context, ClipboardTileService::class.java),
        context.getString(R.string.tile_clipboard),
        Icon.createWithResource(context, R.drawable.ic_paste),
        context.mainExecutor,
    ) { result ->
        when (result) {
            StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ADDED -> {
                markTileAdded(context)
                onUpdated()
            }
            StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ALREADY_ADDED -> {
                markTileAdded(context)
                Toast.makeText(context, "The tile is already there", Toast.LENGTH_SHORT).show()
                onUpdated()
            }
        }
    }
}

private fun openAppDetailsSettings(context: Context) {
    try {
        context.startActivity(
            Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS).apply {
                data = Uri.fromParts("package", context.packageName, null)
            },
        )
    } catch (_: Throwable) {
    }
}

private tailrec fun Context.findActivity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.findActivity()
    else -> null
}
