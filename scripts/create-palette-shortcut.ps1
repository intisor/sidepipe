param(
    [string]$ExePath = (Join-Path $PSScriptRoot "..\apps\sidepipe-ui\src-tauri\target\release\sidepipe-ui.exe"),
    [string]$Hotkey = "CTRL+ALT+S"
)

$ErrorActionPreference = "Stop"
if (-not (Test-Path $ExePath)) {
    throw "sidepipe-ui.exe not found at $ExePath"
}

$desktop = [Environment]::GetFolderPath("Desktop")
$lnkPath = Join-Path $desktop "Sidepipe Palette.lnk"
$ws = New-Object -ComObject WScript.Shell
$shortcut = $ws.CreateShortcut($lnkPath)
$shortcut.TargetPath = $ExePath
$shortcut.WorkingDirectory = Split-Path $ExePath -Parent
$shortcut.Hotkey = $Hotkey
$shortcut.Description = "Sidepipe Local Context Command Palette"
$shortcut.Save()

Write-Host "Created shortcut: $lnkPath (global hotkey: $Hotkey)"
