$ErrorActionPreference = 'Stop'
. "$(Split-Path -Parent $PSScriptRoot)\target\style-audit\hidden-lib.ps1"
$out = "$(Split-Path -Parent $PSScriptRoot)\target\align-audit"
New-Item -ItemType Directory -Force -Path $out | Out-Null
$log = Join-Path $out 'taskbar-group.log'
function Log([string]$m) { $m | Out-File -LiteralPath $log -Append -Encoding UTF8 }
Set-Content -LiteralPath $log -Value 'taskbar-group-audit'
function Capture-Window($win, [string]$name) {
    $bmp = New-Object System.Drawing.Bitmap($win.W, $win.H)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $g.GetHdc()
    $ok = [RhDesk]::PrintWindow($win.Hwnd, $hdc, 2)
    $g.ReleaseHdc($hdc); $g.Dispose()
    if ($ok) { $bmp.Save((Join-Path $out $name), [System.Drawing.Imaging.ImageFormat]::Png) }
    $bmp.Dispose()
    Log "CAPTURE $name ok=$ok rect=$($win.X),$($win.Y),$($win.W),$($win.H) class=$($win.Class) title=$($win.Title)"
}

$root = "$(Split-Path -Parent $PSScriptRoot)\verification\align-fixture"
$desktopDir = Join-Path $root 'Desktop'
New-Item -ItemType Directory -Force -Path $desktopDir | Out-Null
Set-Content -LiteralPath (Join-Path $desktopDir 'readme.txt') -Value 'hello' -Encoding UTF8
$pinnedDir = Join-Path $root 'pinned-empty'
if (Test-Path -LiteralPath $pinnedDir) { Remove-Item -LiteralPath $pinnedDir -Recurse -Force }
New-Item -ItemType Directory -Force -Path $pinnedDir | Out-Null
$pinOrder = Join-Path $root 'pin-order.txt'
if (Test-Path -LiteralPath $pinOrder) { Remove-Item -LiteralPath $pinOrder -Force }

