using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Interop;
using Microsoft.Win32;
using BatteryChargeStatus = System.Windows.Forms.BatteryChargeStatus;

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

    public static bool Explorer
    {
        get => File.Exists(Shortcut);
        set
        {
            if (!value) { File.Delete(Shortcut); return; }
            dynamic shell = Activator.CreateInstance(Type.GetTypeFromProgID("WScript.Shell", true)!)!;
            dynamic link = shell.CreateShortcut(Shortcut);
            link.TargetPath = Environment.ProcessPath;
            link.Description = "Send with Selo";
            link.Save();
        }
    }
}

sealed class ClipboardSync
{
    [DllImport("user32.dll", SetLastError = true)]
    static extern bool AddClipboardFormatListener(IntPtr window);
    [DllImport("user32.dll")]
    static extern bool RemoveClipboardFormatListener(IntPtr window);
    [DllImport("user32.dll")]
    static extern uint GetClipboardSequenceNumber();

    readonly HwndSource source;
    readonly Action<string> send;
    readonly Action<string> report;
    public bool Enabled { get; set; }

    public ClipboardSync(Window window, Action<string> send, Action<string> report)
    {
        this.send = send;
        this.report = report;
        var handle = new WindowInteropHelper(window).EnsureHandle();
        source = HwndSource.FromHwnd(handle);
        source.AddHook(WindowMessage);
        if (!AddClipboardFormatListener(handle)) report("Could not watch the clipboard. You can still send text manually.");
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
                var text = Read(false);
                if (text != null && sequence == GetClipboardSequenceNumber()) send(text);
                return;
            }
            catch (ExternalException) { }
        }
    }

    public static string? Read(bool manual)
    {
        var data = Clipboard.GetDataObject();
        if (data == null || !data.GetDataPresent(DataFormats.UnicodeText)) return null;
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
        if (data.GetData(DataFormats.UnicodeText) is not string text || string.IsNullOrEmpty(text)
            || Encoding.UTF8.GetByteCount(text) > 256 * 1024) return null;
        if (!manual && text.TrimStart().StartsWith("selo://", StringComparison.OrdinalIgnoreCase)) return null;
        return text;
    }

    public static void Write(string text, bool secret = false)
    {
        var data = new DataObject();
        data.SetText(text);
        data.SetData("Selo.Local", new MemoryStream([1]));
        if (secret) data.SetData("ExcludeClipboardContentFromMonitorProcessing", new MemoryStream([1]));
        Clipboard.SetDataObject(data, true);
    }
}
