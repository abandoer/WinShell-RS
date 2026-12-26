param(
    [Parameter(Mandatory = $true)][string]$HostExe,
    [Parameter(Mandatory = $true)][string]$FixtureExe,
    [Parameter(Mandatory = $true)][string]$WorkDir,
    [Parameter(Mandatory = $true)][string]$ReportPath,
    [switch]$InnerMode,
    [string]$InnerDesktopName = ''
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies 'System.dll','System.Drawing.dll' -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public class TrayMsgProbe {
    public class Info {
        public IntPtr Hwnd;
        public string Title = "";
        public string Class = "";
        public int Pid;
        public int Left, Top, Right, Bottom;
        public bool Visible;
        public int Width { get { return Right - Left; } }
        public int Height { get { return Bottom - Top; } }
        public override string ToString() {
            return string.Format("hwnd={0} title=\"{1}\" pid={2} rect={3},{4},{5},{6} size={7}x{8} vis={9}",
                Hwnd, Title, Pid, Left, Top, Right, Bottom, Width, Height, Visible);
        }
    }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct STARTUPINFO {
        public int cb; public IntPtr lpReserved; public string lpDesktop; public string lpTitle;
        public int dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute;
        public int dwFlags; public short wShowWindow, cbReserved2; public IntPtr lpReserved2;
        public IntPtr hStdInput, hStdOutput, hStdError;
    }
    [StructLayout(LayoutKind.Sequential)] public struct PROCESS_INFORMATION { public IntPtr hProcess, hThread; public int dwProcessId, dwThreadId; }
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern IntPtr CreateDesktopW(string name, IntPtr device, IntPtr devmode, int flags, uint access, IntPtr sa);
    [DllImport("user32.dll")] public static extern bool CloseDesktop(IntPtr h);
    [DllImport("user32.dll")] public static extern bool SwitchDesktop(IntPtr h);
    [DllImport("user32.dll", SetLastError = true)] public static extern IntPtr OpenInputDesktop(uint flags, bool inherit, uint access);
    [DllImport("user32.dll")] static extern bool EnumDesktopWindows(IntPtr desk, EnumProc cb, IntPtr lp);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll", SetLastError = true)] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
    [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(POINT p);
    [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr h, uint flags);
    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")] public static extern IntPtr GetWindowLongPtrW(IntPtr h, int index);
    public static string HitDebug(int x, int y, IntPtr expected) {
        POINT p; p.X = x; p.Y = y;
        IntPtr hit = WindowFromPoint(p);
        IntPtr root = GetAncestor(hit, 2);
        long ex = GetWindowLongPtrW(hit, -20).ToInt64();
        long style = GetWindowLongPtrW(hit, -16).ToInt64();
        string title = "";
        if (root != IntPtr.Zero) title = Describe(root).Title;
        return string.Format("hit=0x{0:X} root=0x{1:X} rootTitle=\"{2}\" expected=0x{3:X} ex=0x{4:X} style=0x{5:X}",
            hit.ToInt64(), root.ToInt64(), title, expected.ToInt64(), ex, style);
    }
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, int dx, int dy, uint data, UIntPtr extra);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
    [DllImport("user32.dll")] public static extern int GetSystemMetrics(int index);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
    [DllImport("kernel32.dll")] public static extern uint WaitForSingleObject(IntPtr h, uint ms);
    [DllImport("kernel32.dll")] public static extern bool TerminateProcess(IntPtr h, uint code);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
    [DllImport("kernel32.dll")] public static extern uint GetLastError();

    public static Info Describe(IntPtr h) {
        var t = new StringBuilder(512); GetWindowTextW(h, t, 512);
        var c = new StringBuilder(256); GetClassNameW(h, c, 256);
        RECT r; GetWindowRect(h, out r);
        uint pid; GetWindowThreadProcessId(h, out pid);
        return new Info { Hwnd = h, Title = t.ToString(), Class = c.ToString(), Pid = (int)pid,
            Left = r.L, Top = r.T, Right = r.R, Bottom = r.B, Visible = IsWindowVisible(h) };
    }
    public static List<Info> Windows(IntPtr desk) {
        var list = new List<Info>();
        EnumDesktopWindows(desk, (h, lp) => { list.Add(Describe(h)); return true; }, IntPtr.Zero);
        return list;
    }
    public static Info Find(IntPtr desk, string title) {
        foreach (var w in Windows(desk)) if (w.Title == title) return w;
        return null;
    }
    public static bool Capture(IntPtr hwnd, string path) {
        Info w = Describe(hwnd);
        int width = Math.Max(1, w.Right - w.Left), height = Math.Max(1, w.Bottom - w.Top);
        using (var bmp = new Bitmap(width, height, PixelFormat.Format32bppArgb)) {
            using (var g = Graphics.FromImage(bmp)) {
                IntPtr hdc = g.GetHdc();
                bool ok = PrintWindow(hwnd, hdc, 2);
                g.ReleaseHdc(hdc);
                if (!ok) return false;
            }
            bmp.Save(path, ImageFormat.Png);
        }
        return true;
    }
    public static int[] ClientSize(IntPtr hwnd) {
        RECT r; GetClientRect(hwnd, out r);
        return new int[] { r.R - r.L, r.B - r.T };
    }
    public static void PostClick(IntPtr hwnd, int x, int y) {
        IntPtr lp = (IntPtr)((x & 0xffff) | ((y & 0xffff) << 16));
        PostMessageW(hwnd, 0x0200u, IntPtr.Zero, lp);
        Thread.Sleep(25);
        PostMessageW(hwnd, 0x0201u, (IntPtr)1, lp);
        Thread.Sleep(45);
        PostMessageW(hwnd, 0x0202u, IntPtr.Zero, lp);
    }
    public static void PostMove(IntPtr hwnd, int x, int y) {
        IntPtr lp = (IntPtr)((x & 0xffff) | ((y & 0xffff) << 16));
        PostMessageW(hwnd, 0x0200u, IntPtr.Zero, lp);
    }
    public static void MoveCursor(int sx, int sy) {
        SetCursorPos(sx, sy);
        Thread.Sleep(25);
        mouse_event(0x0001u, 4, 0, 0, UIntPtr.Zero);
        Thread.Sleep(20);
        mouse_event(0x0001u, -4, 0, 0, UIntPtr.Zero);
        Thread.Sleep(45);
    }
    public static string CurrentCursor() {
        POINT p; GetCursorPos(out p);
        return p.X + "," + p.Y;
    }
    public static void RealClick(int sx, int sy) {
        MoveCursor(sx, sy);
        Thread.Sleep(120);
        mouse_event(0x0002u, 0, 0, 0, UIntPtr.Zero);
        Thread.Sleep(70);
        mouse_event(0x0004u, 0, 0, 0, UIntPtr.Zero);
    }
    public static int[] ColorBox(string path, string kind, int x0, int x1) {
        using (var bmp = new Bitmap(path)) {
            int minX = int.MaxValue, minY = int.MaxValue, maxX = -1, maxY = -1, count = 0;
            int lo = Math.Max(0, x0), hi = Math.Min(bmp.Width - 1, x1);
            for (int y = 0; y < bmp.Height; y++) {
                for (int x = lo; x <= hi; x++) {
                    Color p = bmp.GetPixel(x, y);
                    bool hit = false;
                    if (kind == "magenta") hit = p.R > 180 && p.G < 90 && p.B > 180;
                    if (hit) {
                        if (x < minX) minX = x; if (x > maxX) maxX = x;
                        if (y < minY) minY = y; if (y > maxY) maxY = y;
                        count++;
                    }
                }
            }
            return new int[] { minX, minY, maxX, maxY, count };
        }
    }
    public static object[] StartHidden(string exe, string argsLine, string cwd, string desktopName) {
        string cmd = "\"" + exe + "\" " + argsLine;
        STARTUPINFO si = new STARTUPINFO();
        si.cb = Marshal.SizeOf(typeof(STARTUPINFO));
        si.lpDesktop = "WinSta0\\" + desktopName;
        PROCESS_INFORMATION pi;
        bool ok = CreateProcessW(exe, new StringBuilder(cmd), IntPtr.Zero, IntPtr.Zero, false, 0, IntPtr.Zero, cwd, ref si, out pi);
        if (!ok) throw new Exception("CreateProcessW failed err=" + GetLastError() + " exe=" + exe);
        CloseHandle(pi.hThread);
        return new object[] { pi.hProcess, pi.dwProcessId };
    }
    public static void StopHidden(IntPtr h) {
        if (h == IntPtr.Zero) return;
        TerminateProcess(h, 0);
        WaitForSingleObject(h, 2000);
        CloseHandle(h);
    }
}
'@

$script:LogPath = $ReportPath
function Log([string]$m) {
    Add-Content -LiteralPath $script:LogPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8
}
function WaitFor([scriptblock]$cond, [int]$timeoutMs = 8000, [int]$stepMs = 60) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($timeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) {
        if (& $cond) { return $true }
        Start-Sleep -Milliseconds $stepMs
    }
    return $false
}
function TextOf([string]$path) {
    if (-not (Test-Path -LiteralPath $path)) { return '' }
    return (Get-Content -LiteralPath $path -Raw -ErrorAction SilentlyContinue)
}
function CountOf([string]$path, [string]$needle) {
    $text = TextOf $path
    if (-not $text) { return 0 }
    return ([regex]::Matches($text, [regex]::Escape($needle))).Count
}
function FindWin([string]$title) {
    return [TrayMsgProbe]::Find($script:Desk, $title)
}
function Start-HiddenProc([string]$exe, [string]$argLine, [string]$cwd) {
    $arr = [TrayMsgProbe]::StartHidden($exe, $argLine, $cwd, $script:DesktopName)
    return @{ Handle = [IntPtr]$arr[0]; Pid = [int]$arr[1] }
}
function Stop-HiddenProc($p) {
    if ($p -and $p.Handle -and $p.Handle -ne [IntPtr]::Zero) {
        [TrayMsgProbe]::StopHidden($p.Handle)
        $p.Handle = [IntPtr]::Zero
    }
}

