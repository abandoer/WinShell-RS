$ErrorActionPreference = 'Stop'
. "$(Split-Path -Parent $PSScriptRoot)\target\style-audit\hidden-lib.ps1"
$exe = if ($env:WIN_SHELL_TEST_EXE) { $env:WIN_SHELL_TEST_EXE } else { "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe" }
$report = if ($env:WIN_SHELL_REPORT) { $env:WIN_SHELL_REPORT } else { "$(Split-Path -Parent $PSScriptRoot)\target\mm-taskbar-apps-report.txt" }
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_HOST_MUTEX = 'Local\WinShellRS.HiddenMMTaskbarApps'
$env:WIN_SHELL_TASKBAR_LOG = "$(Split-Path -Parent $PSScriptRoot)\target\mm-taskbar-apps.log"
Remove-Item -LiteralPath $env:WIN_SHELL_TASKBAR_LOG -ErrorAction SilentlyContinue
$adv = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced'
$savedItem = Get-ItemProperty -Path $adv -Name 'MMTaskbarMode' -ErrorAction SilentlyContinue
$hadMM = $null -ne $savedItem -and $savedItem.PSObject.Properties.Name -contains 'MMTaskbarMode'
$savedMM = if ($hadMM) { [uint32]$savedItem.MMTaskbarMode } else { 0 }
function Set-MM([uint32]$Value) {
    New-ItemProperty -Path $adv -Name 'MMTaskbarMode' -Value $Value -PropertyType DWord -Force | Out-Null
}
function Get-MM { $i = Get-ItemProperty -Path $adv -Name 'MMTaskbarMode' -ErrorAction SilentlyContinue; if ($null -eq $i) { 'missing' } else { [string]$i.MMTaskbarMode } }
function Wait-Taskbar {
    $deadline = (Get-Date).AddMilliseconds(16000)
    while ((Get-Date) -lt $deadline) {
        $w = @([RhDesk]::ListWindows($desk) | Where-Object { $_.Visible -and $_.Title -like 'WinShellTaskbar:*' -and $_.Class -eq 'Zed::Window' -and $_.W -gt 200 } | Select-Object -First 1)[0]
        if ($null -ne $w) { return $w }
        Start-Sleep -Milliseconds 150
    }
    return $null
}
function Count-CenterDiff([string]$A, [string]$B) {
    $ba = [System.Drawing.Bitmap]::new($A); $bb = [System.Drawing.Bitmap]::new($B)
    try {
        $x0 = [int]($ba.Width * 0.15); $x1 = [int]($ba.Width * 0.85)
        $h = [Math]::Min($ba.Height, $bb.Height)
        $diff = 0
        for ($y = 0; $y -lt $h; $y++) {
            for ($x = $x0; $x -lt $x1; $x += 2) {
                if ($ba.GetPixel($x, $y).ToArgb() -ne $bb.GetPixel($x, $y).ToArgb()) { $diff++ }
            }
        }
        return $diff
    } finally { $ba.Dispose(); $bb.Dispose() }
}
function Log-Lines { if (Test-Path $env:WIN_SHELL_TASKBAR_LOG) { Get-Content -LiteralPath $env:WIN_SHELL_TASKBAR_LOG } else { @() } }
$proc = $null
$lines = New-Object System.Collections.Generic.List[string]
try {
    Set-MM 0
    $proc = Start-Hidden $exe
    $taskbar = Wait-Taskbar
    if ($null -eq $taskbar) { throw 'taskbar window not found' }
    Start-Sleep -Milliseconds 1200
    $shot0 = Shot 'mm-mode-all' $taskbar
    $l0 = @(Log-Lines)
    $initOk = @($l0 | Where-Object { $_ -match 'multi-monitor mode=.*primary=true' }).Count -gt 0
    $lines.Add("INIT mode_reg=$(Get-MM) init_log=$initOk taskbar=$($taskbar.W)x$($taskbar.H) shot=$shot0")
    $lines.AddRange([string[]]($l0 | Where-Object { $_ -match 'multi-monitor' } | Select-Object -First 2))

    Set-MM 2
    Start-Sleep -Milliseconds 1400
    $shot2 = Shot 'mm-mode-window-only' $taskbar
    $l1 = @(Log-Lines)
    $hotOk = @($l1 | Where-Object { $_ -match 'multi-monitor apps=.*primary=true' }).Count -gt 0
    $diff = Count-CenterDiff $shot0 $shot2
    $lines.Add("MODE2 reg=$(Get-MM) hot_log=$hotOk center_diff_px=$diff shot=$shot2")
    $lines.AddRange([string[]]($l1 | Where-Object { $_ -match 'multi-monitor' } | Select-Object -Last 2))

    Set-MM 1
    Start-Sleep -Milliseconds 1400
    $shot1 = Shot 'mm-mode-primary-all' $taskbar
    $l2 = @(Log-Lines)
    $mode1Ok = @($l2 | Where-Object { $_ -match 'multi-monitor apps=' }).Count -ge 2
    $diff1 = Count-CenterDiff $shot0 $shot1
    $lines.Add("MODE1 reg=$(Get-MM) hot_log=$mode1Ok center_diff_vs_all=$diff1 shot=$shot1")

    Set-MM 0
    Start-Sleep -Milliseconds 1400
    $shotBack = Shot 'mm-mode-restored' $taskbar
    $l3 = @(Log-Lines)
    $backOk = @($l3 | Where-Object { $_ -match 'multi-monitor apps=' }).Count -ge 3
    $diffBack = Count-CenterDiff $shot0 $shotBack
    $lines.Add("BACK reg=$(Get-MM) hot_log=$backOk center_diff_vs_all=$diffBack shot=$shotBack")
    $lines.Add("SUMMARY init_ok=$initOk hot_mode2_ok=$hotOk mode2_visual_changed=$($diff -gt 200) mode1_hot_ok=$mode1Ok mode1_visual_changed=$($diff1 -gt 200) back_hot_ok=$backOk back_visual_similar=$($diffBack -lt 200)")
} finally {
    if ($null -ne $proc) { Stop-Hidden $proc }
    if ($hadMM) { Set-MM $savedMM } else { Remove-ItemProperty -Path $adv -Name 'MMTaskbarMode' -ErrorAction SilentlyContinue }
    $lines.Add("RESTORED had=$hadMM value=$(Get-MM)")
    [System.IO.File]::WriteAllLines($report, $lines, [System.Text.UTF8Encoding]::new($false))
    $lines | ForEach-Object { Write-Output $_ }
}