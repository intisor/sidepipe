# One-command per-user Windows installer for Sidepipe (daemon + Command Palette + Scheduled Task + Desktop shortcut)
param(
    [string]$SourceRepo = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path,
    [int]$IntervalSec = 300
)

$ErrorActionPreference = "Stop"
$binDir = Join-Path $env:LOCALAPPDATA "Sidepipe\bin"
New-Item -ItemType Directory -Path $binDir -Force | Out-Null

$daemonSrc = Join-Path $SourceRepo "target\staging\release\sidepiped.exe"
$uiSrc = Join-Path $SourceRepo "apps\sidepipe-ui\src-tauri\target\release\sidepipe-ui.exe"
if (-not (Test-Path $daemonSrc)) { throw "Missing $daemonSrc" }
if (-not (Test-Path $uiSrc)) { throw "Missing $uiSrc" }

Copy-Item $daemonSrc (Join-Path $binDir "sidepiped.exe") -Force
Copy-Item $uiSrc (Join-Path $binDir "sidepipe-ui.exe") -Force

$installedDaemon = Join-Path $binDir "sidepiped.exe"
$installedUi = Join-Path $binDir "sidepipe-ui.exe"

# Register watch task at logon
& (Join-Path $SourceRepo "scripts\install-watch-task.ps1") -ExePath $installedDaemon -IntervalSec $IntervalSec

# Create Desktop shortcut with Ctrl+Alt+S global hotkey
& (Join-Path $SourceRepo "scripts\create-palette-shortcut.ps1") -ExePath $installedUi -Hotkey "CTRL+ALT+S"

Write-Host "Installed Sidepipe to $binDir"
& $installedDaemon status
