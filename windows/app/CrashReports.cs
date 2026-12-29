using System;
using System.Diagnostics;
using System.Linq;
using System.Net.Http;
using Sentry;
using Sentry.Protocol;

namespace Selo;

static class CrashReports
{
    public static IDisposable Start(SentryOptions? options = null)
    {
        var sdk = SentrySdk.Init(options ?? Options());
        // Global mode resolves an installation ID at startup. In local mode an
        // empty ID also prevents the SDK's network adapter lookup on capture.
        SentrySdk.ConfigureScope(scope => scope.User.Id = "");
        return sdk;
    }

    public static SentryOptions Options()
    {
        var options = new SentryOptions
        {
            Dsn = "https://3e6efca4fe691951fbb199849d4462a2@o4511192693014528.ingest.de.sentry.io/4512687544205394",
            Release = $"selo-windows@{typeof(CrashReports).Assembly.GetName().Version!.ToString(3)}",
            Environment = "production",
            IsGlobalModeEnabled = false,
            SendDefaultPii = false,
            AutoSessionTracking = false,
            SendClientReports = false,
            DisableFileWrite = true,
            MaxBreadcrumbs = 0,
            CaptureFailedRequests = false,
            DisableSentryHttpMessageHandler = true,
            ReportAssembliesMode = ReportAssembliesMode.None,
            EnableBackpressureHandling = false,
            TracesSampleRate = 0,
            ShutdownTimeout = TimeSpan.FromSeconds(3),
            CreateHttpMessageHandler = () => new SocketsHttpHandler
            {
                AllowAutoRedirect = false,
                UseCookies = false,
                ActivityHeadersPropagator = null,
            },
        };
        options.DisableAppDomainUnhandledExceptionCapture();
        options.DisableAppDomainProcessExitFlush();
        options.DisableUnobservedTaskExceptionCapture();
        options.DisableWinUiUnhandledExceptionIntegration();
        options.DisableDiagnosticSourceIntegration();
        options.DisableSystemDiagnosticsMetricsIntegration();
        options.TracePropagationTargets.Clear();
        options.SetBeforeSendTransaction(_ => null);
        options.SetBeforeSendLog(_ => null);
        options.SetBeforeSendMetric(_ => null);
        options.SetBeforeSendFeedback(_ => null);
        options.SetBeforeSend((ev, hint) =>
        {
            hint.Attachments.Clear();
            if (ev.Exception is not { } error) return null;

            // Rebuild from CLR metadata. Messages, exception data and SDK context
            // can all contain names, transfer details or pairing links.
            var trace = new SentryStackTrace();
            foreach (var frame in new StackTrace(error, false).GetFrames().Reverse())
            {
                var method = frame.GetMethod();
                if (method?.DeclaringType is not { } type || type.Assembly != typeof(CrashReports).Assembly) continue;
                trace.Frames.Add(new SentryStackFrame { Module = type.FullName, Function = method.Name, InApp = true });
            }
            return new SentryEvent
            {
                Level = SentryLevel.Fatal,
                Release = options.Release,
                Environment = options.Environment,
                SentryExceptions = [new SentryException
                {
                    Type = error.GetType().Name,
                    Stacktrace = trace.Frames.Count == 0 ? null : trace,
                }],
            };
        });
        return options;
    }
}
