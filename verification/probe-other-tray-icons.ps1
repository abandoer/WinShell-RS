$ErrorActionPreference = 'Stop'
. "$(Split-Path -Parent $PSScriptRoot)\target\style-audit\hidden-lib.ps1"
$exe = "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe"
$fx = "$(Split-Path -Parent $PSScriptRoot)\target\tray-icons-fixture"
New-Item -ItemType Directory -Path $fx -Force | Out-Null
$snap = Join-Path $fx 'tray-icons.tsv'
$vis = Join-Path $fx 'tray-visible.txt'
$ord = Join-Path $fx 'tray-order.txt'
$wechat = [string]([char]0x5FAE) + [string]([char]0x4FE1)
$cloud = [string]([char]0x4E91) + [string]([char]0x76D8) + [string]([char]0x540C) + [string]([char]0x6B65)
$utf8 = New-Object Text.UTF8Encoding($false)
[IO.File]::WriteAllText($snap, "exe:wechat.exe|1`t$wechat`tC:\Program Files\Tencent\WeChat.exe`nexe:cloudsync.exe|2`t$cloud`tC:\Program Files\Cloud\CloudSync.exe`n", $utf8)
[IO.File]::WriteAllText($vis, "exe:wechat.exe|1`n", $utf8)
if (Test-Path $ord) { Remove-Item $ord -Force }
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_HOST_MUTEX = 'Local\WinShellRS.HiddenOtherTrayIcons'
$env:WIN_SHELL_TRAY_SNAPSHOT_FILE = $snap
$env:WIN_SHELL_TRAY_VISIBLE_FILE = $vis
$env:WIN_SHELL_TRAY_ORDER_FILE = $ord
$env:WIN_SHELL_SETTINGS_LOG = "$(Split-Path -Parent $PSScriptRoot)\target\other-tray-icons-settings.log"
Remove-Item -LiteralPath $env:WIN_SHELL_SETTINGS_LOG -ErrorAction SilentlyContinue
$proc = $null
try {
    $proc = Start-Hidden $exe '--settings othertrayicons'
    $win = Wait-Desktop $proc.ProcessId 12000
    if ($null -eq $win) { throw 'settings window not found' }
    Start-Sleep -Milliseconds 1200
    $p = Shot 'other-tray-icons-before' $win
    Write-Output "SHOT=$p CLIENT=$($win.X),$($win.Y),$($win.W)x$($win.H)"
    Write-Output "VISIBLE_BEFORE=$([IO.File]::ReadAllText($vis).Trim())"

    # Second row toggle (CloudSync currently off -> on)
    Click-Client $win 1178 286 150
    Start-Sleep -Milliseconds 500
    Shot 'other-tray-icons-after-enable' $win | Out-Null
    Write-Output ("VISIBLE_AFTER_ENABLE=" + ([IO.File]::ReadAllText($vis) -replace "`r?`n", ';'))

    # First row toggle (WeChat currently on -> off)
    Click-Client $win 1178 228 150
    Start-Sleep -Milliseconds 500
    Shot 'other-tray-icons-after-disable' $win | Out-Null
    Write-Output ("VISIBLE_AFTER_DISABLE=" + ([IO.File]::ReadAllText($vis) -replace "`r?`n", ';'))

    Write-Output '--- settings log ---'
    Get-Content -LiteralPath $env:WIN_SHELL_SETTINGS_LOG -ErrorAction SilentlyContinue | Select-Object -Last 12
} finally {
    if ($null -ne $proc) { Stop-Hidden $proc }
}