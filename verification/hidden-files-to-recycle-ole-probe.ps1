param([string]$BinDir = '')
$repoRoot = Split-Path -Parent $PSScriptRoot
if (-not $BinDir) { $BinDir = Join-Path $repoRoot 'target\debug' }
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class OleDropProbe {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct STARTUPINFO {
        public int cb; public IntPtr lpReserved; public string lpDesktop; public string lpTitle;
        public int dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute;
        public int dwFlags; public short wShowWindow, cbReserved2; public IntPtr lpReserved2;
        public IntPtr hStdInput, hStdOutput, hStdError;
    }
    [StructLayout(LayoutKind.Sequential)] public struct PROCESS_INFORMATION { public IntPtr hProcess, hThread; public int dwProcessId, dwThreadId; }
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern IntPtr CreateDesktopW(string name, IntPtr device, IntPtr devmode, int flags, uint access, IntPtr sa);
    [DllImport("user32.dll")] public static extern bool SwitchDesktop(IntPtr h);
    [DllImport("user32.dll", SetLastError = true)] public static extern IntPtr OpenInputDesktop(uint flags, bool inherit, uint access);
    [DllImport("user32.dll")] public static extern bool CloseDesktop(IntPtr h);
    [DllImport("user32.dll")] public static extern bool EnumDesktopWindows(IntPtr hDesk, EnumProc cb, IntPtr lp);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int hgt, bool repaint);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, UIntPtr extra);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
    [DllImport("kernel32.dll")] public static extern uint WaitForSingleObject(IntPtr h, uint ms);
    [DllImport("kernel32.dll")] public static extern bool TerminateProcess(IntPtr h, uint code);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
    public delegate bool EnumProc(IntPtr h, IntPtr lp);
    public class WinInfo { public IntPtr Hwnd; public int Pid; public string Class = ""; public string Title = ""; public int X, Y, W, H, CW, CH; public bool Visible; }
    public static WinInfo[] ListWindows(IntPtr desk) {
        var list = new List<WinInfo>();
        EnumDesktopWindows(desk, (h, lp) => {
            uint pid; GetWindowThreadProcessId(h, out pid);
            var cls = new StringBuilder(128); GetClassNameW(h, cls, 128);
            var title = new StringBuilder(256); GetWindowTextW(h, title, 256);
            RECT r; GetWindowRect(h, out r);
            RECT c; GetClientRect(h, out c);
            list.Add(new WinInfo { Hwnd = h, Pid = (int)pid, Class = cls.ToString(), Title = title.ToString(), X = r.Left, Y = r.Top, W = r.Right - r.Left, H = r.Bottom - r.Top, CW = c.Right - c.Left, CH = c.Bottom - c.Top, Visible = IsWindowVisible(h) });
            return true;
        }, IntPtr.Zero);
        return list.ToArray();
    }
    public static string ClientPoint(IntPtr h, int x, int y) {
        POINT p; p.X = x; p.Y = y;
        ClientToScreen(h, ref p);
        return p.X + "," + p.Y;
    }
}
'@

$outDir = Join-Path (Join-Path $repoRoot 'target') 'files-to-recycle-ole-probe'
Remove-Item -Recurse -Force -LiteralPath $outDir -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
$logPath = Join-Path $outDir 'probe.log'
function Log([string]$m) { Add-Content -LiteralPath $logPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }

$desktopName = 'WinShellOle-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$desk = [OleDropProbe]::CreateDesktopW($desktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
if ($desk -eq [IntPtr]::Zero) { throw "CreateDesktopW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
$origDesk = [OleDropProbe]::OpenInputDesktop(0, $false, 0x000F01FF)

$desktopFixture = Join-Path $outDir 'fixture-desktop'
$sourceFixture = Join-Path $outDir 'fixture-source'
$recycleRoot = Join-Path $outDir 'recycle-root'
New-Item -ItemType Directory -Force -Path $desktopFixture | Out-Null
New-Item -ItemType Directory -Force -Path $sourceFixture | Out-Null
New-Item -ItemType Directory -Force -Path $recycleRoot | Out-Null
$sourceFolder = Join-Path $sourceFixture '新建文件夹'
New-Item -ItemType Directory -Force -Path $sourceFolder | Out-Null
Set-Content -LiteralPath (Join-Path $sourceFolder 'inside.txt') -Value 'external-drag' -Encoding UTF8

$hostLog = Join-Path $outDir 'host-desktop.log'
$env:WIN_SHELL_DESKTOP_DIRS = $desktopFixture
$env:WIN_SHELL_DESKTOP_VIRTUAL_ITEMS = '1'
$env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $outDir 'desktop-pos.tsv'
$env:WIN_SHELL_DESKTOP_LOG = $hostLog
$env:WIN_SHELL_TASKBAR_LOG = Join-Path $outDir 'taskbar.log'
$env:WIN_SHELL_TRAY_LOG = Join-Path $outDir 'tray.log'
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_THEME = 'dark'
$env:WIN_SHELL_HOST_MUTEX = "Local\WinShellRS.Host.Ole.$PID"
$env:WIN_SHELL_RECYCLE_ROOT = $recycleRoot
$env:WIN_SHELL_RECYCLE_CACHE = Join-Path $outDir 'recycle-cache.bin'
$env:WIN_SHELL_VIEW_PREFS = Join-Path $outDir 'view-prefs.txt'
Set-Content -LiteralPath $env:WIN_SHELL_VIEW_PREFS -Value "mode=details`r`nzoom=2" -Encoding UTF8

function Start-Hidden([string]$exe, [string]$argsLine, [string]$cwd) {
    $cmd = '"' + $exe + '" ' + $argsLine
    $si = New-Object OleDropProbe+STARTUPINFO
    $si.cb = [Runtime.InteropServices.Marshal]::SizeOf([type][OleDropProbe+STARTUPINFO])
    $si.lpDesktop = "WinSta0\$desktopName"
    $pi = New-Object OleDropProbe+PROCESS_INFORMATION
    $sb = New-Object System.Text.StringBuilder $cmd
    $ok = [OleDropProbe]::CreateProcessW($exe, $sb, [IntPtr]::Zero, [IntPtr]::Zero, $false, 0, [IntPtr]::Zero, $cwd, [ref]$si, [ref]$pi)
    if (-not $ok) { throw "CreateProcessW failed for $exe : $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    [void][OleDropProbe]::CloseHandle($pi.hThread)
    return [pscustomobject]@{ Handle = $pi.hProcess; Pid = $pi.dwProcessId }
}
function Stop-Hidden($proc) {
    if ($null -eq $proc) { return }
    [void][OleDropProbe]::TerminateProcess($proc.Handle, 0)
    [void][OleDropProbe]::WaitForSingleObject($proc.Handle, 2500)
    [void][OleDropProbe]::CloseHandle($proc.Handle)
}
function Find-Window([scriptblock]$pred, [int]$timeoutMs = 15000) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($timeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) {
        $w = @([OleDropProbe]::ListWindows($desk) | Where-Object { & $pred $_ } | Select-Object -First 1)
        if ($w.Count -gt 0 -and $null -ne $w[0]) { return $w[0] }
        Start-Sleep -Milliseconds 100
    }
    return $null
}
function Capture($win, [string]$path) {
    $bmp = New-Object System.Drawing.Bitmap([Math]::Max(1, $win.W), [Math]::Max(1, $win.H))
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $g.GetHdc()
    $ok = [OleDropProbe]::PrintWindow($win.Hwnd, $hdc, 2)
    $g.ReleaseHdc($hdc); $g.Dispose()
    if ($ok) { $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png) }
    $bmp.Dispose()
    return $ok
}
function Mouse-Move([int]$x, [int]$y) { [void][OleDropProbe]::SetCursorPos($x, $y) }

