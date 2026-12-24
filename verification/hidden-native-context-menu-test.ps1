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

public static class NativeCtxDesk {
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

Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class NativeCtxMenu {
    [DllImport("user32.dll")] public static extern IntPtr SendMessageW(IntPtr hWnd, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern int GetMenuItemCount(IntPtr hMenu);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetMenuStringW(IntPtr hMenu, uint uIDItem, StringBuilder lpString, int nMaxCount, uint uFlag);
    [DllImport("user32.dll")] static extern IntPtr GetSubMenu(IntPtr hMenu, int nPos);
    [DllImport("user32.dll")] static extern uint GetMenuItemID(IntPtr hMenu, int nPos);
    [DllImport("user32.dll")] static extern uint GetMenuState(IntPtr hMenu, uint uId, uint uFlags);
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
            var sb = new StringBuilder(160);
            GetMenuStringW(menu, (uint)i, sb, 160, 0x400);
            list[i] = sb.ToString();
        }
        return list;
    }
    static void Walk(IntPtr menu, int depth, System.Collections.Generic.List<string> output) {
        int n = GetMenuItemCount(menu);
        for (int i = 0; i < n; i++) {
            var sb = new StringBuilder(200);
            GetMenuStringW(menu, (uint)i, sb, 200, 0x400);
            uint state = GetMenuState(menu, (uint)i, 0x400);
            uint id = GetMenuItemID(menu, i);
            IntPtr sub = GetSubMenu(menu, i);
            string flags = ((state & 0x3) != 0 ? "disabled " : "") + ((state & 0x8) != 0 ? "checked " : "") + (sub != IntPtr.Zero ? "submenu" : "");
            output.Add(new string(' ', depth * 2) + "[" + i + "] id=" + id + " state=0x" + state.ToString("x") + (flags.Length > 0 ? " " + flags : "") + " \"" + sb.ToString() + "\"");
            if (sub != IntPtr.Zero) Walk(sub, depth + 1, output);
        }
    }
    public static string[] MenuTree(IntPtr hwnd) {
        IntPtr menu = SendMessageW(hwnd, 0x01E1, IntPtr.Zero, IntPtr.Zero);
        var output = new System.Collections.Generic.List<string>();
        if (menu != IntPtr.Zero) Walk(menu, 0, output);
        return output.ToArray();
    }
}
"@

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$logPath = Join-Path $OutDir 'native-context-menu.log'
Set-Content -LiteralPath $logPath -Value 'native-context-menu' -Encoding UTF8
function Log([string]$m) { Add-Content -LiteralPath $logPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }

