// Two processes exercise the same native entry points and JSON used by WPF.
// Only the invitation links and a test handshake go through stdio.
using System.Diagnostics;
using System.Text.Json;
using System.Threading.Channels;
using Selo;

var child = args.Length != 0;
var root = child ? args[0] : Directory.CreateTempSubdirectory("selo-bridge-").FullName;
var dir = Path.Combine(root, child ? "phone" : "pc");
var events = Channel.CreateUnbounded<JsonElement>();
using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(45));
using var engine = new Engine(data => events.Writer.TryWrite(data));
engine.Start(Path.Combine(dir, "data"), Path.Combine(dir, "in"), child ? "Phone" : "PC", child ? "phone" : "desktop", true);
var token = timeout.Token;
var json = JsonSerializerOptions.Web;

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
    await engine.Request(new { op = "probe" });
    var clip = await Expect("clipboard");
    Check(clip.GetProperty("text").GetString() == "pc copy", "Automatic clipboard");
    await engine.Request(new { op = "clipboard", text = "phone copy", manual = true, peer = pc.Id });
    var folder = Path.Combine(dir, "Photos");
    Directory.CreateDirectory(folder);
    File.WriteAllText(Path.Combine(folder, "file ١.txt"), "contents");
    await engine.Request(new { op = "features", peer = pc.Id, features = new Features(true, true, false) });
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
    Check(peer.Kind == "phone" && peer.Share.Clipboard, "Missing phone features");
    await Expect("peers", m => m.GetProperty("peers")[0].Deserialize<Peer>(json)!.Status
        == "Connected · Battery 42%, charging");
    await engine.Request(new { op = "clipboard", text = "pc copy", manual = false });
    var clip = await Expect("clipboard");
    Check(clip.GetProperty("text").GetString() == "phone copy", "Explicit clipboard");
    var file = await Received();
    Check(file.CanReveal && file.Count == 1 && File.ReadAllText(Path.Combine(file.Saved.Single(), "file ١.txt")) == "contents", "Received folder");
    await phone.WaitForExitAsync(token);
    Check(phone.ExitCode == 0, "Phone failed");
    await engine.Request(new { op = "send", peers = new[] { peer.Id }, paths = Array.Empty<string>(), text = "https://example.com/👋" });
    using var again = Child(true);
    await again.WaitForExitAsync(token);
    Check(again.ExitCode == 0, "Restart failed");
    await engine.Request(new { op = "unpair", peer = peer.Id });
    await Expect("peers", m => m.GetProperty("peers").GetArrayLength() == 0);
    Console.WriteLine("One-time transfer, pairing, clipboard, folders, restart, queue and removal passed.");
}
finally
{
    engine.Dispose();
    Directory.Delete(root, true);
}
