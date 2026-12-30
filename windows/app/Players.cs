using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text.Json;
using System.Threading.Tasks;
using System.Windows.Threading;
using Windows.ApplicationModel;
using Windows.Media.Control;
using Session = Windows.Media.Control.GlobalSystemMediaTransportControlsSession;
using Status = Windows.Media.Control.GlobalSystemMediaTransportControlsSessionPlaybackStatus;

namespace Selo;

/// What other apps play, for devices that show it. Runs on the UI thread.
sealed class Players
{
    readonly Action<Media?> report;
    // A new track changes several things, one after the other.
    readonly DispatcherTimer settle;
    readonly List<Session> followed = [];
    GlobalSystemMediaTransportControlsSessionManager? manager;
    bool following;

    public Players(Dispatcher dispatcher, Action<Media?> report)
    {
        this.report = report;
        settle = new(TimeSpan.FromMilliseconds(150), DispatcherPriority.Normal, (_, _) => Update(), dispatcher);
        settle.Stop();
    }

    public async void Follow(bool wanted)
    {
        if (wanted == following) return;
        following = wanted;
        if (!wanted)
        {
            settle.Stop();
            if (manager != null) manager.SessionsChanged -= SessionsChanged;
            Watch([]);
            report(null);
            return;
        }
        try { manager ??= await GlobalSystemMediaTransportControlsSessionManager.RequestAsync(); }
        catch (Exception) { return; } // Some editions of Windows have no media features.
        if (!following) return;
        manager.SessionsChanged -= SessionsChanged;
        manager.SessionsChanged += SessionsChanged;
        Update();
    }

    public async void Press(string player, string action, long position)
    {
        try
        {
            if (Current() is not { } session || session.SourceAppUserModelId != player) return;
            await (action switch
            {
                "play" => session.TryPlayAsync(),
                "pause" => session.TryPauseAsync(),
                "next" => session.TrySkipNextAsync(),
                "previous" => session.TrySkipPreviousAsync(),
                "seek" => session.TryChangePlaybackPositionAsync(position * TimeSpan.TicksPerMillisecond),
                _ => Task.FromResult(false).AsAsyncOperation(),
            });
        }
        catch (Exception) { } // The player may have closed by now.
    }

    // Windows reports these on other threads.
    void Changed() => settle.Dispatcher.InvokeAsync(() => { if (following) settle.Start(); });
    void SessionsChanged(GlobalSystemMediaTransportControlsSessionManager sender, SessionsChangedEventArgs e) => Changed();
    void PlaybackChanged(Session sender, PlaybackInfoChangedEventArgs e) => Changed();
    void PropertiesChanged(Session sender, MediaPropertiesChangedEventArgs e) => Changed();
    void TimelineChanged(Session sender, TimelinePropertiesChangedEventArgs e) => Changed();

    void Watch(IEnumerable<Session> sessions)
    {
        foreach (var session in followed)
        {
            session.PlaybackInfoChanged -= PlaybackChanged;
            session.MediaPropertiesChanged -= PropertiesChanged;
            session.TimelinePropertiesChanged -= TimelineChanged;
        }
        followed.Clear();
        followed.AddRange(sessions);
        foreach (var session in followed)
        {
            session.PlaybackInfoChanged += PlaybackChanged;
            session.MediaPropertiesChanged += PropertiesChanged;
            session.TimelinePropertiesChanged += TimelineChanged;
        }
    }

    async void Update()
    {
        settle.Stop();
        Media? media = null;
        try
        {
            if (manager == null) return;
            Watch(manager.GetSessions());
            if (Current() is { } session) media = await Describe(session);
        }
        catch (Exception) { } // The player may have closed by now.
        if (following) report(media);
    }

    /// The one that plays, and the one that Windows would control if several do.
    Session? Current()
    {
        if (manager?.GetCurrentSession() is not { } current) return null;
        if (Is(current, Status.Playing)) return current;
        return manager.GetSessions().FirstOrDefault(s => Is(s, Status.Playing))
            ?? (Is(current, Status.Paused) ? current : null);
    }

    static bool Is(Session session, Status status) => session.GetPlaybackInfo()?.PlaybackStatus == status;

    static async Task<Media> Describe(Session session)
    {
        var properties = await session.TryGetMediaPropertiesAsync();
        var info = session.GetPlaybackInfo();
        var timeline = session.GetTimelineProperties();
        var playing = info.PlaybackStatus == Status.Playing;
        var rate = info.PlaybackRate ?? 1;
        var length = timeline.EndTime - timeline.StartTime;
        long? position = null;
        if (length > TimeSpan.Zero)
        {
            // It is from the last change, and has moved on since.
            var passed = playing ? (DateTimeOffset.Now - timeline.LastUpdatedTime) * rate : TimeSpan.Zero;
            var now = timeline.Position - timeline.StartTime + (passed < length ? passed : TimeSpan.Zero);
            position = (long)Math.Clamp(now.TotalMilliseconds, 0, length.TotalMilliseconds);
        }
        return new(session.SourceAppUserModelId, AppName(session.SourceAppUserModelId),
            properties?.Title ?? "", properties?.Artist ?? "", playing,
            position, position == null ? null : (long)length.TotalMilliseconds, rate,
            info.Controls.IsPlayPauseToggleEnabled
                || (playing ? info.Controls.IsPauseEnabled : info.Controls.IsPlayEnabled),
            info.Controls.IsNextEnabled, info.Controls.IsPreviousEnabled, info.Controls.IsPlaybackPositionEnabled);
    }

    /// Desktop programs only have the name of their file, such as "firefox.exe".
    static string AppName(string id)
    {
        try { return AppInfo.GetFromAppUserModelId(id).DisplayInfo.DisplayName; }
        catch (Exception) { return Path.GetFileNameWithoutExtension(id.Split('!').Last()); }
    }
}
