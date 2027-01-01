package com.fariszr.selo

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.drawable.Icon
import android.media.session.MediaSession
import android.net.Uri
import android.os.Build
import android.text.format.DateUtils
import android.text.format.Formatter
import android.webkit.MimeTypeMap
import android.widget.Toast
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.RemoteInput
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import com.fariszr.selo.engine.CallAlert
import com.fariszr.selo.engine.CallPhase
import com.fariszr.selo.engine.Device
import com.fariszr.selo.engine.Media
import com.fariszr.selo.engine.MediaAction
import com.fariszr.selo.engine.NotificationAction
import com.fariszr.selo.engine.NotificationButton
import com.fariszr.selo.engine.Phase
import com.fariszr.selo.engine.RemoteNotification
import com.fariszr.selo.engine.Transfer
import java.io.File
import java.util.UUID

object Notifications {
    private const val CHANNEL_CONNECTION = "connection"
    const val CONNECTION_ID = 1005
    const val CHANNEL_TRANSFERS = "transfers"
    const val CHANNEL_RECEIVED = "received"
    const val CHANNEL_WAITING = "waiting"

    const val CHANNEL_CLIPBOARD = "clipboard"
    const val CHANNEL_MIRRORED = "mirrored"
    const val CHANNEL_CALLS = "calls"
    private const val CHANNEL_RING = "ring"
    private const val CHANNEL_MEDIA = "media"

    const val ONGOING_ID = 1001
    private const val CLIPBOARD_ID = 1002
    // Told apart by their tags.
    private const val MIRRORED_ID = 1003
    private const val CALL_ID = 1004
    private const val PRESSED_ID = 1006
    const val RING_ID = 1007
    const val MEDIA_ID = 1008
    private const val RESULT_ID_BASE = 2000
    private const val WAITING_ID_BASE = 3000

    const val ACTION_CANCEL_TRANSFER = "com.fariszr.selo.action.CANCEL_TRANSFER"
    const val ACTION_COPY_TEXT = "com.fariszr.selo.action.COPY_TEXT"
    const val ACTION_DISMISS_MIRRORED = "com.fariszr.selo.action.DISMISS_MIRRORED"
    const val ACTION_PRESS_BUTTON = "com.fariszr.selo.action.PRESS_BUTTON"
    const val ACTION_STOP_RINGING = "com.fariszr.selo.action.STOP_RINGING"
    const val ACTION_MEDIA = "com.fariszr.selo.action.MEDIA"
    const val EXTRA_DEVICE_ID = "device_id"
    const val EXTRA_REMOTE_ID = "remote_id"
    const val EXTRA_TRANSFER_ID = "transfer_id"
    const val EXTRA_NOTIFICATION_ID = "notification_id"
    const val EXTRA_NOTIFICATION_TAG = "notification_tag"
    const val EXTRA_TEXT = "text"
    private const val EXTRA_DEVICE_NAME = "device_name"
    private const val EXTRA_TITLE = "title"
    private const val EXTRA_MESSAGE_ID = "message_id"
    private const val EXTRA_BUTTON_ID = "button_id"
    private const val EXTRA_BUTTON_TITLE = "button_title"
    private const val EXTRA_ATTEMPT_ID = "attempt_id"
    private const val KEY_REPLY = "reply"
    // Android shows three, and the last one is ours.
    private const val MAX_REMOTE_BUTTONS = 2

    private const val SENT_TIMEOUT_MS = 5 * 1000L
    private const val ANSWERED_TIMEOUT_MS = 1000L
    private const val CLIPBOARD_TIMEOUT_MS = 2 * 60 * 1000L
    // In case the news that a call ended never arrives.
    private const val CALL_TIMEOUT_MS = 60 * 1000L
    // The text travels to the system inside the notification, which has a size limit.
    private const val MAX_COPY_CHARS = 64 * 1024

    @Volatile
    private var lastEndedCall: String? = null

