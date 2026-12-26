param(
    [string]$ExeDir = "$(Split-Path -Parent $PSScriptRoot)\target\release",
    [string]$OutDir = "$(Split-Path -Parent $PSScriptRoot)\target\files-item-actions-probe"
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class FilesItemProbe {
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
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern IntPtr SendMessageW(IntPtr hWnd, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern int GetMenuItemCount(IntPtr hMenu);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetMenuStringW(IntPtr hMenu, uint uIDItem, StringBuilder lpString, int nMaxCount, uint uFlag);
    [DllImport("user32.dll")] static extern IntPtr GetSubMenu(IntPtr hMenu, int nPos);
    [DllImport("user32.dll")] static extern uint GetMenuItemID(IntPtr hMenu, int nPos);
    [DllImport("user32.dll")] static extern uint GetMenuState(IntPtr hMenu, uint uId, uint uFlags);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
    [DllImport("kernel32.dll")] public static extern uint WaitForSingleObject(IntPtr h, uint ms);
    [DllImport("kernel32.dll")] public static extern bool TerminateProcess(IntPtr h, uint code);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] static extern bool AttachThreadInput(uint a, uint b, bool attach);
    [DllImport("user32.dll")] static extern bool GetKeyboardState(byte[] state);
    [DllImport("user32.dll")] static extern bool SetKeyboardState(byte[] state);
    static uint attA, attB;
    public static void CtrlDown(IntPtr hwnd) {
        uint pid; attB = GetWindowThreadProcessId(hwnd, out pid); attA = GetCurrentThreadId();
        AttachThreadInput(attA, attB, true);
        byte[] ks = new byte[256]; GetKeyboardState(ks); ks[0x11] = 0x80; SetKeyboardState(ks);
    }
    public static void CtrlUp() {
        byte[] ks = new byte[256]; GetKeyboardState(ks); ks[0x11] = 0; SetKeyboardState(ks);
        AttachThreadInput(attA, attB, false);
    }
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
    public static IntPtr MenuOf(IntPtr menuHwnd) { return SendMessageW(menuHwnd, 0x01E1, IntPtr.Zero, IntPtr.Zero); }
    static void Walk(IntPtr menu, int depth, List<string> output) {
        int n = GetMenuItemCount(menu);
        for (int i = 0; i < n; i++) {
            var sb = new StringBuilder(240);
            GetMenuStringW(menu, (uint)i, sb, 240, 0x400);
            uint state = GetMenuState(menu, (uint)i, 0x400);
            uint id = GetMenuItemID(menu, i);
            IntPtr sub = GetSubMenu(menu, i);
            string flags = ((state & 0x3) != 0 ? "disabled " : "") + ((state & 0x8) != 0 ? "checked " : "") + (sub != IntPtr.Zero ? "submenu" : "");
            output.Add(new string(' ', depth * 2) + "[" + i + "] id=" + id + " state=0x" + state.ToString("x") + (flags.Length > 0 ? " " + flags : "") + " \"" + sb.ToString() + "\"");
            if (sub != IntPtr.Zero) Walk(sub, depth + 1, output);
        }
    }
    public static string[] MenuTree(IntPtr menuHwnd) {
        IntPtr menu = MenuOf(menuHwnd);
        var output = new List<string>();
        if (menu != IntPtr.Zero) Walk(menu, 0, output);
        return output.ToArray();
    }
    public static int SelectLabel(IntPtr menuHwnd, string contains, out string detail) {
        IntPtr menu = MenuOf(menuHwnd);
        int n = GetMenuItemCount(menu);
        int target = -1;
        for (int i = 0; i < n; i++) {
            var sb = new StringBuilder(240);
            GetMenuStringW(menu, (uint)i, sb, 240, 0x400);
            if (sb.ToString().Contains(contains)) { target = i; break; }
        }
        if (target < 0) { detail = "not_found"; return 0; }
        uint state = GetMenuState(menu, (uint)target, 0x400);
        if ((state & 0x3) != 0) { detail = "disabled"; return -2; }
        int after = 0;
        for (int i = target + 1; i < n; i++) {
            var sb = new StringBuilder(240);
            GetMenuStringW(menu, (uint)i, sb, 240, 0x400);
            uint st = GetMenuState(menu, (uint)i, 0x400);
            if (sb.Length > 0 && (st & 0x3) == 0) after++;
        }
        detail = "target=" + target + " selectable_after=" + after + " up=" + (after + 1);
        for (int k = 0; k < after + 1; k++) {
            PostMessageW(menuHwnd, 0x0100, (IntPtr)0x26, IntPtr.Zero);
            System.Threading.Thread.Sleep(45);
            PostMessageW(menuHwnd, 0x0101, (IntPtr)0x26, IntPtr.Zero);
            System.Threading.Thread.Sleep(35);
        }
        PostMessageW(menuHwnd, 0x0100, (IntPtr)0x0D, IntPtr.Zero);
        System.Threading.Thread.Sleep(40);
        PostMessageW(menuHwnd, 0x0101, (IntPtr)0x0D, IntPtr.Zero);
        return 1;
    }
}
'@

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$logPath = Join-Path $OutDir 'probe.log'
Set-Content -LiteralPath $logPath -Value 'files-item-menu-probe' -Encoding UTF8
function Log([string]$m) { Add-Content -LiteralPath $logPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }

$desktopName = 'WinShellFilesItem-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$desk = [FilesItemProbe]::CreateDesktopW($desktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
if ($desk -eq [IntPtr]::Zero) { throw "CreateDesktopW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
function Start-Hidden([string]$exe, [string]$argsLine, [string]$cwd) {
    $cmd = '"' + $exe + '" ' + $argsLine
    $si = New-Object FilesItemProbe+STARTUPINFO
    $si.cb = [Runtime.InteropServices.Marshal]::SizeOf([type][FilesItemProbe+STARTUPINFO])
    $si.lpDesktop = "WinSta0\$desktopName"
    $pi = New-Object FilesItemProbe+PROCESS_INFORMATION
    $sb = New-Object System.Text.StringBuilder $cmd
    $ok = [FilesItemProbe]::CreateProcessW($exe, $sb, [IntPtr]::Zero, [IntPtr]::Zero, $false, 0, [IntPtr]::Zero, $cwd, [ref]$si, [ref]$pi)
    if (-not $ok) { throw "CreateProcessW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    [void][FilesItemProbe]::CloseHandle($pi.hThread)
    [pscustomobject]@{ Handle = $pi.hProcess; Pid = $pi.dwProcessId }
}
function Stop-Hidden($proc) {
    if ($null -eq $proc) { return }
    [void][FilesItemProbe]::TerminateProcess($proc.Handle, 0)
    [void][FilesItemProbe]::WaitForSingleObject($proc.Handle, 2000)
    [void][FilesItemProbe]::CloseHandle($proc.Handle)
}
function Wait-Window([scriptblock]$probe, [int]$TimeoutMs = 12000) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($TimeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) {
        $w = & $probe
        if ($null -ne $w) { return $w }
        Start-Sleep -Milliseconds 100
    }
    return $null
}
function Capture($win, [string]$path) {
    $bmp = New-Object System.Drawing.Bitmap([Math]::Max(1, $win.W), [Math]::Max(1, $win.H))
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $g.GetHdc()
    $ok = [FilesItemProbe]::PrintWindow($win.Hwnd, $hdc, 2)
    $g.ReleaseHdc($hdc); $g.Dispose()
    if ($ok) { $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png) }
    $bmp.Dispose()
    return $ok
}
function LParam([int]$x, [int]$y) { return [IntPtr](((($y -band 0xFFFF)) -shl 16) -bor ($x -band 0xFFFF)) }
function LeftClick($win, [int]$x, [int]$y) {
    $lp = LParam $x $y
    [void][FilesItemProbe]::PostMessageW($win.Hwnd, 0x0200, [IntPtr]::Zero, $lp)
    Start-Sleep -Milliseconds 30
    [void][FilesItemProbe]::PostMessageW($win.Hwnd, 0x0201, [IntPtr]1, $lp)
    Start-Sleep -Milliseconds 50
    [void][FilesItemProbe]::PostMessageW($win.Hwnd, 0x0202, [IntPtr]::Zero, $lp)
    Start-Sleep -Milliseconds 150
}
function RightClick($win, [int]$x, [int]$y) {
    $lp = LParam $x $y
    [void][FilesItemProbe]::PostMessageW($win.Hwnd, 0x0200, [IntPtr]::Zero, $lp)
    Start-Sleep -Milliseconds 30
    [void][FilesItemProbe]::PostMessageW($win.Hwnd, 0x0204, [IntPtr]2, $lp)
    Start-Sleep -Milliseconds 60
    [void][FilesItemProbe]::PostMessageW($win.Hwnd, 0x0205, [IntPtr]::Zero, $lp)
}
function Find-Menu([int]$pidValue) {
    return @([FilesItemProbe]::ListWindows($desk) | Where-Object { $_.Class -eq '#32768' -and $_.Visible -and $_.Pid -eq $pidValue } | Select-Object -First 1)
}
function PressKey($win, [int]$vk) {
    [void][FilesItemProbe]::PostMessageW($win.Hwnd, 0x0100, [IntPtr]$vk, [IntPtr]::Zero)
    Start-Sleep -Milliseconds 60
    [void][FilesItemProbe]::PostMessageW($win.Hwnd, 0x0101, [IntPtr]$vk, [IntPtr]::Zero)
}

$filesProc = $null
try {
    $fixture = Join-Path $OutDir 'fixture'
    $recycleRoot = Join-Path $OutDir 'recycle-root'
    Remove-Item -Recurse -Force -LiteralPath $fixture -ErrorAction SilentlyContinue
    Remove-Item -Recurse -Force -LiteralPath $recycleRoot -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path $fixture | Out-Null
    New-Item -ItemType Directory -Force -Path $recycleRoot | Out-Null
    Set-Content -LiteralPath (Join-Path $fixture 'alpha.txt') -Value 'alpha' -Encoding UTF8
    Set-Content -LiteralPath (Join-Path $fixture 'beta.txt') -Value 'beta' -Encoding UTF8
    $env:WIN_SHELL_RECYCLE_ROOT = $recycleRoot
    $env:WIN_SHELL_RECYCLE_CACHE = (Join-Path $OutDir 'recycle-cache.bin')
    $env:WIN_SHELL_VIEW_PREFS = Join-Path $OutDir 'view-prefs.txt'
    Set-Content -LiteralPath $env:WIN_SHELL_VIEW_PREFS -Value "mode=details`r`nzoom=2" -Encoding UTF8
    $exe = Join-Path $ExeDir 'win-files.exe'
    $cwd = Split-Path -Parent $ExeDir
    $filesProc = Start-Hidden $exe ('--path "' + $fixture + '"') $cwd
    Log "FILES_PID=$($filesProc.Pid)"
    $win = Wait-Window { @([FilesItemProbe]::ListWindows($desk) | Where-Object { $_.Pid -eq $filesProc.Pid -and $_.Visible -and $_.W -gt 500 -and $_.H -gt 400 } | Select-Object -First 1) } 15000
    if (-not $win) { throw 'win-files window missing' }
    Start-Sleep -Milliseconds 1400

    LeftClick $win 250 180
    Start-Sleep -Milliseconds 250
    RightClick $win 250 180
    $menu = Wait-Window { Find-Menu $filesProc.Pid } 5000
    if (-not $menu) { throw 'item menu missing' }
    Log "ITEM_MENU hwnd=$($menu.Hwnd) size=$($menu.W)x$($menu.H)"
    $tree = [FilesItemProbe]::MenuTree($menu.Hwnd)
    foreach ($line in $tree) { Log "  TREE $line" }
    Log "ITEM_MENU_CAP=$(Capture $menu (Join-Path $OutDir '01-item-menu.png'))"
    $delLabel = ([char[]](0x5220,0x9664) -join '')
    $detail = ''
    $sel = [FilesItemProbe]::SelectLabel($menu.Hwnd, $delLabel, [ref]$detail)
    Log "SELECT_DELETE=$sel detail=$detail"
    Start-Sleep -Milliseconds 800
    $alpha = Join-Path $fixture 'alpha.txt'
    Log "BEFORE_CONFIRM ALPHA_EXISTS=$(Test-Path -LiteralPath $alpha) FIXTURE=[$((Get-ChildItem -LiteralPath $fixture -Name) -join ',')] CAP=$(Capture $win (Join-Path $OutDir '02-delete-prompt.png'))"
    PressKey $win 0x0D
    Start-Sleep -Milliseconds 1000
    Log "AFTER_CONFIRM ALPHA_EXISTS=$(Test-Path -LiteralPath $alpha) FIXTURE=[$((Get-ChildItem -LiteralPath $fixture -Name) -join ',')] RECYCLE=[$((Get-ChildItem -LiteralPath $recycleRoot -Recurse -File -Name) -join ',')] CAP=$(Capture $win (Join-Path $OutDir '03-after-delete.png'))"

    RightClick $win 800 600
    $menu = Wait-Window { Find-Menu $filesProc.Pid } 5000
    if (-not $menu) { throw 'background menu missing' }
    Log "BG_MENU hwnd=$($menu.Hwnd) size=$($menu.W)x$($menu.H)"
    $tree = [FilesItemProbe]::MenuTree($menu.Hwnd)
    foreach ($line in $tree) { Log "  TREE $line" }
    $detail = ''
    $sel = [FilesItemProbe]::SelectLabel($menu.Hwnd, 'Ctrl+Z', [ref]$detail)
    Log "SELECT_UNDO=$sel detail=$detail"
    Start-Sleep -Milliseconds 1500
    Log "ALPHA_EXISTS_AFTER_UNDO=$(Test-Path -LiteralPath $alpha) FIXTURE=[$((Get-ChildItem -LiteralPath $fixture -Name) -join ',')] CAP=$(Capture $win (Join-Path $OutDir '04-after-undo.png'))"
    $beta = Join-Path $fixture 'beta.txt'
    Log "=== MULTI SELECT (marquee) ==="
    $dragLp = LParam 500 400
    [void][FilesItemProbe]::PostMessageW($win.Hwnd, 0x0200, [IntPtr]::Zero, $dragLp)
    Start-Sleep -Milliseconds 60
    [void][FilesItemProbe]::PostMessageW($win.Hwnd, 0x0201, [IntPtr]1, $dragLp)
    Start-Sleep -Milliseconds 80
    foreach ($pt in @(@(480,350), @(420,280), @(360,220), @(300,180), @(260,160))) {
        $mvLp = LParam $pt[0] $pt[1]
        [void][FilesItemProbe]::PostMessageW($win.Hwnd, 0x0200, [IntPtr]1, $mvLp)
        Start-Sleep -Milliseconds 70
    }
    [void][FilesItemProbe]::PostMessageW($win.Hwnd, 0x0202, [IntPtr]::Zero, (LParam 260 160))
    Start-Sleep -Milliseconds 350
    Log "MULTI_SELECT_CAP=$(Capture $win (Join-Path $OutDir '05-multi-selected.png'))"
    RightClick $win 250 212
    $menu = Wait-Window { Find-Menu $filesProc.Pid } 5000
    if (-not $menu) { throw 'multi item menu missing' }
    Log "MULTI_MENU hwnd=$($menu.Hwnd) size=$($menu.W)x$($menu.H)"
    foreach ($line in ([FilesItemProbe]::MenuTree($menu.Hwnd))) { if ($line -match 'Delete|delete|Control') { Log "  MULTI_TREE $line" } }
    $detail = ''
    $sel = [FilesItemProbe]::SelectLabel($menu.Hwnd, $delLabel, [ref]$detail)
    Log "MULTI_SELECT_DELETE=$sel detail=$detail"
    Start-Sleep -Milliseconds 800
    Log "MULTI_BEFORE_CONFIRM ALPHA=$(Test-Path -LiteralPath $alpha) BETA=$(Test-Path -LiteralPath $beta) CAP=$(Capture $win (Join-Path $OutDir '06-multi-delete-prompt.png'))"
    PressKey $win 0x0D
    Start-Sleep -Milliseconds 1200
    Log "MULTI_AFTER_DELETE ALPHA=$(Test-Path -LiteralPath $alpha) BETA=$(Test-Path -LiteralPath $beta) FIXTURE=[$((Get-ChildItem -LiteralPath $fixture -Name) -join ',')] RECYCLE=[$((Get-ChildItem -LiteralPath $recycleRoot -Recurse -File -Name) -join ',')] CAP=$(Capture $win (Join-Path $OutDir '07-multi-after-delete.png'))"
    RightClick $win 800 600
    $menu = Wait-Window { Find-Menu $filesProc.Pid } 5000
    if (-not $menu) { throw 'background menu missing after multi delete' }
    $detail = ''
    $sel = [FilesItemProbe]::SelectLabel($menu.Hwnd, 'Ctrl+Z', [ref]$detail)
    Log "MULTI_SELECT_UNDO=$sel detail=$detail"
    Start-Sleep -Milliseconds 1600
    Log "MULTI_AFTER_UNDO ALPHA=$(Test-Path -LiteralPath $alpha) BETA=$(Test-Path -LiteralPath $beta) FIXTURE=[$((Get-ChildItem -LiteralPath $fixture -Name) -join ',')] CAP=$(Capture $win (Join-Path $OutDir '08-multi-after-undo.png'))"
    Log "=== ITEM PROPERTIES ==="
    LeftClick $win 250 180
    Start-Sleep -Milliseconds 250
    RightClick $win 250 180
    $menu = Wait-Window { Find-Menu $filesProc.Pid } 5000
    if (-not $menu) { throw 'item menu missing for properties' }
    $detail = ''
    $propLabel = ([char[]](0x5C5E,0x6027) -join '')
    $sel = [FilesItemProbe]::SelectLabel($menu.Hwnd, $propLabel, [ref]$detail)
    Log "SELECT_PROPERTIES=$sel detail=$detail"
    Start-Sleep -Milliseconds 1800
    $visAll = @([FilesItemProbe]::ListWindows($desk) | Where-Object { $_.Visible })
    Log "PROPS_VISIBLE_COUNT=$($visAll.Count)"
    foreach ($w in $visAll) { Log "  VIS hwnd=$($w.Hwnd) pid=$($w.Pid) class=[$($w.Class)] title=[$($w.Title)] $($w.W)x$($w.H)" }
    $propWin = @($visAll | Where-Object { $_.Hwnd -ne $win.Hwnd -and $_.Class -ne '#32768' -and $_.W -gt 200 -and $_.H -gt 100 } | Select-Object -First 1)
    if ($propWin) {
        Log "PROPS_WINDOW hwnd=$($propWin.Hwnd) pid=$($propWin.Pid) title=$($propWin.Title) size=$($propWin.W)x$($propWin.H) cap=$(Capture $propWin (Join-Path $OutDir '09-item-properties.png'))"
        [void][FilesItemProbe]::PostMessageW($propWin.Hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)
        Start-Sleep -Milliseconds 800
        $still = @([FilesItemProbe]::ListWindows($desk) | Where-Object { $_.Hwnd -eq $propWin.Hwnd -and $_.Visible }).Count
        Log "PROPS_CLOSED=$($still -eq 0)"
    } else {
        Log 'PROPS_WINDOW=MISSING'
    }
    Log "AFTER_PROPS_CAP=$(Capture $win (Join-Path $OutDir '10-after-item-properties.png'))"

    Log "=== CREATE SHORTCUT ==="
    LeftClick $win 250 180
    Start-Sleep -Milliseconds 250
    RightClick $win 250 180
    $menu = Wait-Window { Find-Menu $filesProc.Pid } 5000
    if (-not $menu) { throw 'item menu missing for shortcut' }
    $detail = ''
    $shortcutLabel = ([char[]](0x521B,0x5EFA,0x5FEB,0x6377,0x65B9,0x5F0F) -join '')
    $sel = [FilesItemProbe]::SelectLabel($menu.Hwnd, $shortcutLabel, [ref]$detail)
    Log "SELECT_CREATE_SHORTCUT=$sel detail=$detail"
    Start-Sleep -Milliseconds 2000
    $items = @(Get-ChildItem -LiteralPath $fixture -Name)
    Log "AFTER_CREATE_SHORTCUT ITEMS=[$($items -join ',')] CAP=$(Capture $win (Join-Path $OutDir '11-after-create-shortcut.png'))"
    $lnk = @(Get-ChildItem -LiteralPath $fixture -Filter '*.lnk' -File)
    if ($lnk.Count -gt 0) {
        Log "SHORTCUT_FILE=$($lnk[0].Name) SIZE=$($lnk[0].Length)"
        Remove-Item -LiteralPath $lnk[0].FullName -Force
    } else {
        Log 'SHORTCUT_FILE=MISSING'
    }

    Log "=== MULTI PROPERTIES ==="
    $dragLp = LParam 500 400
    [void][FilesItemProbe]::PostMessageW($win.Hwnd, 0x0200, [IntPtr]::Zero, $dragLp)
    Start-Sleep -Milliseconds 60
    [void][FilesItemProbe]::PostMessageW($win.Hwnd, 0x0201, [IntPtr]1, $dragLp)
    Start-Sleep -Milliseconds 80
    foreach ($pt in @(@(480,350), @(420,280), @(360,220), @(300,180), @(260,160))) {
        [void][FilesItemProbe]::PostMessageW($win.Hwnd, 0x0200, [IntPtr]1, (LParam $pt[0] $pt[1]))
        Start-Sleep -Milliseconds 70
    }
    [void][FilesItemProbe]::PostMessageW($win.Hwnd, 0x0202, [IntPtr]::Zero, (LParam 260 160))
    Start-Sleep -Milliseconds 350
    RightClick $win 250 212
    $menu = Wait-Window { Find-Menu $filesProc.Pid } 5000
    if (-not $menu) { throw 'multi item menu missing for properties' }
    $detail = ''
    $sel = [FilesItemProbe]::SelectLabel($menu.Hwnd, $propLabel, [ref]$detail)
    Log "SELECT_MULTI_PROPERTIES=$sel detail=$detail"
    Start-Sleep -Milliseconds 2200
    $visAll = @([FilesItemProbe]::ListWindows($desk) | Where-Object { $_.Visible })
    Log "MULTI_PROPS_VISIBLE_COUNT=$($visAll.Count)"
    foreach ($w in $visAll) { Log "  MPVIS hwnd=$($w.Hwnd) pid=$($w.Pid) class=[$($w.Class)] title=[$($w.Title)] $($w.W)x$($w.H)" }
    $multiProp = @($visAll | Where-Object { $_.Hwnd -ne $win.Hwnd -and $_.Class -ne '#32768' -and $_.W -gt 200 -and $_.H -gt 100 } | Select-Object -First 1)
    if ($multiProp) {
        Log "MULTI_PROPS_WINDOW title=[$($multiProp.Title)] size=$($multiProp.W)x$($multiProp.H) cap=$(Capture $multiProp (Join-Path $OutDir '12-multi-properties.png'))"
        [void][FilesItemProbe]::PostMessageW($multiProp.Hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)
        Start-Sleep -Milliseconds 800
    } else {
        Log 'MULTI_PROPS_WINDOW=MISSING'
    }
    Log "AFTER_MULTI_PROPS_CAP=$(Capture $win (Join-Path $OutDir '13-after-multi-properties.png'))"
    $leftover = Find-Menu $filesProc.Pid
    if ($leftover) { [void][FilesItemProbe]::PostMessageW($leftover.Hwnd, 0x001F, [IntPtr]::Zero, [IntPtr]::Zero) }
    Log 'PROBE_DONE'
} catch {
    Log "ERROR=$($_.Exception.Message)"
    throw
} finally {
    if ($filesProc) { Stop-Hidden $filesProc }
    if ($desk -ne [IntPtr]::Zero) { [void][FilesItemProbe]::CloseDesktop($desk) }
    foreach ($name in 'WIN_SHELL_RECYCLE_ROOT','WIN_SHELL_RECYCLE_CACHE','WIN_SHELL_VIEW_PREFS') { Remove-Item "Env:$name" -ErrorAction SilentlyContinue }
}