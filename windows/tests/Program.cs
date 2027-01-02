// Two processes exercise the same native entry points and JSON used by WPF.
// Only the invitation links and a test handshake go through stdio.
using System.Diagnostics;
using System.Text.Json;
using System.Threading.Channels;
using Selo;

var child = args.Length != 0;
var json = JsonSerializerOptions.Web;
if (!child)
{
    CrashReportTest.Check();
    var offline = JsonSerializer.Deserialize<Peer>("""{"connected":false,"lastSeenMs":1735823100000}""", json)!;
    var seen = DateTimeOffset.FromUnixTimeMilliseconds(1735823100000).LocalDateTime;
    Check(offline.Status == $"Last seen {seen:g}", "Last seen should use local date and time");
    Check((offline with { Connected = true }).Status == "Connected", "Connected device showing last seen");
    Check((offline with { LastSeenMs = null }).Status == "Available on demand", "Missing last seen");
    Check((offline with { LastSeenMs = ulong.MaxValue }).Status == "Available on demand", "Invalid last seen");

    var active = JsonSerializer.Deserialize<Transfer>("""
        {"phase":"active","done":1024,"total":67584,"direct":true,"bytesPerSecond":1024,"secondsRemaining":65}
        """, json)!;
    const string progress = "1 KB of 66 KB · Direct";
    Check(active.Detail == progress + " · 1 KB/s · 1:05 remaining", "Transfer speed and minutes");
    Check((active with { SecondsRemaining = 90061 }).Detail.EndsWith("25:01:01 remaining"), "Transfer over a day");
    Check((active with { BytesPerSecond = null }).Detail == progress, "Missing transfer speed");
    Check((active with { SecondsRemaining = null }).Detail == progress, "Missing transfer estimate");
    Check((active with { Phase = "waiting" }).Detail == "Will resume automatically", "Stale speed while waiting");
}
var root = child ? args[0] : Directory.CreateTempSubdirectory("selo-bridge-").FullName;
var dir = Path.Combine(root, child ? "phone" : "pc");
var events = Channel.CreateUnbounded<JsonElement>();
using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(45));
using var engine = new Engine(data => events.Writer.TryWrite(data));
engine.Start(Path.Combine(dir, "data"), Path.Combine(dir, "in"), child ? "Phone" : "PC", child ? "phone" : "desktop", true);
var token = timeout.Token;

static void Check(bool ok, string message)
{
    if (!ok) throw new Exception(message);
}

async Task<JsonElement> Expect(string kind, Func<JsonElement, bool>? match = null)
{
    while (true)
    {
        var data = await events.Reader.ReadAsync(token);
        var name = data.GetProperty("event").GetString();
        if (name == "fatal") throw new Exception(data.GetProperty("message").GetString());
        if (name == kind && (match == null || match(data))) return data;
    }
}

async Task<Transfer> Received()
{
    var e = await Expect("transfer", e =>
    {
        var t = e.GetProperty("transfer").Deserialize<Transfer>(json)!;
        Check(t.Phase != "failed", t.Error ?? "Transfer failed");
        return t.Incoming && t.Phase == "done";
    });
    return e.GetProperty("transfer").Deserialize<Transfer>(json)!;
}

async Task<Code> MakeCode(string op)
{
    var code = (await engine.Request(new { op })).Deserialize<Code>(json)!;
    Check(code.Width >= 21 && code.Modules.Length == code.Width * code.Width, "Invalid QR size");
    return code;
}

async Task<Peer> Paired()
{
    var message = await Expect("peers", m => m.GetProperty("peers").GetArrayLength() == 1);
    return message.GetProperty("peers")[0].Deserialize<Peer>(json)!;
}

