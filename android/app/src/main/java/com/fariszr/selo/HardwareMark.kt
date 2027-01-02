package com.fariszr.selo

import android.annotation.SuppressLint
import android.content.Context
import android.provider.Settings
import java.security.MessageDigest

/**
 * Lets this phone recognise its own old entry after Selo was deleted and installed again.
 * Android keeps this id for the signing key, user and device. Other devices only get the hash.
 */
@SuppressLint("HardwareIds")
internal fun hardwareMark(context: Context): String? =
    hardwareMark(Settings.Secure.getString(context.contentResolver, Settings.Secure.ANDROID_ID))

internal fun hardwareMark(androidId: String?): String? {
    if (androidId.isNullOrBlank()) return null
    return MessageDigest.getInstance("SHA-256")
        .digest("selo-hardware-mark-v1\u0000$androidId".toByteArray())
        .joinToString("") { "%02x".format(it) }
}
