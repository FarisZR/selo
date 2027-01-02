using System;
using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Text.Json;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using Microsoft.Win32;
using static Selo.Strings;

namespace Selo;

public partial class MainWindow : Window
{
    readonly Engine engine;
    readonly ClipboardSync clipboard;
    readonly ObservableCollection<Transfer> transfers = new();
    readonly Toasts toasts;
    readonly CallAudio audio;
    readonly Players players;
    Peer[] peers = [];
    Peer? sharing;
    CodeWindow? code;
    string[] files = [];
    bool sending;
    bool stopped;
    int clipboardSeq;
    public string DownloadDir { get; }

    internal MainWindow(Engine engine, string downloads, Action<string, string> balloon)
    {
        InitializeComponent();
        this.engine = engine;
        DownloadDir = downloads;
        Downloads.Text = Tr("Files arrive in {0}", downloads);
        TransferList.ItemsSource = transfers;
        NotificationList.ItemsSource = notices;
        Navigation.SelectedIndex = 0;
        SetupStartup.IsChecked = Startup.IsChecked = Desktop.Startup;
        Explorer.IsChecked = Desktop.Explorer;
        Mute.IsChecked = Desktop.Mute;
        if (App.ReportsAvailable)
        {
            CrashReporting.Visibility = Visibility.Visible;
            ShareCrashReports.IsChecked = Desktop.ShareCrashReports;
        }
        StartUpdates();
        audio = new CallAudio(Report);
        players = new Players(Dispatcher, media => Run(async () => await engine.Request(new { op = "media", media })));
        toasts = new Toasts(Dispatcher, BringToFront, Report, balloon);
        clipboard = new ClipboardSync(
            this,
            () => peers.Any(p => p.Share.Clipboard && p.Receives.Contains("clipboard_image")),
            payload => _ = SendAutomaticClipboard(payload),
            Report);
    }

    internal void BringToFront()
    {
        if (code != null) { code.Activate(); return; }
        Show();
        if (WindowState == WindowState.Minimized) WindowState = WindowState.Normal;
        Activate();
        if (Pages.IsEnabled) Refresh();
    }

    void ClosingWindow(object? sender, CancelEventArgs e)
    {
        if (!stopped) { e.Cancel = true; Hide(); }
    }

    internal void Stop()
    {
        stopped = true;
        updateTimer.Stop();
        checking?.Cancel();
        pending?.Dispose();
        clipboard.Stop();
        audio.Restore();
        players.Follow(false);
        toasts.Stop();
    }

    void Quit(object sender, RoutedEventArgs e) => Application.Current.Shutdown();
    internal void Resume() => Run(async () =>
    {
        await engine.Request(new { op = "resume" });
        await engine.Request(new { op = "battery", battery = Desktop.Battery() });
    });
    internal void SendBattery() => Run(async () =>
        await engine.Request(new { op = "battery", battery = Desktop.Battery() }));
    void Refresh(object? sender = null, RoutedEventArgs? e = null) =>
        Run(async () => await engine.Request(new { op = "probe" }));

    void Navigate(object sender, SelectionChangedEventArgs e)
    {
        var index = Navigation.SelectedIndex;
        if (index != -1) sharing = null;
        Heading.Text = index switch
        {
            0 => Tr("Devices"), 1 => Tr("One-time transfer"), 2 => Tr("Transfers"),
            3 => Tr("Phone"), 4 => Tr("Settings"), _ => sharing?.Name ?? Tr("Sharing"),
        };
        PairButton.Visibility = Devices.Visibility = Visible(index == 0);
        Compose.Visibility = Visible(index is 0 or 1);
        OneTime.Visibility = SendOnce.Visibility = Visible(index == 1);
        History.Visibility = Visible(index == 2);
        Phone.Visibility = Visible(index == 3);
        Settings.Visibility = Visible(index == 4);
        Sharing.Visibility = Visible(index == -1);
        Scroll.ScrollToTop();
    }

    static Visibility Visible(bool visible) => visible ? Visibility.Visible : Visibility.Collapsed;
    void Back(object sender, RoutedEventArgs e) => Navigation.SelectedIndex = 0;

