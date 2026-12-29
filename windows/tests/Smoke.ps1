# Run on a clean Windows CI runner, with an empty user profile.
param([switch]$Check, [switch]$SkipInstaller)
$ErrorActionPreference = "Stop"
$env:SELO_DISABLE_CRASH_REPORTS = "1"
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
if (!$Check) { Expand-Archive dist/selo-windows-x86_64.zip -DestinationPath target/windows-smoke -Force }
function Test-SeloWindow($app) {
    # Get-Process can lose the exit code once the last Windows handle closes.
    $handle = $app.Handle
    Write-Host "Opening $($app.Path) (PID $($app.Id))"
    try {
        $condition = [System.Windows.Automation.PropertyCondition]::new(
            [System.Windows.Automation.AutomationElement]::AutomationIdProperty, "QuitSelo")
        $deadline = (Get-Date).AddSeconds(30)
        do {
            Start-Sleep -Milliseconds 250
            $app.Refresh()
            if ($app.HasExited) { throw "Selo quit unexpectedly" }
            if ($app.MainWindowHandle -eq 0) { continue }
            $root = [System.Windows.Automation.AutomationElement]::FromHandle($app.MainWindowHandle)
            $quit = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition)
            if ($quit) { break }
        } while ((Get-Date) -lt $deadline)
        if (!$quit) { throw "Selo did not open its main window" }
        $quit.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
        if (!$app.WaitForExit(30000)) { throw "Selo was still running 30 seconds after Quit" }
        if ($null -eq $app.ExitCode) { throw "Windows did not return a Selo exit code" }
        if ($app.ExitCode -ne 0) {
            Get-WinEvent -FilterHashtable @{ LogName = "Application"; ProviderName = ".NET Runtime" } -MaxEvents 2 -ErrorAction SilentlyContinue |
                Select-Object -ExpandProperty Message | Write-Host
            throw "Selo exited with $($app.ExitCode)"
        }
        Write-Host "Quit Selo exited cleanly"
    } finally {
        if (!$app.HasExited) { $app.Kill() }
    }
}

Test-SeloWindow ([System.Diagnostics.Process]::Start((Resolve-Path target/windows-smoke/Selo.exe).Path))
if ($SkipInstaller) { return }

$setup = "dist/selo-windows-x86_64-setup.exe"
function Invoke-SeloSetup($exe) {
    Write-Host "Running $exe"
    $process = Start-Process $exe "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART" -PassThru -Wait
    if ($process.ExitCode -ne 0) { throw "Installer exited with $($process.ExitCode)" }
}

Invoke-SeloSetup $setup
$installed = (Get-ItemProperty HKCU:\Software\Selo).InstalledExe
if (!(Test-Path $installed)) { throw "Missing installed app" }
# Keep the test offline. Reinstalling must preserve the user's preference and data.
Set-ItemProperty HKCU:\Software\Selo AutoUpdate 0 -Type DWord
$marker = "$env:LOCALAPPDATA\Selo\test-profile"
Set-Content $marker "preserve"
Write-Host "Installing the update and restarting in the tray"
$upgrade = [System.Diagnostics.Process]::Start((Resolve-Path $setup).Path, "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /UPDATE=tray")
if (!$upgrade.WaitForExit(120000)) { throw "Installer did not exit" }
if ($upgrade.ExitCode -ne 0) { throw "Update exited with $($upgrade.ExitCode)" }
if ((Get-ItemProperty HKCU:\Software\Selo).AutoUpdate -ne 0) { throw "Lost update preference" }
$deadline = (Get-Date).AddSeconds(15)
do {
    Start-Sleep -Milliseconds 250
    $tray = Get-Process Selo -ErrorAction SilentlyContinue | Where-Object Path -eq $installed
} until ($tray -or (Get-Date) -ge $deadline)
if (!$tray) { throw "Update did not restart Selo" }
# Starting Selo again must open the existing tray instance.
Start-Sleep -Seconds 2
Start-Process $installed
Test-SeloWindow $tray
Invoke-SeloSetup (Join-Path (Split-Path $installed) unins000.exe)
if ((Test-Path $installed) -or !(Test-Path $marker)) { throw "Uninstall did not preserve the profile" }
