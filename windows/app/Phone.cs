using System;
using System.Collections.Generic;
using System.Collections.ObjectModel;
using System.Linq;
using System.Text.Json;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Threading;
using static Selo.Strings;

namespace Selo;

record Mirrored(string Peer, string Name, Notice Item)
{
    public string Source => Item.App.Length == 0 ? Name : $"{Item.App} · {Name}";
    public string Key => $"notice/{Peer}/{Item.Id}";
}

public partial class MainWindow
{
    readonly ObservableCollection<Mirrored> notices = new();
    readonly Dictionary<(string Peer, string Id), (DispatcherTimer Timeout, TextBlock Label)> calls = new();

    void ShowSharing(object sender, RoutedEventArgs e)
    {
        sharing = (Peer)((Button)sender).DataContext;
        Navigation.SelectedIndex = -1;
        PeerClipboard.IsChecked = sharing.Share.Clipboard;
        PeerNotifications.IsChecked = sharing.Share.Notifications;
        PeerCalls.IsChecked = sharing.Share.Calls;
        PeerMedia.IsChecked = sharing.Share.Media;
        LabelSharing();
        Apps.Children.Clear();
        Run(LoadApps);
    }

    void LabelSharing()
    {
        if (sharing == null) return;
        foreach (var (check, label, content) in new[] { (PeerClipboard, Tr("Clipboard"), "clipboard"),
            (PeerNotifications, Tr("Notifications"), "notification"), (PeerCalls, Tr("Calls"), "call"),
            (PeerMedia, Tr("Media controls"), "media") })
            check.Content = (content == "clipboard" ? sharing.CanReceiveClipboard : sharing.Receives.Contains(content)) ? label
                : Tr("{0} · {1} doesn’t accept this right now", label, sharing.Name);
    }

    void SavePeer(object sender, RoutedEventArgs e) => Run(async () =>
    {
        var features = new Features(PeerClipboard.IsChecked == true, PeerNotifications.IsChecked == true, PeerCalls.IsChecked == true,
            PeerMedia.IsChecked == true);
        await engine.Request(new { op = "features", peer = sharing!.Id, features });
    });

    void Unpair(object sender, RoutedEventArgs e)
    {
        var device = sharing!;
        if (MessageBox.Show(this, Tr("Remove {0} from all your devices? Pending transfers with it will stop.", device.Name),
            Tr("Remove device"), MessageBoxButton.YesNo, MessageBoxImage.Warning, MessageBoxResult.No) == MessageBoxResult.Yes)
            Run(async () => await engine.Request(new { op = "unpair", peer = device.Id }));
    }

    void Leave(object sender, RoutedEventArgs e) => Run(async () =>
    {
        bool Confirm(string title, string text) => MessageBox.Show(this, text, title, MessageBoxButton.OKCancel,
            MessageBoxImage.Warning, MessageBoxResult.Cancel) == MessageBoxResult.OK;
        if (!Confirm(Tr("Leave network?"), Tr("All your devices will disconnect from this one, and waiting transfers will be cancelled. Received files stay. You can pair again any time.")))
            return;
        LeaveButton.IsEnabled = false;
        LeaveButton.Content = Tr("Telling your other devices…");
        try
        {
            async Task<bool> Ask(bool anyway) => (await engine.Request(new { op = "leave", anyway })).GetBoolean();
            if (!await Ask(false) && Confirm(Tr("Leave anyway"), Tr("None of your devices could be reached") + "\n\n"
                + Tr("They will keep listing this device until you remove it on one of them.")))
                await Ask(true);
        }
        finally
        {
            LeaveButton.IsEnabled = true;
            LeaveButton.Content = Tr("Leave network");
        }
    });

    void RefreshApps(object sender, RoutedEventArgs e) => Run(LoadApps);
    void AllowAll(object sender, RoutedEventArgs e) => SetApp(sharing!.Id, null, true);
    void BlockAll(object sender, RoutedEventArgs e) => SetApp(sharing!.Id, null, false);

