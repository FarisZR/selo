using System;
using System.IO;
using System.IO.Pipes;
using System.Security.Principal;
using System.Text.Json;
using System.Threading.Tasks;
using System.Windows;
using Microsoft.Win32;
using Forms = System.Windows.Forms;
using static Selo.Strings;

namespace Selo;

public partial class App : Application
{
    static readonly string Pipe = "Selo-" + WindowsIdentity.GetCurrent().User;
    FileStream? instance;
    readonly System.Threading.Mutex running = new(false, "Selo.Desktop.Running");
    Engine? engine;
    Forms.NotifyIcon? tray;
    MainWindow? window;

    protected override void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);
        try
        {
            var data = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Selo");
            Directory.CreateDirectory(data);
            try { instance = File.Open(Path.Combine(data, "instance"), FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None); }
            catch (IOException)
            {
                using var pipe = new NamedPipeClientStream(".", Pipe, PipeDirection.Out, PipeOptions.CurrentUserOnly);
                pipe.Connect(4000);
                JsonSerializer.Serialize(pipe, e.Args);
                Shutdown();
                return;
            }

            engine = new Engine(message => Dispatcher.InvokeAsync(() => window!.Update(message)));
            window = new MainWindow(engine, Desktop.Downloads(), Balloon);
            MainWindow = window;
            var menu = new Forms.ContextMenuStrip();
            menu.Items.Add(Tr("Open Selo"), null, (_, _) => window.BringToFront());
            menu.Items.Add(Tr("Send clipboard"), null, (_, _) => window.ShareClipboard());
            menu.Items.Add(Tr("Open downloads"), null, (_, _) => window.ShowDownloads());
            menu.Items.Add(Tr("Quit Selo"), null, (_, _) => Shutdown());
            tray = new Forms.NotifyIcon
            {
                Text = "Selo",
                Icon = System.Drawing.Icon.ExtractAssociatedIcon(Environment.ProcessPath!),
                Visible = true,
                ContextMenuStrip = menu,
            };
            tray.MouseClick += (_, args) => { if (args.Button == Forms.MouseButtons.Left) window.BringToFront(); };
            tray.BalloonTipClicked += (_, _) => window.BringToFront();
            engine.Start(data, window.DownloadDir, Environment.MachineName, Desktop.Battery() != null ? "laptop" : "desktop");
            SystemEvents.PowerModeChanged += PowerChanged;
            Launch(e.Args);
            _ = Listen();
        }
        catch (Exception error)
        {
            MessageBox.Show(error.Message, Tr("Could not start Selo"), MessageBoxButton.OK, MessageBoxImage.Error);
            Shutdown(1);
        }
    }

    void Balloon(string title, string body) =>
        tray?.ShowBalloonTip(5000, title, string.IsNullOrWhiteSpace(body) ? Tr("Open Selo") : body, Forms.ToolTipIcon.None);

    void Launch(string[] args)
    {
        if (args is ["--tray"]) return;
        window!.BringToFront();
        window.AcceptFiles(args);
    }

    async Task Listen()
    {
        while (true)
        {
            try
            {
                using var pipe = new NamedPipeServerStream(Pipe, PipeDirection.In, 1, PipeTransmissionMode.Byte,
                    PipeOptions.CurrentUserOnly | PipeOptions.Asynchronous);
                await pipe.WaitForConnectionAsync();
                var args = await JsonSerializer.DeserializeAsync<string[]>(pipe);
                if (args != null) Launch(args);
            }
            catch (JsonException) { }
            catch (IOException) { await Task.Delay(300); }
        }
    }

    void PowerChanged(object sender, PowerModeChangedEventArgs e)
    {
        if (e.Mode == PowerModes.Resume) Dispatcher.InvokeAsync(() => window!.Resume());
        // Also comes every few percent, and whenever charging starts or stops.
        if (e.Mode == PowerModes.StatusChange) Dispatcher.InvokeAsync(() => window!.SendBattery());
    }

    protected override void OnExit(ExitEventArgs e)
    {
        SystemEvents.PowerModeChanged -= PowerChanged;
        tray?.Dispose();
        window?.Stop();
        engine?.Dispose();
        instance?.Dispose();
        running.Dispose();
        base.OnExit(e);
    }
}
