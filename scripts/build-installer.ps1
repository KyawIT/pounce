# Builds dist\Pounce-Setup.exe. Needs Rust and NSIS 3 (https://nsis.sourceforge.io).
param([string]$Version = '0.1.0', [string]$MakeNsis)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
if (-not $MakeNsis) {
    $places = @((Get-Command makensis.exe -ErrorAction SilentlyContinue).Source, "${env:ProgramFiles(x86)}\NSIS\makensis.exe", "$env:ProgramFiles\NSIS\makensis.exe")
    $MakeNsis = $places | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
    if (-not $MakeNsis) { throw 'NSIS is not installed. Get it with: winget install NSIS.NSIS' }
}
$env:POUNCE_VERSION = $Version
cargo build --release --locked -p pounce -p pounce-content -p pounce-plugin -p pounce-index --bins
if ($LASTEXITCODE) { throw 'The build failed.' }
$bin = if ($env:CARGO_TARGET_DIR) { "$env:CARGO_TARGET_DIR\release" } else { "$PWD\target\release" }
New-Item -ItemType Directory -Force dist | Out-Null
& $MakeNsis /V2 /WX /INPUTCHARSET UTF8 "/DVERSION=$Version" "/DBIN=$bin" installer\pounce.nsi
if ($LASTEXITCODE) { throw 'The installer could not be built.' }
Get-FileHash dist\Pounce-Setup.exe
