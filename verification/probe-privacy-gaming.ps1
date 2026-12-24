$ErrorActionPreference = 'Stop'
. "$(Split-Path -Parent $PSScriptRoot)\target\style-audit\hidden-lib.ps1"
$exe = "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe"
$entries = @(
    @{ Path = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo'; Name = 'Enabled' },
    @{ Path = 'HKCU:\Control Panel\International\User Profile'; Name = 'HttpAcceptLanguageOptOut' },
    @{ Path = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced'; Name = 'Start_TrackProgs' },
    @{ Path = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\GameDVR'; Name = 'AppCaptureEnabled' }
)
$saved = @{}
foreach ($entry in $entries) {
    if (-not (Test-Path $entry.Path)) { New-Item -Path $entry.Path -Force | Out-Null }
    $item = Get-ItemProperty -Path $entry.Path -Name $entry.Name -ErrorAction SilentlyContinue
    $had = $null -ne $item -and $item.PSObject.Properties.Name -contains $entry.Name
    $saved["$($entry.Path)|$($entry.Name)"] = [pscustomobject]@{ Path = $entry.Path; Name = $entry.Name; Had = $had; Value = if ($had) { [uint32]$item.($entry.Name) } else { 0 } }
}
function Read-Reg([string]$Path, [string]$Name) {
    $item = Get-ItemProperty -Path $Path -Name $Name -ErrorAction SilentlyContinue
    if ($null -eq $item -or $item.PSObject.Properties.Name -notcontains $Name) { return 'missing' }
    return [string]$item.$Name
}
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_HOST_MUTEX = 'Local\WinShellRS.HiddenPrivacyGaming'
$env:WIN_SHELL_SETTINGS_LOG = "$(Split-Path -Parent $PSScriptRoot)\target\privacy-gaming-settings.log"
Remove-Item -LiteralPath $env:WIN_SHELL_SETTINGS_LOG -ErrorAction SilentlyContinue
$proc = $null
try {
    $proc = Start-Hidden $exe '--settings privacy'
    $win = Wait-Desktop $proc.ProcessId 12000
    if ($null -eq $win) { throw 'privacy window not found' }
    Start-Sleep -Milliseconds 1300
    Write-Output ("PRIVACY_BEFORE ad={0} lang={1} track={2}" -f (Read-Reg $entries[0].Path $entries[0].Name), (Read-Reg $entries[1].Path $entries[1].Name), (Read-Reg $entries[2].Path $entries[2].Name))
    Click-Client $win 1179 165 180
    Click-Client $win 1179 241 180
    Click-Client $win 1179 318 180
    Start-Sleep -Milliseconds 500
    Shot 'privacy-after-toggles' $win | Out-Null
    Write-Output ("PRIVACY_AFTER ad={0} lang={1} track={2}" -f (Read-Reg $entries[0].Path $entries[0].Name), (Read-Reg $entries[1].Path $entries[1].Name), (Read-Reg $entries[2].Path $entries[2].Name))

    Stop-Hidden $proc
    $proc = Start-Hidden $exe '--settings gaming'
    $win = Wait-Desktop $proc.ProcessId 12000
    if ($null -eq $win) { throw 'gaming window not found' }
    Start-Sleep -Milliseconds 1300
    Write-Output ("GAMING_BEFORE capture={0}" -f (Read-Reg $entries[3].Path $entries[3].Name))
    Click-Client $win 1179 241 200
    Start-Sleep -Milliseconds 500
    Shot 'gaming-after-capture' $win | Out-Null
    Write-Output ("GAMING_AFTER capture={0}" -f (Read-Reg $entries[3].Path $entries[3].Name))

    Write-Output '--- settings log ---'
    Get-Content -LiteralPath $env:WIN_SHELL_SETTINGS_LOG -ErrorAction SilentlyContinue | Select-Object -Last 12
} finally {
    if ($null -ne $proc) { Stop-Hidden $proc }
    foreach ($key in $saved.Keys) {
        $entry = $saved[$key]
        if ($entry.Had) {
            New-ItemProperty -Path $entry.Path -Name $entry.Name -Value ([uint32]$entry.Value) -PropertyType DWord -Force | Out-Null
        } else {
            Remove-ItemProperty -Path $entry.Path -Name $entry.Name -ErrorAction SilentlyContinue
        }
    }
    Write-Output ("RESTORED ad={0} lang={1} track={2} capture={3}" -f (Read-Reg $entries[0].Path $entries[0].Name), (Read-Reg $entries[1].Path $entries[1].Name), (Read-Reg $entries[2].Path $entries[2].Name), (Read-Reg $entries[3].Path $entries[3].Name))
}