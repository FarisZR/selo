using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Net.Http;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Threading;
using Microsoft.Win32;
using static Selo.Strings;

namespace Selo;

public partial class MainWindow
{
    const string SettingsKey = @"HKEY_CURRENT_USER\Software\Selo";
    static readonly Version Current = typeof(App).Assembly.GetName().Version!;
    static readonly string Setup = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        "Selo", "Updates", UpdateFeed.Installer);
    readonly DispatcherTimer updateTimer = new();
    CancellationTokenSource? checking;
    FileStream? pending;
    long nextCheck;
    bool installing;
    bool Automatic => AutoUpdate.IsChecked == true;

    void StartUpdates()
    {
        var installed = Registry.GetValue(SettingsKey, "InstalledExe", null) as string;
        var version = $"Selo {Current.ToString(3)}";
        if (!string.Equals(installed, Environment.ProcessPath, StringComparison.OrdinalIgnoreCase))
        {
            UpdateStatus.Text = Tr("{0} · Install Selo to get automatic updates.", version);
            AutoUpdate.Visibility = UpdateButton.Visibility = Visibility.Collapsed;
            return;
        }

        UpdateStatus.Text = version;
        AutoUpdate.IsChecked = Registry.GetValue(SettingsKey, "AutoUpdate", 1) is not 0;
        nextCheck = Registry.GetValue(SettingsKey, "NextCheck", 0L) as long? ?? 0;
        IsVisibleChanged += (_, _) => { if (pending != null) ScheduleUpdate(); };
        updateTimer.Tick += (_, _) =>
        {
            updateTimer.Stop();
            if (pending == null) CheckUpdates();
            else InstallUpdate(false);
        };
        ScheduleUpdate();
    }

    void ScheduleUpdate()
    {
        updateTimer.Stop();
        if (stopped || !Automatic || checking != null || installing || (pending != null && IsVisible)) return;
        var delay = nextCheck - DateTimeOffset.UtcNow.ToUnixTimeSeconds();
        updateTimer.Interval = pending != null ? TimeSpan.FromSeconds(30)
            : TimeSpan.FromSeconds(delay is > 0 and <= 86400 ? delay : 5);
        updateTimer.Start();
    }

    void SaveUpdates(object sender, RoutedEventArgs e) => Run(() =>
    {
        Registry.SetValue(SettingsKey, "AutoUpdate", Automatic ? 1 : 0);
        if (!Automatic) checking?.Cancel();
        ScheduleUpdate();
        return Task.CompletedTask;
    });

    void UpdateClicked(object sender, RoutedEventArgs e)
    {
        if (pending == null) CheckUpdates();
        else InstallUpdate(true);
    }

    async void CheckUpdates()
    {
        if (checking != null || stopped) return;
        updateTimer.Stop();
        UpdateButton.IsEnabled = false;
        using var cancel = new CancellationTokenSource(TimeSpan.FromMinutes(15));
        checking = cancel;
        nextCheck = DateTimeOffset.UtcNow.AddHours(1).ToUnixTimeSeconds();
        try
        {
            UpdateStatus.Text = Tr("Checking for updates…");
            using var http = new HttpClient { MaxResponseContentBufferSize = 65536, Timeout = TimeSpan.FromSeconds(30) };
            var client = new UpdateClient(http, UpdateFeed.Production);
            var release = await client.Check(Current, cancel.Token);
            if (release == null)
            {
                File.Delete(Setup);
                nextCheck = DateTimeOffset.UtcNow.AddDays(1).ToUnixTimeSeconds();
                Registry.SetValue(SettingsKey, "NextCheck", nextCheck, RegistryValueKind.QWord);
                UpdateStatus.Text = Tr("Selo {0} is up to date.", Current.ToString(3));
                return;
            }

            UpdateStatus.Text = Tr("Downloading Selo {0}…", release.Version);
            Directory.CreateDirectory(Path.GetDirectoryName(Setup)!);
            var installer = await client.Download(release, Setup, cancel.Token);
            if (stopped || cancel.IsCancellationRequested) { installer.Dispose(); return; }
            pending = installer;
            UpdateStatus.Text = Tr("Selo {0} is ready.", release.Version);
            UpdateButton.Content = Tr("Install and restart");
        }
        catch (OperationCanceledException) when (!Automatic && cancel.IsCancellationRequested)
        {
            UpdateStatus.Text = Tr("Update check cancelled.");
        }
        catch (Exception)
        {
            UpdateStatus.Text = Tr("Could not check or verify the update. Try again later.");
        }
        finally
        {
            checking = null;
            UpdateButton.IsEnabled = true;
            ScheduleUpdate();
        }
    }

    bool InUse => !Pages.IsEnabled || sending || code != null || calls.Count > 0 ||
        transfers.Any(t => t.Phase is "connecting" or "active") ||
        files.Length > 0 || Draft.Text.Length > 0 || Destination.Text.Length > 0;

    async void InstallUpdate(bool manual)
    {
        if (pending == null || stopped || installing) return;
        installing = true;
        UpdateButton.IsEnabled = false;
        updateTimer.Stop();
        try
        {
            var ready = !InUse && (await engine.Request(new { op = "canRestart" })).GetBoolean();
            if (stopped || (!manual && (IsVisible || !Automatic))) return;
            if (!ready || InUse)
            {
                if (manual) UpdateStatus.Text = Tr("Finish your transfer, draft or call before restarting.");
                return;
            }

            var mode = manual ? "window" : "tray";
            Process.Start(new ProcessStartInfo(pending.Name, $"/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /UPDATE={mode}")
            {
                UseShellExecute = false,
                WorkingDirectory = Path.GetDirectoryName(pending.Name)!,
            });
            Application.Current.Shutdown();
        }
        catch (Exception)
        {
            UpdateStatus.Text = Tr("Could not start the installer. Try again.");
        }
        finally
        {
            installing = false;
            UpdateButton.IsEnabled = true;
            ScheduleUpdate();
        }
    }
}
