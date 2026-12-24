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

public static class TmUiDesk {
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
$logPath = Join-Path $OutDir 'taskmgr-ui.log'
Set-Content -LiteralPath $logPath -Value 'taskmgr-ui' -Encoding UTF8
function Log([string]$m) { Add-Content -LiteralPath $logPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }

$desktopName = 'WinShellTmUi-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$desk = [TmUiDesk]::CreateDesktopW($desktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
if ($desk -eq [IntPtr]::Zero) { throw "CreateDesktopW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
function Start-Hidden([string]$exe, [string]$argsLine, [string]$cwd) {
    $cmd = '"' + $exe + '" ' + $argsLine
    $si = New-Object TmUiDesk+STARTUPINFO
    $si.cb = [Runtime.InteropServices.Marshal]::SizeOf([type][TmUiDesk+STARTUPINFO])
    $si.lpDesktop = "WinSta0\$desktopName"
    $pi = New-Object TmUiDesk+PROCESS_INFORMATION
    $sb = New-Object System.Text.StringBuilder $cmd
    $ok = [TmUiDesk]::CreateProcessW($exe, $sb, [IntPtr]::Zero, [IntPtr]::Zero, $false, 0, [IntPtr]::Zero, $cwd, [ref]$si, [ref]$pi)
    if (-not $ok) { throw "CreateProcessW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    [TmUiDesk]::CloseHandle($pi.hThread) | Out-Null
    [pscustomobject]@{ Handle = $pi.hProcess; Pid = $pi.dwProcessId }
}
function Stop-Hidden($proc) {
    if ($null -eq $proc) { return }
    [TmUiDesk]::TerminateProcess($proc.Handle, 0) | Out-Null
    [TmUiDesk]::WaitForSingleObject($proc.Handle, 2000) | Out-Null
    [TmUiDesk]::CloseHandle($proc.Handle) | Out-Null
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
    $ok = [TmUiDesk]::PrintWindow($win.Hwnd, $hdc, 2)
    $g.ReleaseHdc($hdc); $g.Dispose()
    if ($ok) { $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png) }
    $bmp.Dispose()
    return $ok
}
function LParam([int]$X, [int]$Y) { return [IntPtr]((($Y -band 0xFFFF) -shl 16) -bor ($X -band 0xFFFF)) }
function Click-Client($win, [int]$X, [int]$Y) {
    $lp = LParam $X $Y
    [TmUiDesk]::PostMessageW($win.Hwnd, 0x0200, [IntPtr]0, $lp) | Out-Null
    Start-Sleep -Milliseconds 35
    [TmUiDesk]::PostMessageW($win.Hwnd, 0x0201, [IntPtr]1, $lp) | Out-Null
    Start-Sleep -Milliseconds 45
    [TmUiDesk]::PostMessageW($win.Hwnd, 0x0202, [IntPtr]0, $lp) | Out-Null
    Start-Sleep -Milliseconds 180
}
function RightClick-Client($win, [int]$X, [int]$Y) {
    $lp = LParam $X $Y
    [TmUiDesk]::PostMessageW($win.Hwnd, 0x0200, [IntPtr]0, $lp) | Out-Null
    Start-Sleep -Milliseconds 40
    [TmUiDesk]::PostMessageW($win.Hwnd, 0x0204, [IntPtr]2, $lp) | Out-Null
    Start-Sleep -Milliseconds 50
    [TmUiDesk]::PostMessageW($win.Hwnd, 0x0205, [IntPtr]0, $lp) | Out-Null
    Start-Sleep -Milliseconds 250
}

$procs = New-Object System.Collections.ArrayList
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$approvedKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run'
$probeName = 'AAA WinShell Startup UI Probe'
$hadApprovedKey = Test-Path -LiteralPath $approvedKey
if (-not $hadApprovedKey) { New-Item -Path $approvedKey -Force | Out-Null }
Set-ItemProperty -Path $runKey -Name $probeName -Value '"C:\Windows\System32\cmd.exe" /c exit'
Remove-ItemProperty -Path $approvedKey -Name $probeName -ErrorAction SilentlyContinue
try {
    $env:WIN_SHELL_SURFACE = 'solid'
    $env:WIN_SHELL_THEME = 'dark'
    $cwd = Split-Path -Parent $ExeDir
    $fixtureExe = Join-Path (Split-Path -Parent $ExeDir) 'verification\multi-window-fixture.exe'
    if (-not (Test-Path -LiteralPath $fixtureExe)) { $fixtureExe = "$(Split-Path -Parent $PSScriptRoot)\verification\multi-window-fixture.exe" }
    $f1 = Start-Hidden $fixtureExe '2 "AlignFixtureA"' $cwd
    $f2 = Start-Hidden $fixtureExe '2 "AlignFixtureB"' $cwd
    [void]$procs.Add($f1); [void]$procs.Add($f2)

    $tmExe = Join-Path $ExeDir 'win-taskmgr.exe'
    $tmProc = Start-Hidden $tmExe '--page processes' $cwd
    [void]$procs.Add($tmProc)
    Log "TASKMGR_PID=$($tmProc.Pid)"
    $tmWin = Wait-Window { @([TmUiDesk]::ListWindows($desk) | Where-Object { $_.Pid -eq $tmProc.Pid -and $_.Visible -and $_.W -gt 500 -and $_.H -gt 400 } | Select-Object -First 1) } 12000 150
    if (-not $tmWin) { Log 'TASKMGR_WINDOW_MISSING'; throw 'taskmgr window missing' }
    Log "TASKMGR_WINDOW=$($tmWin.X),$($tmWin.Y),$($tmWin.W),$($tmWin.H) CLIENT=$($tmWin.ClientW)x$($tmWin.ClientH)"
    Start-Sleep -Milliseconds 3000
    $p1 = Join-Path $OutDir 'taskmgr-processes-collapsed.png'
    Log "CAPTURE processes-collapsed=$((Capture-Window $tmWin $p1))"

    # Click the chevron of the collapsed `multi-window-fixture (2)` group to expand it.
    $sx = $tmWin.ClientW / 1220.0
    $sy = $tmWin.ClientH / 780.0
    Click-Client $tmWin ([int](270 * $sx)) ([int](354 * $sy))
    Start-Sleep -Milliseconds 650
    $pExpanded = Join-Path $OutDir 'taskmgr-processes-expanded.png'
    Log "CAPTURE processes-expanded=$((Capture-Window $tmWin $pExpanded))"
    Click-Client $tmWin ([int](270 * $sx)) ([int](354 * $sy))
    Start-Sleep -Milliseconds 400

    # Switch to startup apps page by clicking left navigation rail item 5 (启动应用).
    Click-Client $tmWin ([int](70 * $sx)) ([int](226 * $sy))
    Start-Sleep -Milliseconds 1000
    $p2 = Join-Path $OutDir 'taskmgr-startup.png'
    Log "CAPTURE startup=$((Capture-Window $tmWin $p2))"

    # Right click the first startup row (the temporary AAA probe).
    RightClick-Client $tmWin ([int](520 * $sx)) ([int](201 * $sy))
    Start-Sleep -Milliseconds 500
    $p3 = Join-Path $OutDir 'taskmgr-startup-menu.png'
    Log "CAPTURE startup-menu=$((Capture-Window $tmWin $p3))"

    # Choose the first menu item (禁用) and verify StartupApproved flips to disabled.
    Click-Client $tmWin ([int](580 * $sx)) ([int](221 * $sy))
    Start-Sleep -Milliseconds 900
    $disabledBytes = Get-ItemProperty -Path $approvedKey -Name $probeName -ErrorAction SilentlyContinue
    $disabledValue = if ($null -ne $disabledBytes) { $disabledBytes.$probeName } else { $null }
    $disabledFlag = ($null -ne $disabledValue -and $disabledValue[0] -band 1) -eq 1
    Log "MENU_DISABLE_REGISTRY_DISABLED=$disabledFlag"
    $p4 = Join-Path $OutDir 'taskmgr-startup-disabled.png'
    Log "CAPTURE startup-disabled=$((Capture-Window $tmWin $p4))"

    # Right click again while the 6 s green action bar is still visible (row shifted +35 px)
    # and choose the first menu item (启用); verify re-enabled.
    RightClick-Client $tmWin ([int](520 * $sx)) ([int](236 * $sy))
    Start-Sleep -Milliseconds 450
    Click-Client $tmWin ([int](580 * $sx)) ([int](256 * $sy))
    Start-Sleep -Milliseconds 900
    $enabledBytes = Get-ItemProperty -Path $approvedKey -Name $probeName -ErrorAction SilentlyContinue
    $enabledValue = if ($null -ne $enabledBytes) { $enabledBytes.$probeName } else { $null }
    $enabledFlag = ($null -ne $enabledValue -and ($enabledValue[0] -band 1) -eq 0)
    Log "MENU_ENABLE_REGISTRY_ENABLED=$enabledFlag"
    $p5 = Join-Path $OutDir 'taskmgr-startup-enabled.png'
    Log "CAPTURE startup-enabled=$((Capture-Window $tmWin $p5))"
    $ok = $disabledFlag -and $enabledFlag
    Log "RESULT_TASKMGR_CONTEXT_MENU=$ok"
    if (-not $ok) { $script:exitCode = 1 }
} catch {
    Log "ERROR=$($_.Exception.Message)"
} finally {
    foreach ($p in $procs) { Stop-Hidden $p }
    Remove-ItemProperty -Path $runKey -Name $probeName -ErrorAction SilentlyContinue
    Remove-ItemProperty -Path $approvedKey -Name $probeName -ErrorAction SilentlyContinue
    if (-not $hadApprovedKey) { Remove-Item -Path $approvedKey -Force -ErrorAction SilentlyContinue }
    [TmUiDesk]::CloseDesktop($desk) | Out-Null
}
if ($script:exitCode -eq 1) { exit 1 }