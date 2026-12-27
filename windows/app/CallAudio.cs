using System;
using System.Collections.Generic;
using NAudio.CoreAudioApi;
using Windows.Media.Control;

namespace Selo;

sealed class CallAudio(Action<string> report)
{
    MMDevice? muted;
    List<GlobalSystemMediaTransportControlsSession>? paused;

    public async void Mute()
    {
        if (paused != null) return;
        var current = paused = new();
        try
        {
            using var devices = new MMDeviceEnumerator();
            var device = devices.GetDefaultAudioEndpoint(DataFlow.Render, Role.Multimedia);
            if (device.AudioEndpointVolume.Mute) device.Dispose();
            else
            {
                device.AudioEndpointVolume.Mute = true;
                muted = device;
            }
        }
        catch (Exception ex) { report($"Could not mute audio. {ex.Message}"); }

        try
        {
            var manager = await GlobalSystemMediaTransportControlsSessionManager.RequestAsync();
            foreach (var player in manager.GetSessions())
            {
                if (current != paused) return;
                var state = player.GetPlaybackInfo();
                if (state.PlaybackStatus != GlobalSystemMediaTransportControlsSessionPlaybackStatus.Playing ||
                    !state.Controls.IsPauseEnabled || !await player.TryPauseAsync()) continue;
                if (current == paused) current.Add(player);
                else await player.TryPlayAsync();
            }
        }
        catch (Exception ex) { report($"Could not pause media. {ex.Message}"); }
    }

    public async void Restore()
    {
        if (paused is not { } players) return;
        paused = null;
        if (muted != null)
        {
            try { muted.AudioEndpointVolume.Mute = false; }
            catch (Exception ex) { report($"Could not restore audio. {ex.Message}"); }
            finally { muted.Dispose(); muted = null; }
        }
        foreach (var player in players)
        {
            try
            {
                if (player.GetPlaybackInfo().PlaybackStatus == GlobalSystemMediaTransportControlsSessionPlaybackStatus.Paused)
                    await player.TryPlayAsync();
            }
            catch (Exception) { } // The player may have closed during the call.
        }
    }
}
