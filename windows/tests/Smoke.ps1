# Run on a clean Windows CI runner, with an empty user profile.
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Expand-Archive dist/selo-windows-x86_64.zip -DestinationPath target/windows-smoke -Force
$app = Start-Process target/windows-smoke/Selo.exe -PassThru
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
