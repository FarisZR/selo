package com.fariszr.selo

import android.content.Intent

// Chrome puts a page icon in ClipData so the Android share sheet can display a preview.
internal fun primaryShareText(
    action: String?,
    mimeType: String?,
    text: CharSequence?,
    hasStream: Boolean,
): String? {
    if (action != Intent.ACTION_SEND || text.isNullOrBlank()) return null
    val type = mimeType?.substringBefore(';')?.trim()?.lowercase()
    if (type == "text/plain" || type == "text/uri-list") return text.toString()

    // A link accompanying an explicit image or document stream is a caption.
    if (hasStream) return null
    val link = text.trim()
    return if (webLink.matches(link)) text.toString() else null
}

private val webLink = Regex("""https?://\S+""", RegexOption.IGNORE_CASE)