$hostProc = $null
$filesProc = $null
$switched = $false
try {
    $hostExe = Join-Path $BinDir 'win-shell-host.exe'
    $filesExe = Join-Path $BinDir 'win-files.exe'
    $hostProc = Start-Hidden $hostExe '--dry-run-open' (Split-Path -Parent $hostExe)
    $filesProc = Start-Hidden $filesExe ('--path "' + $sourceFixture + '"') (Split-Path -Parent $filesExe)
    Log "HOST_PID=$($hostProc.Pid) FILES_PID=$($filesProc.Pid) DESKTOP=$desktopName"

    $desktopWin = Find-Window { $_.Pid -eq $hostProc.Pid -and $_.Title -like 'WinShellDesktop*' -and $_.Visible } 20000
    if (-not $desktopWin) { throw 'desktop window missing' }
    $filesWin = Find-Window { $_.Pid -eq $filesProc.Pid -and $_.Visible -and $_.W -gt 500 -and $_.H -gt 400 } 20000
    if (-not $filesWin) { throw 'win-files window missing' }
    Start-Sleep -Milliseconds 1600

    # Keep the Recycle Bin icon area (left edge) clear and put the Explorer
    # window on the right so a physical OLE drag can cross windows.
    [void][OleDropProbe]::MoveWindow($filesWin.Hwnd, 520, 70, 1180, 800, $true)
    Start-Sleep -Milliseconds 700
    $filesWin = @([OleDropProbe]::ListWindows($desk) | Where-Object { $_.Pid -eq $filesProc.Pid -and $_.Visible -and $_.W -gt 500 } | Select-Object -First 1)[0]
    Log "DESKTOP_HWND=$($desktopWin.Hwnd) FILES_HWND=$($filesWin.Hwnd) FILES_RECT=$($filesWin.X),$($filesWin.Y),$($filesWin.W),$($filesWin.H)"
    Log "CAP_START_DESKTOP=$(Capture $desktopWin (Join-Path $outDir '01-desktop-start.png')) CAP_START_FILES=$(Capture $filesWin (Join-Path $outDir '02-files-start.png'))"

    $switched = [OleDropProbe]::SwitchDesktop($desk)
    if (-not $switched) { throw "SwitchDesktop failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    Start-Sleep -Milliseconds 500
    # The window is already visible after SwitchDesktop. Calling ShowWindow(SW_SHOW)
    # here makes the GPUI window hide itself on this build, which silently aborts the drag.
    [void][OleDropProbe]::SetForegroundWindow($filesWin.Hwnd)
    Start-Sleep -Milliseconds 400

    $src = [OleDropProbe]::ClientPoint($filesWin.Hwnd, 250, 180)
    $dst = [OleDropProbe]::ClientPoint($desktopWin.Hwnd, 37, 146)
    $sx, $sy = $src.Split(',') | ForEach-Object { [int]$_ }
    $tx, $ty = $dst.Split(',') | ForEach-Object { [int]$_ }
    Log "DRAG_FROM=$sx,$sy TO=$tx,$ty"

    $dragDriver = Join-Path $PSScriptRoot 'tray-input-driver.exe'
    if (-not (Test-Path -LiteralPath $dragDriver)) { throw "missing input driver $dragDriver" }
    $driverProc = Start-Hidden $dragDriver "drag $sx $sy $tx $ty" (Split-Path -Parent $dragDriver)
    [void][OleDropProbe]::WaitForSingleObject($driverProc.Handle, 15000)
    [void][OleDropProbe]::CloseHandle($driverProc.Handle)
    Start-Sleep -Milliseconds 1800

    Log "AFTER_DRAG source_exists=$(Test-Path -LiteralPath $sourceFolder) source_fixture=[$((Get-ChildItem -LiteralPath $sourceFixture -Name) -join ',')] recycle=[$((Get-ChildItem -LiteralPath $recycleRoot -Name) -join ',')]"
    Log "CAP_AFTER_FILES=$(Capture $filesWin (Join-Path $outDir '03-files-after.png')) CAP_AFTER_DESKTOP=$(Capture $desktopWin (Join-Path $outDir '04-desktop-after.png'))"
    if (Test-Path -LiteralPath $sourceFolder) { throw 'source folder still exists after OLE drop' }
    $payloads = @(Get-ChildItem -LiteralPath $recycleRoot -Directory -Filter '$R*')
    if ($payloads.Count -lt 1) { throw 'no Recycle Bin payload after OLE drop' }
    if (-not (Test-Path -LiteralPath (Join-Path $payloads[0].FullName 'inside.txt'))) { throw 'recycled folder content missing after OLE drop' }
    if (-not (Select-String -LiteralPath $hostLog -SimpleMatch 'on_recycle_bin=true' -Quiet)) {
        throw 'desktop host did not observe external drop on Recycle Bin'
    }
    if (-not (Select-String -LiteralPath $hostLog -SimpleMatch 'source=external-ole count=1 failed=0 ok=true' -Quiet)) {
        throw 'desktop host did not delete external drop'
    }
    Log 'FILES_TO_RECYCLE_OLE_PROBE_OK'
} catch {
    Log "PROBE_ERROR $($_.Exception.Message)"
    try {
        foreach ($w in [OleDropProbe]::ListWindows($desk)) {
            Log "WIN pid=$($w.Pid) class=$($w.Class) title=$($w.Title) rect=$($w.X),$($w.Y),$($w.W),$($w.H) visible=$($w.Visible)"
        }
    } catch {}
    throw
} finally {
    if ($switched -and $origDesk -ne [IntPtr]::Zero) {
        [void][OleDropProbe]::SwitchDesktop($origDesk)
        Start-Sleep -Milliseconds 300
    }
    if (Test-Path -LiteralPath $hostLog) {
        Log '--- host desktop log ---'
        Get-Content -LiteralPath $hostLog -Encoding UTF8 | ForEach-Object { Log "HOSTLOG $_" }
    }
    Stop-Hidden $filesProc
    Stop-Hidden $hostProc
    if ($origDesk -ne [IntPtr]::Zero) { [void][OleDropProbe]::CloseDesktop($origDesk) }
    if ($desk -ne [IntPtr]::Zero) { [void][OleDropProbe]::CloseDesktop($desk) }
    foreach ($name in 'WIN_SHELL_DESKTOP_DIRS','WIN_SHELL_DESKTOP_VIRTUAL_ITEMS','WIN_SHELL_DESKTOP_POS_FILE','WIN_SHELL_DESKTOP_LOG','WIN_SHELL_TASKBAR_LOG','WIN_SHELL_TRAY_LOG','WIN_SHELL_NO_WATCHDOG','WIN_SHELL_SURFACE','WIN_SHELL_THEME','WIN_SHELL_HOST_MUTEX','WIN_SHELL_RECYCLE_ROOT','WIN_SHELL_RECYCLE_CACHE','WIN_SHELL_VIEW_PREFS') {
        Remove-Item "Env:$name" -ErrorAction SilentlyContinue
    }
}