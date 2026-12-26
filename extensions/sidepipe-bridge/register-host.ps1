param(
    [Parameter(Mandatory = $true)]
    [string]$ExtensionId,
    [string]$ExePath = (Join-Path $PSScriptRoot "..\..\target\release\sidepiped.exe")
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path $ExePath)) {
    throw "sidepiped binary not found at $ExePath. Run 'cargo build --release --workspace' first."
}

$hostDir = Join-Path $env:LOCALAPPDATA "Sidepipe\native-host"
New-Item -ItemType Directory -Path $hostDir -Force | Out-Null

# Chrome/Edge/Brave pass the origin as argv[1]; wrap via tiny .cmd so we pass `native-host` subcommand.
$wrapperPath = Join-Path $hostDir "sidepipe-native-host.cmd"
"@echo off`r`n`"$ExePath`" native-host" | Set-Content -Path $wrapperPath -Encoding ASCII

$manifestPath = Join-Path $hostDir "com.sidepipe.bridge.json"
$manifest = @{
    name            = "com.sidepipe.bridge"
    description     = "Sidepipe local native messaging host"
    path            = $wrapperPath
    type            = "stdio"
    allowed_origins = @("chrome-extension://$ExtensionId/")
} | ConvertTo-Json -Depth 4
$manifest | Set-Content -Path $manifestPath -Encoding UTF8

$regKeys = @(
    "HKCU:\Software\Google\Chrome\NativeMessagingHosts\com.sidepipe.bridge",
    "HKCU:\Software\Microsoft\Edge\NativeMessagingHosts\com.sidepipe.bridge",
    "HKCU:\Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\com.sidepipe.bridge"
)

foreach ($key in $regKeys) {
    New-Item -Path $key -Force | Out-Null
    Set-ItemProperty -Path $key -Name "(Default)" -Value $manifestPath
    Write-Host "Registered: $key -> $manifestPath"
}

Write-Host "Done. Reload the Sidepipe Bridge extension to connect."
