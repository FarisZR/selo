using System;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using Microsoft.Win32;
using BatteryChargeStatus = System.Windows.Forms.BatteryChargeStatus;
using static Selo.Strings;

namespace Selo;

static class Desktop
{
    const string Run = @"Software\Microsoft\Windows\CurrentVersion\Run";
    const string Settings = @"Software\Selo";
    static readonly string Shortcut = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.SendTo), "Selo.lnk");

    [DllImport("shell32.dll")]
    static extern int SHGetKnownFolderPath(in Guid folder, uint flags, IntPtr token,
        [MarshalAs(UnmanagedType.LPWStr)] out string path);

    public static string Downloads()
    {
        var downloads = new Guid("374DE290-123F-4565-9164-39C4925E467B");
        return SHGetKnownFolderPath(downloads, 0, IntPtr.Zero, out var path) == 0
            ? path : Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "Downloads");
    }

    /// Nothing without a battery, or if Windows cannot tell.
    public static Battery? Battery()
    {
        var power = System.Windows.Forms.SystemInformation.PowerStatus;
        var state = power.BatteryChargeStatus;
        if (state == BatteryChargeStatus.Unknown || state.HasFlag(BatteryChargeStatus.NoSystemBattery)) return null;
        return new((int)Math.Round(power.BatteryLifePercent * 100), state.HasFlag(BatteryChargeStatus.Charging));
    }

    public static bool Startup
    {
        get => Registry.GetValue(@"HKEY_CURRENT_USER\" + Run, "Selo", null) != null;
        set
        {
            using var key = Registry.CurrentUser.CreateSubKey(Run);
            if (value) key.SetValue("Selo", $"\"{Environment.ProcessPath}\" --tray");
            else key.DeleteValue("Selo", false);
        }
    }

    public static bool Mute
    {
        get => Registry.GetValue(@"HKEY_CURRENT_USER\" + Settings, "Mute", 1) is not 0;
        set => Registry.SetValue(@"HKEY_CURRENT_USER\" + Settings, "Mute", value ? 1 : 0);
    }

    public static bool ShareCrashReports
    {
        get => Registry.GetValue(@"HKEY_CURRENT_USER\" + Settings, "ShareCrashReports", 1) is not 0;
        set => Registry.SetValue(@"HKEY_CURRENT_USER\" + Settings, "ShareCrashReports", value ? 1 : 0);
    }

    public static bool Explorer
    {
        get => File.Exists(Shortcut);
        set
        {
            if (!value) { File.Delete(Shortcut); return; }
            dynamic shell = Activator.CreateInstance(Type.GetTypeFromProgID("WScript.Shell", true)!)!;
            dynamic link = shell.CreateShortcut(Shortcut);
            link.TargetPath = Environment.ProcessPath;
            link.Description = Tr("Send with Selo");
            link.Save();
        }
    }
}

sealed record ClipboardPayload(string? Text, byte[]? ImageBytes, BitmapSource? Bitmap);
sealed record PreparedImage(BitmapSource Bitmap, byte[] Png, byte[]? Jpeg);

sealed class ClipboardSync
{
    public const int AutoImageLimit = 16 * 1024 * 1024;
    public const int MaxImageLimit = 64 * 1024 * 1024;

    [DllImport("user32.dll", SetLastError = true)]
    static extern bool AddClipboardFormatListener(IntPtr window);
    [DllImport("user32.dll")]
    static extern bool RemoveClipboardFormatListener(IntPtr window);
    [DllImport("user32.dll")]
    static extern uint GetClipboardSequenceNumber();

    readonly HwndSource source;
    readonly Func<bool> wantsImages;
    readonly Action<ClipboardPayload> send;
    readonly Action<string> report;
    public bool Enabled { get; set; }

    public ClipboardSync(Window window, Func<bool> wantsImages, Action<ClipboardPayload> send, Action<string> report)
    {
        this.wantsImages = wantsImages;
        this.send = send;
        this.report = report;
        var handle = new WindowInteropHelper(window).EnsureHandle();
        source = HwndSource.FromHwnd(handle);
        source.AddHook(WindowMessage);
        if (!AddClipboardFormatListener(handle)) report(Tr("Could not watch the clipboard. You can still send it manually."));
    }

    public void Stop()
    {
        Enabled = false;
        if (!source.IsDisposed)
        {
            RemoveClipboardFormatListener(source.Handle);
            source.RemoveHook(WindowMessage);
        }
    }

    IntPtr WindowMessage(IntPtr window, int message, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        const int ClipboardUpdate = 0x031D;
        if (message == ClipboardUpdate && Enabled) _ = ReadChange(GetClipboardSequenceNumber());
        return IntPtr.Zero;
    }

    // The source may still hold the clipboard lock. A newer copy wins during retries.
    async Task ReadChange(uint sequence)
    {
        for (var retry = 0; retry < 5; retry++)
        {
            await Task.Delay(40);
            if (!Enabled || sequence != GetClipboardSequenceNumber()) return;
            try
            {
                var payload = Read(false, wantsImages());
                if (payload != null && sequence == GetClipboardSequenceNumber()) send(payload);
                return;
            }
            catch (ExternalException) { }
        }
    }

    public static bool IsImageAddress(string text)
    {
        var trimmed = text.Trim();
        return (trimmed.StartsWith("http://", StringComparison.Ordinal)
            || trimmed.StartsWith("https://", StringComparison.Ordinal)
            || trimmed.StartsWith("file://", StringComparison.Ordinal)
            || trimmed.StartsWith("data:", StringComparison.Ordinal))
            && !trimmed.Any(char.IsWhiteSpace);
    }

    static bool IsPng(byte[] bytes) =>
        bytes.Length >= 8
        && bytes[0] == 0x89 && bytes[1] == 0x50 && bytes[2] == 0x4E && bytes[3] == 0x47
        && bytes[4] == 0x0D && bytes[5] == 0x0A && bytes[6] == 0x1A && bytes[7] == 0x0A;

    static bool IsJpeg(byte[] bytes) =>
        bytes.Length >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF;

    static byte[]? ReadStream(IDataObject data, string format, int maxBytes)
    {
        if (!data.GetDataPresent(format, false)) return null;
        if (data.GetData(format, false) is not Stream stream) return null;
        if (stream.CanSeek) stream.Position = 0;
        using var buffer = new MemoryStream();
        var chunk = new byte[81920];
        int read;
        while ((read = stream.Read(chunk, 0, chunk.Length)) > 0)
        {
            buffer.Write(chunk, 0, read);
            if (buffer.Length > maxBytes) return buffer.ToArray();
        }
        return buffer.Length > 0 ? buffer.ToArray() : null;
    }

    public static ClipboardPayload? Read(bool manual, bool readImage)
    {
        var data = Clipboard.GetDataObject();
        if (data == null) return null;
        if (!manual)
        {
            foreach (var marker in new[] { "ExcludeClipboardContentFromMonitorProcessing", "Clipboard Viewer Ignore", "Selo.Local" })
                if (data.GetDataPresent(marker, false)) return null;
            // These two formats carry a DWORD. Only 1 explicitly permits sharing.
            foreach (var flag in new[] { "CanUploadToCloudClipboard", "CanIncludeInClipboardHistory" })
                if (data.GetDataPresent(flag, false) &&
                    (data.GetData(flag, false) is not MemoryStream stream ||
                     stream.Length != 4 || BitConverter.ToUInt32(stream.ToArray()) != 1)) return null;
        }
        string? rawText = data.GetDataPresent(DataFormats.UnicodeText)
            ? data.GetData(DataFormats.UnicodeText) as string
            : null;
        string? validText = null;
        if (!string.IsNullOrEmpty(rawText)
            && Encoding.UTF8.GetByteCount(rawText) <= 256 * 1024
            && (manual || !rawText.TrimStart().StartsWith("selo://", StringComparison.OrdinalIgnoreCase)))
        {
            validText = rawText;
        }

        byte[]? imageBytes = null;
        BitmapSource? bitmap = null;
        var allowImage = readImage
            && !data.GetDataPresent(DataFormats.FileDrop, false)
            && (string.IsNullOrWhiteSpace(rawText) || IsImageAddress(rawText));
        if (allowImage)
        {
            try
            {
                var limit = manual ? MaxImageLimit : AutoImageLimit;
                var png = ReadStream(data, "PNG", limit);
                if (png != null && IsPng(png))
                {
                    imageBytes = png;
                }
                else
                {
                    var jfif = ReadStream(data, "JFIF", limit);
                    if (jfif != null && IsJpeg(jfif))
                    {
                        imageBytes = jfif;
                    }
                    else if (Clipboard.ContainsImage())
                    {
                        // Copy on the STA thread and freeze so PNG encoding can run off the UI thread.
                        var source = Clipboard.GetImage();
                        if (source != null)
                        {
                            var copy = new WriteableBitmap(source);
                            copy.Freeze();
                            bitmap = copy;
                        }
                    }
                }
            }
            catch (ExternalException) when (validText != null) { }
        }

        if (validText == null && imageBytes == null && bitmap == null) return null;
        return new ClipboardPayload(validText, imageBytes, bitmap);
    }

    public static string? WriteTempImage(byte[]? rawBytes, BitmapSource? bitmap, int maxBytes)
    {
        var path = Path.Combine(Path.GetTempPath(), $"selo-clip-{Guid.NewGuid():N}.png");
        try
        {
            if (rawBytes != null)
            {
                if (rawBytes.Length > maxBytes) return null;
                if (IsJpeg(rawBytes)) path = Path.ChangeExtension(path, ".jpg");
                File.WriteAllBytes(path, rawBytes);
                return path;
            }
            if (bitmap == null) return null;
            var encoder = new PngBitmapEncoder();
            encoder.Frames.Add(BitmapFrame.Create(bitmap));
            using (var file = File.Create(path)) encoder.Save(file);
            if (new FileInfo(path).Length > maxBytes)
            {
                File.Delete(path);
                return null;
            }
            return path;
        }
        catch
        {
            try { File.Delete(path); } catch { }
            throw;
        }
    }

    public static PreparedImage? PrepareReceivedImage(string path, string mime)
    {
        if (!File.Exists(path)) return null;
        var raw = File.ReadAllBytes(path);
        using var stream = new MemoryStream(raw, writable: false);
        var decoder = BitmapDecoder.Create(stream, BitmapCreateOptions.PreservePixelFormat, BitmapCacheOption.OnLoad);
        if (decoder.Frames.Count == 0) return null;
        var frame = decoder.Frames[0];
        BitmapSource oriented = ApplyExifOrientation(frame, mime);
        if (oriented.CanFreeze && !oriented.IsFrozen) oriented.Freeze();
        byte[] png;
        byte[]? jpeg = null;
        if (mime == "image/jpeg")
        {
            jpeg = raw;
            var encoder = new PngBitmapEncoder();
            encoder.Frames.Add(BitmapFrame.Create(oriented));
            using var output = new MemoryStream();
            encoder.Save(output);
            png = output.ToArray();
        }
        else
        {
            png = raw;
        }
        return new PreparedImage(oriented, png, jpeg);
    }

    static BitmapSource ApplyExifOrientation(BitmapFrame frame, string mime)
    {
        if (mime != "image/jpeg") return frame;
        int orientation = 1;
        try
        {
            if (frame.Metadata is BitmapMetadata metadata && metadata.ContainsQuery("/app1/ifd/{ushort=274}")
                && metadata.GetQuery("/app1/ifd/{ushort=274}") is { } value)
            {
                orientation = Convert.ToInt32(value);
            }
        }
        catch { }

        Transform? transform = orientation switch
        {
            2 => new ScaleTransform(-1, 1),
            3 => new RotateTransform(180),
            4 => new ScaleTransform(1, -1),
            5 => new TransformGroup { Children = { new RotateTransform(90), new ScaleTransform(-1, 1) } },
            6 => new RotateTransform(90),
            7 => new TransformGroup { Children = { new RotateTransform(270), new ScaleTransform(-1, 1) } },
            8 => new RotateTransform(270),
            _ => null,
        };
        return transform == null ? frame : new TransformedBitmap(frame, transform);
    }

    public static void Write(string text, bool secret = false)
    {
        var data = new DataObject();
        data.SetText(text);
        data.SetData("Selo.Local", new MemoryStream([1]));
        if (secret) data.SetData("ExcludeClipboardContentFromMonitorProcessing", new MemoryStream([1]));
        Clipboard.SetDataObject(data, true);
    }

    public static async Task WriteImage(PreparedImage image)
    {
        for (var retry = 0; retry < 5; retry++)
        {
            try
            {
                var data = new DataObject();
                data.SetImage(image.Bitmap);
                data.SetData("PNG", new MemoryStream(image.Png, writable: false));
                if (image.Jpeg != null) data.SetData("JFIF", new MemoryStream(image.Jpeg, writable: false));
                data.SetData("Selo.Local", new MemoryStream([1]));
                Clipboard.SetDataObject(data, true);
                return;
            }
            catch (ExternalException) when (retry < 4)
            {
                await Task.Delay(40);
            }
        }
    }
}
