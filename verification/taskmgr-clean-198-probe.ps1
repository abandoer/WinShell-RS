param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [Parameter(Mandatory = $true)][string]$OutDir,
    [string]$LogPath = ''
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class TmCleanDesk {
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
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
    [DllImport("kernel32.dll")] public static extern uint WaitForSingleObject(IntPtr h, uint ms);
    [DllImport("kernel32.dll")] public static extern bool TerminateProcess(IntPtr h, uint code);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
    public delegate bool EnumProc(IntPtr h, IntPtr lp);
    public class WinInfo { public IntPtr Hwnd; public int Pid; public int X, Y, W, H, ClientW, ClientH; public bool Visible; }
    public static WinInfo[] ListWindows(IntPtr desk) {
        var list = new List<WinInfo>();
        EnumDesktopWindows(desk, (h, lp) => {
            uint pid; GetWindowThreadProcessId(h, out pid);
            RECT r; GetWindowRect(h, out r);
            RECT c; GetClientRect(h, out c);
            list.Add(new WinInfo { Hwnd = h, Pid = (int)pid, X = r.Left, Y = r.Top, W = r.Right - r.Left, H = r.Bottom - r.Top, ClientW = c.Right - c.Left, ClientH = c.Bottom - c.Top, Visible = IsWindowVisible(h) });
            return true;
        }, IntPtr.Zero);
        return list.ToArray();
    }
}
'@

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
if ([string]::IsNullOrWhiteSpace($LogPath)) { $LogPath = Join-Path $OutDir 'taskmgr-clean.log' }
Set-Content -LiteralPath $LogPath -Value 'taskmgr-clean' -Encoding UTF8
function Log([string]$m) { Add-Content -LiteralPath $LogPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }

$desktopName = 'WinShellTmClean-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$desk = [TmCleanDesk]::CreateDesktopW($desktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
if ($desk -eq [IntPtr]::Zero) { throw "CreateDesktopW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
$proc = $null
$exitCode = 0
try {
    $env:WIN_SHELL_SURFACE = 'solid'
    $env:WIN_SHELL_THEME = 'dark'
    $exe = (Resolve-Path -LiteralPath $Exe).Path
    $si = New-Object TmCleanDesk+STARTUPINFO
    $si.cb = [Runtime.InteropServices.Marshal]::SizeOf([type][TmCleanDesk+STARTUPINFO])
    $si.lpDesktop = "WinSta0\$desktopName"
    $pi = New-Object TmCleanDesk+PROCESS_INFORMATION
    $sb = New-Object System.Text.StringBuilder ('"' + $exe + '" --page settings')
    $ok = [TmCleanDesk]::CreateProcessW($exe, $sb, [IntPtr]::Zero, [IntPtr]::Zero, $false, 0, [IntPtr]::Zero, (Split-Path -Parent $exe), [ref]$si, [ref]$pi)
    if (-not $ok) { throw "CreateProcessW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    [TmCleanDesk]::CloseHandle($pi.hThread) | Out-Null
    $proc = $pi.hProcess
    Log "TASKMGR_PID=$($pi.dwProcessId)"

    $win = $null
    $deadline = [DateTime]::UtcNow.AddMilliseconds(12000)
    while ([DateTime]::UtcNow -lt $deadline -and $null -eq $win) {
        $win = [TmCleanDesk]::ListWindows($desk) | Where-Object { $_.Pid -eq $pi.dwProcessId -and $_.Visible -and $_.W -gt 500 -and $_.H -gt 400 } | Select-Object -First 1
        if ($null -eq $win) { Start-Sleep -Milliseconds 150 }
    }
    if ($null -eq $win) { throw 'taskmgr window missing' }
    Log "TASKMGR_WINDOW=$($win.W)x$($win.H) CLIENT=$($win.ClientW)x$($win.ClientH)"
    Start-Sleep -Milliseconds 2500

    $bmp = New-Object System.Drawing.Bitmap([Math]::Max(1, $win.W), [Math]::Max(1, $win.H))
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $g.GetHdc()
    $captured = [TmCleanDesk]::PrintWindow($win.Hwnd, $hdc, 2)
    $g.ReleaseHdc($hdc); $g.Dispose()
    $outPath = Join-Path $OutDir 'taskmgr-settings-clean.png'
    if ($captured) { $bmp.Save($outPath, [System.Drawing.Imaging.ImageFormat]::Png) }
    $bmp.Dispose()
    Log "CAPTURE settings-clean=$captured path=$outPath"
    if (-not $captured) { $exitCode = 1 }
} catch {
    Log "ERROR=$($_.Exception.Message)"
    $exitCode = 1
} finally {
    if ($null -ne $proc) {
        [TmCleanDesk]::TerminateProcess($proc, 0) | Out-Null
        [TmCleanDesk]::WaitForSingleObject($proc, 2000) | Out-Null
        [TmCleanDesk]::CloseHandle($proc) | Out-Null
    }
    [TmCleanDesk]::CloseDesktop($desk) | Out-Null
}
if ($exitCode -ne 0) { exit 1 }