    fun createChannels(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java)
        nm.createNotificationChannels(
            listOf(
                NotificationChannel(
                    CHANNEL_CONNECTION,
                    context.getString(R.string.channel_connection),
                    NotificationManager.IMPORTANCE_LOW,
                ).apply {
                    setSound(null, null)
                    setShowBadge(false)
                },
                NotificationChannel(
                    CHANNEL_TRANSFERS,
                    context.getString(R.string.channel_transfers),
                    NotificationManager.IMPORTANCE_LOW,
                ).apply {
                    description = context.getString(R.string.channel_transfers_desc)
                    setShowBadge(false)
                },
                NotificationChannel(
                    CHANNEL_RECEIVED,
                    context.getString(R.string.channel_received),
                    NotificationManager.IMPORTANCE_DEFAULT,
                ).apply {
                    description = context.getString(R.string.channel_received_desc)
                },
                NotificationChannel(
                    CHANNEL_WAITING,
                    context.getString(R.string.channel_waiting),
                    NotificationManager.IMPORTANCE_LOW,
                ).apply {
                    description = context.getString(R.string.channel_waiting_desc)
                    setShowBadge(false)
                },
                NotificationChannel(
                    CHANNEL_CLIPBOARD,
                    context.getString(R.string.channel_clipboard),
                    NotificationManager.IMPORTANCE_LOW,
                ).apply {
                    description = context.getString(R.string.channel_clipboard_desc)
                    setShowBadge(false)
                },
                NotificationChannel(
                    CHANNEL_MIRRORED,
                    context.getString(R.string.channel_mirrored),
                    NotificationManager.IMPORTANCE_DEFAULT,
                ).apply {
                    description = context.getString(R.string.channel_mirrored_desc)
                },
                NotificationChannel(
                    CHANNEL_CALLS,
                    context.getString(R.string.channel_calls),
                    NotificationManager.IMPORTANCE_HIGH,
                ).apply {
                    description = context.getString(R.string.channel_calls_desc)
                    setShowBadge(false)
                },
                NotificationChannel(
                    CHANNEL_RING,
                    context.getString(R.string.channel_ring),
                    NotificationManager.IMPORTANCE_HIGH,
                ).apply {
                    description = context.getString(R.string.channel_ring_desc)
                    // The ringing itself is louder.
                    setSound(null, null)
                    setShowBadge(false)
                },
                NotificationChannel(
                    CHANNEL_MEDIA,
                    context.getString(R.string.media_controls),
                    NotificationManager.IMPORTANCE_LOW,
                ).apply {
                    description = context.getString(R.string.channel_media_desc)
                    setShowBadge(false)
                },
            )
        )
    }

    fun canPost(context: Context): Boolean {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            if (ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS)
                != PackageManager.PERMISSION_GRANTED
            ) {
                return false
            }
        }
        return NotificationManagerCompat.from(context).areNotificationsEnabled()
    }

    fun buildConnection(context: Context, status: String): Notification =
        NotificationCompat.Builder(context, CHANNEL_CONNECTION)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(status)
            .setContentIntent(openAppPendingIntent(context))
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setLocalOnly(true)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setShowWhen(false)
            .build()

    fun buildOngoing(context: Context, transfers: List<Transfer>): Notification {
        val active = transfers.filter {
            it.phase == Phase.ACTIVE || it.phase == Phase.CONNECTING || it.phase == Phase.WAITING
        }
        val primary = active.firstOrNull { it.phase == Phase.ACTIVE } ?: active.firstOrNull()

        val title = when {
            primary == null && transfers.any { it.phase == Phase.DONE } -> context.getString(R.string.finishing_transfer)
            primary == null -> context.getString(R.string.syncing_with_devices)
            primary.phase == Phase.CONNECTING && !primary.incoming ->
                context.getString(R.string.connecting_to, primary.deviceName)
            primary.phase == Phase.WAITING && !primary.incoming ->
                context.getString(R.string.waiting_for, primary.deviceName)
            primary.incoming -> context.getString(R.string.receiving_from, itemSummary(context, primary), primary.deviceName)
            else -> context.getString(R.string.sending_item, itemSummary(context, primary), primary.deviceName)
        }

        val totalBytes = active.sumOf { it.bytesTotal }
        val doneBytes = active.sumOf { it.bytesDone }
        val determinate = primary?.phase == Phase.ACTIVE && totalBytes > 0uL
        val percent = if (determinate) {
            ((doneBytes.toDouble() / totalBytes.toDouble()) * 100.0).toInt().coerceIn(0, 100)
        } else {
            0
        }

        val detail = when {
            active.size > 1 -> context.getString(R.string.transfers_in_progress, active.size)
            determinate -> primary?.let { estimate(context, it) }
                ?: context.getString(R.string.progress_bytes, formatBytes(context, doneBytes), formatBytes(context, totalBytes))
            primary?.phase == Phase.WAITING -> context.getString(R.string.send_when_available, itemSummary(context, primary))
            else -> null
        }

        val cancelIntent = cancelPendingIntent(context, primary?.id.orEmpty(), ONGOING_ID)
        val openIntent = openAppPendingIntent(context)

        if (Build.VERSION.SDK_INT >= 36) {
            val style = Notification.ProgressStyle().apply {
                if (determinate) {
                    setProgressSegments(listOf(Notification.ProgressStyle.Segment(100)))
                    setProgress(percent)
                } else {
                    setProgressIndeterminate(true)
                }
            }
            val builder = Notification.Builder(context, CHANNEL_TRANSFERS)
                .setSmallIcon(R.drawable.ic_notification)
                .setContentTitle(title)
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .setCategory(Notification.CATEGORY_PROGRESS)
                .setContentIntent(openIntent)
                .setStyle(style)
            if (detail != null) builder.setContentText(detail)
            if (primary != null) {
                builder.addAction(
                    Notification.Action.Builder(null, context.getString(R.string.cancel), cancelIntent).build()
                )
            }
            return builder.build()
        }

        val builder = NotificationCompat.Builder(context, CHANNEL_TRANSFERS)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(title)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setCategory(NotificationCompat.CATEGORY_PROGRESS)
            .setContentIntent(openIntent)
            .setProgress(100, percent, !determinate)
        if (detail != null) builder.setContentText(detail)
        if (primary != null) {
            builder.addAction(0, context.getString(R.string.cancel), cancelIntent)
        }
        return builder.build()
    }

    fun showWaiting(context: Context, transfer: Transfer) {
        if (!canPost(context)) return
        val id = waitingNotificationId(transfer.id)
        val builder = NotificationCompat.Builder(context, CHANNEL_WAITING)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(context.getString(R.string.waiting_for, transfer.deviceName))
            .setContentText(context.getString(R.string.send_when_available, itemSummary(context, transfer)))
            .setCategory(NotificationCompat.CATEGORY_STATUS)
            .setContentIntent(openAppPendingIntent(context))
            .setAutoCancel(false)
            .addAction(0, context.getString(R.string.cancel), cancelPendingIntent(context, transfer.id, id))
        notifySafe(context, id, builder.build())
    }

    fun cancelWaiting(context: Context, transferId: String) {
        NotificationManagerCompat.from(context).cancel(waitingNotificationId(transferId))
    }

    fun showSent(context: Context, transfer: Transfer) {
        cancelWaiting(context, transfer.id)
        if (!canPost(context)) return
        val id = resultNotificationId(transfer.id)
        val builder = NotificationCompat.Builder(context, CHANNEL_WAITING)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(context.getString(R.string.sent_to, transfer.deviceName))
            .setContentText(itemSummary(context, transfer))
            .setTimeoutAfter(3_000L)
            .setAutoCancel(true)
            .setContentIntent(openAppPendingIntent(context))
        notifySafe(context, id, builder.build())
    }

    fun showReceived(context: Context, transfer: Transfer) {
        if (!canPost(context)) return
        val id = resultNotificationId(transfer.id)
        val title = context.getString(R.string.received_from, transfer.deviceName)

        val text = transfer.text
        if (text != null && transfer.saved.isEmpty()) {
            val url = extractUrl(text)
            val copyPi = copyPendingIntent(context, text, id)
            val tapPi = if (url != null) {
                val viewIntent = Intent(Intent.ACTION_VIEW, Uri.parse(url)).apply {
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                }
                PendingIntent.getActivity(
                    context,
                    id,
                    viewIntent,
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                )
            } else {
                copyPi
            }
            val builder = NotificationCompat.Builder(context, CHANNEL_RECEIVED)
                .setSmallIcon(R.drawable.ic_notification)
                .setContentTitle(title)
                .setContentText(text)
                .setStyle(NotificationCompat.BigTextStyle().bigText(text))
                .setAutoCancel(true)
                .setContentIntent(tapPi)
                .addAction(0, context.getString(R.string.copy), copyPi)
            notifySafe(context, id, builder.build())
            return
        }

        val singleFile = transfer.saved.singleOrNull()?.let(::File)?.takeIf { it.isFile }
        if (singleFile != null) {
            val uri = fileUri(context, singleFile)
            val mime = mimeTypeFor(singleFile)
            val openIntent = Intent(Intent.ACTION_VIEW).apply {
                setDataAndType(uri, mime)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            val openPi = PendingIntent.getActivity(
                context,
                id,
                openIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
            val shareIntent = Intent.createChooser(
                Intent(Intent.ACTION_SEND).apply {
                    type = mime
                    putExtra(Intent.EXTRA_STREAM, uri)
                    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                },
                null,
            ).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            val sharePi = PendingIntent.getActivity(
                context,
                id + 10_000,
                shareIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )

            val builder = NotificationCompat.Builder(context, CHANNEL_RECEIVED)
                .setSmallIcon(R.drawable.ic_notification)
                .setContentTitle(title)
                .setContentText(context.getString(R.string.saved_to_downloads, singleFile.name))
                .setAutoCancel(true)
                .setContentIntent(openPi)
                .addAction(0, context.getString(R.string.open_action), openPi)
                .addAction(0, context.getString(R.string.share), sharePi)

            if (mime.startsWith("image/")) {
                decodePreview(singleFile)?.let { bitmap ->
                    builder.setLargeIcon(bitmap)
                    builder.setStyle(
                        NotificationCompat.BigPictureStyle()
                            .bigPicture(bitmap)
                            .bigLargeIcon(null as Bitmap?)
                    )
                }
            }
            notifySafe(context, id, builder.build())
            return
        }

        val builder = NotificationCompat.Builder(context, CHANNEL_RECEIVED)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(title)
            .setContentText(context.getString(R.string.saved_to_downloads, itemSummary(context, transfer)))
            .setAutoCancel(true)
            .setContentIntent(openAppPendingIntent(context))
        notifySafe(context, id, builder.build())
    }

    fun showFailed(context: Context, transfer: Transfer) {
        cancelWaiting(context, transfer.id)
        if (!canPost(context)) return
        val id = resultNotificationId(transfer.id)
        val title = if (transfer.incoming) {
            context.getString(R.string.could_not_receive_from, transfer.deviceName)
        } else {
            context.getString(R.string.send_failed_to, transfer.deviceName)
        }
        val error = transfer.error?.takeIf { it.isNotBlank() } ?: context.getString(R.string.transfer_failed)
        val builder = NotificationCompat.Builder(context, CHANNEL_RECEIVED)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(title)
            .setContentText(error)
            .setStyle(NotificationCompat.BigTextStyle().bigText(error))
            .setAutoCancel(true)
            .setContentIntent(openAppPendingIntent(context))
        notifySafe(context, id, builder.build())
    }

    fun showSendFailed(context: Context, deviceName: String?, error: String) {
        if (!canPost(context)) return
        val title = if (!deviceName.isNullOrBlank()) {
            context.getString(R.string.send_failed_to, deviceName)
        } else {
            context.getString(R.string.send_failed)
        }
        val message = error.takeIf { it.isNotBlank() } ?: context.getString(R.string.transfer_failed)
        val id = resultNotificationId("send-fail:$title:$message")
        val builder = NotificationCompat.Builder(context, CHANNEL_RECEIVED)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(title)
            .setContentText(message)
            .setStyle(NotificationCompat.BigTextStyle().bigText(message))
            .setAutoCancel(true)
            .setContentIntent(openAppPendingIntent(context))
        notifySafe(context, id, builder.build())
    }

    fun showRelayWarning(context: Context, message: String) {
        if (!canPost(context)) return
        val alert = NotificationCompat.Builder(context, CHANNEL_WAITING)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(context.getString(R.string.selo_connection))
            .setContentText(message)
            .setStyle(NotificationCompat.BigTextStyle().bigText(message))
            .setContentIntent(openAppPendingIntent(context))
            .setAutoCancel(true)
            .setTimeoutAfter(60_000)
            .setSilent(true)
        notifySafe(context, resultNotificationId("relay"), alert.build())
    }

    /** [text] is null for an image. */
    fun showClipboardReceived(context: Context, fromName: String, text: String?) {
        if (!canPost(context)) return
        val builder = NotificationCompat.Builder(context, CHANNEL_CLIPBOARD)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(context.getString(R.string.clipboard_from, fromName))
            .setContentText(text ?: context.getString(R.string.image))
            .setSilent(true)
            .setTimeoutAfter(CLIPBOARD_TIMEOUT_MS)
            .setAutoCancel(true)
        if (text != null && text.length <= MAX_COPY_CHARS) {
            val copyPi = copyPendingIntent(context, text, CLIPBOARD_ID)
            builder.setContentIntent(copyPi).addAction(0, context.getString(R.string.copy), copyPi)
        }
        notifySafe(context, CLIPBOARD_ID, builder.build())
    }

    fun showMirroredNotification(
        context: Context,
        deviceId: String,
        deviceName: String,
        notification: RemoteNotification,
    ) {
        val apps = NotificationApps(context, deviceId, sending = false)
        apps.remember(notification.appId, notification.app)
        if (!apps.allows(notification.appId) || !canPost(context)) return
        val dismissIntent = Intent(context, NotificationActionReceiver::class.java).apply {
            action = ACTION_DISMISS_MIRRORED
            // Extras do not tell pending intents apart, an identifier does.
            identifier = remoteTag(deviceId, notification.id)
            putExtra(EXTRA_DEVICE_ID, deviceId)
            putExtra(EXTRA_REMOTE_ID, notification.id)
        }
        val dismissPi = PendingIntent.getBroadcast(
            context,
            0,
            dismissIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val builder = NotificationCompat.Builder(context, CHANNEL_MIRRORED)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(notification.title.ifBlank { notification.app })
            .setContentText(notification.text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(notification.text))
            .setSubText("${notification.app} · $deviceName")
            .setWhen(notification.timestampMs.toLong())
            .setShowWhen(true)
            .setOnlyAlertOnce(true)
            .setLocalOnly(true)
            .setAutoCancel(true)
            .setContentIntent(openAppPendingIntent(context))
        for (button in notification.buttons.take(MAX_REMOTE_BUTTONS)) {
            builder.addAction(remoteButton(context, deviceId, deviceName, notification, button))
        }
        builder.addAction(0, context.getString(R.string.dismiss), dismissPi)
        notifySafe(context, MIRRORED_ID, builder.build(), remoteTag(deviceId, notification.id))
    }

    private fun remoteButton(
        context: Context,
        deviceId: String,
        deviceName: String,
        notification: RemoteNotification,
        button: NotificationButton,
    ): NotificationCompat.Action {
        val messageId = notification.dismissId ?: notification.id
        val intent = Intent(context, NotificationActionReceiver::class.java).apply {
            action = ACTION_PRESS_BUTTON
            identifier = "${remoteTag(deviceId, messageId)}|${button.id}"
            putExtra(EXTRA_DEVICE_ID, deviceId)
            putExtra(EXTRA_DEVICE_NAME, deviceName)
            putExtra(EXTRA_REMOTE_ID, notification.id)
            putExtra(EXTRA_MESSAGE_ID, messageId)
            putExtra(EXTRA_TITLE, notification.title.ifBlank { notification.app })
            putExtra(EXTRA_BUTTON_ID, button.id)
            putExtra(EXTRA_BUTTON_TITLE, button.title)
        }
        // The system can only add the typed text to a mutable one.
        val mutability =
            if (button.reply) PendingIntent.FLAG_MUTABLE else PendingIntent.FLAG_IMMUTABLE
        val pending = PendingIntent.getBroadcast(
            context, 0, intent, PendingIntent.FLAG_UPDATE_CURRENT or mutability,
        )
        // Nobody may answer for the user on a locked device that lies around.
        val action = NotificationCompat.Action.Builder(0, button.title, pending)
            .setAuthenticationRequired(true)
        if (button.reply) {
            action.addRemoteInput(RemoteInput.Builder(KEY_REPLY).setLabel(button.title).build())
        }
        return action.build()
    }

    /** Has the device that a notification came from press its button, and says how that went. */
    fun pressRemoteButton(context: Context, intent: Intent) {
        val deviceId = intent.getStringExtra(EXTRA_DEVICE_ID) ?: return
        val remoteId = intent.getStringExtra(EXTRA_REMOTE_ID) ?: return
        val messageId = intent.getStringExtra(EXTRA_MESSAGE_ID) ?: return
        val buttonId = intent.getStringExtra(EXTRA_BUTTON_ID) ?: return
        val typed = RemoteInput.getResultsFromIntent(intent)?.getCharSequence(KEY_REPLY)?.toString()
        val text = typed ?: intent.getStringExtra(EXTRA_TEXT)
        // Stays the same when trying again, so that a reply is sent only once.
        val attemptId = intent.getStringExtra(EXTRA_ATTEMPT_ID) ?: UUID.randomUUID().toString()

        val title = intent.getStringExtra(EXTRA_TITLE).orEmpty()
        val deviceName = intent.getStringExtra(EXTRA_DEVICE_NAME).orEmpty()
        val buttonTitle = intent.getStringExtra(EXTRA_BUTTON_TITLE).orEmpty()
        val builder = NotificationCompat.Builder(context, CHANNEL_MIRRORED)
            .setSmallIcon(R.drawable.ic_notification)
            .setSubText(deviceName)
            .setLocalOnly(true)
            .setAutoCancel(true)
            .setContentIntent(openAppPendingIntent(context))
        fun show(state: String, body: String) {
            builder.setContentTitle(state).setContentText(body)
                .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            if (canPost(context)) notifySafe(context, PRESSED_ID, builder.build(), attemptId)
        }
        // A reply is shown from here on, so that its text cannot get lost.
        if (text != null) {
            builder.setSilent(true)
            show(context.getString(R.string.replying_to, title), text)
        }
        if (typed != null) {
            // Since Android 15 one that was replied to cannot be cancelled until
            // an update of it is on screen.
            val answered = NotificationCompat.Builder(context, CHANNEL_MIRRORED)
                .setSmallIcon(R.drawable.ic_notification)
                .setContentTitle(title)
                .setLocalOnly(true)
                .setSilent(true)
                .setTimeoutAfter(ANSWERED_TIMEOUT_MS)
            notifySafe(context, MIRRORED_ID, answered.build(), remoteTag(deviceId, remoteId))
        }
        val action = NotificationAction(attemptId, messageId, buttonId, text)
        context.seloCore.actOnNotification(deviceId, action) { problem ->
            builder.setSilent(false)
            when {
                problem == null && text != null -> {
                    builder.setSilent(true).setTimeoutAfter(SENT_TIMEOUT_MS)
                    show(context.getString(R.string.reply_sent, title), text)
                }
                problem == null ->
                    NotificationManagerCompat.from(context).cancel(attemptId, PRESSED_ID)
                else -> {
                    // Built fresh: copying an intent that carried RemoteInput keeps internal
                    // ClipData state that crashes Android 15 when clipData is cleared.
                    val again = Intent(context, NotificationActionReceiver::class.java).apply {
                        setAction(ACTION_PRESS_BUTTON)
                        identifier = attemptId
                        putExtra(EXTRA_DEVICE_ID, deviceId)
                        putExtra(EXTRA_DEVICE_NAME, deviceName)
                        putExtra(EXTRA_REMOTE_ID, remoteId)
                        putExtra(EXTRA_MESSAGE_ID, messageId)
                        putExtra(EXTRA_TITLE, title)
                        putExtra(EXTRA_BUTTON_ID, buttonId)
                        putExtra(EXTRA_BUTTON_TITLE, buttonTitle)
                        putExtra(EXTRA_ATTEMPT_ID, attemptId)
                        if (text != null) putExtra(EXTRA_TEXT, text)
                    }
                    val flags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
                    builder.addAction(
                        0, context.getString(R.string.try_again), PendingIntent.getBroadcast(context, 0, again, flags),
                    )
                    if (text != null) {
                        builder.addAction(
                            0, context.getString(R.string.copy), copyPendingIntent(context, text, PRESSED_ID, attemptId),
                        )
                        show(context.getString(R.string.reply_to, title), "$problem\n\n$text")
                    } else {
                        show(buttonTitle, problem)
                    }
                }
            }
        }
    }

    fun cancelMirroredNotification(context: Context, deviceId: String, id: String) {
        NotificationManagerCompat.from(context).cancel(remoteTag(deviceId, id), MIRRORED_ID)
    }

    fun handleCallAlert(context: Context, deviceId: String, deviceName: String, call: CallAlert) {
        val tag = remoteTag(deviceId, call.id)
        if (call.phase == CallPhase.ENDED) {
            lastEndedCall = tag
            NotificationManagerCompat.from(context).cancel(tag, CALL_ID)
            return
        }
        if (call.phase == CallPhase.TALKING) {
            NotificationManagerCompat.from(context).cancel(tag, CALL_ID)
            return
        }
        // A short call can end before the news that it rings arrives.
        if (lastEndedCall == tag || !canPost(context)) return
        val builder = NotificationCompat.Builder(context, CHANNEL_CALLS)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(call.caller.ifBlank { context.getString(R.string.incoming_call) })
            .setContentText(context.getString(R.string.ringing_on, deviceName))
            .setSubText(call.app)
            .setCategory(NotificationCompat.CATEGORY_CALL)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setTimeoutAfter(CALL_TIMEOUT_MS)
            .setOnlyAlertOnce(true)
            .setLocalOnly(true)
            .setAutoCancel(true)
            .setContentIntent(openAppPendingIntent(context))
        notifySafe(context, CALL_ID, builder.build(), tag)
    }

    fun buildRinging(context: Context, deviceName: String): Notification {
        val stop = PendingIntent.getBroadcast(
            context,
            0,
            Intent(context, NotificationActionReceiver::class.java).setAction(ACTION_STOP_RINGING),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val open = PendingIntent.getActivity(
            context,
            0,
            Intent(context, RingActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            PendingIntent.FLAG_IMMUTABLE,
        )
        return NotificationCompat.Builder(context, CHANNEL_RING)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(context.getString(R.string.this_device_is_ringing))
            .setContentText(context.getString(R.string.ring_requested, deviceName))
            .setCategory(NotificationCompat.CATEGORY_ALARM)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .setLocalOnly(true)
            .setOngoing(true)
            // Newer versions let the user swipe it away regardless.
            .setDeleteIntent(stop)
            .setContentIntent(open)
            .apply { if (!BuildConfig.IS_PLAY) setFullScreenIntent(open, true) }
            .addAction(0, context.getString(R.string.stop), stop)
            .build()
    }

    fun showRinging(context: Context, deviceName: String) {
        if (canPost(context)) notifySafe(context, RING_ID, buildRinging(context, deviceName))
    }

    fun cancelRinging(context: Context) {
        NotificationManagerCompat.from(context).cancel(RING_ID)
    }

    fun showMedia(context: Context, device: Device, media: Media, session: MediaSession.Token) {
        val builder = Notification.Builder(context, CHANNEL_MEDIA)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(media.heading())
            .setContentText(media.artist)
            .setSubText(device.name)
            .setCategory(Notification.CATEGORY_TRANSPORT)
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .setLocalOnly(true)
            .setShowWhen(false)
            .setOngoing(media.playing)
            .setContentIntent(openAppPendingIntent(context))
        // From Android 13 on, the system draws its own buttons for the session.
        val buttons = buildList {
            if (media.canPrevious) add(MediaButton.PREVIOUS)
            if (media.canToggle) add(if (media.playing) MediaButton.PAUSE else MediaButton.PLAY)
            if (media.canNext) add(MediaButton.NEXT)
        }
        for (button in buttons) {
            val press = Intent(context, NotificationActionReceiver::class.java).apply {
                action = ACTION_MEDIA
                identifier = "${device.id}|$button"
                putExtra(EXTRA_DEVICE_ID, device.id)
                putExtra(EXTRA_BUTTON_ID, button.name)
            }
            builder.addAction(
                Notification.Action.Builder(
                    Icon.createWithResource(context, button.icon),
                    context.getString(button.label),
                    PendingIntent.getBroadcast(context, 0, press, PendingIntent.FLAG_IMMUTABLE),
                ).build()
            )
        }
        builder.style = Notification.MediaStyle()
            .setMediaSession(session)
            .setShowActionsInCompactView(*buttons.indices.toList().toIntArray())
        notifySafe(context, MEDIA_ID, builder.build(), device.id)
    }

    fun cancelMedia(context: Context, deviceId: String) {
        NotificationManagerCompat.from(context).cancel(deviceId, MEDIA_ID)
    }

    fun pressMediaButton(context: Context, intent: Intent, onDone: () -> Unit) {
        val deviceId = intent.getStringExtra(EXTRA_DEVICE_ID) ?: return onDone()
        val button = MediaButton.entries.find { it.name == intent.getStringExtra(EXTRA_BUTTON_ID) } ?: return onDone()
        context.seloCore.controlMedia(deviceId, button.action, onDone)
    }

    private enum class MediaButton(val action: MediaAction, val icon: Int, val label: Int) {
        PREVIOUS(MediaAction.Previous, R.drawable.ic_previous, R.string.previous_track),
        PAUSE(MediaAction.Pause, R.drawable.ic_pause, R.string.pause),
        PLAY(MediaAction.Play, R.drawable.ic_play, R.string.play),
        NEXT(MediaAction.Next, R.drawable.ic_next, R.string.next_track),
    }

    private fun remoteTag(deviceId: String, id: String) = "$deviceId|$id"

    fun itemSummary(context: Context, transfer: Transfer): String {
        val text = transfer.text
        if (text != null && transfer.fileCount == 0u) {
            return context.getString(R.string.text_item)
        }
        val count = transfer.fileCount.toInt()
        return when {
            count <= 1 -> transfer.names.firstOrNull() ?: context.getString(R.string.file_item)
            transfer.names.size == 1 -> transfer.names.first()
            else -> context.getString(R.string.file_count, count)
        }
    }

    fun estimate(context: Context, transfer: Transfer): String? {
        val speed = transfer.bytesPerSecond ?: return null
        val seconds = transfer.secondsRemaining ?: return null
        val clock = DateUtils.formatElapsedTime(seconds.toLong())
        return context.getString(R.string.transfer_estimate, formatBytes(context, speed), clock)
    }

    fun formatBytes(context: Context, bytes: ULong): String {
        val clamped = bytes.coerceAtMost(Long.MAX_VALUE.toULong()).toLong()
        return Formatter.formatShortFileSize(context, clamped)
    }

    fun fileUri(context: Context, file: File): Uri =
        FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", file)

    fun mimeTypeFor(file: File): String {
        val ext = file.extension.lowercase()
        return if (ext.isNotEmpty()) {
            MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) ?: "*/*"
        } else {
            "*/*"
        }
    }

    fun extractUrl(text: String): String? {
        val trimmed = text.trim()
        if (trimmed.any { it.isWhitespace() }) return null
        if (!trimmed.startsWith("https://", ignoreCase = true) &&
            !trimmed.startsWith("http://", ignoreCase = true)
        ) {
            return null
        }
        val uri = runCatching { Uri.parse(trimmed) }.getOrNull() ?: return null
        return if (!uri.host.isNullOrBlank()) trimmed else null
    }

    private fun decodePreview(file: File): Bitmap? = runCatching {
        val opts = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(file.absolutePath, opts)
        val maxDim = maxOf(opts.outWidth, opts.outHeight)
        if (maxDim <= 0) return null
        var sample = 1
        while (maxDim / sample > 1024) sample *= 2
        val decodeOpts = BitmapFactory.Options().apply { inSampleSize = sample }
        BitmapFactory.decodeFile(file.absolutePath, decodeOpts)
    }.getOrNull()

    private fun openAppPendingIntent(context: Context): PendingIntent {
        val intent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP
        }
        return PendingIntent.getActivity(
            context,
            0,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }

    private fun cancelPendingIntent(
        context: Context,
        transferId: String,
        notificationId: Int,
    ): PendingIntent {
        val intent = Intent(context, NotificationActionReceiver::class.java).apply {
            action = ACTION_CANCEL_TRANSFER
            putExtra(EXTRA_TRANSFER_ID, transferId)
            putExtra(EXTRA_NOTIFICATION_ID, notificationId)
        }
        return PendingIntent.getBroadcast(
            context,
            notificationId,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }

    private fun copyPendingIntent(
        context: Context,
        text: String,
        notificationId: Int,
        tag: String? = null,
    ): PendingIntent {
        val intent = Intent(context, NotificationActionReceiver::class.java).apply {
            action = ACTION_COPY_TEXT
            if (tag != null) identifier = tag
            putExtra(EXTRA_TEXT, text)
            putExtra(EXTRA_NOTIFICATION_ID, notificationId)
            if (tag != null) putExtra(EXTRA_NOTIFICATION_TAG, tag)
        }
        return PendingIntent.getBroadcast(
            context,
            notificationId + 20_000,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }

    private fun resultNotificationId(transferId: String): Int =
        RESULT_ID_BASE + (transferId.hashCode() and 0x0FFF)

    private fun waitingNotificationId(transferId: String): Int =
        WAITING_ID_BASE + (transferId.hashCode() and 0x0FFF)

    private fun notifySafe(
        context: Context,
        id: Int,
        notification: Notification,
        tag: String? = null,
    ) {
        try {
            NotificationManagerCompat.from(context).notify(tag, id, notification)
        } catch (_: SecurityException) {
            // Permission may have been revoked between check and notify.
        }
    }
}

class NotificationActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val notificationId = intent.getIntExtra(Notifications.EXTRA_NOTIFICATION_ID, -1)
        when (intent.action) {
            Notifications.ACTION_CANCEL_TRANSFER -> {
                val transferId = intent.getStringExtra(Notifications.EXTRA_TRANSFER_ID).orEmpty()
                if (notificationId >= 0 && notificationId != Notifications.ONGOING_ID) {
                    NotificationManagerCompat.from(context).cancel(notificationId)
                }
                val pending = goAsync()
                context.seloCore.cancelFromNotification(transferId) {
                    pending.finish()
                }
            }
            Notifications.ACTION_STOP_RINGING -> {
                val pending = goAsync()
                Ringer.stop(context) { pending.finish() }
            }
            Notifications.ACTION_DISMISS_MIRRORED -> {
                val deviceId = intent.getStringExtra(Notifications.EXTRA_DEVICE_ID) ?: return
                val remoteId = intent.getStringExtra(Notifications.EXTRA_REMOTE_ID) ?: return
                Notifications.cancelMirroredNotification(context, deviceId, remoteId)
                val pending = goAsync()
                context.seloCore.dismissRemoteNotification(deviceId, remoteId) {
                    pending.finish()
                }
            }
            Notifications.ACTION_MEDIA -> {
                val pending = goAsync()
                Notifications.pressMediaButton(context, intent) { pending.finish() }
            }
            Notifications.ACTION_PRESS_BUTTON -> Notifications.pressRemoteButton(context, intent)
            Notifications.ACTION_COPY_TEXT -> {
                val text = intent.getStringExtra(Notifications.EXTRA_TEXT) ?: return
                val cm = context.getSystemService(ClipboardManager::class.java)
                cm.setPrimaryClip(ClipData.newPlainText("Selo", text))
                Toast.makeText(context, context.getString(R.string.copied), Toast.LENGTH_SHORT).show()
                if (notificationId >= 0) {
                    val tag = intent.getStringExtra(Notifications.EXTRA_NOTIFICATION_TAG)
                    NotificationManagerCompat.from(context).cancel(tag, notificationId)
                }
            }
        }
    }
}