$dpiOk = [TrayMsgProbe]::SetProcessDpiAwarenessContext([IntPtr](-4))
if ($InnerMode) {
    $script:DesktopName = $InnerDesktopName
    $script:Desk = [IntPtr]::Zero
    $script:OrigDesk = [IntPtr]::Zero
} else {
    $script:DesktopName = 'WinShellTrayMsg-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
    $script:Desk = [TrayMsgProbe]::CreateDesktopW($script:DesktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
    if ($script:Desk -eq [IntPtr]::Zero) { throw "CreateDesktopW failed err=$([TrayMsgProbe]::GetLastError())" }
    $script:OrigDesk = [TrayMsgProbe]::OpenInputDesktop(0, $false, 0x000F01FF)
    if ($script:OrigDesk -eq [IntPtr]::Zero) { throw "OpenInputDesktop failed err=$([TrayMsgProbe]::GetLastError())" }
    if (-not [TrayMsgProbe]::SwitchDesktop($script:Desk)) { throw "SwitchDesktop failed err=$([TrayMsgProbe]::GetLastError())" }
}
$origCursor = New-Object TrayMsgProbe+POINT
[void][TrayMsgProbe]::GetCursorPos([ref]$origCursor)
Start-Sleep -Milliseconds 500

$hostProc = $null; $fixtureProc = $null
$overall = $false
try {
    New-Item -ItemType Directory -Force -Path $WorkDir | Out-Null
    $desktopDir = Join-Path $WorkDir 'Desktop'
    New-Item -ItemType Directory -Force -Path $desktopDir | Out-Null
    $visibleFile = Join-Path $WorkDir 'tray-visible.txt'
    $orderFile = Join-Path $WorkDir 'tray-order.txt'
    Set-Content -LiteralPath $visibleFile -Value '' -Encoding ASCII
    Remove-Item -LiteralPath $orderFile -ErrorAction SilentlyContinue
    $trayLog = Join-Path $WorkDir 'tray.log'
    $fixtureLog = Join-Path $WorkDir 'fixture.log'
    Remove-Item -LiteralPath $trayLog -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $fixtureLog -ErrorAction SilentlyContinue
    $env:WIN_SHELL_DESKTOP_DIRS = $desktopDir
    $env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $WorkDir 'desktop-pos.tsv'
    $env:WIN_SHELL_TRAY_LOG = $trayLog
    $env:WIN_SHELL_TRAY_VISIBLE_FILE = $visibleFile
    $env:WIN_SHELL_TRAY_ORDER_FILE = $orderFile
    $env:WIN_SHELL_NO_WATCHDOG = '1'
    $env:WIN_SHELL_SURFACE = 'solid'
    $screenW = [TrayMsgProbe]::GetSystemMetrics(0)
    $screenH = [TrayMsgProbe]::GetSystemMetrics(1)
    Log "DESKTOP[$($script:DesktopName)] dpi_aware=$dpiOk screen=${screenW}x${screenH}"

    $hostProc = Start-HiddenProc $HostExe '--dry-run-open' (Split-Path -Parent $HostExe)
    $taskbar = $null
    [void](WaitFor { $script:tb = FindWin 'WinShellTaskbar:0:0'; return ($null -ne $script:tb -and $script:tb.Visible) } 25000 100)
    $taskbar = $script:tb
    if (-not $taskbar) { throw 'taskbar window not found' }
    Log "TASKBAR $taskbar"

    $fixtureProc = Start-HiddenProc $FixtureExe "`"$fixtureLog`"" (Split-Path -Parent $FixtureExe)
    $firstMsg = WaitFor { (TextOf $fixtureLog) -like '*NIM_MODIFY_INFO title=张三 ok=True*' } 9000 80
    Log "FIXTURE_FIRST_MESSAGE=$firstMsg"
    if (-not $firstMsg) { throw 'fixture first NIF_INFO not sent' }
    Start-Sleep -Milliseconds 450

    # Click the overflow chevron. With every icon hidden it sits left of the
    # clock/system icons; scan a broad strip instead of assuming 1920px width.
    $cs = [TrayMsgProbe]::ClientSize($taskbar.Hwnd)
    Log "TASKBAR_CLIENT=$($cs[0])x$($cs[1])"
    $chevronX = -1
    for ($x = $cs[0] - 420; $x -le ($cs[0] - 40); $x += 8) {
        [TrayMsgProbe]::PostClick($taskbar.Hwnd, $x, 24)
        Start-Sleep -Milliseconds 140
        $ov = FindWin 'WinShellTrayOverflow'
        if ($ov -and $ov.Visible) {
            $chevronX = $x
            # Close it again so the real hover can open it cleanly.
            [TrayMsgProbe]::PostClick($taskbar.Hwnd, 40, 24)
            Start-Sleep -Milliseconds 300
            break
        }
    }
    Log "CHEVRON_X=$chevronX"
    if ($chevronX -lt 0) { throw 'chevron not found' }
    [TrayMsgProbe]::PostClick($taskbar.Hwnd, $chevronX, 24)
    $ovOpen = WaitFor { $script:ov = FindWin 'WinShellTrayOverflow'; return ($null -ne $script:ov -and $script:ov.Visible) } 3000 60
    if (-not $ovOpen) { throw 'overflow did not open' }
    Start-Sleep -Milliseconds 300
    $ov = FindWin 'WinShellTrayOverflow'
    $ovShot = Join-Path $WorkDir '01-overflow-open.png'
    [void][TrayMsgProbe]::Capture($ov.Hwnd, $ovShot)
    $box = [TrayMsgProbe]::ColorBox($ovShot, 'magenta', 0, 99999)
    Log "OVERFLOW $ov magenta_box=$($box -join ',')"
    if ($box[4] -lt 4) { throw 'magenta hidden icon missing in overflow' }
    $iconClientX = [int](($box[0] + $box[2]) / 2)
    $iconClientY = [int](($box[1] + $box[3]) / 2)
    $iconX = $ov.Left + $iconClientX
    $iconY = $ov.Top + $iconClientY

    [TrayMsgProbe]::MoveCursor($iconX, $iconY)
    Log ("CURSOR_AT_ICON=" + [TrayMsgProbe]::CurrentCursor() + " want=$iconX,$iconY")
    Start-Sleep -Milliseconds 120
    [TrayMsgProbe]::PostMove($ov.Hwnd, $iconClientX, $iconClientY)
    Start-Sleep -Milliseconds 90
    [TrayMsgProbe]::PostMove($ov.Hwnd, $iconClientX + 1, $iconClientY)
    $shown = WaitFor { (TextOf $trayLog) -like '*tooltip message shown*title="张三"*clickable=true*' } 4000 60
    Log "HOVER_FIRST_MESSAGE_SHOWN=$shown icon=$iconX,$iconY"
    Start-Sleep -Milliseconds 250
    $tip = FindWin 'WinShellTrayTooltip'
    Log "TOOLTIP_AFTER_HOVER $tip"
    $shot1 = Join-Path $WorkDir '02-tooltip-first-message.png'
    if ($tip -and $tip.Visible) { [void][TrayMsgProbe]::Capture($tip.Hwnd, $shot1); Log "TOOLTIP_FIRST_SHOT=$shot1" }
    $firstTipW = if ($tip) { $tip.Width } else { 0 }
    $firstTipH = if ($tip) { $tip.Height } else { 0 }

    # Move the real pointer from the hidden icon into the tooltip card and
    # keep it there past the 160 ms icon-leave grace: an interactive message
    # card must stay open so it can be clicked.
    $tipMidX = if ($tip) { [int](($tip.Left + $tip.Right) / 2) } else { $iconX }
    $tipMidY = if ($tip) { [int](($tip.Top + $tip.Bottom) / 2) } else { $iconY - 40 }
    [TrayMsgProbe]::MoveCursor($tipMidX, $tipMidY)
    Log ("CURSOR_AT_CARD=" + [TrayMsgProbe]::CurrentCursor() + " want=$tipMidX,$tipMidY")
    Start-Sleep -Milliseconds 60
    if ($tip) { [TrayMsgProbe]::PostMove($tip.Hwnd, [int]($tip.Width / 2), [int]($tip.Height / 2)) }
    Start-Sleep -Milliseconds 420
    $tipHover = FindWin 'WinShellTrayTooltip'
    $staysInCard = $tipHover -and $tipHover.Visible
    Log "CARD_STAYS_UNDER_POINTER=$staysInCard pointer=$tipMidX,$tipMidY tip=$tipHover"

    # Click the card with real mouse input: the host must replay the tray
    # activation, acknowledge the balloon, hide the card and log the action.
    $clicked = $false
    if ($staysInCard) {
        Log ("HIT_DEBUG " + [TrayMsgProbe]::HitDebug($tipMidX, $tipMidY, $tipHover.Hwnd))
        [TrayMsgProbe]::RealClick($tipMidX, $tipMidY)
        $clicked = WaitFor { (TextOf $fixtureLog) -like '*CALLBACK*' } 1500 80
        Log "REAL_CLICK_CALLBACK=$clicked"
        if (-not $clicked) {
            [TrayMsgProbe]::PostClick($tipHover.Hwnd, [int]($tipHover.Width / 2), [int]($tipHover.Height / 2))
            $clicked = WaitFor { (TextOf $fixtureLog) -like '*CALLBACK*' } 1800 80
            Log "POST_CLICK_CALLBACK=$clicked"
        }
    }
    $cardActivated = WaitFor { (TextOf $trayLog) -like '*tooltip card activated*toast=false*' } 2500 60
    Start-Sleep -Milliseconds 650
    $tipAfterClick = FindWin 'WinShellTrayTooltip'
    $tooltipHiddenAfterClick = -not ($tipAfterClick -and $tipAfterClick.Visible)
    Log "CLICK_CALLBACK=$clicked card_activated=$cardActivated tooltip_hidden_after_click=$tooltipHiddenAfterClick"

    # Reopen overflow and hover the same icon: after acknowledging the message
    # only the plain app label may show (no stale balloon, no click hint).
    [TrayMsgProbe]::MoveCursor($iconX, $iconY)
    Start-Sleep -Milliseconds 200
    [TrayMsgProbe]::PostClick($taskbar.Hwnd, $chevronX, 24)
    $ovReopen = WaitFor { $script:ov2 = FindWin 'WinShellTrayOverflow'; return ($null -ne $script:ov2 -and $script:ov2.Visible) } 3000 60
    Start-Sleep -Milliseconds 300
    [TrayMsgProbe]::MoveCursor($iconX, $iconY)
    Start-Sleep -Milliseconds 120
    [TrayMsgProbe]::PostMove($ov2.Hwnd, $iconClientX, $iconClientY)
    Start-Sleep -Milliseconds 90
    [TrayMsgProbe]::PostMove($ov2.Hwnd, $iconClientX + 1, $iconClientY)
    Start-Sleep -Milliseconds 700
    $tipPlain = FindWin 'WinShellTrayTooltip'
    $plainVisible = $tipPlain -and $tipPlain.Visible
    $shownAfterRehover = CountOf $trayLog 'tooltip message shown'
    $plainH = if ($tipPlain) { $tipPlain.Height } else { 0 }
    $plainW = if ($tipPlain) { $tipPlain.Width } else { 0 }
    $shot3 = Join-Path $WorkDir '04-tooltip-after-click-plain.png'
    if ($plainVisible) { [void][TrayMsgProbe]::Capture($tipPlain.Hwnd, $shot3); Log "TOOLTIP_PLAIN_SHOT=$shot3" }
    Log "REHOVER_AFTER_CLICK overflow=$ovReopen tooltip_visible=$plainVisible size=${plainW}x$plainH msg_log_delta=$($shownAfterRehover - 1) first_msg_height=$firstTipH"

    # Close overflow, then verify the plain taskbar button label popup (Start):
    # it must appear compact and disappear promptly once the pointer leaves
    # the taskbar for another location instead of hanging on screen.
    [TrayMsgProbe]::PostClick($taskbar.Hwnd, 40, 24)
    Start-Sleep -Milliseconds 350
    $startFoundX = -1; $startTip = $null
    $startY = $taskbar.Top + 24
    foreach ($cand in (300..1500 | Where-Object { $_ % 24 -eq 0 })) {
        [TrayMsgProbe]::MoveCursor($taskbar.Left + $cand, $startY)
        Start-Sleep -Milliseconds 35
        [TrayMsgProbe]::PostMove($taskbar.Hwnd, $cand, 24)
        Start-Sleep -Milliseconds 150
        $candTip = FindWin 'WinShellTrayTooltip'
        if ($candTip -and $candTip.Visible -and $candTip.Width -le 100 -and $candTip.Height -le 60) {
            $startFoundX = $cand; $startTip = $candTip; break
        }
        [TrayMsgProbe]::MoveCursor($taskbar.Left + $cand, $taskbar.Top - 120)
        Start-Sleep -Milliseconds 45
    }
    $shot4 = Join-Path $WorkDir '05-taskbar-label-tooltip.png'
    if ($startTip) { [void][TrayMsgProbe]::Capture($startTip.Hwnd, $shot4) }
    Log "TASKBAR_LABEL_HOVER x=$startFoundX tip=$startTip"
    $leaveAt = [DateTime]::UtcNow
    [TrayMsgProbe]::MoveCursor(960, 380)
    $labelHidden = WaitFor { $t = FindWin 'WinShellTrayTooltip'; return -not ($t -and $t.Visible) } 1200 25
    $labelHideMs = [int](([DateTime]::UtcNow - $leaveAt).TotalMilliseconds)
    Log "TASKBAR_LABEL_HIDDEN_AFTER_LEAVE=$labelHidden elapsed_ms=$labelHideMs"

    $pass = $firstMsg -and $ovOpen -and $shown -and ($tip -and $tip.Visible) -and $staysInCard -and $clicked -and $cardActivated -and $tooltipHiddenAfterClick -and $ovReopen -and $plainVisible -and ($shownAfterRehover -eq 1) -and ($startFoundX -gt 0) -and $labelHidden -and ($labelHideMs -lt 1000)
    $overall = [bool]$pass
    Log "RESULT pass=$overall first_tip=${firstTipW}x$firstTipH plain_tip=${plainW}x$plainH start_tip=$startTip label_hide_ms=$labelHideMs"
}
catch {
    Log "ERROR $($_.Exception.Message)"
}
finally {
    Stop-HiddenProc $fixtureProc
    Stop-HiddenProc $hostProc
    [void][TrayMsgProbe]::SetCursorPos($origCursor.X, $origCursor.Y)
    if (-not $InnerMode) {
        [void][TrayMsgProbe]::SwitchDesktop($script:OrigDesk)
        Start-Sleep -Milliseconds 300
        [void][TrayMsgProbe]::CloseDesktop($script:Desk)
        [void][TrayMsgProbe]::CloseDesktop($script:OrigDesk)
    }
    Set-Content -LiteralPath (Join-Path $WorkDir 'inner-done.txt') -Value ($(if ($overall) { 'True' } else { 'False' })) -Encoding ASCII
}
if ($overall) { Write-Output 'PASS' } else { Write-Output 'FAIL'; exit 1 }