$desktopName = 'WinShellNativeCtx-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$desk = [NativeCtxDesk]::CreateDesktopW($desktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
if ($desk -eq [IntPtr]::Zero) { throw "CreateDesktopW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
function Start-Hidden([string]$exe, [string]$argsLine, [string]$cwd) {
    $cmd = '"' + $exe + '" ' + $argsLine
    $si = New-Object NativeCtxDesk+STARTUPINFO
    $si.cb = [Runtime.InteropServices.Marshal]::SizeOf([type][NativeCtxDesk+STARTUPINFO])
    $si.lpDesktop = "WinSta0\$desktopName"
    $pi = New-Object NativeCtxDesk+PROCESS_INFORMATION
    $sb = New-Object System.Text.StringBuilder $cmd
    $ok = [NativeCtxDesk]::CreateProcessW($exe, $sb, [IntPtr]::Zero, [IntPtr]::Zero, $false, 0, [IntPtr]::Zero, $cwd, [ref]$si, [ref]$pi)
    if (-not $ok) { throw "CreateProcessW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    [NativeCtxDesk]::CloseHandle($pi.hThread) | Out-Null
    [pscustomobject]@{ Handle = $pi.hProcess; Pid = $pi.dwProcessId }
}
function Stop-Hidden($proc) {
    if ($null -eq $proc) { return }
    [NativeCtxDesk]::TerminateProcess($proc.Handle, 0) | Out-Null
    [NativeCtxDesk]::WaitForSingleObject($proc.Handle, 2000) | Out-Null
    [NativeCtxDesk]::CloseHandle($proc.Handle) | Out-Null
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
    $ok = [NativeCtxDesk]::PrintWindow($win.Hwnd, $hdc, 2)
    $g.ReleaseHdc($hdc); $g.Dispose()
    if ($ok) { $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png) }
    $bmp.Dispose()
    return $ok
}
function LParam([int]$x, [int]$y) { return [IntPtr](((($y -band 0xFFFF)) -shl 16) -bor ($x -band 0xFFFF)) }
function RightClick($win, [int]$x, [int]$y) {
    $lp = LParam $x $y
    [void][NativeCtxDesk]::PostMessageW($win.Hwnd, 0x0200, [IntPtr]::Zero, $lp)
    Start-Sleep -Milliseconds 30
    [void][NativeCtxDesk]::PostMessageW($win.Hwnd, 0x0204, [IntPtr]2, $lp)
    Start-Sleep -Milliseconds 60
    [void][NativeCtxDesk]::PostMessageW($win.Hwnd, 0x0205, [IntPtr]::Zero, $lp)
}
function LeftClick($win, [int]$x, [int]$y) {
    $lp = LParam $x $y
    [void][NativeCtxDesk]::PostMessageW($win.Hwnd, 0x0200, [IntPtr]::Zero, $lp)
    Start-Sleep -Milliseconds 30
    [void][NativeCtxDesk]::PostMessageW($win.Hwnd, 0x0201, [IntPtr]1, $lp)
    Start-Sleep -Milliseconds 50
    [void][NativeCtxDesk]::PostMessageW($win.Hwnd, 0x0202, [IntPtr]::Zero, $lp)
}
function PressKey($win, [int]$vk) {
    [void][NativeCtxDesk]::PostMessageW($win.Hwnd, 0x0100, [IntPtr]$vk, [IntPtr]::Zero)
    Start-Sleep -Milliseconds 60
    [void][NativeCtxDesk]::PostMessageW($win.Hwnd, 0x0101, [IntPtr]$vk, [IntPtr]::Zero)
}
function ClickMenu($menu, [int]$x, [int]$y) {
    $lp = LParam $x $y
    [void][NativeCtxDesk]::PostMessageW($menu.Hwnd, 0x0200, [IntPtr]::Zero, $lp)
    Start-Sleep -Milliseconds 80
    [void][NativeCtxDesk]::PostMessageW($menu.Hwnd, 0x0201, [IntPtr]1, $lp)
    Start-Sleep -Milliseconds 80
    [void][NativeCtxDesk]::PostMessageW($menu.Hwnd, 0x0202, [IntPtr]::Zero, $lp)
}
function Find-Menu([int]$pidValue) {
    return @([NativeCtxDesk]::ListWindows($desk) | Where-Object { $_.Class -eq '#32768' -and $_.Visible -and $_.Pid -eq $pidValue } | Select-Object -First 1)
}
function Dump-Menu([string]$tag, $menu) {
    $items = [NativeCtxMenu]::Items($menu.Hwnd)
    Log "$tag hwnd=$($menu.Hwnd) size=$($menu.W)x$($menu.H) count=$($items.Count) items=$($items -join ' | ')"
    foreach ($line in [NativeCtxMenu]::MenuTree($menu.Hwnd)) {
        Log "$tag TREE $line"
    }
    return $items
}
function Has-ThirdParty($items) {
    return @($items | Where-Object { $_ -match 'Git|Grok|TRAE|NVIDIA|7-Zip|WinRAR|Tortoise|WinShell|在.*中打开|Open with|打开方式' }).Count -gt 0
}

$hostProc = $null
$filesProc = $null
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
    $env:WIN_SHELL_HOST_MUTEX = "Local\WinShellRS.Host.VerifyNativeCtx.$PID"

    $hostExe = Join-Path $ExeDir 'win-shell-host.exe'
    $cwd = Split-Path -Parent $ExeDir
    $hostProc = Start-Hidden $hostExe '--dry-run-open' $cwd
    Log "HOST_PID=$($hostProc.Pid)"
    $desktopWin = Wait-Window { @([NativeCtxDesk]::ListWindows($desk) | Where-Object { $_.Pid -eq $hostProc.Pid -and $_.Title -like 'WinShellDesktop*' -and $_.Visible } | Select-Object -First 1) } 20000 150
    if (-not $desktopWin) { throw 'desktop window missing' }
    Start-Sleep -Milliseconds 900
    $deskCap = Join-Path $OutDir 'desktop-icons.png'
    Log "DESKTOP_CAPTURE=$(Capture-Window $desktopWin $deskCap) path=$deskCap"

    # Desktop background right-click must directly open the full Shell menu.
    RightClick $desktopWin 1200 600
    $menu1 = Wait-Window { Find-Menu $hostProc.Pid } 5000 100
    if (-not $menu1) { throw 'desktop background context menu did not appear' }
    $items1 = Dump-Menu 'DESKTOP_BACKGROUND_MENU' $menu1
    $cap1 = Join-Path $OutDir 'desktop-background-menu.png'
    Log "DESKTOP_BG_CAPTURE=$(Capture-Window $menu1 $cap1) path=$cap1"
    $classicBg = @($items1 | Where-Object { $_ -match '新建|New|显示设置|个性化' }).Count -gt 0
    $viewBg = @($items1 | Where-Object { $_ -match '查看|View|排序方式|Sort by|刷新|Refresh' }).Count -ge 3
    $thirdBg = Has-ThirdParty $items1
    Log "DESKTOP_BACKGROUND_NATIVE=$($classicBg -and $thirdBg -and $viewBg) classic=$classicBg third_party=$thirdBg view=$viewBg"
    if (-not ($classicBg -and $thirdBg -and $viewBg)) { throw "desktop background is not the full Shell menu: $($items1 -join ' | ')" }
    PressKey $menu1 0x1B
    Start-Sleep -Milliseconds 400

    # Right-click desktop file icon -> complete Shell item menu (incl. Open with / extensions).
    RightClick $desktopWin 40 32
    $menu2 = Wait-Window { Find-Menu $hostProc.Pid } 5000 100
    if (-not $menu2) { throw 'desktop item context menu did not appear' }
    $items2 = Dump-Menu 'DESKTOP_ITEM_MENU' $menu2
    $cap2 = Join-Path $OutDir 'desktop-item-menu.png'
    Log "DESKTOP_ITEM_CAPTURE=$(Capture-Window $menu2 $cap2) path=$cap2"
    $openWith = @($items2 | Where-Object { $_ -match '打开方式|Open with|7-Zip|WinRAR' }).Count -gt 0
    Log "DESKTOP_ITEM_NATIVE=$openWith items_count=$($items2.Count)"
    PressKey $menu2 0x1B
    Start-Sleep -Milliseconds 400

    # Multi-selection on desktop -> shell menu still opens.
    LeftClick $desktopWin 40 32
    Start-Sleep -Milliseconds 250
    [NativeCtxMenu]::CtrlDown($desktopWin.Hwnd)
    Start-Sleep -Milliseconds 120
    LeftClick $desktopWin 28 128
    Start-Sleep -Milliseconds 150
    [NativeCtxMenu]::CtrlUp()
    Start-Sleep -Milliseconds 250
    RightClick $desktopWin 28 128
    $menu3 = Wait-Window { Find-Menu $hostProc.Pid } 5000 100
    if (-not $menu3) { throw 'desktop multi-selection context menu did not appear' }
    $items3 = Dump-Menu 'DESKTOP_MULTI_MENU' $menu3
    Log "DESKTOP_MULTI_OPENED=True count=$($items3.Count)"
    PressKey $menu3 0x1B
    Start-Sleep -Milliseconds 400

    Stop-Hidden $hostProc
    $hostProc = $null

    # ---- win-files explorer right-click (folder view) ----
    $fixture = Join-Path $OutDir 'files-fixture'
    Remove-Item -Recurse -Force -LiteralPath $fixture -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path $fixture | Out-Null
    Set-Content -LiteralPath (Join-Path $fixture 'alpha.txt') -Value 'alpha' -Encoding UTF8
    Set-Content -LiteralPath (Join-Path $fixture 'beta.txt') -Value 'beta' -Encoding UTF8
    $env:WIN_SHELL_VIEW_PREFS = Join-Path $OutDir 'view-prefs.txt'
    Set-Content -LiteralPath $env:WIN_SHELL_VIEW_PREFS -Value "mode=details`r`nzoom=2" -Encoding UTF8
    $filesExe = Join-Path $ExeDir 'win-files.exe'
    $filesProc = Start-Hidden $filesExe ('--path "' + $fixture + '"') $cwd
    Log "FILES_PID=$($filesProc.Pid)"
    $filesWin = Wait-Window { @([NativeCtxDesk]::ListWindows($desk) | Where-Object { $_.Pid -eq $filesProc.Pid -and $_.Visible -and $_.W -gt 500 -and $_.H -gt 400 } | Select-Object -First 1) } 15000 150
    if (-not $filesWin) { throw 'win-files window missing' }
    Start-Sleep -Milliseconds 1200
    $filesCap = Join-Path $OutDir 'files-window.png'
    Log "FILES_CAPTURE=$(Capture-Window $filesWin $filesCap) path=$filesCap"

    # Row right-click (first file row in details view; header is above y~160).
    RightClick $filesWin 250 180
    $fMenu1 = Wait-Window { Find-Menu $filesProc.Pid } 5000 100
    if (-not $fMenu1) { throw 'win-files item context menu did not appear' }
    $fItems1 = Dump-Menu 'FILES_ITEM_MENU' $fMenu1
    $fCap1 = Join-Path $OutDir 'files-item-menu.png'
    Log "FILES_ITEM_CAPTURE=$(Capture-Window $fMenu1 $fCap1) path=$fCap1"
    $fItemNative = @($fItems1 | Where-Object { $_ -match '打开方式|Open with|剪切|复制|重命名|属性|7-Zip|WinRAR|Git' }).Count -ge 3
    Log "FILES_ITEM_NATIVE=$fItemNative count=$($fItems1.Count)"
    if (-not $fItemNative) { throw "win-files item menu is not the full Shell menu: $($fItems1 -join ' | ')" }
    # Command invocation (CMINVOKECOMMANDINFOEX with a real hidden owner HWND
    # and multi-select IShellItemArray) is verified deterministically by the
    # win-fs unit test `multi_item_shell_menu_builds_and_invokes_copy_path`.
    # Synthetic clicks/keys on a non-input hidden desktop do not drive the
    # native menu tracking loop, so only dismiss the menu here.
    PressKey $fMenu1 0x1B
    Start-Sleep -Milliseconds 400
    $staleMenu = Find-Menu $filesProc.Pid
    if ($staleMenu) {
        # WM_CANCELMODE cancels the native menu tracking loop when a posted
        # key did not reach it.
        [void][NativeCtxDesk]::PostMessageW($staleMenu.Hwnd, 0x001F, [IntPtr]::Zero, [IntPtr]::Zero)
        Start-Sleep -Milliseconds 400
    }
    if (Find-Menu $filesProc.Pid) { throw 'win-files item context menu did not close before background right-click' }

    # Blank area right-click -> current folder background menu (not desktop root).
    RightClick $filesWin 800 600
    $fMenu2 = Wait-Window { Find-Menu $filesProc.Pid } 5000 100
    if (-not $fMenu2) { throw 'win-files background context menu did not appear' }
    $fItems2 = Dump-Menu 'FILES_BACKGROUND_MENU' $fMenu2
    $fCap2 = Join-Path $OutDir 'files-background-menu.png'
    Log "FILES_BG_CAPTURE=$(Capture-Window $fMenu2 $fCap2) path=$fCap2"
    $fBgNative = @($fItems2 | Where-Object { $_ -match '新建|New|排序|查看|刷新|在终端|Open in Terminal|Git Bash' }).Count -ge 3
    $fBgView = @($fItems2 | Where-Object { $_ -match '查看|View|排序方式|Sort by|刷新|Refresh' }).Count -ge 3
    Log "FILES_BACKGROUND_NATIVE=$($fBgNative -and $fBgView) count=$($fItems2.Count) view=$fBgView"
    if (-not ($fBgNative -and $fBgView)) { throw "win-files background menu is not the folder Shell menu: $($fItems2 -join ' | ')" }
    PressKey $fMenu2 0x1B
    Start-Sleep -Milliseconds 400

    Log 'RESULT_NATIVE_CONTEXT_MENU=True'
} catch {
    Log "ERROR=$($_.Exception.Message)"
} finally {
    if ($hostProc) { Stop-Hidden $hostProc }
    if ($filesProc) { Stop-Hidden $filesProc }
    [void][NativeCtxDesk]::CloseDesktop($desk)
    foreach ($name in 'WIN_SHELL_DESKTOP_DIRS','WIN_SHELL_DESKTOP_POS_FILE','WIN_SHELL_DESKTOP_LOG','WIN_SHELL_TASKBAR_LOG','WIN_SHELL_TRAY_LOG','WIN_SHELL_NO_WATCHDOG','WIN_SHELL_SURFACE','WIN_SHELL_THEME','WIN_SHELL_HOST_MUTEX','WIN_SHELL_VIEW_PREFS') {
        Remove-Item "Env:$name" -ErrorAction SilentlyContinue
    }
}