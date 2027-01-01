using System;
using System.Collections.Concurrent;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Threading;
using System.Threading.Tasks;
using static Selo.Strings;

namespace Selo;

record Features(bool Clipboard, bool Notifications, bool Calls, bool Media);
record RingStatus(bool On, bool Failed, string Note);
record Battery(int Percent, bool Charging);
record Media(string Player, string App, string Title, string Artist, bool Playing,
    [property: JsonPropertyName("position_ms")] long? Position, [property: JsonPropertyName("duration_ms")] long? Duration, double Rate,
    [property: JsonPropertyName("can_toggle")] bool CanToggle, [property: JsonPropertyName("can_next")] bool CanNext,
    [property: JsonPropertyName("can_previous")] bool CanPrevious, [property: JsonPropertyName("can_seek")] bool CanSeek);
record Peer(string Id, string Name, string Kind, bool Connected, Features Share, string[] Receives, Battery? Battery,
    RingStatus? Ring, Media? Media, ulong? LastSeenMs)
{
    public string Status => Ring?.Note ?? (!Connected ? OfflineStatus
        : Battery == null ? Tr("Connected")
        : Tr(Battery.Charging ? "Connected, battery {0}%, charging" : "Connected, battery {0}%", Battery.Percent));
    string OfflineStatus => LastSeenMs is { } ms && ms <= (ulong)DateTimeOffset.MaxValue.ToUnixTimeMilliseconds()
        ? Tr("Last seen {0}", DateTimeOffset.FromUnixTimeMilliseconds((long)ms).LocalDateTime.ToString("g"))
        : Tr("Available on demand");
    public string SendLabel => Tr("Send to {0}", Name);
    public bool Ringing => Ring?.On == true;
    public bool CanRing => Receives.Contains("ring");
    public bool CanReceiveDraft => Receives.Contains("file") || Receives.Contains("text");
    public bool CanReceiveClipboard => Receives.Contains("clipboard") || Receives.Contains("clipboard_image");
    public string RingAction => Ringing ? Tr("Stop ringing") : Tr("Ring");
    public bool HasMedia => Media != null;
    public bool CanToggleMedia => Media?.CanToggle == true && Receives.Contains("media_control");
    public string MediaAction => Media?.Playing == true ? Tr("Pause") : Tr("Play");
    public string MediaTitle => Media == null ? ""
        : string.Join(" · ", new[] { Media.Title.Length > 0 ? Media.Title : Media.App, Media.Artist }.Where(s => s.Length > 0));
    public string Icon => Kind switch { "phone" => "\uE8EA", "tablet" => "\uE70A", "laptop" => "\uE7F8", _ => "\uE7F4" };
}

record Code(string Link, string? Id, int Width, string Modules);
record NoticeButton(string Id, string Title, bool Reply);
record Notice(string Id, [property: JsonPropertyName("app_id")] string AppId, string App, string Title, string Text,
    [property: JsonPropertyName("dismiss_id")] string? DismissId, NoticeButton[]? Buttons);
