using System.IO.Compression;
using System.Net;
using System.Reflection;
using System.Text;
using System.Text.Json;
using Sentry;

namespace Selo;

sealed class CrashReportTest : HttpMessageHandler
{
    readonly List<string> requests = [];

    protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken token)
    {
        var content = request.Content!;
        await using var body = await content.ReadAsStreamAsync(token);
        using var reader = new StreamReader(content.Headers.ContentEncoding.Contains("gzip")
            ? new GZipStream(body, CompressionMode.Decompress) : body);
        requests.Add(await reader.ReadToEndAsync(token));
        return new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent("{}") };
    }

    public static void Check()
    {
        using var http = new CrashReportTest();
        var options = CrashReports.Options();
        options.Dsn = "https://test@example.invalid/1";
        options.CreateHttpMessageHandler = () => http;
        const string secret = "PRIVATE_FILE_OR_PAIRING_LINK";
        using (CrashReports.Start(options))
        {
            SentrySdk.CaptureMessage(secret);
            SentrySdk.ConfigureScope(scope =>
            {
                scope.User.Username = secret;
                scope.SetTag("device", secret);
                scope.AddAttachment(Encoding.UTF8.GetBytes(secret), secret);
            });
            SentrySdk.AddBreadcrumb(secret);
            SentrySdk.CaptureFeedback(secret);
            SentrySdk.Logger.LogInfo(secret);
            SentrySdk.Metrics.EmitCounter(secret, 1);
            SentrySdk.StartTransaction(secret, secret).Finish();
            try { throw new InvalidOperationException(secret, new IOException(secret)); }
            catch (Exception error)
            {
                error.Data["clipboard"] = secret;
                SentrySdk.CaptureException(error);
            }
        }

        // The SDK exposes no public way to tell whether it resolved a hardware ID.
        var id = typeof(SentryOptions).GetField("_lazyInstallationId", BindingFlags.Instance | BindingFlags.NonPublic);
        if (id?.GetValue(options) is not Lazy<string?> { IsValueCreated: false })
            throw new Exception("Sentry tried to read a device identifier");

        // Inspect the SDK's actual transport output, after all enrichment and filtering.
        var envelope = http.requests.Single();
        var lines = envelope.Split('\n', StringSplitOptions.RemoveEmptyEntries);
        if (lines.Length != 3 || envelope.Contains(secret)) throw new Exception("Unexpected Sentry data");
        using var header = JsonDocument.Parse(lines[0]);
        Only(header.RootElement, "sdk", "event_id", "sent_at");
        Only(header.RootElement.GetProperty("sdk"), "name", "version");
        using var body = JsonDocument.Parse(lines[2]);
        var report = body.RootElement;
        Only(report, "event_id", "timestamp", "platform", "release", "exception", "level", "environment", "sdk");
        Only(report.GetProperty("sdk"));
        var crash = report.GetProperty("exception").GetProperty("values").EnumerateArray().Single();
        Only(crash, "type", "stacktrace");
        var frames = crash.GetProperty("stacktrace").GetProperty("frames");
        foreach (var frame in frames.EnumerateArray()) Only(frame, "module", "function", "in_app");
        if (crash.GetProperty("type").GetString() != nameof(InvalidOperationException) ||
            frames[0].GetProperty("function").GetString() != nameof(Check) ||
            report.GetProperty("environment").GetString() != "production" ||
            report.GetProperty("release").GetString() != options.Release)
            throw new Exception("Missing Windows crash metadata");
    }

    static void Only(JsonElement obj, params string[] keys)
    {
        foreach (var field in obj.EnumerateObject())
            if (!keys.Contains(field.Name)) throw new Exception($"Unexpected Sentry field {field.Name}");
    }
}
