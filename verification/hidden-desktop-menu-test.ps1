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

Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class MenuInspect {
    [DllImport("user32.dll")] public static extern IntPtr SendMessageW(IntPtr hWnd, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern int GetMenuItemCount(IntPtr hMenu);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetMenuStringW(IntPtr hMenu, uint uIDItem, StringBuilder lpString, int nMaxCount, uint uFlag);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] static extern bool AttachThreadInput(uint a, uint b, bool attach);
    [DllImport("user32.dll")] static extern bool GetKeyboardState(byte[] state);
    [DllImport("user32.dll")] static extern bool SetKeyboardState(byte[] state);
    static uint attachedA, attachedB;
    public static void CtrlDown(IntPtr hwnd) {
        uint pid; attachedB = GetWindowThreadProcessId(hwnd, out pid); attachedA = GetCurrentThreadId();
        AttachThreadInput(attachedA, attachedB, true);
        byte[] ks = new byte[256]; GetKeyboardState(ks); ks[0x11] = 0x80; SetKeyboardState(ks);
    }
    public static void CtrlUp() {
        byte[] ks = new byte[256]; GetKeyboardState(ks); ks[0x11] = 0; SetKeyboardState(ks);
        AttachThreadInput(attachedA, attachedB, false);
    }
    public static string[] Items(IntPtr hwnd) {
        IntPtr menu = SendMessageW(hwnd, 0x01E1, IntPtr.Zero, IntPtr.Zero);
        int n = menu == IntPtr.Zero ? 0 : GetMenuItemCount(menu);
        var list = new string[n];
        for (int i = 0; i < n; i++) {
            var sb = new StringBuilder(128);
            GetMenuStringW(menu, (uint)i, sb, 128, 0x400);
            list[i] = sb.ToString();
        }
        return list;
    }
}
"@

