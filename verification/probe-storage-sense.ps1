$ErrorActionPreference = 'Stop'
. "$(Split-Path -Parent $PSScriptRoot)\target\style-audit\hidden-lib.ps1"
$exe = "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe"
$sp = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\StorageSense\Parameters\StoragePolicy'
$names = @('01', '256', '128')
$saved = @{}
foreach ($name in $names) {
    $item = Get-ItemProperty -Path $sp -Name $name -ErrorAction SilentlyContinue
    $had = $null -ne $item -and $item.PSObject.Properties.Name -contains $name
    $saved[$name] = [pscustomobject]@{ Had = $had; Value = if ($had) { [uint32]$item.$name } else { 0 } }
}
function Read-Policy([string]$Name) {
    $item = Get-ItemProperty -Path $sp -Name $Name -ErrorAction SilentlyContinue
    if ($null -eq $item -or $item.PSObject.Properties.Name -notcontains $Name) { return 'missing' }
    return [string]$item.$Name
}
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_HOST_MUTEX = 'Local\WinShellRS.HiddenStorageSense'
$env:WIN_SHELL_SETTINGS_LOG = "$(Split-Path -Parent $PSScriptRoot)\target\storage-sense-settings.log"
Remove-Item -LiteralPath $env:WIN_SHELL_SETTINGS_LOG -ErrorAction SilentlyContinue
$proc = $null
try {
    $proc = Start-Hidden $exe '--settings storage'
    $win = Wait-Desktop $proc.ProcessId 12000
    if ($null -eq $win) { throw 'settings window not found' }
    Start-Sleep -Milliseconds 1400
    Shot 'storage-sense-before' $win | Out-Null
    Write-Output ("BEFORE on={0} cleanup={1} recycle={2}" -f (Read-Policy '01'), (Read-Policy '256'), (Read-Policy '128'))

    Click-Client $win 1179 446 200
    Start-Sleep -Milliseconds 400
    Shot 'storage-sense-off' $win | Out-Null
    Write-Output ("AFTER_OFF on={0}" -f (Read-Policy '01'))
    Click-Client $win 1179 446 200
    Start-Sleep -Milliseconds 400
    Write-Output ("AFTER_ON on={0}" -f (Read-Policy '01'))

    Click-Client $win 1167 522 200
    Start-Sleep -Milliseconds 400
    Shot 'storage-sense-cleanup-60' $win | Out-Null
    Write-Output ("AFTER_CLEANUP_CLICK cleanup={0}" -f (Read-Policy '256'))

    Click-Client $win 1167 599 200
    Start-Sleep -Milliseconds 400
    Shot 'storage-sense-recycle-60' $win | Out-Null
    Write-Output ("AFTER_RECYCLE_CLICK recycle={0}" -f (Read-Policy '128'))

    Write-Output '--- settings log ---'
    Get-Content -LiteralPath $env:WIN_SHELL_SETTINGS_LOG -ErrorAction SilentlyContinue | Select-Object -Last 10
} finally {
    if ($null -ne $proc) { Stop-Hidden $proc }
    foreach ($name in $names) {
        $entry = $saved[$name]
        if ($entry.Had) {
            New-ItemProperty -Path $sp -Name $name -Value ([uint32]$entry.Value) -PropertyType DWord -Force | Out-Null
        } else {
            Remove-ItemProperty -Path $sp -Name $name -ErrorAction SilentlyContinue
        }
    }
    Write-Output ("RESTORED on={0} cleanup={1} recycle={2}" -f (Read-Policy '01'), (Read-Policy '256'), (Read-Policy '128'))
}