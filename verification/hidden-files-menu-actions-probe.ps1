param(
    [string]$ExeDir = "$(Split-Path -Parent $PSScriptRoot)\target\release",
    [string]$OutDir = "$(Split-Path -Parent $PSScriptRoot)\target\files-menu-actions-probe"
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class FilesMenuProbe {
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
    public static string Stem(string label) {
        string s = label ?? "";
        int tab = s.IndexOf('\t'); if (tab >= 0) s = s.Substring(0, tab);
        int p = s.IndexOf('('); if (p < 0) p = s.IndexOf((char)0xFF08); if (p >= 0) s = s.Substring(0, p);
        return s.Replace("&", "").Trim();
    }
    public static int SelectableOrdinal(IntPtr menuHwnd, string search) {
        IntPtr menu = MenuOf(menuHwnd);
        if (menu == IntPtr.Zero) return 0;
        int n = GetMenuItemCount(menu);
        int ordinal = 0;
        for (int i = 0; i < n; i++) {
            var sb = new StringBuilder(240);
            GetMenuStringW(menu, (uint)i, sb, 240, 0x400);
            string label = sb.ToString();
            uint state = GetMenuState(menu, (uint)i, 0x400);
            bool selectable = label.Length > 0 && (state & 0x3) == 0;
            if (selectable) ordinal++;
            string stem = Stem(label);
            if (stem == search || (search.Length > 0 && stem.Contains(search) && Stem(label).Length == search.Length)) return selectable ? ordinal : -2;
        }
        // Fallback: substring match (e.g. labels with extra suffix text).
        ordinal = 0;
        for (int i = 0; i < n; i++) {
            var sb = new StringBuilder(240);
            GetMenuStringW(menu, (uint)i, sb, 240, 0x400);
            string label = sb.ToString();
            uint state = GetMenuState(menu, (uint)i, 0x400);
            bool selectable = label.Length > 0 && (state & 0x3) == 0;
            if (selectable) ordinal++;
            if (search.Length > 0 && Stem(label).Contains(search)) return selectable ? ordinal : -2;
        }
        return 0;
    }
    public static string Highlighted(IntPtr menuHwnd) {
        IntPtr menu = MenuOf(menuHwnd);
        if (menu == IntPtr.Zero) return "(no menu)";
        var sb2 = new StringBuilder();
        int n = GetMenuItemCount(menu);
        for (int i = 0; i < n; i++) {
            uint state = GetMenuState(menu, (uint)i, 0x400);
            if ((state & 0x80) != 0 || (state & 0x10000) != 0) {
                var sb = new StringBuilder(240);
                GetMenuStringW(menu, (uint)i, sb, 240, 0x400);
                sb2.Append("[" + i + " state=0x" + state.ToString("x") + " " + sb.ToString() + "] ");
            }
        }
        return sb2.Length > 0 ? sb2.ToString() : "(none)";
    }
    public static string HighlightedStem(IntPtr menuHwnd) {
        IntPtr menu = MenuOf(menuHwnd);
        if (menu == IntPtr.Zero) return "";
        int n = GetMenuItemCount(menu);
        for (int i = 0; i < n; i++) {
            uint state = GetMenuState(menu, (uint)i, 0x400);
            if ((state & 0x80) != 0 || (state & 0x10000) != 0) {
                var sb = new StringBuilder(240);
                GetMenuStringW(menu, (uint)i, sb, 240, 0x400);
                return Stem(sb.ToString());
            }
        }
        return "";
    }
    public static void Key(IntPtr h, int vk, int ms) {
        PostMessageW(h, 0x0100, (IntPtr)vk, IntPtr.Zero);
        System.Threading.Thread.Sleep(ms);
        PostMessageW(h, 0x0101, (IntPtr)vk, IntPtr.Zero);
        System.Threading.Thread.Sleep(55);
    }
}
'@

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$logPath = Join-Path $OutDir 'probe.log'
Set-Content -LiteralPath $logPath -Value 'files-menu-actions-probe' -Encoding UTF8
function Log([string]$m) { Add-Content -LiteralPath $logPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }
function U([int[]]$codes) { return ([char[]]$codes -join '') }

$LView = U @(0x67E5,0x770B)
$LSort = U @(0x6392,0x5E8F,0x65B9,0x5F0F)
$LRefresh = U @(0x5237,0x65B0)
$LCustomize = U @(0x81EA,0x5B9A,0x4E49,0x6587,0x4EF6,0x5939)
$LPaste = U @(0x7C98,0x8D34)
$LNew = U @(0x65B0,0x5EFA)
$LProps = U @(0x5C5E,0x6027)
$LShare = U @(0x6388,0x4E88,0x8BBF,0x95EE,0x6743,0x9650)
$LList = U @(0x5217,0x8868)
$LLarge = U @(0x5927,0x56FE,0x6807)
$LAuto = U @(0x81EA,0x52A8,0x6392,0x5217,0x56FE,0x6807)
$LAlign = U @(0x5C06,0x56FE,0x6807,0x4E0E,0x7F51,0x683C,0x5BF9,0x9F50)
$LSize = U @(0x5927,0x5C0F)
$LDesc = U @(0x9012,0x51CF)
$LWinShellOpen = U @(0x5728,0x20,0x57,0x69,0x6E,0x53,0x68,0x65,0x6C,0x6C,0x20,0x4E2D,0x6253,0x5F00)
$LFolder = U @(0x6587,0x4EF6,0x5939)
$LTextDoc = U @(0x6587,0x672C,0x6587,0x6863)
$LUndoNew = U @(0x64A4,0x6D88,0x20,0x65B0,0x5EFA)

$desktopName = 'WinShellMenuAct-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$desk = [FilesMenuProbe]::CreateDesktopW($desktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
if ($desk -eq [IntPtr]::Zero) { throw "CreateDesktopW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
function Start-Hidden([string]$exe, [string]$argsLine, [string]$cwd) {
    $cmd = '"' + $exe + '" ' + $argsLine
    $si = New-Object FilesMenuProbe+STARTUPINFO
    $si.cb = [Runtime.InteropServices.Marshal]::SizeOf([type][FilesMenuProbe+STARTUPINFO])
    $si.lpDesktop = "WinSta0\$desktopName"
    $pi = New-Object FilesMenuProbe+PROCESS_INFORMATION
    $sb = New-Object System.Text.StringBuilder $cmd
    $ok = [FilesMenuProbe]::CreateProcessW($exe, $sb, [IntPtr]::Zero, [IntPtr]::Zero, $false, 0, [IntPtr]::Zero, $cwd, [ref]$si, [ref]$pi)
    if (-not $ok) { throw "CreateProcessW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    [void][FilesMenuProbe]::CloseHandle($pi.hThread)
    [pscustomobject]@{ Handle = $pi.hProcess; Pid = $pi.dwProcessId }
}
function Stop-Hidden($proc) {
    if ($null -eq $proc) { return }
    [void][FilesMenuProbe]::TerminateProcess($proc.Handle, 0)
    [void][FilesMenuProbe]::WaitForSingleObject($proc.Handle, 2000)
    [void][FilesMenuProbe]::CloseHandle($proc.Handle)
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
    $ok = [FilesMenuProbe]::PrintWindow($win.Hwnd, $hdc, 2)
    $g.ReleaseHdc($hdc); $g.Dispose()
    if ($ok) { $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png) }
    $bmp.Dispose()
    return $ok
}
function LParam([int]$x, [int]$y) { return [IntPtr](((($y -band 0xFFFF)) -shl 16) -bor ($x -band 0xFFFF)) }
function LeftClick($win, [int]$x, [int]$y) {
    $lp = LParam $x $y
    [void][FilesMenuProbe]::PostMessageW($win.Hwnd, 0x0200, [IntPtr]::Zero, $lp)
    Start-Sleep -Milliseconds 30
    [void][FilesMenuProbe]::PostMessageW($win.Hwnd, 0x0201, [IntPtr]1, $lp)
    Start-Sleep -Milliseconds 50
    [void][FilesMenuProbe]::PostMessageW($win.Hwnd, 0x0202, [IntPtr]::Zero, $lp)
    Start-Sleep -Milliseconds 150
}
function RightClick($win, [int]$x, [int]$y) {
    $lp = LParam $x $y
    [void][FilesMenuProbe]::PostMessageW($win.Hwnd, 0x0200, [IntPtr]::Zero, $lp)
    Start-Sleep -Milliseconds 30
    [void][FilesMenuProbe]::PostMessageW($win.Hwnd, 0x0204, [IntPtr]2, $lp)
    Start-Sleep -Milliseconds 60
    [void][FilesMenuProbe]::PostMessageW($win.Hwnd, 0x0205, [IntPtr]::Zero, $lp)
}
function Popups([int]$pidValue) {
    return @([FilesMenuProbe]::ListWindows($desk) | Where-Object { $_.Class -eq '#32768' -and $_.Visible -and $_.Pid -eq $pidValue })
}
function Get-Prefs {
    if (Test-Path -LiteralPath $env:WIN_SHELL_VIEW_PREFS) { return ((Get-Content -LiteralPath $env:WIN_SHELL_VIEW_PREFS) -join '|') }
    return ''
}
function Open-BgMenu {
    Close-AnyPopups $filesProc.Pid
    RightClick $win 800 600
    $m = Wait-Window { @(Popups $filesProc.Pid | Select-Object -First 1) } 5000
    if (-not $m) { throw 'background menu missing' }
    return $m
}
function Move-Highlight($hwnd, [string]$label) {
    for ($i = 0; $i -lt 26; $i++) {
        $cur = [FilesMenuProbe]::HighlightedStem($hwnd)
        if ($cur -eq $label) { return $true }
        [FilesMenuProbe]::Key($hwnd, 0x28, 40)
    }
    Log "  MOVE_FAIL target=[$label] now=[$([FilesMenuProbe]::HighlightedStem($hwnd))]"
    return $false
}
function Invoke-Root($root, [string]$label) {
    Log "  INVOKE_ROOT label=[$label]"
    if (-not (Move-Highlight $root.Hwnd $label)) { Close-AnyPopups $filesProc.Pid; return -1 }
    [FilesMenuProbe]::Key($root.Hwnd, 0x0D, 40)
    return 0
}
function Invoke-Sub($root, [int]$pidValue, [string]$parentLabel, [string]$childLabel, [int]$childIndex = 0) {
    Log "  INVOKE_SUB parent=[$parentLabel] child=[$childLabel] childIndex=$childIndex"
    if (-not (Move-Highlight $root.Hwnd $parentLabel)) { Close-AnyPopups $pidValue; return -1 }
    [FilesMenuProbe]::Key($root.Hwnd, 0x27, 45)
    $sub = Wait-Window { @(Popups $pidValue | Where-Object { $_.Hwnd -ne $root.Hwnd } | Select-Object -Last 1) } 3000
    if (-not $sub) { Log '  SUBMENU_MISSING'; Close-AnyPopups $pidValue; return -2 }
    $subWin = @($sub)[0]
    $subTree = [FilesMenuProbe]::MenuTree($subWin.Hwnd)
    Log "  subWin=$($subWin.Hwnd) $($subWin.W)x$($subWin.H) lines=$($subTree.Count)"
    if ($childIndex -gt 0) {
        if ([FilesMenuProbe]::HighlightedStem($subWin.Hwnd) -eq '') { [FilesMenuProbe]::Key($subWin.Hwnd, 0x28, 40) }
    } else {
        if (-not (Move-Highlight $subWin.Hwnd $childLabel)) {
            foreach ($line in ($subTree | Select-Object -First 8)) { Log "    SUBTREE $line" }
            Close-AnyPopups $pidValue
            return -2
        }
    }
    [FilesMenuProbe]::Key($subWin.Hwnd, 0x0D, 40)
    return 0
}
function New-WindowsSince($beforeHwnds) {
    $all = @([FilesMenuProbe]::ListWindows($desk) | Where-Object { $_.Visible -and $_.W -gt 30 -and $_.H -gt 30 })
    $out = @()
    foreach ($w in $all) { if ($beforeHwnds -notcontains $w.Hwnd -and $w.Class -ne '#32768' -and $w.Hwnd -ne $win.Hwnd) { $out += $w } }
    return $out
}
function Close-Dialogs($wins) {
    foreach ($w in $wins) {
        [void][FilesMenuProbe]::PostMessageW($w.Hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)
        Start-Sleep -Milliseconds 300
        $still = @([FilesMenuProbe]::ListWindows($desk) | Where-Object { $_.Hwnd -eq $w.Hwnd -and $_.Visible })
        if ($still.Count -gt 0) { [void][FilesMenuProbe]::PostMessageW($w.Hwnd, 0x001F, [IntPtr]::Zero, [IntPtr]::Zero) }
    }
    Start-Sleep -Milliseconds 300
}
function Close-AnyPopups([int]$pidValue) {
    for ($round = 0; $round -lt 4; $round++) {
        $ps = @(Popups $pidValue)
        if ($ps.Count -eq 0) { return }
        foreach ($p in $ps) { [FilesMenuProbe]::Key($p.Hwnd, 0x1B, 20) }
        Start-Sleep -Milliseconds 180
    }
    $left = @(Popups $pidValue)
    if ($left.Count -gt 0) { Log "WARN leftover_popups=$($left.Count)" }
}

$filesProc = $null
try {
    $fixture = Join-Path $OutDir 'fixture'
    Remove-Item -Recurse -Force -LiteralPath $fixture -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path $fixture | Out-Null
    Set-Content -LiteralPath (Join-Path $fixture 'a_big.txt') -Value ('x' * 5000) -Encoding ASCII
    Set-Content -LiteralPath (Join-Path $fixture 'm_mid.txt') -Value ('x' * 500) -Encoding ASCII
    Set-Content -LiteralPath (Join-Path $fixture 'z_small.txt') -Value ('x' * 10) -Encoding ASCII
    $env:WIN_SHELL_VIEW_PREFS = Join-Path $OutDir 'view-prefs.txt'
    Set-Content -LiteralPath $env:WIN_SHELL_VIEW_PREFS -Value "mode=details`r`nzoom=2`r`nauto_arrange=1`r`nalign_to_grid=1" -Encoding UTF8
    $exe = Join-Path $ExeDir 'win-files.exe'
    $filesProc = Start-Hidden $exe ('--path "' + $fixture + '"') (Split-Path -Parent $ExeDir)
    Log "FILES_PID=$($filesProc.Pid)"
    $win = Wait-Window { @([FilesMenuProbe]::ListWindows($desk) | Where-Object { $_.Pid -eq $filesProc.Pid -and $_.Visible -and $_.W -gt 500 -and $_.H -gt 400 } | Select-Object -First 1) } 15000
    if (-not $win) { throw 'win-files window missing' }
    Start-Sleep -Milliseconds 1400
    Log "INIT WINDOW=$($win.X),$($win.Y),$($win.W)x$($win.H) PREFS=[$(Get-Prefs)] CAP=$(Capture $win (Join-Path $OutDir '00-start.png'))"

    Log '=== VIEW LIST ==='
    $m = Open-BgMenu
    $r = Invoke-Sub $m $filesProc.Pid $LView $LList
    Start-Sleep -Milliseconds 700
    Log "VIEW_LIST r=$r PREFS=[$(Get-Prefs)] CAP=$(Capture $win (Join-Path $OutDir '01-view-list.png'))"

    Log '=== VIEW LARGE ==='
    $m = Open-BgMenu
    $r = Invoke-Sub $m $filesProc.Pid $LView $LLarge
    Start-Sleep -Milliseconds 700
    $m2 = Open-BgMenu
    $tree = [FilesMenuProbe]::MenuTree($m2.Hwnd)
    $checked = @($tree | Where-Object { $_ -match 'checked' } | ForEach-Object { $_.Trim() })
    Log "VIEW_LARGE r=$r PREFS=[$(Get-Prefs)] CHECKED=[$($checked -join ' ; ')] CAP=$(Capture $win (Join-Path $OutDir '02-view-large.png'))"
    Close-AnyPopups $filesProc.Pid

    Log '=== VIEW AUTO ARRANGE TOGGLE ==='
    $m = Open-BgMenu
    $r = Invoke-Sub $m $filesProc.Pid $LView $LAuto
    Start-Sleep -Milliseconds 600
    Log "AUTO_OFF r=$r PREFS=[$(Get-Prefs)] CAP=$(Capture $win (Join-Path $OutDir '03-auto-off.png'))"
    $m = Open-BgMenu
    $tree = [FilesMenuProbe]::MenuTree($m.Hwnd)
    $line = ($tree | Where-Object { $_ -match [regex]::Escape($LAuto) } | Select-Object -First 1)
    Log "AUTO_OFF_MENU $(("$line").Trim())"
    $r = Invoke-Sub $m $filesProc.Pid $LView $LAuto
    Start-Sleep -Milliseconds 600
    Log "AUTO_ON r=$r PREFS=[$(Get-Prefs)]"

    Log '=== VIEW ALIGN GRID TOGGLE ==='
    $m = Open-BgMenu
    $r = Invoke-Sub $m $filesProc.Pid $LView $LAlign
    Start-Sleep -Milliseconds 600
    Log "ALIGN_OFF r=$r PREFS=[$(Get-Prefs)]"
    $m = Open-BgMenu
    $tree = [FilesMenuProbe]::MenuTree($m.Hwnd)
    $line = ($tree | Where-Object { $_ -match [regex]::Escape($LAlign) } | Select-Object -First 1)
    Log "ALIGN_OFF_MENU $(("$line").Trim())"
    $r = Invoke-Sub $m $filesProc.Pid $LView $LAlign
    Start-Sleep -Milliseconds 600
    Log "ALIGN_ON r=$r PREFS=[$(Get-Prefs)]"

    Log '=== SORT BY SIZE ==='
    $m = Open-BgMenu
    $r = Invoke-Sub $m $filesProc.Pid $LSort $LSize
    Start-Sleep -Milliseconds 700
    Log "SORT_SIZE r=$r CAP=$(Capture $win (Join-Path $OutDir '04-sort-size.png'))"
    $m2 = Open-BgMenu
    $tree = [FilesMenuProbe]::MenuTree($m2.Hwnd)
    $line = ($tree | Where-Object { $_ -match [regex]::Escape($LSize) -and $_ -match 'checked' } | Select-Object -First 1)
    Log "SORT_SIZE_MENU $(("$line").Trim())"
    Close-AnyPopups $filesProc.Pid

    Log '=== SORT DESCENDING ==='
    $m = Open-BgMenu
    $r = Invoke-Sub $m $filesProc.Pid $LSort $LDesc
    Start-Sleep -Milliseconds 700
    $m2 = Open-BgMenu
    $tree = [FilesMenuProbe]::MenuTree($m2.Hwnd)
    $line = ($tree | Where-Object { $_ -match [regex]::Escape($LDesc) -and $_ -match 'checked' } | Select-Object -First 1)
    Log "SORT_DESC r=$r MENU=$(("$line").Trim()) CAP=$(Capture $win (Join-Path $OutDir '05-sort-desc.png'))"
    Close-AnyPopups $filesProc.Pid

    Log '=== REFRESH ==='
    Set-Content -LiteralPath (Join-Path $fixture 'gamma_refresh.txt') -Value 'gamma' -Encoding UTF8
    $m = Open-BgMenu
    $r = Invoke-Root $m $LRefresh
    Start-Sleep -Milliseconds 800
    Log "REFRESH r=$r CAP=$(Capture $win (Join-Path $OutDir '06-after-refresh.png'))"

    Log '=== PROPERTIES ==='
    $before = @([FilesMenuProbe]::ListWindows($desk) | Where-Object { $_.Visible } | ForEach-Object { $_.Hwnd })
    $m = Open-BgMenu
    $r = Invoke-Root $m $LProps
    Start-Sleep -Milliseconds 1200
    $new = @(New-WindowsSince $before)
    Log "PROPERTIES r=$r new_windows=$($new.Count) popups=$(@(Popups $filesProc.Pid).Count) CAP=$(Capture $win (Join-Path $OutDir '07-after-properties.png'))"
    foreach ($p in @(Popups $filesProc.Pid)) { Log "  PROP_POPUP hwnd=$($p.Hwnd) $($p.W)x$($p.H) lines=$(([FilesMenuProbe]::MenuTree($p.Hwnd) | Select-Object -First 2) -join ' | ')" }
    foreach ($w in $new) { Log "  NEWWIN hwnd=$($w.Hwnd) pid=$($w.Pid) class=$($w.Class) title=[$($w.Title)] $($w.W)x$($w.H) CAP=$(Capture $w (Join-Path $OutDir ('07-props-' + $w.Hwnd + '.png')))" }
    Close-Dialogs $new

    Log '=== CUSTOMIZE FOLDER ==='
    $before = @([FilesMenuProbe]::ListWindows($desk) | Where-Object { $_.Visible } | ForEach-Object { $_.Hwnd })
    $m = Open-BgMenu
    $r = Invoke-Root $m $LCustomize
    Start-Sleep -Milliseconds 1200
    $new = @(New-WindowsSince $before)
    Log "CUSTOMIZE r=$r new_windows=$($new.Count) popups=$(@(Popups $filesProc.Pid).Count) CAP=$(Capture $win (Join-Path $OutDir '08-after-customize.png'))"
    foreach ($w in $new) { Log "  NEWWIN hwnd=$($w.Hwnd) pid=$($w.Pid) class=$($w.Class) title=[$($w.Title)] $($w.W)x$($w.H) CAP=$(Capture $w (Join-Path $OutDir ('08-customize-' + $w.Hwnd + '.png')))" }
    Close-Dialogs $new

    Log '=== NEW SUBMENU: FOLDER ==='
    $before = @([FilesMenuProbe]::ListWindows($desk) | Where-Object { $_.Visible } | ForEach-Object { $_.Hwnd })
    $m = Open-BgMenu
    $r = Invoke-Sub $m $filesProc.Pid $LNew $LFolder
    Start-Sleep -Milliseconds 1200
    $new = @(New-WindowsSince $before)
    Log "NEW_FOLDER r=$r new_windows=$($new.Count) FIXTURE=[$((Get-ChildItem -LiteralPath $fixture -Name) -join ',')] CAP=$(Capture $win (Join-Path $OutDir '09-new-folder.png'))"
    foreach ($w in $new) { Log "  NEWWIN hwnd=$($w.Hwnd) pid=$($w.Pid) class=$($w.Class) title=[$($w.Title)] $($w.W)x$($w.H)" }
    Close-AnyPopups $filesProc.Pid
    Close-Dialogs $new

    Log '=== NEW SUBMENU: TEXT DOCUMENT ==='
    $before = @([FilesMenuProbe]::ListWindows($desk) | Where-Object { $_.Visible } | ForEach-Object { $_.Hwnd })
    $m = Open-BgMenu
    $r = Invoke-Sub $m $filesProc.Pid $LNew $LTextDoc
    Start-Sleep -Milliseconds 1200
    $new = @(New-WindowsSince $before)
    Log "NEW_TEXT r=$r new_windows=$($new.Count) FIXTURE=[$((Get-ChildItem -LiteralPath $fixture -Name) -join ',')] CAP=$(Capture $win (Join-Path $OutDir '09-new-text.png'))"
    foreach ($w in $new) { Log "  NEWWIN hwnd=$($w.Hwnd) pid=$($w.Pid) class=$($w.Class) title=[$($w.Title)] $($w.W)x$($w.H)" }
    Close-AnyPopups $filesProc.Pid
    Close-Dialogs $new

    Log '=== UNDO NATIVE NEW (TEXT) ==='
    $m = Open-BgMenu
    $r = Invoke-Root $m $LUndoNew
    Start-Sleep -Milliseconds 1000
    Log "UNDO_NEW_TEXT r=$r FIXTURE=[$((Get-ChildItem -LiteralPath $fixture -Name) -join ',')] CAP=$(Capture $win (Join-Path $OutDir '09-undo-new-text.png'))"

    Log '=== UNDO NATIVE NEW (FOLDER) ==='
    $m = Open-BgMenu
    $r = Invoke-Root $m $LUndoNew
    Start-Sleep -Milliseconds 1000
    Log "UNDO_NEW_FOLDER r=$r FIXTURE=[$((Get-ChildItem -LiteralPath $fixture -Name) -join ',')] CAP=$(Capture $win (Join-Path $OutDir '09-undo-new-folder.png'))"

    Log '=== SHARE SUBMENU ==='
    $before = @([FilesMenuProbe]::ListWindows($desk) | Where-Object { $_.Visible } | ForEach-Object { $_.Hwnd })
    $m = Open-BgMenu
    $r = Invoke-Sub $m $filesProc.Pid $LShare '' 1
    Start-Sleep -Milliseconds 1200
    $new = @(New-WindowsSince $before)
    $pops = @(Popups $filesProc.Pid)
    Log "SHARE r=$r new_windows=$($new.Count) popups=$($pops.Count)"
    foreach ($w in $new) { Log "  NEWWIN hwnd=$($w.Hwnd) pid=$($w.Pid) class=$($w.Class) title=[$($w.Title)] $($w.W)x$($w.H) CAP=$(Capture $w (Join-Path $OutDir ('10-share-' + $w.Hwnd + '.png')))" }
    foreach ($p in $pops) { Log "  POPUP $($p.Hwnd) $($p.W)x$($p.H)" }
    Close-AnyPopups $filesProc.Pid
    Close-Dialogs $new

    Log '=== OPEN IN WINSHELL VERB ==='
    $before = @([FilesMenuProbe]::ListWindows($desk) | Where-Object { $_.Visible } | ForEach-Object { $_.Hwnd })
    $m = Open-BgMenu
    $r = Invoke-Root $m $LWinShellOpen
    Start-Sleep -Milliseconds 1500
    $new = @(New-WindowsSince $before)
    Log "OPEN_WINSHELL r=$r new_windows=$($new.Count)"
    foreach ($w in $new) { Log "  NEWWIN hwnd=$($w.Hwnd) pid=$($w.Pid) class=$($w.Class) title=[$($w.Title)] $($w.W)x$($w.H)" }
    Close-Dialogs $new

    Log "FINAL PREFS=[$(Get-Prefs)]"
    Log 'PROBE_DONE'
} catch {
    Log "ERROR=$($_.Exception.Message)"
    throw
} finally {
    if ($filesProc) { Stop-Hidden $filesProc }
    if ($desk -ne [IntPtr]::Zero) { [void][FilesMenuProbe]::CloseDesktop($desk) }
    Remove-Item 'Env:WIN_SHELL_VIEW_PREFS' -ErrorAction SilentlyContinue
}