    void Report(string text)
    {
        Message.Text = text;
        Banner.Visibility = Visibility.Visible;
    }
    void HideBanner(object sender, RoutedEventArgs e) => Banner.Visibility = Visibility.Collapsed;

    async void Run(Func<Task> work)
    {
        try { await work(); }
        catch (Exception error)
        {
            if (stopped) return;
            Report(error.Message);
            if (!IsVisible) toasts.Show("Selo", error.Message);
        }
    }

    internal void Update(JsonElement message)
    {
        if (stopped) return;
        T Get<T>(string key) => message.GetProperty(key).Deserialize<T>(JsonSerializerOptions.Web)!;
        switch (Get<string>("event"))
        {
            case "fatal":
                MessageBox.Show(Get<string>("message"), Tr("Selo could not start"), MessageBoxButton.OK, MessageBoxImage.Error);
                Application.Current.Shutdown(1);
                break;
            case "state":
                Pages.IsEnabled = true;
                Machine.Text = DeviceName.Text = Get<string>("name");
                Relay.Text = Get<string>("relay");
                SetPeers(Get<Peer[]>("peers"));
                ApplyFeatures(Get<Features>("features"));
                transfers.Clear();
                foreach (var t in Get<Transfer[]>("transfers")) ShowTransfer(t, false);
                NoHistory.Visibility = Visible(transfers.Count == 0);
                SendBattery();
                players.Follow(Get<bool>("mediaWanted"));
                if (IsVisible) Refresh();
                break;
            case "peers":
                SetPeers(Get<Peer[]>("peers"));
                players.Follow(Get<bool>("mediaWanted"));
                break;
            case "mediaControl":
                var press = message.GetProperty("control");
                players.Press(press.GetProperty("player").GetString()!, press.GetProperty("action").GetString()!,
                    press.TryGetProperty("position_ms", out var position) ? position.GetInt64() : 0);
                break;
            case "features": ApplyFeatures(Get<Features>("features")); break;
            case "paired":
                if (code is { Pairing: true }) code.Close();
                Report(Tr("Paired with {0}", Get<string>("name")));
                toasts.Show(Tr("Device paired"), Get<string>("name"));
                break;
            case "warning":
                Report(Get<string>("message"));
                toasts.Show(Tr("Selo connection"), Message.Text);
                break;
            case "transfer": ShowTransfer(Get<Transfer>("transfer"), true); break;
            case "clipboard":
                if (clipboard.Enabled && Allows(Get<string>("peer"), f => f.Clipboard))
                    Copy(Get<string>("text"));
                break;
            case "clipboardImage":
                if (clipboard.Enabled && Allows(Get<string>("peer"), f => f.Clipboard))
                    ReceiveClipboardImage(Get<string>("path"), Get<string>("mime"));
                break;
            case "notification":
                ReceiveNotification(Get<string>("peer"), Get<string>("name"), Get<Notice>("item"));
                break;
            case "dismissed": RemoveNotice(Get<string>("peer"), Get<string>("id")); break;
            case "call": ReceiveCall(Get<string>("peer"), Get<string>("name"), Get<Call>("item")); break;
        }
    }

    bool Allows(string id, Func<Features, bool> check) => peers.Any(p => p.Id == id && check(p.Share));

    void SetPeers(Peer[] list)
    {
        foreach (var item in list)
            if (!IsVisible && item.Ring is { } ring && ring != peers.FirstOrDefault(p => p.Id == item.Id)?.Ring)
                toasts.Show(item.Name, ring.Note, $"ring/{item.Id}");
        peers = list;
        DeviceList.ItemsSource = list;
        NoDevices.Visibility = Visible(list.Length == 0);
        AllButton.Visibility = Visible(list.Length > 1);
        SendHint.Visibility = Network.Visibility = Visible(list.Length > 0);
        if (list.FirstOrDefault(p => p.Id == sharing?.Id) is { } peer)
        {
            sharing = peer;
            LabelSharing();
        }
        else if (sharing != null) Navigation.SelectedIndex = 0;
        PrunePhoneEvents();
    }

    void ApplyFeatures(Features features)
    {
        AutoClipboard.IsChecked = clipboard.Enabled = features.Clipboard;
        Mirror.IsChecked = features.Notifications;
        Alerts.IsChecked = features.Calls;
        MediaControls.IsChecked = features.Media;
        PrunePhoneEvents();
    }

