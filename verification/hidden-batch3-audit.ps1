param(
    [Parameter(Mandatory = $true)][string]$ExeDir,
    [Parameter(Mandatory = $true)][string]$OutDir
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class Batch3Desk {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct STARTUPINFO {
        public int cb; public IntPtr lpReserved; public string lpDesktop; public string lpTitle;
        public int dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute;
        public int dwFlags; public short wShowWindow, cbReserved2; public IntPtr lpReserved2;
        public IntPtr hStdInput, hStdOutput, hStdError;
    }
    [StructLayout(LayoutKind.Sequential)] public struct PROCESS_INFORMATION { public IntPtr hProcess, hThread; public int dwProcessId, dwThreadId; }
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern IntPtr CreateDesktopW(string name, IntPtr device, IntPtr devmode, int flags, uint access, IntPtr sa);
    [DllImport("user32.dll")] public static extern bool CloseDesktop(IntPtr h);
    [DllImport("user32.dll")] public static extern bool EnumDesktopWindows(IntPtr hDesk, EnumProc cb, IntPtr lp);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
    [DllImport("kernel32.dll")] public static extern uint WaitForSingleObject(IntPtr h, uint ms);
    [DllImport("kernel32.dll")] public static extern bool TerminateProcess(IntPtr h, uint code);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
    public delegate bool EnumProc(IntPtr h, IntPtr lp);
    public class WinInfo { public IntPtr Hwnd; public int Pid; public string Class = ""; public string Title = ""; public int X, Y, W, H; public bool Visible; }
    public static WinInfo[] ListWindows(IntPtr desk) {
        var list = new List<WinInfo>();
        EnumDesktopWindows(desk, (h, lp) => {
            uint pid; GetWindowThreadProcessId(h, out pid);
            var cls = new StringBuilder(128); GetClassNameW(h, cls, 128);
            var title = new StringBuilder(256); GetWindowTextW(h, title, 256);
            RECT r; GetWindowRect(h, out r);
            list.Add(new WinInfo { Hwnd = h, Pid = (int)pid, Class = cls.ToString(), Title = title.ToString(), X = r.Left, Y = r.Top, W = r.Right - r.Left, H = r.Bottom - r.Top, Visible = IsWindowVisible(h) });
            return true;
        }, IntPtr.Zero);
        return list.ToArray();
    }
}
'@

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$logPath = Join-Path $OutDir 'batch3-audit.log'
Set-Content -LiteralPath $logPath -Value 'batch3-audit' -Encoding UTF8
function Log([string]$m) { Add-Content -LiteralPath $logPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }

$desktopName = 'WinShellBatch3-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$desk = [Batch3Desk]::CreateDesktopW($desktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
if ($desk -eq [IntPtr]::Zero) { throw "CreateDesktopW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
function Start-Hidden([string]$exe, [string]$argsLine, [string]$cwd) {
    $cmd = '"' + $exe + '" ' + $argsLine
    $si = New-Object Batch3Desk+STARTUPINFO
    $si.cb = [Runtime.InteropServices.Marshal]::SizeOf([type][Batch3Desk+STARTUPINFO])
    $si.lpDesktop = "WinSta0\$desktopName"
    $pi = New-Object Batch3Desk+PROCESS_INFORMATION
    $sb = New-Object System.Text.StringBuilder $cmd
    $ok = [Batch3Desk]::CreateProcessW($exe, $sb, [IntPtr]::Zero, [IntPtr]::Zero, $false, 0, [IntPtr]::Zero, $cwd, [ref]$si, [ref]$pi)
    if (-not $ok) { throw "CreateProcessW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    [Batch3Desk]::CloseHandle($pi.hThread) | Out-Null
    [pscustomobject]@{ Handle = $pi.hProcess; Pid = $pi.dwProcessId }
}
function Stop-Hidden($proc) {
    if ($null -eq $proc) { return }
    [Batch3Desk]::TerminateProcess($proc.Handle, 0) | Out-Null
    [Batch3Desk]::WaitForSingleObject($proc.Handle, 2000) | Out-Null
    [Batch3Desk]::CloseHandle($proc.Handle) | Out-Null
}
function Wait-Window([scriptblock]$probe, [int]$TimeoutMs = 12000, [int]$StepMs = 100) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($TimeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) {
        $w = & $probe
        if ($null -ne $w) { return $w }
        Start-Sleep -Milliseconds $StepMs
    }
    return $null
}
function Capture-Window($win, [string]$path) {
    $bmp = New-Object System.Drawing.Bitmap([Math]::Max(1, $win.W), [Math]::Max(1, $win.H))
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $g.GetHdc()
    $ok = [Batch3Desk]::PrintWindow($win.Hwnd, $hdc, 2)
    $g.ReleaseHdc($hdc); $g.Dispose()
    if ($ok) { $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png) }
    $bmp.Dispose()
    return $ok
}
function LParam([int]$x, [int]$y) { return [IntPtr](((($y -band 0xFFFF)) -shl 16) -bor ($x -band 0xFFFF)) }
function RightClick($win, [int]$x, [int]$y) {
    $lp = LParam $x $y
    [void][Batch3Desk]::PostMessageW($win.Hwnd, 0x0200, [IntPtr]::Zero, $lp)
    Start-Sleep -Milliseconds 30
    [void][Batch3Desk]::PostMessageW($win.Hwnd, 0x0204, [IntPtr]2, $lp)
    Start-Sleep -Milliseconds 60
    [void][Batch3Desk]::PostMessageW($win.Hwnd, 0x0205, [IntPtr]::Zero, $lp)
}
function PressKey($win, [int]$vk) {
    [void][Batch3Desk]::PostMessageW($win.Hwnd, 0x0100, [IntPtr]$vk, [IntPtr]::Zero)
    Start-Sleep -Milliseconds 60
    [void][Batch3Desk]::PostMessageW($win.Hwnd, 0x0101, [IntPtr]$vk, [IntPtr]::Zero)
}
function Find-Menu([int]$pidValue) {
    return @([Batch3Desk]::ListWindows($desk) | Where-Object { $_.Class -eq '#32768' -and $_.Visible -and $_.Pid -eq $pidValue } | Select-Object -First 1)
}
function Wait-Log([string]$path, [string]$needle, [int]$timeoutMs = 5000) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($timeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) {
        if ((Test-Path -LiteralPath $path) -and ((Get-Content -LiteralPath $path -Raw -ErrorAction SilentlyContinue) -like "*$needle*")) { return $true }
        Start-Sleep -Milliseconds 80
    }
    return $false
}

