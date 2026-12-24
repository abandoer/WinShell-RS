$ErrorActionPreference = 'Stop'
. "$(Split-Path -Parent $PSScriptRoot)\target\style-audit\hidden-lib.ps1"
$exe = "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe"
$dwmPath = 'HKCU:\Software\Microsoft\Windows\DWM'
$perPath = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize'
$names = @(
    @{ Path = $dwmPath; Name = 'AccentColor' },
    @{ Path = $dwmPath; Name = 'ColorizationColor' },
    @{ Path = $perPath; Name = 'EnableTransparency' },
    @{ Path = $perPath; Name = 'ColorPrevalence' }
)
$saved = @{}
foreach ($entry in $names) {
    $item = Get-ItemProperty -Path $entry.Path -Name $entry.Name -ErrorAction SilentlyContinue
    $had = $null -ne $item -and $item.PSObject.Properties.Name -contains $entry.Name
    $saved["$($entry.Path)|$($entry.Name)"] = [pscustomobject]@{
        Path = $entry.Path; Name = $entry.Name; Had = $had; Value = if ($had) { [uint32]$item.($entry.Name) } else { 0 }
    }
}
function Read-Reg([string]$Path, [string]$Name) {
    $item = Get-ItemProperty -Path $Path -Name $Name -ErrorAction SilentlyContinue
    if ($null -eq $item -or $item.PSObject.Properties.Name -notcontains $Name) { return 'missing' }
    return [string]$item.$Name
}
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_HOST_MUTEX = 'Local\WinShellRS.HiddenPersonalizationColor'
$env:WIN_SHELL_SETTINGS_LOG = "$(Split-Path -Parent $PSScriptRoot)\target\personalization-color-settings.log"
Remove-Item -LiteralPath $env:WIN_SHELL_SETTINGS_LOG -ErrorAction SilentlyContinue
$proc = $null
try {
    $proc = Start-Hidden $exe '--settings personalization'
    $win = Wait-Desktop $proc.ProcessId 12000
    if ($null -eq $win) { throw 'settings window not found' }
    Start-Sleep -Milliseconds 1300
    Shot 'personalization-color-before' $win | Out-Null
    Write-Output ("BEFORE accent={0} colorization={1} transparency={2} prevalence={3}" -f (Read-Reg $dwmPath 'AccentColor'), (Read-Reg $dwmPath 'ColorizationColor'), (Read-Reg $perPath 'EnableTransparency'), (Read-Reg $perPath 'ColorPrevalence'))

    # Orange swatch (client coords = screenshot minus non-client 8,39)
    Click-Client $win 537 405 200
    Start-Sleep -Milliseconds 500
    Shot 'personalization-color-accent-orange' $win | Out-Null
    Write-Output ("AFTER_ACCENT accent={0} colorization={1}" -f (Read-Reg $dwmPath 'AccentColor'), (Read-Reg $dwmPath 'ColorizationColor'))

    # Transparency toggle
    Click-Client $win 1179 483 200
    Start-Sleep -Milliseconds 400
    Shot 'personalization-color-transparency-off' $win | Out-Null
    Write-Output ("AFTER_TRANSPARENCY_OFF transparency={0}" -f (Read-Reg $perPath 'EnableTransparency'))
    Click-Client $win 1179 483 200
    Start-Sleep -Milliseconds 400
    Write-Output ("AFTER_TRANSPARENCY_ON transparency={0}" -f (Read-Reg $perPath 'EnableTransparency'))

    # Accent on taskbar toggle
    Click-Client $win 1179 562 200
    Start-Sleep -Milliseconds 400
    Shot 'personalization-color-prevalence-on' $win | Out-Null
    Write-Output ("AFTER_PREVALENCE_ON prevalence={0}" -f (Read-Reg $perPath 'ColorPrevalence'))
    Click-Client $win 1179 562 200
    Start-Sleep -Milliseconds 400
    Write-Output ("AFTER_PREVALENCE_OFF prevalence={0}" -f (Read-Reg $perPath 'ColorPrevalence'))

    Write-Output '--- settings log ---'
    Get-Content -LiteralPath $env:WIN_SHELL_SETTINGS_LOG -ErrorAction SilentlyContinue | Select-Object -Last 10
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
    Write-Output ("RESTORED accent={0} colorization={1} transparency={2} prevalence={3}" -f (Read-Reg $dwmPath 'AccentColor'), (Read-Reg $dwmPath 'ColorizationColor'), (Read-Reg $perPath 'EnableTransparency'), (Read-Reg $perPath 'ColorPrevalence'))
}