# Run on a clean Windows CI runner, with an empty user profile.
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Expand-Archive dist/selo-windows-x86_64.zip -DestinationPath target/windows-smoke -Force
function Test-SeloWindow($app) {
    try {
        $condition = [System.Windows.Automation.PropertyCondition]::new(
            [System.Windows.Automation.AutomationElement]::NameProperty, "Quit Selo")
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
        if (!$app.WaitForExit(15000) -or $app.ExitCode -ne 0) { throw "Selo did not shut down cleanly" }
    } finally {
        if (!$app.HasExited) { $app.Kill() }
    }
}

Test-SeloWindow (Start-Process target/windows-smoke/Selo.exe -PassThru)
$setup = "dist/selo-windows-x86_64-setup.exe"
function Invoke-SeloSetup($exe) {
    $process = Start-Process $exe "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART" -PassThru -Wait
    if ($process.ExitCode) { throw "Installer exited with $($process.ExitCode)" }
}

Invoke-SeloSetup $setup
$installed = (Get-ItemProperty HKCU:\Software\Selo).InstalledExe
if (!(Test-Path $installed)) { throw "Missing installed app" }
# Keep the test offline. Reinstalling must preserve the user's preference and data.
Set-ItemProperty HKCU:\Software\Selo AutoUpdate 0 -Type DWord
$marker = "$env:LOCALAPPDATA\Selo\test-profile"
Set-Content $marker "preserve"
$upgrade = Start-Process $setup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /UPDATE=tray" -PassThru
if (!$upgrade.WaitForExit(120000) -or $upgrade.ExitCode) { throw "Update failed" }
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
