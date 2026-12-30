# Selo for Windows

On Windows 10 (version 2004 or later) or Windows 11 on x64, run
[the Selo installer](https://github.com/FarisZR/selo/releases/latest/download/selo-windows-x86_64-setup.exe).
It installs for your account and includes the .NET runtime. Windows may show an
unknown publisher warning on first install.

Selo checks GitHub once a day while running. It downloads updates and restarts
in the tray after transfers and calls finish. Close the window to let it
restart. Open **Settings → Updates** to check now or turn off automatic updates.
The [portable ZIP](https://github.com/FarisZR/selo/releases/latest/download/selo-windows-x86_64.zip) requires
manual updates. To switch from the ZIP, choose **Quit Selo** in the tray
before running the installer.

- Choose **Pair a device** and scan the QR code on your phone, or paste a
  pairing link. Use **One-time transfer** for a guest.
- Drop files or folders into the window, or enter text. Select a device to send.
  **Transfers** shows progress and where received files went. **Open downloads**
  opens your Windows Downloads folder.
- Open **Phone** for mirrored notifications and calls. Use **Sharing** beside
  each device to choose what to sync and which apps can notify you. **Settings**
  controls automatic clipboard sync, media controls, call muting and media pause.
- Closing the window leaves Selo in the system tray. Enable automatic startup
  and File Explorer’s **Send to → Selo** shortcut in **Settings**. Choose
  **Quit Selo** before uninstalling. Pairings, keys and queued transfers stay
  in `%LOCALAPPDATA%\Selo`.
- To stop sending [crash reports](https://getselo.app/privacy/#diagnostics)
  to Sentry, turn off **Share crash reports** in **Settings**. Set
  `SELO_DISABLE_CRASH_REPORTS=1` to disable reporting before first launch.

## Build from source

Install the .NET 10 SDK, stable Rust for x64 MSVC and the Visual Studio C++
build tools. Install Inno Setup 6 to build the installer, or omit `-Installer`
for the portable ZIP alone. Run in PowerShell from the repository root.

```powershell
./windows/build.ps1 -Installer
dotnet run --project windows/tests
dotnet run --project windows/sign -- dist 1.2.3 --test
```

The build writes the ZIP and installer to `dist`. The [Windows client](app)
uses WPF and the [Rust library](native) in the same process. The test
starts two clients with temporary profiles and local connections. On Linux,
run `cargo build -p selo-windows` followed by `dotnet run --project windows/tests`
to exercise the same bridge without a Windows desktop.

Run `dotnet run --project windows/sign -- --test` to check signed updates
without building an installer. [CI](../.github/workflows/native.yml) builds and tests
the self-contained installer and ZIP when packaging changes or when run
manually. Download both from the `selo-windows-x86_64` Actions artifact.