record Call(string Id, string Caller, string App, string Phase);
record Transfer(string Id, string Peer, string Name, bool Incoming, string Phase, string[] Names,
    int Count, string? Text, ulong Done, ulong Total, bool Direct, string[] Saved, string? Error, string? Link,
    ulong? BytesPerSecond, ulong? SecondsRemaining)
{
    public bool Finished => Phase is "done" or "failed" or "cancelled";
    public bool CanCopy => Incoming && Phase == "done" && Text != null;
    public bool CanReveal => Incoming && Phase == "done" && Saved.Length > 0;
    public double Percent => Total == 0 ? 0 : 100.0 * Done / Total;
    public string Title => Text != null ? Text[..Math.Min(120, Text.Length)].ReplaceLineEndings(" ")
        : Names.Length == 1 ? Names[0] : Tr("{0} files", Count);
    public string Status => Phase switch
    {
        "connecting" => Tr("Connecting to {0}", Name),
        "waiting" => Tr("Waiting for {0}", Name),
        "active" => Incoming ? Tr("Receiving from {0}", Name) : Tr("Sending to {0}", Name),
        "done" => Incoming ? Tr("Received from {0}", Name) : Tr("Sent to {0}", Name),
        "failed" => Tr("Transfer with {0} failed", Name),
        _ => Tr("Cancelled · {0}", Name),
    };
    public string Detail => Phase switch
    {
        "failed" => Error ?? Tr("Try again"),
        "active" => Progress(),
        "waiting" => Tr("Will resume automatically"),
        _ when CanReveal => string.Join(Environment.NewLine, Saved.Take(3)),
        _ => Text == null ? Size(Total) : Tr("Text"),
    };

    string Progress()
    {
        var progress = Tr("{0} of {1} · {2}", Size(Done), Size(Total), Direct ? Tr("Direct") : Tr("Via relay"));
        if (BytesPerSecond is not { } rate || SecondsRemaining is not { } seconds) return progress;
        var time = seconds < 3600 ? $"{seconds / 60}:{seconds % 60:00}"
            : $"{seconds / 3600}:{seconds / 60 % 60:00}:{seconds % 60:00}";
        return progress + " · " + Tr("{0}/s · {1} remaining", Size(rate), time);
    }

    static string Size(ulong bytes) => bytes switch
    {
        >= 1 << 30 => $"{bytes / (double)(1 << 30):0.##} GB",
        >= 1 << 20 => $"{bytes / (double)(1 << 20):0.##} MB",
        >= 1024 => $"{bytes / 1024.0:0.##} KB",
        _ => $"{bytes} B",
    };
}

sealed class Engine(Action<JsonElement> onEvent, Action<Exception>? reportCrash = null) : IDisposable
{
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    delegate void Callback(int id, IntPtr data, nuint size);

    [DllImport("selo_windows", CallingConvention = CallingConvention.Cdecl)]
    static extern void selo_run([MarshalAs(UnmanagedType.LPUTF8Str)] string options, Callback callback);

    [DllImport("selo_windows", CallingConvention = CallingConvention.Cdecl)]
    [return: MarshalAs(UnmanagedType.I1)]
    static extern bool selo_post(int id, [MarshalAs(UnmanagedType.LPUTF8Str)] string? body);

    readonly ConcurrentDictionary<int, TaskCompletionSource<JsonElement>> pending = new();
    int serial;
    Task? worker;

    public void Start(string data, string downloads, string name, string kind, bool local = false)
    {
        var options = JsonSerializer.Serialize(new { data, downloads, name, kind, local });
        worker = Task.Factory.StartNew(() =>
        {
            try { selo_run(options, Receive); }
            catch (Exception e) { Fatal(e); }
            finally
            {
                foreach (var reply in pending.Values) reply.TrySetCanceled();
            }
        }, TaskCreationOptions.LongRunning);
    }

    void Fatal(Exception error)
    {
        reportCrash?.Invoke(error);
        onEvent(JsonSerializer.SerializeToElement(new { @event = "fatal", message = error.Message }));
    }

    void Receive(int id, IntPtr data, nuint size)
    {
        try
        {
            var message = JsonSerializer.Deserialize<JsonElement>(Marshal.PtrToStringUTF8(data, checked((int)size))!);
            if (id == 0) onEvent(message);
            else if (pending.TryRemove(id, out var reply))
            {
                if (message.TryGetProperty("error", out var error))
                    reply.TrySetException(new InvalidOperationException(error.GetString()));
                else reply.TrySetResult(message.GetProperty("value"));
            }
        }
        catch (Exception e) { Fatal(e); } // Never unwind across the native callback.
    }

    public Task<JsonElement> Request(object command)
    {
        var id = Interlocked.Increment(ref serial);
        var source = new TaskCompletionSource<JsonElement>(TaskCreationOptions.RunContinuationsAsynchronously);
        pending[id] = source;
        if (!selo_post(id, JsonSerializer.Serialize(command, JsonSerializerOptions.Web)))
        {
            pending.TryRemove(id, out _);
            source.TrySetException(new InvalidOperationException(Tr("Selo is not running")));
        }
        return source.Task;
    }

    public void Dispose()
    {
        if (worker == null || worker.IsCompleted) return;
        selo_post(0, null);
        worker.Wait(TimeSpan.FromSeconds(5));
    }
}
