param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [Parameter(Mandatory = $true)][string]$WorkRoot
)
$ErrorActionPreference = 'Stop'
Add-Type @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class CwdDesk {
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
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
    [DllImport("kernel32.dll")] public static extern uint WaitForSingleObject(IntPtr h, uint ms);
    [DllImport("kernel32.dll")] public static extern bool TerminateProcess(IntPtr h, uint code);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
    [DllImport("kernel32.dll")] public static extern bool GetExitCodeProcess(IntPtr h, out uint code);
    public delegate bool EnumProc(IntPtr h, IntPtr lp);
    public class WinInfo { public IntPtr Hwnd; public int Pid; public string Class = ""; public string Title = ""; public bool Visible; }
    public static WinInfo[] ListWindows(IntPtr desk, int pid) {
        var list = new List<WinInfo>();
        EnumDesktopWindows(desk, (h, lp) => {
            uint wpid; GetWindowThreadProcessId(h, out wpid);
            if ((int)wpid != pid) return true;
            var cls = new StringBuilder(128); GetClassNameW(h, cls, 128);
            var title = new StringBuilder(256); GetWindowTextW(h, title, 256);
            list.Add(new WinInfo { Hwnd = h, Pid = (int)wpid, Class = cls.ToString(), Title = title.ToString(), Visible = IsWindowVisible(h) });
            return true;
        }, IntPtr.Zero);
        return list.ToArray();
    }
}
'@

New-Item -ItemType Directory -Force -Path $WorkRoot | Out-Null
$desktopName = 'WinShellCwd-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$desk = [CwdDesk]::CreateDesktopW($desktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
if ($desk -eq [IntPtr]::Zero) { throw "CreateDesktopW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }

function Start-Hidden([string]$exe, [string]$argsLine, [string]$cwd) {
    $cmd = '"' + $exe + '" ' + $argsLine
    $si = New-Object CwdDesk+STARTUPINFO
    $si.cb = [Runtime.InteropServices.Marshal]::SizeOf([type][CwdDesk+STARTUPINFO])
    $si.lpDesktop = "WinSta0\$desktopName"
    $pi = New-Object CwdDesk+PROCESS_INFORMATION
    $sb = New-Object System.Text.StringBuilder $cmd
    $ok = [CwdDesk]::CreateProcessW($exe, $sb, [IntPtr]::Zero, [IntPtr]::Zero, $false, 0, [IntPtr]::Zero, $cwd, [ref]$si, [ref]$pi)
    if (-not $ok) { throw "CreateProcessW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    [CwdDesk]::CloseHandle($pi.hThread) | Out-Null
    [pscustomobject]@{ Handle = $pi.hProcess; Pid = $pi.dwProcessId }
}
function Wait-Window($deskHandle, [int]$pidValue, [int]$TimeoutMs = 15000) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($TimeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) {
        $wins = [CwdDesk]::ListWindows($deskHandle, $pidValue) | Where-Object { $_.Visible -and ($_.Class -eq 'Zed::Window' -or $_.Title -like '*资源管理器*') }
        if ($wins.Count -gt 0) { return $wins | Select-Object -First 1 }
        Start-Sleep -Milliseconds 150
    }
    return $null
}
function Stop-Hidden($proc) {
    if ($null -eq $proc) { return }
    [CwdDesk]::TerminateProcess($proc.Handle, 0) | Out-Null
    [CwdDesk]::WaitForSingleObject($proc.Handle, 3000) | Out-Null
    [CwdDesk]::CloseHandle($proc.Handle) | Out-Null
}

$script:failed = $false
$runs = @(
    @{ Name = 'this-pc-cwd'; Args = 'files --this-pc'; Relative = $false },
    @{ Name = 'relative-path-cwd'; Args = 'files --path child'; Relative = $true }
)
try {
    foreach ($run in $runs) {
        $locked = Join-Path $WorkRoot ("locked-" + $run.Name)
        if (Test-Path -LiteralPath $locked) { Remove-Item -LiteralPath $locked -Recurse -Force }
        New-Item -ItemType Directory -Force -Path $locked | Out-Null
        Set-Content -LiteralPath (Join-Path $locked 'marker.txt') -Value 'marker' -Encoding UTF8
        New-Item -ItemType Directory -Force -Path (Join-Path $locked 'child') | Out-Null
        $proc = Start-Hidden $Exe $run.Args $locked
        $win = Wait-Window $desk $proc.Pid
        if ($null -eq $win) {
            "RESULT $($run.Name) WINDOW=false PID=$($proc.Pid)"
            $script:failed = $true
        } else {
            $renamed = $locked + '-renamed'
            if (Test-Path -LiteralPath $renamed) { Remove-Item -LiteralPath $renamed -Recurse -Force }
            $renameOk = $false
            $renameErr = ''
            try {
                Rename-Item -LiteralPath $locked -NewName ([IO.Path]::GetFileName($renamed)) -ErrorAction Stop
                $renameOk = $true
            } catch {
                $renameErr = $_.Exception.Message
            }
            $title = ($win.Title -replace '"', '')
            $class = ($win.Class -replace '"', '')
            $errText = ($renameErr -replace '"', "'")
            "RESULT $($run.Name) WINDOW=true TITLE=`"$title`" CLASS=`"$class`" RENAME_OK=$renameOk ERR=`"$errText`""
            if (-not $renameOk) { $script:failed = $true }
            if (Test-Path -LiteralPath $renamed) { Remove-Item -LiteralPath $renamed -Recurse -Force }
        }
        Stop-Hidden $proc
        if (Test-Path -LiteralPath $locked) { Remove-Item -LiteralPath $locked -Recurse -Force }
    }
} finally {
    [CwdDesk]::CloseDesktop($desk) | Out-Null
}
if ($script:failed) { exit 1 }