    async Task LoadApps()
    {
        var peer = sharing?.Id;
        if (peer == null) return;
        var result = await engine.Request(new { op = "apps", peer });
        if (sharing?.Id != peer) return;
        Apps.Children.Clear();
        AppHint.Text = result.GetProperty("block_new").GetBoolean()
            ? Tr("New apps are blocked. Apps appear here as notifications arrive.")
            : Tr("New apps are allowed. Apps appear here as notifications arrive.");
        foreach (var app in result.GetProperty("apps").EnumerateObject().OrderBy(a => a.Value[0].GetString()))
        {
            var id = app.Name;
            var check = new CheckBox { Content = app.Value[0].GetString(), IsChecked = app.Value[1].GetBoolean(), ToolTip = id };
            check.Click += (_, _) => SetApp(peer, id, check.IsChecked == true);
            Apps.Children.Add(check);
        }
    }

    void SetApp(string peer, string? app, bool enabled) => Run(async () =>
    {
        await engine.Request(new { op = "app", peer, app, enabled });
        if (!enabled)
            foreach (var n in notices.Where(n => n.Peer == peer && (app == null || n.Item.AppId == app)).ToArray())
                RemoveNotice(peer, n.Item.Id);
        if (sharing?.Id == peer) await LoadApps();
    });

    void OpenPhone()
    {
        BringToFront();
        Navigation.SelectedIndex = 3;
    }

    void ReceiveNotification(string peer, string name, Notice item)
    {
        if (Mirror.IsChecked != true || !Allows(peer, f => f.Notifications)) return;
        RemoveNotice(peer, item.Id);
        if (notices.Count >= 100) RemoveNotice(notices[^1].Peer, notices[^1].Item.Id);
        var notice = new Mirrored(peer, name, item);
        notices.Insert(0, notice);
        UpdateNoticeCount();
        // Windows shows five buttons, and the last two are ours.
        var choices = (item.Buttons ?? []).Take(3).Select(b => new Toasts.Choice(b.Title,
            text => _ = Press(notice, b, text, Guid.NewGuid().ToString()), b.Reply)).ToArray();
        toasts.Show(item.Title.Length == 0 ? Tr("Notification") : item.Title,
            $"{notice.Source}\n{item.Text}", notice.Key, OpenPhone, () => Dismiss(notice),
            () => SetApp(peer, item.AppId, false), choices);
        if (sharing?.Id == peer) Run(LoadApps);
    }

    void RemoveNotice(string peer, string id)
    {
        if (notices.FirstOrDefault(n => n.Peer == peer && n.Item.Id == id) is not { } notice) return;
        notices.Remove(notice);
        toasts.Hide(notice.Key);
        UpdateNoticeCount();
    }

    void UpdateNoticeCount()
    {
        NoNotifications.Visibility = Visible(notices.Count == 0);
        PhoneTitle.Text = notices.Count == 0 ? Tr("Phone") : Tr("Phone ({0})", notices.Count);
    }

    void Dismiss(object sender, RoutedEventArgs e) => Dismiss((Mirrored)((Button)sender).DataContext);
    void Dismiss(Mirrored notice)
    {
        if (!notices.Contains(notice)) return;
        RemoveNotice(notice.Peer, notice.Item.Id);
        Run(async () => await engine.Request(new { op = "dismiss", peer = notice.Peer, id = notice.Item.DismissId ?? notice.Item.Id }));
    }

    async void PressButton(object sender, RoutedEventArgs e)
    {
        var button = (Button)sender;
        var choice = (NoticeButton)button.DataContext;
        var box = ((Panel)button.Parent).Children.OfType<TextBox>().Single();
        var text = choice.Reply ? box.Text : null;
        // Sending the same text again after a failure is the same reply, not a second one.
        var id = box.Tag is (string earlier, string sent) && sent == text ? earlier : Guid.NewGuid().ToString();
        box.Tag = (id, text);
        button.IsEnabled = false;
        if (await Press((Mirrored)button.Tag, choice, text, id))
        {
            box.Tag = null;
            if (box.Text == text) box.Clear();
        }
        button.IsEnabled = true;
    }

