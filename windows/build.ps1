param([string]$Version, [switch]$Installer, [string]$TestLibrary)
$ErrorActionPreference = "Stop"
Push-Location "$PSScriptRoot/.."
try {
    if (!$Version) {
        $Version = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).packages |
            Where-Object name -eq 'selo-windows' | Select-Object -ExpandProperty version
    }
    if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw 'Expected a version like 1.2.3' }
    if ($TestLibrary) {
        # Use the runner's desktop runtime and the same DLL as the bridge tests.
        $stage = Join-Path $PWD "target/windows-smoke"
        if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
        $options = @("--no-self-contained", "-p:NativeLibrary=$TestLibrary")
    } else {
        cargo build --release --locked -p selo-windows
        if ($LASTEXITCODE) { throw "Could not build the Selo engine" }
        $stage = Join-Path ([System.IO.Path]::GetTempPath()) ("selo-" + [guid]::NewGuid())
        $options = @("--self-contained", "true")
    }
    dotnet publish windows/app -c Release -r win-x64 @options -p:DebugType=None "-p:Version=$Version" -o $stage
    if ($LASTEXITCODE) { throw "Could not build Selo for Windows" }
    Copy-Item LICENSE $stage
    New-Item -ItemType Directory -Force dist | Out-Null
    if (!$TestLibrary) {
        Compress-Archive "$stage/*" dist/selo-windows-x86_64.zip -Force
    }
    if ($Installer) {
        $compiler = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
        if (!(Test-Path $compiler)) { $compiler = (Get-Command ISCC.exe).Source }
        & $compiler /Qp "/DSeloVersion=$Version" "/DStage=$stage" windows/Selo.iss
        if ($LASTEXITCODE) { throw "Could not build the Selo installer" }
    }
} finally {
    if (!$TestLibrary -and $stage -and (Test-Path $stage)) { Remove-Item $stage -Recurse -Force }
    Pop-Location
}
