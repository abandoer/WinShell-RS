$ErrorActionPreference = 'Stop'
. "$(Split-Path -Parent $PSScriptRoot)\target\style-audit\hidden-lib.ps1"
$out = "$(Split-Path -Parent $PSScriptRoot)\target\align-audit"
New-Item -ItemType Directory -Force -Path $out | Out-Null
$log = Join-Path $out 'log.txt'
function Log([string]$m) { $m | Out-File -LiteralPath $log -Append -Encoding UTF8 }
Set-Content -LiteralPath $log -Value 'align-audit'
function Capture-Window($win, [string]$name) {
    $bmp = New-Object System.Drawing.Bitmap($win.W, $win.H)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $g.GetHdc()
    $ok = [RhDesk]::PrintWindow($win.Hwnd, $hdc, 2)
    $g.ReleaseHdc($hdc); $g.Dispose()
    if ($ok) { $bmp.Save((Join-Path $out $name), [System.Drawing.Imaging.ImageFormat]::Png) }
    $bmp.Dispose()
    Log "CAPTURE $name ok=$ok rect=$($win.X),$($win.Y),$($win.W),$($win.H) pid=$($win.Pid) title=$($win.Title)"
}

# 1) win-taskmgr processes page
$env:WIN_SHELL_SURFACE = 'solid'
$p = Start-Hidden "$(Split-Path -Parent $PSScriptRoot)\target\release\win-taskmgr.exe" ''
try {
    Start-Sleep -Milliseconds 2600
    $wins = @([RhDesk]::ListWindows($desk) | Where-Object { $_.Pid -eq $p.ProcessId -and $_.Visible -and $_.W -gt 500 -and $_.H -gt 400 })
    Log "TASKMGR_WINS=$($wins | ForEach-Object { "$($_.Class):$($_.Title):$($_.W)x$($_.H)" } | Out-String)"
    $tm = $wins | Select-Object -First 1
    if ($tm) { Capture-Window $tm 'taskmgr-processes.png' }
} finally { Stop-Hidden $p }

# 2) win-files with fixture
$fixture = "$(Split-Path -Parent $PSScriptRoot)\target\style-audit\fixture"
$prefs = Join-Path $out 'view-prefs.txt'
[System.IO.File]::WriteAllText($prefs, "mode=details`r`nzoom=2`r`n")
$env:WIN_SHELL_VIEW_PREFS = $prefs
$env:WIN_SHELL_THEME = 'dark'
$p = Start-Hidden "$(Split-Path -Parent $PSScriptRoot)\target\release\win-files.exe" ('--path "' + $fixture + '"')
try {
    Start-Sleep -Milliseconds 2200
    $wins = @([RhDesk]::ListWindows($desk) | Where-Object { $_.Pid -eq $p.ProcessId -and $_.Visible -and $_.W -gt 500 -and $_.H -gt 400 })
    Log "FILES_WINS=$($wins | ForEach-Object { "$($_.Class):$($_.Title):$($_.W)x$($_.H)" } | Out-String)"
    $fw = $wins | Select-Object -First 1
    if ($fw) { Capture-Window $fw 'files-details.png' }
} finally { Stop-Hidden $p }

# 3) win-shell-host on hidden desktop (dry-run-open)
$root = "$(Split-Path -Parent $PSScriptRoot)\verification\align-fixture"
$desktopDir = Join-Path $root 'Desktop'
New-Item -ItemType Directory -Force -Path $desktopDir | Out-Null
Set-Content -LiteralPath (Join-Path $desktopDir 'readme.txt') -Value 'hello' -Encoding UTF8
$env:WIN_SHELL_DESKTOP_DIRS = $desktopDir
$env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $root 'desktop-pos.tsv'
$env:WIN_SHELL_TRAY_LOG = Join-Path $root 'tray.log'
$env:WIN_SHELL_DESKTOP_LOG = Join-Path $root 'desktop.log'
$env:WIN_SHELL_TASKBAR_LOG = Join-Path $root 'taskbar.log'
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_THEME = 'dark'
$p = Start-Hidden "$(Split-Path -Parent $PSScriptRoot)\target\release\win-shell-host.exe" '--dry-run-open'
try {
    Start-Sleep -Milliseconds 3000
    $wins = @([RhDesk]::ListWindows($desk) | Where-Object { $_.Pid -eq $p.ProcessId -and $_.Visible })
    Log "HOST_WINS=$($wins | ForEach-Object { "$($_.Class):$($_.Title):$($_.W)x$($_.H)" } | Out-String)"
    $tb = $wins | Where-Object { $_.Title -like 'WinShellTaskbar*' } | Select-Object -First 1
    $ds = $wins | Where-Object { $_.Title -like 'WinShellDesktop*' } | Select-Object -First 1
    if ($tb) { Capture-Window $tb 'host-taskbar.png' }
    if ($ds) { Capture-Window $ds 'host-desktop.png' }
} finally {
    Stop-Hidden $p
    foreach ($name in 'WIN_SHELL_DESKTOP_DIRS','WIN_SHELL_DESKTOP_POS_FILE','WIN_SHELL_TRAY_LOG','WIN_SHELL_DESKTOP_LOG','WIN_SHELL_TASKBAR_LOG','WIN_SHELL_NO_WATCHDOG','WIN_SHELL_SURFACE','WIN_SHELL_THEME','WIN_SHELL_VIEW_PREFS') {
        Remove-Item "Env:$name" -ErrorAction SilentlyContinue
    }
}
Write-Output 'AUDIT_DONE'