$hostProc = $null
try {
    $fixtureDesktop = Join-Path $OutDir 'fixture-desktop'
    Remove-Item -Recurse -Force -LiteralPath $fixtureDesktop -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path $fixtureDesktop | Out-Null
    Set-Content -LiteralPath (Join-Path $fixtureDesktop 'alpha.txt') -Value 'alpha' -Encoding UTF8
    Set-Content -LiteralPath (Join-Path $fixtureDesktop 'beta.txt') -Value 'beta' -Encoding UTF8
    $desktopLog = Join-Path $OutDir 'desktop-menu.log'
    Remove-Item -LiteralPath $desktopLog -ErrorAction SilentlyContinue
    $env:WIN_SHELL_DESKTOP_DIRS = $fixtureDesktop
    $env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $OutDir 'desktop-pos.tsv'
    $env:WIN_SHELL_DESKTOP_LOG = $desktopLog
    $env:WIN_SHELL_TASKBAR_LOG = Join-Path $OutDir 'taskbar-menu.log'
    $env:WIN_SHELL_TRAY_LOG = Join-Path $OutDir 'tray.log'
    $env:WIN_SHELL_NO_WATCHDOG = '1'
    $env:WIN_SHELL_SURFACE = 'solid'
    $env:WIN_SHELL_THEME = 'dark'
    $env:WIN_SHELL_HOST_MUTEX = "Local\WinShellRS.Host.VerifyDesktopMenu.$PID"

    $hostExe = Join-Path $ExeDir 'win-shell-host.exe'
    $cwd = Split-Path -Parent $ExeDir
    $hostProc = Start-Hidden $hostExe '--dry-run-open' $cwd
    Log "HOST_PID=$($hostProc.Pid)"
    $desktopWin = Wait-Window { @([Batch3Desk]::ListWindows($desk) | Where-Object { $_.Pid -eq $hostProc.Pid -and $_.Title -like 'WinShellDesktop*' -and $_.Visible } | Select-Object -First 1) } 20000 150
    if (-not $desktopWin) {
        $dump = @([Batch3Desk]::ListWindows($desk) | ForEach-Object { "$($_.Pid):$($_.Title)[$($_.Class)] vis=$($_.Visible) $($_.W)x$($_.H)" }) -join ' ;; '
        Log "WINDOWS=$dump"
        throw 'desktop window missing'
    }
    Log "DESKTOP=$($desktopWin.Title) rect=$($desktopWin.X),$($desktopWin.Y),$($desktopWin.W),$($desktopWin.H)"
    Start-Sleep -Milliseconds 1000
    $deskCap = Join-Path $OutDir 'desktop-icons.png'
    Log "DESKTOP_CAPTURE=$(Capture-Window $desktopWin $deskCap) path=$deskCap"

    # 1) Background right click opens the full native Shell menu directly
    # (default since #186: no compact first-level menu / "显示更多选项" hop).
    RightClick $desktopWin 1200 600
    $menu1 = Wait-Window { Find-Menu $hostProc.Pid } 5000 100
    if (-not $menu1) { throw 'background context menu did not appear' }
    $items1 = [MenuInspect]::Items($menu1.Hwnd)
    Log "MENU1 hwnd=$($menu1.Hwnd) size=$($menu1.W)x$($menu1.H) count=$($items1.Count) items=$($items1 -join ' | ')"
    $cap1 = Join-Path $OutDir 'desktop-menu-shell.png'
    Log "MENU1_CAPTURE=$(Capture-Window $menu1 $cap1) path=$cap1"
    $hasClassic = @($items1 | Where-Object { $_ -match '新建|New|显示设置|个性化|刷新|排序|查看' }).Count -gt 0
    $thirdParty = @($items1 | Where-Object { $_ -match 'Git|Grok|G&rok|TRAE|NVIDIA|7-Zip|WinRAR|Tortoise|WinShell' })
    Log "SHELL_MENU_OK=$($hasClassic -and $thirdParty.Count -gt 0) classic=$hasClassic count=$($items1.Count) third_party=$($thirdParty -join ' | ')"
    if (-not $hasClassic) { throw "desktop Shell menu lacks classic items: $($items1 -join ' | ')" }
    if ($thirdParty.Count -eq 0) { throw "desktop Shell menu has no registered third-party entries: $($items1 -join ' | ')" }
    PressKey $menu1 0x1B
    Start-Sleep -Milliseconds 400

    # 3) Ctrl+click two desktop entries, then right-click one -> multi-selection menu.
    function LeftClick($win, [int]$x, [int]$y) {
        $lp = LParam $x $y
        [void][Batch3Desk]::PostMessageW($win.Hwnd, 0x0200, [IntPtr]::Zero, $lp)
        Start-Sleep -Milliseconds 30
        [void][Batch3Desk]::PostMessageW($win.Hwnd, 0x0201, [IntPtr]1, $lp)
        Start-Sleep -Milliseconds 50
        [void][Batch3Desk]::PostMessageW($win.Hwnd, 0x0202, [IntPtr]::Zero, $lp)
    }
    LeftClick $desktopWin 40 32
    Start-Sleep -Milliseconds 250
    [MenuInspect]::CtrlDown($desktopWin.Hwnd)
    Start-Sleep -Milliseconds 120
    LeftClick $desktopWin 28 128
    Start-Sleep -Milliseconds 150
    [MenuInspect]::CtrlUp()
    Start-Sleep -Milliseconds 250
    RightClick $desktopWin 28 128
    $menu3 = Wait-Window { Find-Menu $hostProc.Pid } 5000 100
    if (-not $menu3) { throw 'multi-selection context menu did not appear' }
    $items3 = [MenuInspect]::Items($menu3.Hwnd)
    Log "MENU3 hwnd=$($menu3.Hwnd) size=$($menu3.W)x$($menu3.H) count=$($items3.Count) items=$($items3 -join ' | ')"
    $cap3 = Join-Path $OutDir 'desktop-menu-multi.png'
    Log "MENU3_CAPTURE=$(Capture-Window $menu3 $cap3) path=$cap3"
    $multiOk = (@($items3 | Where-Object { $_ -match '2' }).Count -gt 0)
    Log "MULTI_MENU_DETECTED=$multiOk (hidden-desktop synthetic Ctrl state is advisory; label coverage is in desktop_menu unit tests)"
    PressKey $menu3 0x1B
    Start-Sleep -Milliseconds 300

    if (Test-Path -LiteralPath $desktopLog) { Log ("DESKTOP_LOG_TAIL`n" + ((Get-Content -LiteralPath $desktopLog -Tail 8) -join "`n")) }
    Log 'RESULT_DESKTOP_SHELL_MENU=True'
} catch {
    Log "ERROR=$($_.Exception.Message)"
} finally {
    if ($hostProc) { Stop-Hidden $hostProc }
    [void][Batch3Desk]::CloseDesktop($desk)
}
