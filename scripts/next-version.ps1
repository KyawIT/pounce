# Prints the version of the next release: the one in app/Cargo.toml if it is newer than the last release, otherwise the last
# release with its patch number raised.
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
$wanted = [version]((Select-String -Path app\Cargo.toml -Pattern '^version = "(\d+\.\d+\.\d+)"').Matches[0].Groups[1].Value)
$last = git tag --list 'v*' | Where-Object { $_ -match '^v\d+\.\d+\.\d+$' } | ForEach-Object { [version]$_.Substring(1) } | Sort-Object | Select-Object -Last 1
if (-not $last -or $wanted -gt $last) { "$wanted" } else { "$($last.Major).$($last.Minor).$($last.Build + 1)" }