$env:WIN_SHELL_DESKTOP_DIRS = $desktopDir
$env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $root 'desktop-pos.tsv'
$env:WIN_SHELL_TRAY_LOG = Join-Path $root 'tray.log'
$env:WIN_SHELL_DESKTOP_LOG = Join-Path $root 'desktop.log'
$env:WIN_SHELL_TASKBAR_LOG = Join-Path $root 'taskbar.log'
$env:WIN_SHELL_PINNED_DIR = $pinnedDir
$env:WIN_SHELL_PIN_ORDER_FILE = $pinOrder
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_THEME = 'dark'
Set-Content -LiteralPath $env:WIN_SHELL_TASKBAR_LOG -Value 'taskbar-log' -Encoding UTF8
$hostProc = $null
$formOne = $null
$formTwo = $null
try {
    $hostProc = Start-Hidden "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe" '--dry-run-open'
    Start-Sleep -Milliseconds 2600
    $taskbar = @([RhDesk]::ListWindows($desk) | Where-Object { $_.Pid -eq $hostProc.ProcessId -and $_.Title -like 'WinShellTaskbar*' -and $_.Visible } | Select-Object -First 1)
    if (-not $taskbar) { throw 'taskbar missing' }
    Log "TASKBAR rect=$($taskbar.X),$($taskbar.Y),$($taskbar.W),$($taskbar.H)"
    Capture-Window $taskbar 'group-taskbar-before.png'

    $formScript = Join-Path $root 'form.ps1'
    $formOne = Start-Hidden 'C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe' ('-NoProfile -STA -WindowStyle Hidden -File "' + $formScript + '" -Title "Align Group One"')
    $formTwo = Start-Hidden 'C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe' ('-NoProfile -STA -WindowStyle Hidden -File "' + $formScript + '" -Title "Align Group Two"')
    $deadline = (Get-Date).AddSeconds(8)
    while ((Get-Date) -lt $deadline) {
        $forms = @([RhDesk]::ListWindows($desk) | Where-Object { ($_.Pid -eq $formOne.ProcessId -or $_.Pid -eq $formTwo.ProcessId) -and $_.Visible -and $_.Title -like 'Align Group*' })
        if ($forms.Count -ge 2) { break }
        Start-Sleep -Milliseconds 200
    }
    $forms = @([RhDesk]::ListWindows($desk) | Where-Object { ($_.Pid -eq $formOne.ProcessId -or $_.Pid -eq $formTwo.ProcessId) -and $_.Visible -and $_.Title -like 'Align Group*' })
    Log ("FORMS=" + ($forms | ForEach-Object { "$($_.Title):$($_.W)x$($_.H):pid$($_.Pid)" }))
    Start-Sleep -Milliseconds 1200
    $taskbar = @([RhDesk]::ListWindows($desk) | Where-Object { $_.Pid -eq $hostProc.ProcessId -and $_.Title -like 'WinShellTaskbar*' -and $_.Visible } | Select-Object -First 1)
    Capture-Window $taskbar 'group-taskbar-two-windows.png'

    # Hover the grouped button (4th slot after start/search/taskview, no pins).
    $clientW = 1920
    $slotW = 44.0
    $total = 4 * 40 + 3 * 4
    $left = ($clientW - $total) / 2
    $groupX = [int]($left + 3 * $slotW + 20)
    Log "HOVER_X=$groupX"
    Post-Mouse $taskbar 0x0200 $groupX 24 0
    Start-Sleep -Milliseconds 900
    $preview = @([RhDesk]::ListWindows($desk) | Where-Object { $_.Pid -eq $hostProc.ProcessId -and $_.Title -like 'WinShellTaskbarPreview*' -and $_.Visible } | Select-Object -First 1)
    if ($preview) {
        Capture-Window $preview 'group-preview.png'
    } else {
        Log 'PREVIEW missing'
    }

    # Right-click the grouped button and verify the menu opens with both windows.
    RightClick-Client $taskbar $groupX 24
    Start-Sleep -Milliseconds 700
    $menuWindows = @([RhDesk]::ListWindows($desk) | Where-Object { $_.Visible -and $_.Class -eq '#32768' })
    Log ("MENU_POPUPS=" + ($menuWindows | ForEach-Object { "$($_.Class):$($_.W)x$($_.H):$($_.X),$($_.Y)" }))
    foreach ($mw in $menuWindows) { Capture-Window $mw ('group-menu-' + [Math]::Abs($mw.X) + '-' + [Math]::Abs($mw.Y) + '.png') }
    $tbLog = Get-Content -LiteralPath $env:WIN_SHELL_TASKBAR_LOG -Raw
    Log ('HAS_WINDOW_MENU_OPEN=' + ($tbLog -match 'window-menu open windows=2'))
    if ($menuWindows.Count -gt 0) {
        [RhDesk]::PostMessageW($menuWindows[0].Hwnd, 0x0100, [IntPtr]0x1B, [IntPtr]0) | Out-Null
        [RhDesk]::PostMessageW($menuWindows[0].Hwnd, 0x0101, [IntPtr]0x1B, [IntPtr]0) | Out-Null
        Start-Sleep -Milliseconds 300
        [RhDesk]::PostMessageW($menuWindows[0].Hwnd, 0x001F, [IntPtr]0, [IntPtr]0) | Out-Null
    }
    Start-Sleep -Milliseconds 400
    Log ('TAIL_LOG=' + ((Get-Content -LiteralPath $env:WIN_SHELL_TASKBAR_LOG -Tail 6) -join ' | '))
} catch {
    Log "ERROR=$($_.Exception.Message)"
} finally {
    Stop-Hidden $formOne
    Stop-Hidden $formTwo
    Stop-Hidden $hostProc
    foreach ($name in 'WIN_SHELL_DESKTOP_DIRS','WIN_SHELL_DESKTOP_POS_FILE','WIN_SHELL_TRAY_LOG','WIN_SHELL_DESKTOP_LOG','WIN_SHELL_TASKBAR_LOG','WIN_SHELL_PINNED_DIR','WIN_SHELL_PIN_ORDER_FILE','WIN_SHELL_NO_WATCHDOG','WIN_SHELL_SURFACE','WIN_SHELL_THEME') {
        Remove-Item "Env:$name" -ErrorAction SilentlyContinue
    }
}
Write-Output 'GROUP_AUDIT_DONE'