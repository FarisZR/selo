using System;
using System.Collections.Generic;
using System.Linq;
using System.Windows.Threading;
using CommunityToolkit.WinUI.Notifications;
using Windows.UI.Notifications;

namespace Selo;

sealed class Toasts
{
    record Entry(string Key, string Tag, Action Open, Action? Dismiss, Action? Mute);
    readonly Dictionary<string, Entry> shown = new();
    readonly Dispatcher dispatcher;
    readonly Action open;
    readonly Action<string> report;
    readonly Action<string, string> balloon;
    ToastNotifierCompat? notifier;

    public Toasts(Dispatcher dispatcher, Action open, Action<string> report, Action<string, string> balloon)
    {
        this.dispatcher = dispatcher;
        this.open = open;
        this.report = report;
        this.balloon = balloon;
        try
        {
            ToastNotificationManagerCompat.OnActivated += args => dispatcher.InvokeAsync(() => Activate(args.Argument));
            notifier = ToastNotificationManagerCompat.CreateToastNotifier();
        }
        catch (Exception) { report("Using system tray alerts. Manage phone notifications in Selo."); }
    }

    public void Show(string title, string body, string? key = null, Action? clicked = null,
        Action? dismiss = null, Action? mute = null)
    {
        if (notifier == null) { balloon(title, body); return; }
        var tag = Guid.NewGuid().ToString("N")[..16];
        key ??= tag;
        Hide(key);
        if (shown.Count >= 200) Hide(shown.Keys.First());
        var entry = new Entry(key, tag, clicked ?? open, dismiss, mute);
        try
        {
            // Keep remote IDs, notification contents and file paths out of activation arguments.
            var builder = new ToastContentBuilder().AddArgument("tag", tag).AddText(title).AddText(body);
            if (dismiss != null) builder.AddButton(new ToastButton().SetContent("Dismiss").AddArgument("action", "dismiss"));
            if (mute != null) builder.AddButton(new ToastButton().SetContent("Mute app here").AddArgument("action", "mute"));
            var toast = new ToastNotification(builder.GetToastContent().GetXml()) { Tag = tag };
            toast.Dismissed += (_, args) =>
            {
                if (args.Reason != ToastDismissalReason.UserCanceled) return;
                dispatcher.InvokeAsync(() =>
                {
                    if (shown.GetValueOrDefault(key) != entry) return;
                    shown.Remove(key);
                    entry.Dismiss?.Invoke();
                });
            };
            shown[key] = entry;
            notifier.Show(toast);
        }
        catch (Exception ex) { shown.Remove(key); report($"Could not show notification. {ex.Message}"); }
    }

    void Activate(string arguments)
    {
        var args = ToastArguments.Parse(arguments);
        if (!args.TryGetValue("tag", out string tag) ||
            shown.Values.FirstOrDefault(t => t.Tag == tag) is not { } entry) { open(); return; }
        Hide(entry.Key);
        args.TryGetValue("action", out string action);
        if (action == "dismiss") entry.Dismiss?.Invoke();
        else if (action == "mute") entry.Mute?.Invoke();
        else entry.Open();
    }

    public void Hide(string key)
    {
        if (!shown.Remove(key, out var entry)) return;
        try { ToastNotificationManagerCompat.History.Remove(entry.Tag); }
        catch (Exception ex) { report($"Could not clear notification. {ex.Message}"); }
    }

    public void Stop()
    {
        foreach (var key in shown.Keys.ToArray()) Hide(key);
    }
}