    void SaveFeatures(object sender, RoutedEventArgs e) => Run(async () =>
    {
        var features = new Features(AutoClipboard.IsChecked == true, Mirror.IsChecked == true, Alerts.IsChecked == true,
            MediaControls.IsChecked == true);
        ApplyFeatures(features);
        await engine.Request(new { op = "features", features });
    });

    void Rename(object sender, RoutedEventArgs e) => Run(async () =>
    {
        var name = await engine.Request(new { op = "name", name = DeviceName.Text });
        Machine.Text = DeviceName.Text = name.GetString();
        Report(Tr("Device name saved"));
    });

    void SaveRelay(object sender, RoutedEventArgs e) => Run(async () =>
    {
        var url = await engine.Request(new { op = "relay", url = Relay.Text });
        Relay.Text = url.GetString();
        Report(string.IsNullOrEmpty(Relay.Text) ? Tr("Using public relays") : Tr("Relay saved"));
    });

    void SaveStartup(object sender, RoutedEventArgs e) => Run(() =>
    {
        try { Desktop.Startup = ((CheckBox)sender).IsChecked == true; }
        finally { SetupStartup.IsChecked = Startup.IsChecked = Desktop.Startup; }
        return Task.CompletedTask;
    });
    void SaveExplorer(object sender, RoutedEventArgs e) => Run(() =>
    {
        try { Desktop.Explorer = Explorer.IsChecked == true; }
        finally { Explorer.IsChecked = Desktop.Explorer; }
        return Task.CompletedTask;
    });
    void SaveMute(object sender, RoutedEventArgs e) => Run(() =>
    {
        Desktop.Mute = Mute.IsChecked == true;
        UpdateAudio();
        return Task.CompletedTask;
    });

    void SaveCrashReports(object sender, RoutedEventArgs e) => Run(() =>
    {
        try { Desktop.ShareCrashReports = ShareCrashReports.IsChecked == true; }
        finally { ShareCrashReports.IsChecked = Desktop.ShareCrashReports; }
        return Task.CompletedTask;
    });

    void StartPairing(object sender, RoutedEventArgs e) => ShowCode(true);
    void StartReceiving(object sender, RoutedEventArgs e) => ShowCode(false);
    void ShowCode(bool pairing)
    {
        if (!Pages.IsEnabled || code != null) return;
        code = new CodeWindow(engine, pairing) { Owner = this };
        code.ShowDialog();
        code = null;
    }

    void DragFiles(object sender, DragEventArgs e)
    {
        if (!e.Data.GetDataPresent(DataFormats.FileDrop)) return;
        e.Effects = DragDropEffects.Copy;
        e.Handled = true;
    }

    void DropFiles(object sender, DragEventArgs e)
    {
        if (e.Data.GetData(DataFormats.FileDrop) is not string[] paths) return;
        AcceptFiles(paths);
        e.Handled = true;
    }

    internal void AcceptFiles(string[] paths)
    {
        var valid = paths.Where(p => File.Exists(p) || Directory.Exists(p)).ToArray();
        if (valid.Length == 0) return;
        if (Navigation.SelectedIndex != 1) Navigation.SelectedIndex = 0;
        SetFiles(files.Concat(valid).Distinct(StringComparer.OrdinalIgnoreCase).ToArray());
    }

    void SetFiles(string[] paths)
    {
        files = paths;
        Draft.IsEnabled = paths.Length == 0;
        Selection.Text = paths.Length == 0 ? Tr("Drop files here or enter text below.")
            : Tr("{0} selected", paths.Length) + " · " + string.Join(", ", paths.Take(5).Select(Path.GetFileName));
        Selection.ToolTip = paths.Length == 0 ? null : string.Join(Environment.NewLine, paths.Take(20));
    }

    void PickFiles(object? sender = null, RoutedEventArgs? e = null)
    {
        var dialog = new OpenFileDialog { Multiselect = true };
        if (dialog.ShowDialog(this) == true) AcceptFiles(dialog.FileNames);
    }

