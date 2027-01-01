package com.fariszr.selo

import android.content.Intent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ShareTextTest {
    private val url = "https://example.org/article?q=1#section"

    @Test
    fun chromeLinkWinsOverClipPreview() {
        assertEquals(url, primaryShareText(Intent.ACTION_SEND, "text/plain", url, hasStream = false))
        assertEquals(url, primaryShareText(Intent.ACTION_SEND, "*/*", url, hasStream = false))
    }

    @Test
    fun styledTextKeepsItsContent() {
        val text = StringBuilder("A page title\n$url")
        assertEquals(
            text.toString(),
            primaryShareText(Intent.ACTION_SEND, "text/plain; charset=UTF-8", text, hasStream = false),
        )
    }

    @Test
    fun imageAndDocumentStreamsKeepPriorityOverCaptions() {
        assertNull(primaryShareText(Intent.ACTION_SEND, "image/png", url, hasStream = true))
        assertNull(primaryShareText(Intent.ACTION_SEND, "application/pdf", url, hasStream = true))
        assertNull(primaryShareText(Intent.ACTION_SEND, "text/plain", "Today's log", hasStream = true))
        assertNull(primaryShareText(Intent.ACTION_SEND, "image/jpeg", "Photo", hasStream = false))
        assertNull(primaryShareText(Intent.ACTION_SEND, "image/png", url, hasStream = false))
    }

    @Test
    fun missingTextDoesNotHideFiles() {
        assertNull(primaryShareText(Intent.ACTION_SEND, "text/plain", null, hasStream = true))
        assertNull(primaryShareText(Intent.ACTION_SEND, "text/plain", "  ", hasStream = false))
    }

    @Test
    fun multipleSharesKeepAllFilesEvenWithLinkText() {
        assertNull(primaryShareText(Intent.ACTION_SEND_MULTIPLE, "text/plain", url, hasStream = true))
        assertNull(primaryShareText(Intent.ACTION_SEND_MULTIPLE, "*/*", url, hasStream = false))
    }
}
