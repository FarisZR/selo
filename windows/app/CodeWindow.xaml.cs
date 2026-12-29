using System;
using System.Text.Json;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using static Selo.Strings;

namespace Selo;

public partial class CodeWindow : Window
{
    readonly Engine engine;
    readonly DispatcherTimer expiry = new() { Interval = TimeSpan.FromMinutes(10) };
    internal bool Pairing { get; }
    internal string? TransferId { get; private set; }

    internal CodeWindow(Engine engine, bool pairing)
    {
        InitializeComponent();
        this.engine = engine;
        Pairing = pairing;
        Title = pairing ? Tr("Pair a device") : Tr("Receive once");
        Join.Visibility = pairing ? Visibility.Visible : Visibility.Collapsed;
        Instructions.Text = pairing
            ? Tr("Scan with Selo on a device you trust. It will join your network and can send files without asking.")
            : Tr("Anyone with this code can send one transfer. Keep this window open. The code expires in 10 minutes.");
        expiry.Tick += (_, _) => Close();
    }

    async void LoadCode(object sender, RoutedEventArgs e)
    {
        try
        {
            var reply = await engine.Request(new { op = Pairing ? "pairCode" : "receive" });
            var code = reply.Deserialize<Code>(JsonSerializerOptions.Web)!;
            TransferId = code.Id;
            if (!IsVisible)
            {
                if (TransferId != null) await engine.Request(new { op = "stopReceiving", id = TransferId });
                return;
            }
            var side = code.Width + 8;
            var pixels = new byte[side * side];
            Array.Fill(pixels, (byte)255);
            for (int i = 0; i < code.Modules.Length; i++)
                if (code.Modules[i] == '1') pixels[(4 + i / code.Width) * side + 4 + i % code.Width] = 0;
            Qr.Source = BitmapSource.Create(side, side, 96, 96, PixelFormats.Gray8, null, pixels, side);
            Link.Text = code.Link;
            CopyButton.IsEnabled = true;
            Status.Text = Tr("Closing this window disables the code.");
            if (!Pairing) expiry.Start();
        }
        catch (Exception ex) { Status.Text = ex.Message; }
    }

    void Copy(object sender, RoutedEventArgs e)
    {
        try { ClipboardSync.Write(Link.Text, secret: true); Status.Text = Tr("Link copied"); }
        catch (Exception ex) { Status.Text = ex.Message; }
    }

    async void Pair(object sender, RoutedEventArgs e)
    {
        PairButton.IsEnabled = false;
        CopyButton.IsEnabled = false;
        Qr.Visibility = Invite.Visibility = Visibility.Collapsed;
        Instructions.Text = Tr("Only pair devices you trust. Reopen this window to show a new code.");
        Status.Text = Tr("Pairing…");
        try
        {
            // Retire our invitation before waiting for another device to reply.
            await engine.Request(new { op = "stopPairing" });
            if (IsVisible) await engine.Request(new { op = "pair", link = Other.Text.Trim() });
        }
        catch (Exception ex) { Status.Text = ex.Message; }
        finally { PairButton.IsEnabled = true; }
    }

    async void Stop(object? sender, EventArgs e)
    {
        expiry.Stop();
        try
        {
            if (Pairing) await engine.Request(new { op = "stopPairing" });
            else if (TransferId != null) await engine.Request(new { op = "stopReceiving", id = TransferId });
        }
        catch (OperationCanceledException) { } // The process is exiting.
    }
}