    void PickFolder(object sender, RoutedEventArgs e)
    {
        var dialog = new OpenFolderDialog { Multiselect = true };
        if (dialog.ShowDialog(this) == true) AcceptFiles(dialog.FolderNames);
    }

    void ResetDraft(object sender, RoutedEventArgs e) { SetFiles([]); Draft.Clear(); }
    void SendToDevice(object sender, RoutedEventArgs e) => Send([((Peer)((Button)sender).DataContext).Id]);
    void SendAll(object sender, RoutedEventArgs e) => Send(peers.Select(p => p.Id).ToArray());
    void SendOneTime(object sender, RoutedEventArgs e) => Send([], Destination.Text.Trim());

    void Send(string[] peers, string? link = null) => Run(async () =>
    {
        if (sending) return;
        if (link == "") { Report(Tr("Paste a one-time link first")); return; }
        if (link == null)
        {
            var content = files.Length == 0 && Draft.Text.Length > 0 ? "text" : "file";
            var targets = this.peers.Where(p => peers.Contains(p.Id) && p.Receives.Contains(content));
            peers = targets.Select(p => p.Id).ToArray();
            if (peers.Length == 0) { Report(Tr("Could not send")); return; }
        }
        if (files.Length == 0 && Draft.Text.Length == 0) PickFiles();
        if (files.Length == 0 && Draft.Text.Length == 0) return;
        string? text = files.Length == 0 ? Draft.Text : null;
        var paths = files;
        sending = true;
        try
        {
            await engine.Request(new { op = "send", peers, link, paths, text });
            if (files == paths) SetFiles([]);
            if (Draft.Text == text) Draft.Clear();
            if (link != null && Destination.Text.Trim() == link) Destination.Clear();
            Navigation.SelectedIndex = 2;
        }
        finally { sending = false; }
    });

    async Task SendAutomaticClipboard(ClipboardPayload payload)
    {
        if (payload.Text != null && peers.Any(p => p.Share.Clipboard && p.Receives.Contains("clipboard")))
        {
            try { await engine.Request(new { op = "clipboard", text = payload.Text, manual = false }); }
            catch (Exception error)
            {
                if (stopped) return;
                Report(error.Message);
                if (!IsVisible) toasts.Show("Selo", error.Message);
            }
        }
        if (payload.ImageBytes == null && payload.Bitmap == null) return;
        try
        {
            var path = await Task.Run(() =>
                ClipboardSync.WriteTempImage(payload.ImageBytes, payload.Bitmap, ClipboardSync.AutoImageLimit));
            if (path == null) return;
            try { await engine.Request(new { op = "clipboardImage", path, manual = false }); }
            finally { try { File.Delete(path); } catch { } }
        }
        catch { }
    }

    void ReceiveClipboardImage(string path, string mime)
    {
        var seq = ++clipboardSeq;
        _ = ApplyClipboardImage(path, mime, seq);
    }

    async Task ApplyClipboardImage(string path, string mime, int seq)
    {
        try
        {
            var image = await Task.Run(() => ClipboardSync.PrepareReceivedImage(path, mime));
            if (stopped || seq != clipboardSeq || image == null) return;
            await ClipboardSync.WriteImage(image);
        }
        catch (Exception error)
        {
            if (!stopped) Report(error.Message);
        }
    }
    void Ring(object sender, RoutedEventArgs e) => Run(async () =>
    {
        var peer = (Peer)((Button)sender).DataContext;
        await engine.Request(new { op = "ring", peer = peer.Id, on = !peer.Ringing });
    });

    void ToggleMedia(object sender, RoutedEventArgs e) => Run(async () =>
    {
        var peer = (Peer)((Button)sender).DataContext;
        await engine.Request(new { op = "controlMedia", peer = peer.Id, action = peer.Media?.Playing == true ? "pause" : "play" });
    });

