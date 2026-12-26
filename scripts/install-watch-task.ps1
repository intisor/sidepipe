param(
    [string]$ExePath = (Join-Path $PSScriptRoot "..\target\release\sidepiped.exe"),
    [int]$IntervalSec = 300,
    [string]$TaskName = "SidepipeWatch"
)

$ErrorActionPreference = "Stop"
if (-not (Test-Path $ExePath)) {
    throw "sidepiped binary not found at $ExePath"
}

$user = if ($env:USERDOMAIN) { "$env:USERDOMAIN\$env:USERNAME" } else { $env:USERNAME }
$action = New-ScheduledTaskAction -Execute $ExePath -Argument "watch --interval-sec $IntervalSec --inbox-only"
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $user
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable -ExecutionTimeLimit (New-TimeSpan -Hours 0)

Register-ScheduledTask -TaskName $TaskName -Action $action -Trigger $trigger -Settings $settings -Force | Out-Null
Write-Host "Registered Scheduled Task '$TaskName' -> $ExePath watch --interval-sec $IntervalSec --inbox-only (at logon for $user)"
