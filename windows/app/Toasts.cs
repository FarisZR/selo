using System;
using System.Collections.Generic;
using System.Linq;
using System.Windows.Threading;
using CommunityToolkit.WinUI.Notifications;
using Windows.UI.Notifications;
using static Selo.Strings;

namespace Selo;

sealed class Toasts
{
    /// Gets the typed text if it is a reply.
    public record Choice(string Title, Action<string?> Run, bool Reply = false);

    record Entry(string Key, string Tag, Action Open, Action? Dismiss, Action? Mute, Choice[] Choices);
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
            ToastNotificationManagerCompat.OnActivated += args =>
            {
                var text = args.UserInput.TryGetValue("reply", out var typed) ? typed as string : null;
                dispatcher.InvokeAsync(() => Activate(args.Argument, text));
            };
            notifier = ToastNotificationManagerCompat.CreateToastNotifier();
        }
        catch (Exception) { report(Tr("Using system tray alerts. Manage phone notifications in Selo.")); }
    }

    public void Show(string title, string body, string? key = null, Action? clicked = null,
        Action? dismiss = null, Action? mute = null, params Choice[] choices)
    {
        if (notifier == null) { balloon(title, body); return; }
        var tag = Guid.NewGuid().ToString("N")[..16];
        key ??= tag;
        Hide(key);
        if (shown.Count >= 200) Hide(shown.Keys.First());
        var entry = new Entry(key, tag, clicked ?? open, dismiss, mute, choices);
        try
        {
            // Keep remote IDs, notification contents and file paths out of activation arguments.
            var builder = new ToastContentBuilder().AddArgument("tag", tag).AddText(title).AddText(body);
            var hasInput = false;
            for (var i = 0; i < choices.Length; i++)
            {
                var button = new ToastButton().SetContent(choices[i].Title).AddArgument("action", $"{i}");
                if (choices[i].Reply && !hasInput)
                {
                    hasInput = true;
                    builder.AddInputTextBox("reply");
                    button.SetTextBoxId("reply");
                }
                builder.AddButton(button);
            }
            if (dismiss != null) builder.AddButton(new ToastButton().SetContent(Tr("Dismiss")).AddArgument("action", "dismiss"));
            if (mute != null) builder.AddButton(new ToastButton().SetContent(Tr("Mute app here")).AddArgument("action", "mute"));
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
        catch (Exception ex) { shown.Remove(key); report(Tr("Could not show notification. {0}", ex.Message)); }
    }

    void Activate(string arguments, string? text)
    {
        var args = ToastArguments.Parse(arguments);
        if (!args.TryGetValue("tag", out string tag) ||
            shown.Values.FirstOrDefault(t => t.Tag == tag) is not { } entry) { open(); return; }
        Hide(entry.Key);
        args.TryGetValue("action", out string action);
        if (action == "dismiss") entry.Dismiss?.Invoke();
        else if (action == "mute") entry.Mute?.Invoke();
        else if (int.TryParse(action, out var choice) && choice >= 0 && choice < entry.Choices.Length)
            entry.Choices[choice].Run(text);
        else entry.Open();
    }

    public void Hide(string key)
    {
        if (!shown.Remove(key, out var entry)) return;
        try { ToastNotificationManagerCompat.History.Remove(entry.Tag); }
        catch (Exception ex) { report(Tr("Could not clear notification. {0}", ex.Message)); }
    }

    public void Stop()
    {
        foreach (var key in shown.Keys.ToArray()) Hide(key);
    }
}
