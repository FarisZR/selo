package com.fariszr.selo

import android.content.Intent

// Chrome puts a page icon in ClipData so the Android share sheet can display a preview.
internal fun primaryShareText(
    action: String?,
    mimeType: String?,
    text: CharSequence?,
    hasStream: Boolean,
): String? {
    // Text accompanying an explicit stream is a caption, even for a text file.
    if (action != Intent.ACTION_SEND || hasStream || text.isNullOrBlank()) return null
    val type = mimeType?.substringBefore(';')?.trim()?.lowercase()
    if (type == "text/plain" || type == "text/uri-list") return text.toString()

    // Some apps attach a typed file only in ClipData.
    if (type != null && type != "*/*" && !type.startsWith("text/")) return null
    val link = text.trim()
    return if (webLink.matches(link)) text.toString() else null
}

private val webLink = Regex("""https?://\S+""", RegexOption.IGNORE_CASE)