    /// Presses a button on the device that the notification came from, and says how that went.
    async Task<bool> Press(Mirrored notice, NoticeButton button, string? text, string id)
    {
        if (button.Reply && string.IsNullOrWhiteSpace(text)) return false;
        var title = notice.Item.Title.Length == 0 ? notice.Source : notice.Item.Title;
        var key = $"action/{id}";
        try
        {
            var notification = notice.Item.DismissId ?? notice.Item.Id;
            var request = engine.Request(new { op = "act", peer = notice.Peer,
                action = new { id, notification, button = button.Id, text } });
            if (await Task.WhenAny(request, Task.Delay(TimeSpan.FromSeconds(2))) != request)
                toasts.Show(Tr("Waiting for {0}", notice.Name), text ?? button.Title, key);
            await request;
            toasts.Hide(key);
            if (text != null) toasts.Show(Tr("Reply to {0} sent", title), text, key);
            return true;
        }
        catch (Exception error)
        {
            if (stopped) return false;
            Report(error.Message);
            var retry = new Toasts.Choice(Tr("Try again"), _ => { var again = Press(notice, button, text, id); });
            if (text == null) toasts.Show($"{title}: {button.Title}", error.Message, key, choices: retry);
            else toasts.Show(Tr("Reply to {0}", title), $"{error.Message}\n{text}", key,
                choices: [retry, new Toasts.Choice(Tr("Copy"), _ => Copy(text))]);
            return false;
        }
    }

    void MuteApp(object sender, RoutedEventArgs e)
    {
        var notice = (Mirrored)((Button)sender).DataContext;
        SetApp(notice.Peer, notice.Item.AppId, false);
    }

    void ReceiveCall(string peer, string name, Call call)
    {
        var key = (peer, call.Id);
        RemoveCall(key);
        if (call.Phase != "ended" && Alerts.IsChecked == true && Allows(peer, f => f.Calls))
        {
            var ringing = call.Phase == "ringing";
            var caller = string.IsNullOrWhiteSpace(call.Caller) ? Tr("Unknown caller") : call.Caller;
            var source = string.IsNullOrWhiteSpace(call.App) ? name : $"{call.App} · {name}";
            var title = ringing ? Tr("Incoming call") : Tr("Call in progress");
            var label = new TextBlock { Text = $"{title} · {caller}\n{source}", TextWrapping = TextWrapping.Wrap,
                Style = (Style)FindResource("Section") };
            CallList.Children.Add(label);
            // Restore audio even when a phone goes offline before it can report the end.
            var timer = new DispatcherTimer { Interval = ringing ? TimeSpan.FromSeconds(90) : TimeSpan.FromHours(2) };
            timer.Tick += (_, _) => { RemoveCall(key); UpdateAudio(); };
            timer.Start();
            calls[key] = (timer, label);
            if (ringing) toasts.Show(title, $"{caller} · {source}", $"call/{peer}/{call.Id}", OpenPhone);
        }
        UpdateAudio();
    }

    void RemoveCall((string Peer, string Id) key)
    {
        if (!calls.Remove(key, out var call)) return;
        call.Timeout.Stop();
        CallList.Children.Remove(call.Label);
        toasts.Hide($"call/{key.Peer}/{key.Id}");
    }

    void PrunePhoneEvents()
    {
        foreach (var n in notices.ToArray())
            if (Mirror.IsChecked != true || !Allows(n.Peer, f => f.Notifications)) RemoveNotice(n.Peer, n.Item.Id);
        foreach (var key in calls.Keys.ToArray())
            if (Alerts.IsChecked != true || !Allows(key.Peer, f => f.Calls)) RemoveCall(key);
        UpdateAudio();
    }

    void UpdateAudio()
    {
        if (calls.Count != 0 && Mute.IsChecked == true) audio.Mute();
        else audio.Restore();
    }
}