$hostProc = $null
$tmProc = $null
$menuOk = $false
$tmActionOk = $false
$settingsActionOk = $false
$detailsCaptureOk = $false
try {
    $fixtureDesktop = Join-Path $OutDir 'fixture-desktop'
    New-Item -ItemType Directory -Force -Path $fixtureDesktop | Out-Null
    Set-Content -LiteralPath (Join-Path $fixtureDesktop 'readme.txt') -Value 'hello' -Encoding UTF8
    $taskbarLog = Join-Path $OutDir 'taskbar-menu.log'
    Remove-Item -LiteralPath $taskbarLog -ErrorAction SilentlyContinue
    $env:WIN_SHELL_DESKTOP_DIRS = $fixtureDesktop
    $env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $OutDir 'desktop-pos.tsv'
    $env:WIN_SHELL_TASKBAR_LOG = $taskbarLog
    $env:WIN_SHELL_TRAY_LOG = Join-Path $OutDir 'tray.log'
    $env:WIN_SHELL_NO_WATCHDOG = '1'
    $env:WIN_SHELL_SURFACE = 'solid'
    $env:WIN_SHELL_THEME = 'dark'

    $hostExe = Join-Path $ExeDir 'win-shell-host.exe'
    $tmExe = Join-Path $ExeDir 'win-taskmgr.exe'
    $cwd = Split-Path -Parent $ExeDir
    $hostProc = Start-Hidden $hostExe '--dry-run-open' $cwd
    Log "HOST_PID=$($hostProc.Pid)"
    $taskbar = Wait-Window { @([Batch3Desk]::ListWindows($desk) | Where-Object { $_.Pid -eq $hostProc.Pid -and $_.Title -like 'WinShellTaskbar*' -and $_.Visible } | Select-Object -First 1) } 20000 150
    if (-not $taskbar) { throw 'taskbar window missing' }
    Log "TASKBAR=$($taskbar.X),$($taskbar.Y),$($taskbar.W),$($taskbar.H)"

    # 1) Open menu and capture it.
    RightClick $taskbar 80 24
    $menu = Wait-Window { Find-Menu $hostProc.Pid } 5000 100
    if ($menu) {
        $menuPath = Join-Path $OutDir 'taskbar-context-menu.png'
        $cap = Capture-Window $menu $menuPath
        $menuOk = $true
        Log "MENU_OPEN rect=$($menu.X),$($menu.Y),$($menu.W),$($menu.H) capture=$cap"
        PressKey $menu 0x1B
        Start-Sleep -Milliseconds 500
        Log "MENU_ESC_CLOSED=$((Find-Menu $hostProc.Pid).Count -eq 0)"
    } else {
        Log 'MENU_NOT_FOUND'
    }

    # 2) Select first item (任务管理器) via keyboard.
    if ($menuOk) {
        RightClick $taskbar 80 24
        $menu = Wait-Window { Find-Menu $hostProc.Pid } 5000 100
        if ($menu) {
            PressKey $menu 0x28
            PressKey $menu 0x0D
            $tmActionOk = Wait-Log $taskbarLog 'taskbar-menu action=taskmanager ok=true dry_run=true' 4000
            Log "MENU_ACTION_TASKMANAGER=$tmActionOk"
            Start-Sleep -Milliseconds 300
            if (Find-Menu $hostProc.Pid) { PressKey (Find-Menu $hostProc.Pid) 0x1B }
        }
    }

    # 3) Select second item (任务栏设置) via keyboard (Down twice skips separator).
    if ($menuOk) {
        RightClick $taskbar 80 24
        $menu = Wait-Window { Find-Menu $hostProc.Pid } 5000 100
        if ($menu) {
            PressKey $menu 0x28
            PressKey $menu 0x28
            PressKey $menu 0x0D
            $settingsActionOk = Wait-Log $taskbarLog 'taskbar-menu action=taskbar-settings ok=true dry_run=true' 4000
            Log "MENU_ACTION_TASKBAR_SETTINGS=$settingsActionOk"
            Start-Sleep -Milliseconds 300
            if (Find-Menu $hostProc.Pid) { PressKey (Find-Menu $hostProc.Pid) 0x1B }
        }
    }
    if (Test-Path -LiteralPath $taskbarLog) {
        Log ("TASKBAR_LOG_TAIL`n" + ((Get-Content -LiteralPath $taskbarLog -Tail 8) -join "`n"))
    }
    Stop-Hidden $hostProc
    $hostProc = $null
    Start-Sleep -Milliseconds 500

    # 4) Task Manager Details page (GPU column) capture.
    $tmProc = Start-Hidden $tmExe '--page details' $cwd
    Log "TASKMGR_PID=$($tmProc.Pid)"
    $tmWin = Wait-Window { @([Batch3Desk]::ListWindows($desk) | Where-Object { $_.Pid -eq $tmProc.Pid -and $_.Visible -and $_.W -gt 500 -and $_.H -gt 400 } | Select-Object -First 1) } 10000 150
    if ($tmWin) {
        Start-Sleep -Milliseconds 1800
        $tmPath = Join-Path $OutDir 'taskmgr-details-gpu.png'
        $detailsCaptureOk = Capture-Window $tmWin $tmPath
        Log "TASKMGR_CAPTURE ok=$detailsCaptureOk rect=$($tmWin.X),$($tmWin.Y),$($tmWin.W),$($tmWin.H)"
    } else {
        Log 'TASKMGR_WINDOW_MISSING'
    }
} catch {
    Log "ERROR=$($_.Exception.Message)"
} finally {
    if ($hostProc) { Stop-Hidden $hostProc }
    if ($tmProc) { Stop-Hidden $tmProc }
    [void][Batch3Desk]::CloseDesktop($desk)
}
Log "RESULT_TASKBAR_MENU_OPEN=$menuOk TASKMANAGER_ACTION=$tmActionOk TASKBAR_SETTINGS_ACTION=$settingsActionOk DETAILS_CAPTURE=$detailsCaptureOk"
Get-Content -LiteralPath $logPath -Raw