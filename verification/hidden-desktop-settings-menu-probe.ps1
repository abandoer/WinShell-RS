$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class D204Desk {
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
    [DllImport("user32.dll")] static extern bool GetMenuItemRect(IntPtr hWnd, IntPtr hMenu, uint uItem, out RECT rect);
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
    public static IntPtr MenuOf(IntPtr menuHwnd) { return SendMessageW(menuHwnd, 0x01E1, IntPtr.Zero, IntPtr.Zero); }
    public static string[] MenuTree(IntPtr menuHwnd) {
        IntPtr menu = MenuOf(menuHwnd);
        var output = new List<string>();
        if (menu != IntPtr.Zero) Walk(menu, 0, output);
        return output.ToArray();
    }
    static void Walk(IntPtr menu, int depth, List<string> output) {
        int n = GetMenuItemCount(menu);
        for (int i = 0; i < n; i++) {
            var sb = new StringBuilder(200);
            GetMenuStringW(menu, (uint)i, sb, 200, 0x400);
            uint id = GetMenuItemID(menu, i);
            IntPtr sub = GetSubMenu(menu, i);
            output.Add(new string(' ', depth * 2) + "[" + i + "] id=" + id + " \"" + sb.ToString() + "\"");
            if (sub != IntPtr.Zero) Walk(sub, depth + 1, output);
        }
    }
    [DllImport("user32.dll")] static extern uint GetMenuState(IntPtr hMenu, uint uId, uint uFlags);
    static void PostKey(IntPtr hwnd, int vk) {
        PostMessageW(hwnd, 0x0100, (IntPtr)vk, IntPtr.Zero);
        System.Threading.Thread.Sleep(40);
        PostMessageW(hwnd, 0x0101, (IntPtr)vk, IntPtr.Zero);
    }
    public static void SendKey(IntPtr hwnd, int vk) { PostKey(hwnd, vk); }
    public static string lastRect = "";
    public static bool SelectItem(IntPtr menuHwnd, string label, int fallbackY) {
        IntPtr menu = MenuOf(menuHwnd);
        int n = GetMenuItemCount(menu);
        int target = -1;
        for (int i = 0; i < n; i++) {
            var sb = new StringBuilder(200);
            GetMenuStringW(menu, (uint)i, sb, 200, 0x400);
            if (sb.ToString() == label) { target = i; break; }
        }
        if (target < 0) return false;
        int after = 0;
        for (int i = target + 1; i < n; i++) {
            var sb = new StringBuilder(200);
            GetMenuStringW(menu, (uint)i, sb, 200, 0x400);
            uint state = GetMenuState(menu, (uint)i, 0x400);
            if (sb.Length > 0 && (state & 0x3) == 0) after++;
        }
        lastRect = "target=" + target + " selectable_after=" + after + " up_presses=" + (after + 1);
        for (int k = 0; k < after + 1; k++) { PostKey(menuHwnd, 0x26); System.Threading.Thread.Sleep(50); }
        System.Threading.Thread.Sleep(80);
        PostKey(menuHwnd, 0x0D);
        return true;
    }
}
'@

$outDir = Join-Path "$(Split-Path -Parent $PSScriptRoot)\target" 'desktop-settings-probe'
Remove-Item -Recurse -Force -LiteralPath $outDir -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
$logPath = Join-Path $outDir 'probe.log'
function Log([string]$m) { Add-Content -LiteralPath $logPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }

$desktopName = 'WinShellD204-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$desk = [D204Desk]::CreateDesktopW($desktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
if ($desk -eq [IntPtr]::Zero) { throw "CreateDesktopW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }

$fixture = Join-Path $outDir 'fixture-desktop'
New-Item -ItemType Directory -Force -Path $fixture | Out-Null
$hostLog = Join-Path $outDir 'host-desktop.log'
$env:WIN_SHELL_DESKTOP_DIRS = $fixture
$env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $outDir 'desktop-pos.tsv'
$env:WIN_SHELL_DESKTOP_LOG = $hostLog
$env:WIN_SHELL_TASKBAR_LOG = Join-Path $outDir 'taskbar.log'
$env:WIN_SHELL_TRAY_LOG = Join-Path $outDir 'tray.log'
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_THEME = 'dark'
$env:WIN_SHELL_HOST_MUTEX = "Local\WinShellRS.Host.D204.$PID"

$exe = "$(Split-Path -Parent $PSScriptRoot)\target\release\win-shell-host.exe"
if (-not (Test-Path -LiteralPath $exe)) { $exe = "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe" }
$cmdLine = '"' + $exe + '" --dry-run-open'
$si = New-Object D204Desk+STARTUPINFO
$si.cb = [Runtime.InteropServices.Marshal]::SizeOf([type][D204Desk+STARTUPINFO])
$si.lpDesktop = "WinSta0\$desktopName"
$pi = New-Object D204Desk+PROCESS_INFORMATION
$sb = New-Object System.Text.StringBuilder $cmdLine
$ok = [D204Desk]::CreateProcessW($exe, $sb, [IntPtr]::Zero, [IntPtr]::Zero, $false, 0, [IntPtr]::Zero, "$(Split-Path -Parent $PSScriptRoot)\target\debug", [ref]$si, [ref]$pi)
if (-not $ok) { throw "CreateProcessW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
[void][D204Desk]::CloseHandle($pi.hThread)
$hostProc = [pscustomobject]@{ Handle = $pi.hProcess; Pid = $pi.dwProcessId }
Log "HOST_PID=$($hostProc.Pid) DESKTOP=$desktopName"

function LParam([int]$x, [int]$y) { return [IntPtr](((($y -band 0xFFFF)) -shl 16) -bor ($x -band 0xFFFF)) }
function RightClick($win, [int]$x, [int]$y) {
    $lp = LParam $x $y
    [void][D204Desk]::PostMessageW($win.Hwnd, 0x0200, [IntPtr]::Zero, $lp)
    Start-Sleep -Milliseconds 30
    [void][D204Desk]::PostMessageW($win.Hwnd, 0x0204, [IntPtr]2, $lp)
    Start-Sleep -Milliseconds 60
    [void][D204Desk]::PostMessageW($win.Hwnd, 0x0205, [IntPtr]::Zero, $lp)
}
function Find-Window([scriptblock]$pred, [int]$timeoutMs = 15000) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($timeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) {
        $w = @([D204Desk]::ListWindows($desk) | Where-Object { & $pred $_ } | Select-Object -First 1)
        if ($w.Count -gt 0 -and $null -ne $w[0]) { return $w[0] }
        Start-Sleep -Milliseconds 100
    }
    return $null
}
function Capture-Menu($win, [string]$path) {
    $bmp = New-Object System.Drawing.Bitmap([Math]::Max(1, $win.W), [Math]::Max(1, $win.H))
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $g.GetHdc()
    $ok = [D204Desk]::PrintWindow($win.Hwnd, $hdc, 2)
    $g.ReleaseHdc($hdc); $g.Dispose()
    if ($ok) { $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png) }
    $bmp.Dispose()
    return $ok
}
try {
    $desktopWin = Find-Window { $_.Pid -eq $hostProc.Pid -and $_.Title -like 'WinShellDesktop*' -and $_.Visible } 20000
    if (-not $desktopWin) { throw 'desktop window missing' }
    Log "DESKTOP_HWND=$($desktopWin.Hwnd) TITLE=$($desktopWin.Title)"
    Start-Sleep -Milliseconds 1200

    foreach ($target in @(
        @{ Label = '显示设置(&D)'; ExpectId = 32065; FallbackY = 248; ExpectLog = 'action=settings label=显示设置 dry_run=true uri=ms-settings:display' },
        @{ Label = '个性化(&R)'; ExpectId = 32066; FallbackY = 292; ExpectLog = 'action=settings label=个性化 dry_run=true uri=ms-settings:personalization' }
    )) {
        RightClick $desktopWin 1200 600
        $menu = Find-Window { $_.Class -eq '#32768' -and $_.Visible -and $_.Pid -eq $hostProc.Pid } 8000
        if (-not $menu) { throw "context menu missing for $($target.Label)" }
        $tree = [D204Desk]::MenuTree($menu.Hwnd)
        Log "MENU_TARGET=$($target.Label) MENU_HWND=$($menu.Hwnd) RECT=$($menu.X),$($menu.Y),$($menu.W),$($menu.H)"
        foreach ($line in $tree) { Log "  TREE $line" }
        $line = @($tree | Where-Object { $_ -match [regex]::Escape($target.Label) }) | Select-Object -First 1
        Log "MATCH=$line EXPECT_ID=$($target.ExpectId)"
        if ($line -notmatch "id=$($target.ExpectId) ") { throw "menu id not rewritten: $line" }
        if ($env:D204_DEBUG_KEYS -eq '1') {
            Log "CAP before=$(Capture-Menu $menu (Join-Path $outDir 'menu-before.png'))"
            [D204Desk]::SendKey($menu.Hwnd, 0x23)
            Start-Sleep -Milliseconds 250
            Log "CAP end=$(Capture-Menu $menu (Join-Path $outDir 'menu-end.png'))"
            [D204Desk]::SendKey($menu.Hwnd, 0x26)
            Start-Sleep -Milliseconds 200
            Log "CAP up1=$(Capture-Menu $menu (Join-Path $outDir 'menu-up1.png'))"
            [D204Desk]::SendKey($menu.Hwnd, 0x26)
            Start-Sleep -Milliseconds 200
            Log "CAP up2=$(Capture-Menu $menu (Join-Path $outDir 'menu-up2.png'))"
            [D204Desk]::SendKey($menu.Hwnd, 0x0D)
            Start-Sleep -Milliseconds 600
            Log "CAP after-enter=$(Capture-Menu $menu (Join-Path $outDir 'menu-after-enter.png'))"
            Log "DEBUG_HOSTLOG_EXISTS=$(Test-Path -LiteralPath $hostLog)"
            if (Test-Path -LiteralPath $hostLog) { Get-Content -LiteralPath $hostLog -Encoding UTF8 | ForEach-Object { Log "DEBUG_HOSTLOG $_" } }
            throw 'debug keys stop'
        }
        $started = Get-Date
        $clicked = [D204Desk]::SelectItem($menu.Hwnd, $target.Label, [int]$target.FallbackY)
        Log "CLICKED=$clicked RECTINFO=$([D204Desk]::lastRect)"
        if (-not $clicked) { throw "failed to click $($target.Label)" }
        $deadline = [DateTime]::UtcNow.AddSeconds(4)
        $found = $false
        while ([DateTime]::UtcNow -lt $deadline) {
            if ((Test-Path -LiteralPath $hostLog) -and (Select-String -LiteralPath $hostLog -SimpleMatch $target.ExpectLog -Quiet)) { $found = $true; break }
            Start-Sleep -Milliseconds 100
        }
        $elapsed = ((Get-Date) - $started).TotalMilliseconds
        Log "ACTION_LOGGED=$found ELAPSED_MS=$([int]$elapsed) EXPECT=$($target.ExpectLog)"
        if (-not $found) { throw "host did not route $($target.Label) to settings" }
        if ($elapsed -gt 3000) { throw "settings action took too long: $elapsed ms" }
        Start-Sleep -Milliseconds 500
        $leftover = Find-Window { $_.Class -eq '#32768' -and $_.Visible -and $_.Pid -eq $hostProc.Pid } 800
        if ($leftover) { [void][D204Desk]::PostMessageW($leftover.Hwnd, 0x0100, [IntPtr]0x1B, [IntPtr]::Zero); Log 'WARN menu still open after selection, dismissed' }
    }
    Log 'D204_PROBE_OK'
} catch {
    Log "PROBE_ERROR $($_.Exception.Message)"
    throw
} finally {
    if (Test-Path -LiteralPath $hostLog) {
        Log '--- host desktop log ---'
        Get-Content -LiteralPath $hostLog -Encoding UTF8 | ForEach-Object { Log "HOSTLOG $_" }
    }
    if ($hostProc) {
        [void][D204Desk]::TerminateProcess($hostProc.Handle, 0)
        [void][D204Desk]::WaitForSingleObject($hostProc.Handle, 2500)
        [void][D204Desk]::CloseHandle($hostProc.Handle)
    }
    if ($desk -ne [IntPtr]::Zero) { [void][D204Desk]::CloseDesktop($desk) }
}