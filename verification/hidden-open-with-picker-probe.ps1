param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [Parameter(Mandatory = $true)][string]$OutPng,
    [Parameter(Mandatory = $true)][string]$TargetFile
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class PickerDesk {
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
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
    [DllImport("kernel32.dll")] public static extern uint WaitForSingleObject(IntPtr h, uint ms);
    [DllImport("kernel32.dll")] public static extern bool TerminateProcess(IntPtr h, uint code);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
    public delegate bool EnumProc(IntPtr h, IntPtr lp);
    public class WinInfo { public IntPtr Hwnd; public int Pid; public string Class = ""; public string Title = ""; public int X, Y, W, H; public bool Visible; }
    public static WinInfo[] ListWindows(IntPtr desk, int pid) {
        var list = new List<WinInfo>();
        EnumDesktopWindows(desk, (h, lp) => {
            uint wpid; GetWindowThreadProcessId(h, out wpid);
            if ((int)wpid != pid) return true;
            var cls = new StringBuilder(128); GetClassNameW(h, cls, 128);
            var title = new StringBuilder(256); GetWindowTextW(h, title, 256);
            RECT r; GetWindowRect(h, out r);
            list.Add(new WinInfo { Hwnd = h, Pid = (int)wpid, Class = cls.ToString(), Title = title.ToString(), X = r.Left, Y = r.Top, W = r.Right - r.Left, H = r.Bottom - r.Top, Visible = IsWindowVisible(h) });
            return true;
        }, IntPtr.Zero);
        return list.ToArray();
    }
}
'@

$desktopName = 'WinShellPicker-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$desk = [PickerDesk]::CreateDesktopW($desktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
if ($desk -eq [IntPtr]::Zero) { throw "CreateDesktopW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
$proc = $null
try {
    $cmd = '"' + $Exe + '" files --open-with "' + $TargetFile + '"'
    $si = New-Object PickerDesk+STARTUPINFO
    $si.cb = [Runtime.InteropServices.Marshal]::SizeOf([type][PickerDesk+STARTUPINFO])
    $si.lpDesktop = "WinSta0\$desktopName"
    $pi = New-Object PickerDesk+PROCESS_INFORMATION
    $sb = New-Object System.Text.StringBuilder $cmd
    $ok = [PickerDesk]::CreateProcessW($Exe, $sb, [IntPtr]::Zero, [IntPtr]::Zero, $false, 0, [IntPtr]::Zero, $env:TEMP, [ref]$si, [ref]$pi)
    if (-not $ok) { throw "CreateProcessW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    [PickerDesk]::CloseHandle($pi.hThread) | Out-Null
    $proc = [pscustomobject]@{ Handle = $pi.hProcess; Pid = $pi.dwProcessId }
    $win = $null
    $deadline = [DateTime]::UtcNow.AddSeconds(15)
    while ([DateTime]::UtcNow -lt $deadline) {
        $win = [PickerDesk]::ListWindows($desk, $proc.Pid) | Where-Object { $_.Visible -and $_.W -gt 200 -and $_.H -gt 200 } | Select-Object -First 1
        if ($null -ne $win) { break }
        Start-Sleep -Milliseconds 150
    }
    if ($null -eq $win) { throw 'picker window not found' }
    Start-Sleep -Milliseconds 800
    $bmp = New-Object System.Drawing.Bitmap($win.W, $win.H)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $g.GetHdc()
    $cap = [PickerDesk]::PrintWindow($win.Hwnd, $hdc, 2)
    $g.ReleaseHdc($hdc)
    $g.Dispose()
    $bmp.Save($OutPng, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    $title = ($win.Title -replace '"', '')
    $class = ($win.Class -replace '"', '')
    "PICKER_CAPTURE_OK=$cap TITLE=`"$title`" CLASS=`"$class`" RECT=$($win.X),$($win.Y),$($win.W),$($win.H)"
} finally {
    if ($null -ne $proc) {
        [PickerDesk]::TerminateProcess($proc.Handle, 0) | Out-Null
        [PickerDesk]::WaitForSingleObject($proc.Handle, 3000) | Out-Null
        [PickerDesk]::CloseHandle($proc.Handle) | Out-Null
    }
    [PickerDesk]::CloseDesktop($desk) | Out-Null
}