param([string]$Version, [switch]$Installer)
$ErrorActionPreference = "Stop"
Push-Location "$PSScriptRoot/.."
try {
    if (!$Version) {
        $Version = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).packages |
            Where-Object name -eq 'selo-windows' | Select-Object -ExpandProperty version
    }
    if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw 'Expected a version like 1.2.3' }
    cargo build --release -p selo-windows
    if ($LASTEXITCODE) { throw "Could not build the Selo engine" }

    $stage = Join-Path ([System.IO.Path]::GetTempPath()) ("selo-" + [guid]::NewGuid())
    dotnet publish windows/app -c Release -r win-x64 --self-contained true -p:DebugType=None "-p:Version=$Version" -o $stage
    if ($LASTEXITCODE) { throw "Could not build Selo for Windows" }
    Copy-Item LICENSE $stage
    New-Item -ItemType Directory -Force dist | Out-Null
    Compress-Archive "$stage/*" dist/selo-windows-x86_64.zip -Force
    if ($Installer) {
        $compiler = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
        if (!(Test-Path $compiler)) { $compiler = (Get-Command ISCC.exe).Source }
        & $compiler /Qp "/DSeloVersion=$Version" "/DStage=$stage" windows/Selo.iss
        if ($LASTEXITCODE) { throw "Could not build the Selo installer" }
    }
} finally {
    if ($stage -and (Test-Path $stage)) { Remove-Item $stage -Recurse -Force }
    Pop-Location
}
