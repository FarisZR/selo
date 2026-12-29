package io.github.fariszr.selo

import android.content.Context
import androidx.core.content.edit
import io.sentry.SentryClient
import io.sentry.SentryEvent
import io.sentry.SentryLevel
import io.sentry.SentryOptions
import io.sentry.protocol.Mechanism
import io.sentry.protocol.SentryException
import io.sentry.protocol.SentryStackFrame
import io.sentry.protocol.SentryStackTrace
import java.util.concurrent.atomic.AtomicBoolean

internal object CrashReports {
    private fun preferences(context: Context) =
        context.getSharedPreferences("crash_reports", Context.MODE_PRIVATE)

    fun enabled(context: Context) = preferences(context).getBoolean("enabled", true)

    fun setEnabled(context: Context, enabled: Boolean) {
        preferences(context).edit { putBoolean("enabled", enabled) }
    }

    fun install(context: Context) {
        val previous = Thread.getDefaultUncaughtExceptionHandler() ?: return
        val handler = handler(previous, { enabled(context) }) { error ->
            send(error, options(BuildConfig.SENTRY_DSN))
        }
        Thread.setDefaultUncaughtExceptionHandler(handler)
    }

    fun handler(
        previous: Thread.UncaughtExceptionHandler,
        enabled: () -> Boolean,
        report: (Throwable) -> Unit,
    ): Thread.UncaughtExceptionHandler {
        val reporting = AtomicBoolean()
        return Thread.UncaughtExceptionHandler { thread, error ->
            // Read the preference at the crash so opting out takes effect immediately.
            try {
                if (enabled() && reporting.compareAndSet(false, true)) report(error)
            } catch (_: Throwable) {
                // Never let reporting interfere with Android's crash handling.
            }
            previous.uncaughtException(thread, error)
        }
    }

    // A one-shot client has no global scope, sessions, disk queue or idle work.
    fun options(publicDsn: String) = SentryOptions().apply {
        dsn = publicDsn
        eventProcessors.clear()
        integrations.clear()
        isSendClientReports = false
        isEnableAutoSessionTracking = false
        shutdownTimeoutMillis = 1_200
        flushTimeoutMillis = 300
        connectionTimeoutMillis = 1_200
        readTimeoutMillis = 1_200
    }

    fun send(error: Throwable, options: SentryOptions) {
        val client = SentryClient(options)
        try {
            client.captureEvent(event(error))
        } finally {
            client.close()
        }
    }

    // Never pass a Throwable to the SDK. Messages, causes and filenames can contain user data.
    private fun event(error: Throwable): SentryEvent {
        val appClass = Regex("""io\.github\.fariszr\.selo\.[A-Za-z0-9_$.]+""")
        val method = Regex("""[A-Za-z0-9_$-]+|<init>|<clinit>""")
        val frames = error.stackTrace.asSequence()
            .filter { appClass.matches(it.className) && method.matches(it.methodName) }
            .take(32)
            .map {
                SentryStackFrame().apply {
                    module = it.className
                    function = it.methodName
                    lineno = it.lineNumber.takeIf { line -> line > 0 }
                    isInApp = true
                }
            }.toList().asReversed()
        val exception = SentryException().apply {
            type = error.javaClass.simpleName.ifEmpty { "Throwable" }
            if (frames.isNotEmpty()) stacktrace = SentryStackTrace(frames)
            mechanism = Mechanism().apply {
                type = "UncaughtExceptionHandler"
                isHandled = false
            }
        }
        return SentryEvent().apply {
            level = SentryLevel.FATAL
            platform = "java"
            environment = "production"
            release = "selo-android@${BuildConfig.VERSION_NAME}"
            dist = if (BuildConfig.IS_PLAY) "play" else "github"
            exceptions = listOf(exception)
        }
    }
}
