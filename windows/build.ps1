$ErrorActionPreference = "Stop"
Push-Location "$PSScriptRoot/.."
try {
    cargo build --release -p selo-windows
    if ($LASTEXITCODE) { throw "Could not build the Selo engine" }

    $stage = Join-Path ([System.IO.Path]::GetTempPath()) ("selo-" + [guid]::NewGuid())
    dotnet publish windows/app -c Release -r win-x64 --self-contained true -p:DebugType=None -o $stage
    if ($LASTEXITCODE) { throw "Could not build Selo for Windows" }
    Copy-Item LICENSE $stage
    New-Item -ItemType Directory -Force dist | Out-Null
    Compress-Archive "$stage/*" dist/selo-windows-x86_64.zip -Force
} finally {
    if ($stage -and (Test-Path $stage)) { Remove-Item $stage -Recurse -Force }
    Pop-Location
}