var state = await Expect("state");
if (!child) Check((await engine.Request(new { op = "canRestart" })).GetBoolean(), "New client should be idle");
if (child)
{
    if (args.Length == 2)
    {
        var saved = state.GetProperty("peers")[0].Deserialize<Peer>(json)!;
        Check(saved.Name == "PC" && !saved.Share.Calls, "Lost peer preferences at restart");
        await engine.Request(new { op = "probe" });
        var queued = await Received();
        Check(queued.Text == "https://example.com/👋" && queued.Link == "https://example.com/%F0%9F%91%8B", "Queued link not delivered");
        return;
    }
    var code = await MakeCode("receive");
    Console.WriteLine(code.Link);
    var incoming = await Received();
    Check(incoming.CanCopy && incoming.Id == code.Id && incoming.Text == "https://example.com/guest", "One-time text");
    Check(incoming.Link == null, "A guest must not open links");
    var link = await Console.In.ReadLineAsync(token);
    await engine.Request(new { op = "pair", link });
    var pc = await Paired();
    Check(pc.Name == "PC", "Pairing failed");
    await engine.Request(new { op = "battery", battery = new Battery(42, true) });
    await engine.Request(new { op = "media", media = new Media("video", "Browser", "A video", "", true, 1000, 60000, 1, true, false, false, true) });
    await engine.Request(new { op = "probe" });
    var press = (await Expect("mediaControl")).GetProperty("control");
    Check(press.GetProperty("player").GetString() == "video" && press.GetProperty("action").GetString() == "pause", "Media button");
    var clip = await Expect("clipboard");
    Check(clip.GetProperty("text").GetString() == "pc copy", "Automatic clipboard");
    await engine.Request(new { op = "clipboard", text = "phone copy", manual = true, peer = pc.Id });
    var clipImage = await Expect("clipboardImage");
    Check(clipImage.GetProperty("mime").GetString() == "image/png"
        && File.ReadAllBytes(clipImage.GetProperty("path").GetString()!).SequenceEqual(new byte[] { 0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3 }),
        "Automatic clipboard image");
    var jpgPath = Path.Combine(dir, "phone.jpg");
    File.WriteAllBytes(jpgPath, [0xFF, 0xD8, 0xFF, 0xE0, 4, 5, 6]);
    await engine.Request(new { op = "clipboardImage", path = jpgPath, manual = true, peer = pc.Id });
    var folder = Path.Combine(dir, "Photos");
    Directory.CreateDirectory(folder);
    File.WriteAllText(Path.Combine(folder, "file ١.txt"), "contents");
    await engine.Request(new { op = "features", peer = pc.Id, features = new Features(true, true, false, true) });
    await engine.Request(new { op = "send", peers = new[] { pc.Id }, paths = new[] { folder } });
    await Expect("transfer", e => e.GetProperty("transfer").GetProperty("phase").GetString() == "done");
    return;
}

Process Child(bool restart)
{
    var options = new ProcessStartInfo(Environment.ProcessPath!) { RedirectStandardInput = true, RedirectStandardOutput = true };
    options.ArgumentList.Add(root);
    if (restart) options.ArgumentList.Add("restart");
    return Process.Start(options)!;
}

try
{
    using var phone = Child(false);
    var link = await phone.StandardOutput.ReadLineAsync(token);
    Check(link?.StartsWith("selo://receive/") == true, "Expected one-time link");
    await engine.Request(new { op = "send", link, peers = Array.Empty<string>(), paths = Array.Empty<string>(), text = "https://example.com/guest" });
    await Expect("transfer", e => e.GetProperty("transfer").GetProperty("phase").GetString() == "done");
    var pair = await MakeCode("pairCode");
    await phone.StandardInput.WriteLineAsync(pair.Link);
    var peer = await Paired();
    Check(peer.Kind == "phone" && peer.Share.Clipboard && peer.Receives.Contains("clipboard_image"), "Missing phone features");
    var reader = peer with { Receives = ["example.reading-progress.v1"], Ring = new RingStatus(true, false, "") };
    Check(!reader.CanReceiveDraft && !reader.CanReceiveClipboard && !reader.CanRing, "Undeclared actions available");
    var images = reader with { Receives = ["clipboard_image"] };
    Check(images.CanReceiveClipboard && !images.CanReceiveDraft, "Image-only clipboard unavailable");
    await Expect("peers", m => m.GetProperty("peers")[0].Deserialize<Peer>(json)! is
        { Status: "Connected, battery 42%, charging", MediaTitle: "A video", CanToggleMedia: true, MediaAction: "Pause" });
    await engine.Request(new { op = "controlMedia", peer = peer.Id, action = "pause" });
    await engine.Request(new { op = "clipboard", text = "pc copy", manual = false });
    var clip = await Expect("clipboard");
    Check(clip.GetProperty("text").GetString() == "phone copy", "Explicit clipboard");
    var pngPath = Path.Combine(dir, "pc.png");
    File.WriteAllBytes(pngPath, [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3]);
    await engine.Request(new { op = "clipboardImage", path = pngPath, manual = false });
    var clipImage = await Expect("clipboardImage");
    Check(clipImage.GetProperty("mime").GetString() == "image/jpeg"
        && File.ReadAllBytes(clipImage.GetProperty("path").GetString()!).SequenceEqual(new byte[] { 0xFF, 0xD8, 0xFF, 0xE0, 4, 5, 6 }),
        "Explicit clipboard image");
    var file = await Received();
    Check(file.CanReveal && file.Count == 1 && File.ReadAllText(Path.Combine(file.Saved.Single(), "file ١.txt")) == "contents", "Received folder");
    await phone.WaitForExitAsync(token);
    Check(phone.ExitCode == 0, "Phone failed");
    await engine.Request(new { op = "send", peers = new[] { peer.Id }, paths = Array.Empty<string>(), text = "https://example.com/👋" });
    using var again = Child(true);
    await again.WaitForExitAsync(token);
    Check(again.ExitCode == 0, "Restart failed");
    Check((await engine.Request(new { op = "leave", anyway = true })).GetBoolean(), "Leaving");
    await Expect("peers", m => m.GetProperty("peers").GetArrayLength() == 0);
    Console.WriteLine("One-time transfer, pairing, clipboard, folders, restart, queue and removal passed.");
}
finally
{
    engine.Dispose();
    Directory.Delete(root, true);
}
