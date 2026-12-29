package io.github.fariszr.selo

import io.github.fariszr.selo.ClipboardSync.ReadStatus
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class SharingTest {
    @Test
    fun imageOnlyPeerDoesNotMakeCopiedTextEmpty() {
        assertEquals(ReadStatus.NotTaken, clipboardTextProblem("Chapter three", takesText = false))
        assertEquals(ReadStatus.Empty, clipboardTextProblem("", takesText = false))
        assertEquals(ReadStatus.Empty, clipboardTextProblem("   ", takesText = true))
        assertNull(clipboardTextProblem("Chapter three", takesText = true))
    }

    @Test
    fun shortcutsFollowWhatTheDeviceCanReceive() {
        assertEquals(Shortcuts.Target.Text, Shortcuts.target(listOf("text")))
        assertEquals(Shortcuts.Target.File, Shortcuts.target(listOf("file")))
        assertEquals(Shortcuts.Target.File, Shortcuts.target(listOf("text", "file")))
        assertNull(Shortcuts.target(listOf("clipboard", "org.example.reader.progress.v1")))
        assertNull(Shortcuts.target(emptyList()))
    }
}
