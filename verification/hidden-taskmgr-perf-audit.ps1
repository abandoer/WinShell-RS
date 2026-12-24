param(
    [Parameter(Mandatory = $true)][string]$ExeDir,
    [Parameter(Mandatory = $true)][string]$OutDir,
    [int]$Disk1RowIndex = -1,
    [int]$NetworkRowIndex = -1
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class PerfAuditDesk {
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
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr w, IntPtr l);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
    [DllImport("kernel32.dll")] public static extern uint WaitForSingleObject(IntPtr h, uint ms);
    [DllImport("kernel32.dll")] public static extern bool TerminateProcess(IntPtr h, uint code);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
    public delegate bool EnumProc(IntPtr h, IntPtr lp);
    public class WinInfo { public IntPtr Hwnd; public int Pid; public string Class = ""; public string Title = ""; public int X, Y, W, H, ClientW, ClientH; public bool Visible; }
    public static WinInfo[] ListWindows(IntPtr desk) {
        var list = new List<WinInfo>();
        EnumDesktopWindows(desk, (h, lp) => {
            uint pid; GetWindowThreadProcessId(h, out pid);
            var cls = new StringBuilder(128); GetClassNameW(h, cls, 128);
            var title = new StringBuilder(256); GetWindowTextW(h, title, 256);
            RECT r; GetWindowRect(h, out r);
            RECT c; GetClientRect(h, out c);
            list.Add(new WinInfo { Hwnd = h, Pid = (int)pid, Class = cls.ToString(), Title = title.ToString(), X = r.Left, Y = r.Top, W = r.Right - r.Left, H = r.Bottom - r.Top, ClientW = c.Right - c.Left, ClientH = c.Bottom - c.Top, Visible = IsWindowVisible(h) });
            return true;
        }, IntPtr.Zero);
        return list.ToArray();
    }
}
'@

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$logPath = Join-Path $OutDir 'taskmgr-perf-audit.log'
Set-Content -LiteralPath $logPath -Value 'taskmgr-perf-audit' -Encoding UTF8
function Log([string]$m) { Add-Content -LiteralPath $logPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }

$desktopName = 'WinShellPerf-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$desk = [PerfAuditDesk]::CreateDesktopW($desktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
if ($desk -eq [IntPtr]::Zero) { throw "CreateDesktopW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
function Start-Hidden([string]$exe, [string]$argsLine, [string]$cwd) {
    $cmd = '"' + $exe + '" ' + $argsLine
    $si = New-Object PerfAuditDesk+STARTUPINFO
    $si.cb = [Runtime.InteropServices.Marshal]::SizeOf([type][PerfAuditDesk+STARTUPINFO])
    $si.lpDesktop = "WinSta0\$desktopName"
    $pi = New-Object PerfAuditDesk+PROCESS_INFORMATION
    $sb = New-Object System.Text.StringBuilder $cmd
    $ok = [PerfAuditDesk]::CreateProcessW($exe, $sb, [IntPtr]::Zero, [IntPtr]::Zero, $false, 0, [IntPtr]::Zero, $cwd, [ref]$si, [ref]$pi)
    if (-not $ok) { throw "CreateProcessW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    [PerfAuditDesk]::CloseHandle($pi.hThread) | Out-Null
    [pscustomobject]@{ Handle = $pi.hProcess; Pid = $pi.dwProcessId }
}
function Stop-Hidden($proc) {
    if ($null -eq $proc) { return }
    [PerfAuditDesk]::TerminateProcess($proc.Handle, 0) | Out-Null
    [PerfAuditDesk]::WaitForSingleObject($proc.Handle, 2000) | Out-Null
    [PerfAuditDesk]::CloseHandle($proc.Handle) | Out-Null
}
function Wait-Window([scriptblock]$probe, [int]$TimeoutMs = 12000, [int]$StepMs = 150) {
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
    $ok = [PerfAuditDesk]::PrintWindow($win.Hwnd, $hdc, 2)
    $g.ReleaseHdc($hdc); $g.Dispose()
    if ($ok) { $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png) }
    $bmp.Dispose()
    return $ok
}
function LParam([int]$X, [int]$Y) { return [IntPtr]((($Y -band 0xFFFF) -shl 16) -bor ($X -band 0xFFFF)) }
function Click-Client($win, [int]$X, [int]$Y) {
    $lp = LParam $X $Y
    [PerfAuditDesk]::PostMessageW($win.Hwnd, 0x0200, [IntPtr]0, $lp) | Out-Null
    Start-Sleep -Milliseconds 35
    [PerfAuditDesk]::PostMessageW($win.Hwnd, 0x0201, [IntPtr]1, $lp) | Out-Null
    Start-Sleep -Milliseconds 45
    [PerfAuditDesk]::PostMessageW($win.Hwnd, 0x0202, [IntPtr]0, $lp) | Out-Null
    Start-Sleep -Milliseconds 150
}

$tmProc = $null
$captureOk = $true
try {
    $env:WIN_SHELL_SURFACE = 'solid'
    $env:WIN_SHELL_THEME = 'dark'
    $tmExe = Join-Path $ExeDir 'win-taskmgr.exe'
    $cwd = Split-Path -Parent $ExeDir
    $tmProc = Start-Hidden $tmExe '--page performance' $cwd
    Log "TASKMGR_PID=$($tmProc.Pid)"
    $tmWin = Wait-Window { @([PerfAuditDesk]::ListWindows($desk) | Where-Object { $_.Pid -eq $tmProc.Pid -and $_.Visible -and $_.W -gt 500 -and $_.H -gt 400 } | Select-Object -First 1) } 12000 150
    if (-not $tmWin) {
        Log 'TASKMGR_WINDOW_MISSING'
        throw 'taskmgr window missing'
    }
    Log "TASKMGR_WINDOW=$($tmWin.X),$($tmWin.Y),$($tmWin.W),$($tmWin.H) CLIENT=$($tmWin.ClientW)x$($tmWin.ClientH)"
    Start-Sleep -Milliseconds 5200
    $cpuPath = Join-Path $OutDir 'taskmgr-perf-cpu.png'
    $ok = Capture-Window $tmWin $cpuPath
    Log "CAPTURE cpu ok=$ok path=$cpuPath"
    $captureOk = $captureOk -and $ok

    $sx = $tmWin.ClientW / 1220.0
    $sy = $tmWin.ClientH / 780.0
    Log "SCALE=$sx,$sy"
    # Resource list: x=236 sidebar + center of 248px list; row height 62 + 4 gap after 40px top bar + 8px padding.
    Click-Client $tmWin ([int](360 * $sx)) ([int](145 * $sy))
    Start-Sleep -Milliseconds 850
    $memPath = Join-Path $OutDir 'taskmgr-perf-mem.png'
    $ok = Capture-Window $tmWin $memPath
    Log "CAPTURE memory ok=$ok path=$memPath"
    $captureOk = $captureOk -and $ok

    Click-Client $tmWin ([int](360 * $sx)) ([int](211 * $sy))
    Start-Sleep -Milliseconds 850
    $diskPath = Join-Path $OutDir 'taskmgr-perf-disk0.png'
    $ok = Capture-Window $tmWin $diskPath
    Log "CAPTURE disk0 ok=$ok path=$diskPath"
    $captureOk = $captureOk -and $ok

    if ($Disk1RowIndex -ge 0) {
        Click-Client $tmWin ([int](360 * $sx)) ([int]((79 + 66 * $Disk1RowIndex) * $sy))
        Start-Sleep -Milliseconds 850
        $disk1Path = Join-Path $OutDir 'taskmgr-perf-disk1.png'
        $ok = Capture-Window $tmWin $disk1Path
        Log "CAPTURE disk1 ok=$ok path=$disk1Path"
        $captureOk = $captureOk -and $ok
    }
    if ($NetworkRowIndex -ge 0) {
        Click-Client $tmWin ([int](360 * $sx)) ([int]((79 + 66 * $NetworkRowIndex) * $sy))
        Start-Sleep -Milliseconds 850
        $netPath = Join-Path $OutDir 'taskmgr-perf-network.png'
        $ok = Capture-Window $tmWin $netPath
        Log "CAPTURE network ok=$ok path=$netPath"
        $captureOk = $captureOk -and $ok
    }
} catch {
    Log "ERROR=$($_.Exception.Message)"
    $captureOk = $false
} finally {
    if ($tmProc) { Stop-Hidden $tmProc }
    [void][PerfAuditDesk]::CloseDesktop($desk)
}
Log "RESULT_CAPTURE=$captureOk"
Get-Content -LiteralPath $logPath -Raw