    void SendClipboard(object sender, RoutedEventArgs e) => ShareClipboard(((Peer)((Button)sender).DataContext).Id);
    internal void ShareClipboard(string? peer = null) => Run(async () =>
    {
        var targetPeers = peer != null ? peers.Where(p => p.Id == peer).ToArray() : peers;
        var takesText = targetPeers.Any(p => p.Receives.Contains("clipboard"));
        var takesImages = targetPeers.Any(p => p.Receives.Contains("clipboard_image"));
        var payload = ClipboardSync.Read(true, true);
        if (payload == null)
            throw new InvalidOperationException(takesImages
                ? Tr("Copy text up to 256 KB or an image first")
                : Tr("Copy text up to 256 KB first"));
        var hasImage = payload.ImageBytes != null || payload.Bitmap != null;
        if (!takesText && !(hasImage && takesImages))
            throw new InvalidOperationException(Tr("Could not send clipboard"));
        if (payload.Text == null && hasImage && !takesImages)
        {
            var single = targetPeers.Length == 1 ? targetPeers[0] : null;
            throw new InvalidOperationException(single != null
                ? Tr("{0} doesn’t accept copied images right now", single.Name)
                : Tr("None of your devices can receive copied images right now"));
        }
        if (takesText && payload.Text != null)
            await engine.Request(new { op = "clipboard", text = payload.Text, peer, manual = true });
        if (hasImage && takesImages)
        {
            var path = await Task.Run(() =>
                ClipboardSync.WriteTempImage(payload.ImageBytes, payload.Bitmap, ClipboardSync.MaxImageLimit))
                ?? throw new InvalidOperationException(Tr("This image is too large for the clipboard. Send it as a file."));
            try { await engine.Request(new { op = "clipboardImage", path, peer, manual = true }); }
            finally { try { File.Delete(path); } catch { } }
        }
        Report(Tr("Clipboard sent"));
        if (!IsVisible) toasts.Show("Selo", Message.Text);
    });

    void ShowTransfer(Transfer item, bool live)
    {
        var previous = transfers.FirstOrDefault(t => t.Id == item.Id && t.Peer == item.Peer && t.Incoming == item.Incoming);
        if (previous != null) transfers[transfers.IndexOf(previous)] = item;
        else
        {
            while (transfers.Count >= 50 && transfers.LastOrDefault(t => t.Finished) is { } oldest)
                transfers.Remove(oldest);
            transfers.Insert(0, item);
        }
        NoHistory.Visibility = Visibility.Collapsed;
        if (item.Incoming && code?.TransferId == item.Id)
        {
            code.Close();
            Navigation.SelectedIndex = 2;
        }
        if (!live || previous?.Phase == item.Phase) return;
        // The engine only sets this for web addresses from paired devices.
        if (item.Link is { } link) Run(() =>
        {
            Process.Start(new ProcessStartInfo(link) { UseShellExecute = true });
            return Task.CompletedTask;
        });
        var key = $"transfer/{item.Peer}/{item.Id}";
        toasts.Hide(key);
        if (item.Phase is "done" or "failed" or "waiting")
            toasts.Show(item.Status, item.Error ?? item.Title, key, () =>
            {
                BringToFront();
                Navigation.SelectedIndex = 2;
                if (item.CanReveal) ShowInFolder(item);
            });
    }

    void ClearHistory(object sender, RoutedEventArgs e) => Run(async () =>
    {
        await engine.Request(new { op = "clear" });
        foreach (var item in transfers.Where(t => t.Finished).ToArray()) transfers.Remove(item);
        NoHistory.Visibility = Visible(transfers.Count == 0);
    });
    void Cancel(object sender, RoutedEventArgs e) => Run(async () =>
        await engine.Request(new { op = "cancel", id = ((Transfer)((Button)sender).DataContext).Id }));
    void CopyText(object sender, RoutedEventArgs e) => Copy(((Transfer)((Button)sender).DataContext).Text!);
    void Copy(string text)
    {
        clipboardSeq++;
        Run(() => { ClipboardSync.Write(text); return Task.CompletedTask; });
    }
    void Reveal(object sender, RoutedEventArgs e) => ShowInFolder((Transfer)((Button)sender).DataContext);
    void ShowInFolder(Transfer t) => Run(() =>
    {
        Process.Start("explorer.exe", $"/select,\"{t.Saved[0]}\"");
        return Task.CompletedTask;
    });
    void OpenDownloads(object sender, RoutedEventArgs e) => ShowDownloads();
    internal void ShowDownloads() => Run(() =>
    {
        Process.Start(new ProcessStartInfo(DownloadDir) { UseShellExecute = true });
        return Task.CompletedTask;
    });
}
