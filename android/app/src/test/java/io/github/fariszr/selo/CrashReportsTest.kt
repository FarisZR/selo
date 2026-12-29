package io.github.fariszr.selo

import io.sentry.Hint
import io.sentry.SentryEnvelope
import io.sentry.transport.ITransport
import io.sentry.transport.NoOpTransport
import java.io.ByteArrayOutputStream
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CrashReportsTest {
    @Test
    fun optOutTakesEffectImmediatelyAndTheOriginalHandlerAlwaysRuns() {
        var enabled = true
        var sent = 0
        var forwarded = 0
        val original = Thread.UncaughtExceptionHandler { _, _ -> forwarded++ }
        val handler = CrashReports.handler(original, { enabled }) {
            sent++
            error("Transport failure")
        }
        enabled = false
        handler.uncaughtException(Thread.currentThread(), IllegalArgumentException())
        assertEquals(0, sent)
        enabled = true
        handler.uncaughtException(Thread.currentThread(), IllegalArgumentException())
        assertEquals(1, sent)
        assertEquals(2, forwarded)
    }

    @Test
    fun onlyCrashDiagnosticsReachTheTransport() {
        val secret = "PRIVATE: Alice's phone, selo://pair/123, 10.1.2.3, /sdcard/bank.pdf"
        val crash = IllegalStateException(secret, RuntimeException(secret)).apply {
            addSuppressed(RuntimeException(secret))
            stackTrace = arrayOf(
                StackTraceElement("io.github.fariszr.selo.Core", "acquire", secret, 42),
                StackTraceElement("io.github.fariszr.selo.Core", secret, null, 43),
                StackTraceElement("io.github.fariszr.selo.$secret", "device", null, 44),
                StackTraceElement("untrusted.Client", "PRIVATE", "file.kt", 45),
            )
        }
        val bytes = ByteArrayOutputStream()
        val options = CrashReports.options("https://public@example.invalid/1")
        assertNull(options.cacheDirPath)
        assertNull(options.distinctId)
        assertFalse(options.isEnableAutoSessionTracking)
        assertFalse(options.isSendClientReports)
        options.setTransportFactory { _, _ ->
            object : ITransport by NoOpTransport.getInstance() {
                override fun send(envelope: SentryEnvelope, hint: Hint) {
                    options.serializer.serialize(envelope, bytes)
                }
            }
        }
        CrashReports.send(crash, options)

        val envelope = bytes.toString("UTF-8")
        val lines = envelope.trimEnd().lines()
        assertEquals(3, lines.size) // Envelope header, item header and a single event.
        assertFalse("PRIVATE" in envelope)
        assertTrue("IllegalStateException" in envelope)
        assertTrue("\"function\":\"acquire\"" in envelope)
        assertTrue("\"lineno\":42" in envelope)
        assertTrue("\"contexts\":{}" in envelope)
        val keys = Regex("\"([^\"]+)\":").findAll(envelope).map { it.groupValues[1] }.toSet()
        val allowed = setOf(
            "event_id", "sdk", "name", "version", "packages", "content_type", "type", "length",
            "timestamp", "exception", "values", "stacktrace", "frames", "function", "module",
            "lineno", "in_app", "mechanism", "handled", "level", "contexts", "release",
            "environment", "platform", "dist",
        )
        assertEquals(emptySet<String>(), keys - allowed)
    }
}
