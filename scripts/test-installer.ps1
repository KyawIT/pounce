# Installs dist\Pounce-Setup.exe, looks whether everything works, updates it while it runs, and removes it again.
# Meant for the clean PC of a workflow. Needs administrator rights and replaces a Pounce that is installed.
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
$folder = "$env:ProgramFiles\Pounce"
$ask = 'target\release\pounce-index.exe'

function Assert($Good, [string]$What) { if (-not $Good) { throw "Failed: $What" }; "ok: $What" }
function Setup([string]$Program) { (Start-Process $Program -ArgumentList '/S' -Wait -PassThru).ExitCode }
# waits for up to 60 s
function Wait-For([scriptblock]$Test) { foreach ($i in 1..60) { if (& $Test) { return $true }; Start-Sleep 1 }; $false }

if (Test-Path $folder) { throw 'Pounce is installed here already.' }

Assert ((Setup dist\Pounce-Setup.exe) -eq 0) 'installs'
Assert ((Get-Service PounceIndex).Status -eq 'Running') 'the index service runs'
Assert (Wait-For { (& $ask ask notepad.exe) -match 'notepad\.exe$' }) 'finds a file of Windows'
$name = "pounce-$(New-Guid).txt"
Set-Content "$env:PUBLIC\$name" 'test'
Assert (Wait-For { (& $ask ask $name) -match [regex]::Escape($name) }) 'finds a new file'
Remove-Item "$env:PUBLIC\$name"
Assert (Test-Path "$env:ProgramData\Microsoft\Windows\Start Menu\Programs\Pounce.lnk") 'is in the Start menu'
Assert ((Get-ItemProperty HKCU:\Software\Microsoft\Windows\CurrentVersion\Run).Pounce -eq "`"$folder\pounce.exe`"") 'starts with Windows'

Start-Process "$folder\pounce.exe"
Start-Sleep 5
Assert (Get-Process pounce) 'the search window runs'
Assert ((Setup dist\Pounce-Setup.exe) -eq 0) 'updates while it runs'
Assert ((Get-Service PounceIndex).Status -eq 'Running') 'the index service runs again'

Start-Process "$folder\pounce.exe"
Start-Sleep 5
[void](Setup "$folder\uninstall.exe") # goes on in a copy of itself
Assert (Wait-For { -not (Test-Path $folder) }) 'removes its folder'
Assert (-not (Test-Path "$env:ProgramData\Microsoft\Windows\Start Menu\Programs\Pounce.lnk")) 'leaves the Start menu'
Assert (-not (Get-Service PounceIndex -ErrorAction SilentlyContinue)) 'removes the index service'
Assert (-not (Get-Process pounce, pounce-content -ErrorAction SilentlyContinue)) 'ends the search window'
Assert (-not (Get-ItemProperty HKCU:\Software\Microsoft\Windows\CurrentVersion\Run).Pounce) 'no longer starts with Windows'
