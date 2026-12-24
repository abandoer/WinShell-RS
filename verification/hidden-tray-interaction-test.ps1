param(
    [Parameter(Mandatory = $true)][string]$HostExe,
    [Parameter(Mandatory = $true)][string]$FixtureExe,
    [Parameter(Mandatory = $true)][string]$DriverExe,
    [Parameter(Mandatory = $true)][string]$AnchorExe,
    [Parameter(Mandatory = $true)][string]$WorkDir,
    [Parameter(Mandatory = $true)][string]$ReportPath
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
Add-Type -ReferencedAssemblies 'System.Drawing.dll','System.Windows.Forms.dll' -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public class TrayProbe2 {
    public class Info {
        public IntPtr Hwnd;
        public string Title = "";
        public string Class = "";
        public int Pid;
        public int Left, Top, Right, Bottom;
        public bool Visible;
        public override string ToString() {
            return string.Format("hwnd={0} title=\"{1}\" pid={2} rect={3},{4},{5},{6} vis={7}",
                Hwnd, Title, Pid, Left, Top, Right, Bottom, Visible);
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
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll", SetLastError = true)] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, UIntPtr extra);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
    [DllImport("user32.dll")] public static extern int GetSystemMetrics(int index);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern uint RegisterWindowMessageW(string name);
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
    public static int[] ClientOrigin(IntPtr hwnd) {
        POINT p = new POINT(); p.X = 0; p.Y = 0;
        ClientToScreen(hwnd, ref p);
        return new int[] { p.X, p.Y };
    }
    public static void Click(IntPtr hwnd, int x, int y, bool right) {
        uint down = right ? 0x0204u : 0x0201u;
        uint up = right ? 0x0205u : 0x0202u;
        IntPtr lp = (IntPtr)((x & 0xffff) | ((y & 0xffff) << 16));
        PostMessageW(hwnd, 0x0200u, IntPtr.Zero, lp);
        Thread.Sleep(30);
        PostMessageW(hwnd, down, right ? (IntPtr)2 : (IntPtr)1, lp);
        Thread.Sleep(50);
        PostMessageW(hwnd, up, IntPtr.Zero, lp);
    }
    public static void RealClick(int sx, int sy) {
        SetCursorPos(sx, sy);
        Thread.Sleep(120);
        mouse_event(0x0002u, 0, 0, 0, UIntPtr.Zero);
        Thread.Sleep(80);
        mouse_event(0x0004u, 0, 0, 0, UIntPtr.Zero);
    }
    public static void RealDrag(int sx, int sy, int ex, int ey) {
        SetCursorPos(sx, sy);
        Thread.Sleep(160);
        mouse_event(0x0002u, 0, 0, 0, UIntPtr.Zero);
        Thread.Sleep(100);
        int steps = 12;
        for (int i = 1; i <= steps; i++) {
            int x = sx + (ex - sx) * i / steps;
            int y = sy + (ey - sy) * i / steps;
            SetCursorPos(x, y);
            Thread.Sleep(25);
        }
        Thread.Sleep(200);
        mouse_event(0x0004u, 0, 0, 0, UIntPtr.Zero);
        Thread.Sleep(160);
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
                    else if (kind == "cyan") hit = p.R < 90 && p.G > 180 && p.B > 180;
                    else if (kind == "yellow") hit = p.R > 180 && p.G > 180 && p.B < 90;
                    else if (kind == "orange") hit = p.R > 150 && p.G > 55 && p.G < 185 && p.B < 85;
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
    public static object StartHidden(string exe, string argsLine, string cwd, string desktopName) {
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
    $line = "$(Get-Date -Format 'HH:mm:ss.fff') $m"
    Add-Content -LiteralPath $script:LogPath -Value $line -Encoding UTF8
}
function WaitFor([scriptblock]$cond, [int]$timeoutMs = 8000, [int]$stepMs = 80) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($timeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) {
        if (& $cond) { return $true }
        Start-Sleep -Milliseconds $stepMs
    }
    return $false
}
function WaitLog([string]$path, [string]$needle, [int]$timeoutMs = 6000) {
    return WaitFor { (Test-Path -LiteralPath $path) -and ((Get-Content -LiteralPath $path -Raw -ErrorAction SilentlyContinue) -like "*$needle*") } $timeoutMs 80
}
function WaitLogCount([string]$path, [string]$needle, [int]$count, [int]$timeoutMs = 6000) {
    return WaitFor {
        if (-not (Test-Path -LiteralPath $path)) { return $false }
        $text = Get-Content -LiteralPath $path -Raw
        ([regex]::Matches($text, [regex]::Escape($needle))).Count -ge $count
    } $timeoutMs 80
}
function FindWin([string]$title) {
    return [TrayProbe2]::Find($script:Desk, $title)
}
function WaitWin([string]$title, [int]$timeoutMs = 8000) {
    $script:Found = $null
    [void](WaitFor { $script:Found = FindWin $title; if ($null -ne $script:Found) { return $true }; return $false } $timeoutMs 80)
    return $script:Found
}
function CenterOfBox([int[]]$box) {
    if ($null -eq $box -or $box[4] -lt 4) { throw "bbox not found: $($box -join ',')" }
    return @([int](($box[0] + $box[2]) / 2), [int](($box[1] + $box[3]) / 2))
}
function ScreenOfImage([TrayProbe2+Info]$win, [int]$imgX, [int]$imgY) {
    return @(($win.Left + $imgX), ($win.Top + $imgY))
}
function ClientOfImage([IntPtr]$hwnd, [TrayProbe2+Info]$win, [int]$imgX, [int]$imgY) {
    $origin = [TrayProbe2]::ClientOrigin($hwnd)
    return @((($win.Left + $imgX) - $origin[0]), (($win.Top + $imgY) - $origin[1]))
}
function FindColorCenters([string]$shot, [int]$x0 = 0, [int]$x1 = 99999) {
    $res = @{}
    foreach ($kind in @('magenta','cyan','yellow','orange')) {
        $res[$kind] = [TrayProbe2]::ColorBox($shot, $kind, $x0, $x1)
    }
    return $res
}
function Start-HiddenProc([string]$exe, [string]$argLine, [string]$cwd) {
    $arr = [TrayProbe2]::StartHidden($exe, $argLine, $cwd, $script:DesktopName)
    return @{ Handle = [IntPtr]$arr[0]; Pid = [int]$arr[1] }
}
function Invoke-InputDriver([string]$argLine) {
    $p = Start-HiddenProc $DriverExe $argLine (Split-Path -Parent $DriverExe)
    Start-Sleep -Milliseconds 1400
    Stop-HiddenProc $p
}
function Start-Host([string]$work, [string]$visibleText, [string]$orderText) {
    $root = Join-Path $work 'hidden-fixture'
    $desktopDir = Join-Path $root 'Desktop'
    New-Item -ItemType Directory -Force -Path $desktopDir | Out-Null
    Set-Content -LiteralPath (Join-Path $desktopDir 'readme.txt') -Value 'hello' -Encoding UTF8
    $visibleFile = Join-Path $root 'tray-visible.txt'
    $orderFile = Join-Path $root 'tray-order.txt'
    if ($visibleText -ne '__KEEP__') { Set-Content -LiteralPath $visibleFile -Value $visibleText -Encoding ASCII }
    if ($orderText -eq '__KEEP__') { }
    elseif ($orderText -ne '') { Set-Content -LiteralPath $orderFile -Value $orderText -Encoding ASCII }
    else { Remove-Item -LiteralPath $orderFile -ErrorAction SilentlyContinue }
    $trayLog = Join-Path $root 'tray.log'
    $taskbarLog = Join-Path $root 'taskbar.log'
    Remove-Item -LiteralPath $trayLog -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $taskbarLog -ErrorAction SilentlyContinue
    $env:WIN_SHELL_DESKTOP_DIRS = $desktopDir
    $env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $root 'desktop-pos.tsv'
    $env:WIN_SHELL_TRAY_LOG = $trayLog
    $env:WIN_SHELL_TASKBAR_LOG = $taskbarLog
    $env:WIN_SHELL_TRAY_VISIBLE_FILE = $visibleFile
    $env:WIN_SHELL_TRAY_ORDER_FILE = $orderFile
    $env:WIN_SHELL_NO_WATCHDOG = '1'
    $env:WIN_SHELL_SURFACE = 'solid'
    $env:WIN_SHELL_DEBUG_SHELLHOOK = '1'
    $proc = Start-HiddenProc $HostExe '--dry-run-open' (Split-Path -Parent $HostExe)
    $tb = WaitWin 'WinShellTaskbar:0:0' 25000
    if ($null -eq $tb) { throw 'host taskbar not found on hidden desktop' }
    Start-Sleep -Milliseconds 900
    return @{ Proc = $proc; Root = $root; VisibleFile = $visibleFile; OrderFile = $orderFile; TrayLog = $trayLog; TaskbarLog = $taskbarLog }
}
function Stop-HiddenProc($p) {
    if ($p -and $p.Handle -and $p.Handle -ne [IntPtr]::Zero) {
        [TrayProbe2]::StopHidden($p.Handle)
        $p.Handle = [IntPtr]::Zero
    }
}
function Get-Keys([string]$path) {
    if (-not (Test-Path -LiteralPath $path)) { return @() }
    return @(Get-Content -LiteralPath $path | Where-Object { $_.Trim().Length -gt 0 })
}
function Compare-Order([int[]]$boxA, [int[]]$boxB, [string]$aName, [string]$bName) {
    $ca = CenterOfBox $boxA; $cb = CenterOfBox $boxB
    return "$aName.x=$($ca[0]) $bName.x=$($cb[0]) leftToRight=$($ca[0] -lt $cb[0])"
}

$key100 = 'exe:tray-interaction-fixture.exe|100'
$key101 = 'exe:tray-interaction-fixture.exe|101'
$key102 = 'exe:tray-interaction-fixture.exe|102'
$dpiOk = [TrayProbe2]::SetProcessDpiAwarenessContext([IntPtr](-4))
$script:DesktopName = 'WinShellTrayTest-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$script:Desk = [TrayProbe2]::CreateDesktopW($script:DesktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
if ($script:Desk -eq [IntPtr]::Zero) { throw "CreateDesktopW failed err=$([TrayProbe2]::GetLastError())" }
$script:OrigDesk = [TrayProbe2]::OpenInputDesktop(0, $false, 0x000F01FF)
if ($script:OrigDesk -eq [IntPtr]::Zero) { throw "OpenInputDesktop failed err=$([TrayProbe2]::GetLastError())" }
$switched = [TrayProbe2]::SwitchDesktop($script:Desk)
if (-not $switched) { throw "SwitchDesktop failed err=$([TrayProbe2]::GetLastError())" }
Start-Sleep -Milliseconds 500

$hostProc = $null; $fixtureProc = $null; $anchorProc = $null
try {
    Remove-Item -LiteralPath $ReportPath -ErrorAction SilentlyContinue
    Log "DESKTOP[name=$($script:DesktopName) switched=$switched dpi_aware=$dpiOk screen=$([TrayProbe2]::GetSystemMetrics(0))x$([TrayProbe2]::GetSystemMetrics(1))]"
    Log "=== TEST_A_DRAG_AND_HOTZONES ==="
    $workA = Join-Path $WorkDir 'interaction'
    New-Item -ItemType Directory -Force -Path $workA | Out-Null
    $ctx = Start-Host $workA "$key100`n$key101`n" ''
    $hostProc = $ctx.Proc
    $fixtureLog = Join-Path $ctx.Root 'fixture.log'
    Remove-Item -LiteralPath $fixtureLog -ErrorAction SilentlyContinue
    $fixtureProc = Start-HiddenProc $FixtureExe "`"$fixtureLog`"" (Split-Path -Parent $FixtureExe)
    $added = WaitLogCount $fixtureLog 'ICON_ADD id=' 3 6000
    Log "FIXTURE_ICONS_ADDED=$added"
    Start-Sleep -Milliseconds 1000
    if (Test-Path -LiteralPath $ctx.TrayLog) { Log ("TRAY_LOG_INIT_BEGIN`n" + ((Get-Content -LiteralPath $ctx.TrayLog -Tail 25) -join "`n") + "`nTRAY_LOG_INIT_END") }
    $taskbar = FindWin 'WinShellTaskbar:0:0'
    Log "TASKBAR_RECT=$($taskbar.Left),$($taskbar.Top),$($taskbar.Right),$($taskbar.Bottom)"
    $tbW = $taskbar.Right - $taskbar.Left
    $trayX0 = $tbW - 520
    $shot = Join-Path $workA '01-initial.png'
    [void][TrayProbe2]::Capture($taskbar.Hwnd, $shot)
    $c = FindColorCenters $shot $trayX0 $tbW
    Log "TRAY_REGION_X0=$trayX0 INITIAL_MAG=$($c.magenta -join ',') CYAN=$($c.cyan -join ',') YELLOW=$($c.yellow -join ',')"
    $magCenter = CenterOfBox $c.magenta
    $cyanCenter = CenterOfBox $c.cyan
    $initOrderOk = $magCenter[0] -lt $cyanCenter[0]
    Log ("INITIAL_ORDER " + (Compare-Order $c.magenta $c.cyan 'magenta' 'cyan'))
    if ($c.yellow[4] -ge 4) { Log "INITIAL_YELLOW_VISIBLE_UNEXPECTED count=$($c.yellow[4])" }

    # 1) Same-area drag: magenta -> cyan (index 0 -> 1).
    $magScr = ScreenOfImage $taskbar $magCenter[0] $magCenter[1]
    $cyanScr = ScreenOfImage $taskbar $cyanCenter[0] $cyanCenter[1]
    Invoke-InputDriver "drag $($magScr[0]) $($magScr[1]) $($cyanScr[0]) $($cyanScr[1])"
    Start-Sleep -Milliseconds 850
    $shot = Join-Path $workA '02-after-taskbar-drag.png'
    [void][TrayProbe2]::Capture($taskbar.Hwnd, $shot)
    $c2 = FindColorCenters $shot $trayX0 $tbW
    $cyan2 = CenterOfBox $c2.cyan; $mag2 = CenterOfBox $c2.magenta
    $dragOrderOk = $cyan2[0] -lt $mag2[0]
    $orderAfterDrag = (Get-Keys $ctx.OrderFile) -join ','
    Log "AFTER_TASKBAR_DRAG order=$orderAfterDrag visual cyan.x=$($cyan2[0]) mag.x=$($mag2[0]) ok=$dragOrderOk"
    if (Test-Path -LiteralPath $ctx.TrayLog) { Log ("TRAY_LOG_DRAG_BEGIN`n" + ((Get-Content -LiteralPath $ctx.TrayLog | Select-String 'drag' | Select-Object -Last 10) -join "`n") + "`nTRAY_LOG_DRAG_END") }
    $fixtureClicksAfterDrag = (Get-Content -LiteralPath $fixtureLog -Raw) -match 'CALLBACK'
    Log "DRAG_SUPPRESSED_CLICK=$(-not $fixtureClicksAfterDrag)"

    # 2) Hotzone: click cyan tray icon -> callback, overflow must stay closed.
    $cyanClient = ClientOfImage $taskbar.Hwnd $taskbar $cyanCenter[0] $cyanCenter[1]
    $beforeClicks = (Get-Content -LiteralPath $fixtureLog | Select-String 'NIN_SELECT').Count
    [TrayProbe2]::Click($taskbar.Hwnd, $cyanClient[0], $cyanClient[1], $false)
    $clickOk = WaitFor { (Get-Content -LiteralPath $fixtureLog | Select-String 'NIN_SELECT').Count -gt $beforeClicks } 3000 60
    Start-Sleep -Milliseconds 300
    $ov = FindWin 'WinShellTrayOverflow'
    $ovClosed = -not ($ov -and $ov.Visible)
    Log "CLICK_TRAY_ICON callback=$clickOk overflow_closed=$ovClosed"
    $mainWin = FindWin 'TrayProbeApp'
    if ($mainWin) { Log "MAIN_FORM_VISIBLE=$($mainWin.Visible)" }

    # 3) Open overflow by clicking chevron left of the visible tray icons.
    $probeBase = [Math]::Min($cyanCenter[0], $magCenter[0])
    $chevronX = -1; $chevronY = $cyanCenter[1]
    for ($x = $probeBase - 10; $x -ge ($probeBase - 90); $x -= 4) {
        $pt = ClientOfImage $taskbar.Hwnd $taskbar $x $chevronY
        [TrayProbe2]::Click($taskbar.Hwnd, $pt[0], $pt[1], $false)
        Start-Sleep -Milliseconds 180
        $ov = FindWin 'WinShellTrayOverflow'
        if ($ov -and $ov.Visible) { $chevronX = $x; break }
    }
    Log "CHEVRON_X=$chevronX"
    if ($chevronX -lt 0) { throw 'chevron probe failed to open overflow' }
    $ovShown = WaitFor { $w = FindWin 'WinShellTrayOverflow'; $w -and $w.Visible } 2500 50
    Log "OVERFLOW_WAIT_VISIBLE=$ovShown"
    Start-Sleep -Milliseconds 250
    $ov = FindWin 'WinShellTrayOverflow'
    $ovShot = Join-Path $workA '03-overflow-open.png'
    [void][TrayProbe2]::Capture($ov.Hwnd, $ovShot)
    $ovColors = FindColorCenters $ovShot
    Log "OVERFLOW_OPEN yellow_box=$($ovColors.yellow -join ',') visible=$($ov.Visible)"
    $overflowHasYellow = $ovColors.yellow[4] -ge 4

    # 4) Blank taskbar click closes overflow.
    [TrayProbe2]::Click($taskbar.Hwnd, 40, 24, $false)
    Start-Sleep -Milliseconds 550
    $ov = FindWin 'WinShellTrayOverflow'
    $blankCloses = -not ($ov -and $ov.Visible)
    Log "BLANK_TASKBAR_CLOSES_OVERFLOW=$blankCloses"

    # 5) Re-open overflow; drag taskbar magenta into overflow (cross-area visible -> hidden).
    $ptCh = ClientOfImage $taskbar.Hwnd $taskbar $chevronX $chevronY
    [TrayProbe2]::Click($taskbar.Hwnd, $ptCh[0], $ptCh[1], $false)
    $reopen = WaitFor { $w = FindWin 'WinShellTrayOverflow'; $w -and $w.Visible } 2500 60
    Log "REOPEN_FOR_CROSS=$reopen"
    Start-Sleep -Milliseconds 350
    $shot = Join-Path $workA '04-before-cross.png'
    [void][TrayProbe2]::Capture($taskbar.Hwnd, $shot)
    $c3 = FindColorCenters $shot $trayX0 $tbW
    $magCenterNow = CenterOfBox $c3.magenta
    $magScr = ScreenOfImage $taskbar $magCenterNow[0] $magCenterNow[1]
    $ov = FindWin 'WinShellTrayOverflow'
    $ovCenter = @([int](($ov.Left + $ov.Right) / 2), [int](($ov.Top + $ov.Bottom) / 2))
    Invoke-InputDriver "drag $($magScr[0]) $($magScr[1]) $($ovCenter[0]) $($ovCenter[1])"
    Start-Sleep -Milliseconds 1000
    $visKeysAfterCross = (Get-Keys $ctx.VisibleFile) -join ','
    $ovNow = FindWin 'WinShellTrayOverflow'
    $ovShot2 = Join-Path $workA '05-overflow-after-cross.png'
    if ($ovNow) { [void][TrayProbe2]::Capture($ovNow.Hwnd, $ovShot2) }
    $ovColors2 = $null
    if ($ovNow) { $ovColors2 = FindColorCenters $ovShot2 }
    $crossOk = ($visKeysAfterCross -notlike "*$key100*") -and ($ovColors2 -and $ovColors2.magenta[4] -ge 4)
    Log "CROSS_TO_OVERFLOW visible_file=[$visKeysAfterCross] overflow_visible=$($ovNow.Visible) magenta_count=$(if($ovColors2){$ovColors2.magenta[4]}else{0}) ok=$crossOk"
    $shot = Join-Path $workA '06-taskbar-after-cross.png'
    [void][TrayProbe2]::Capture($taskbar.Hwnd, $shot)
    $c4 = FindColorCenters $shot $trayX0 $tbW
    Log "MAGENTA_STILL_ON_TASKBAR=$($c4.magenta[4] -ge 4)"

    # 6) Overflow same-area reorder: drag yellow (index1) onto magenta (index0).
    $ovReorderOk = $false
    if ($ovNow -and $ovColors2 -and $ovColors2.yellow[4] -ge 4 -and $ovColors2.magenta[4] -ge 4) {
        $magC = CenterOfBox $ovColors2.magenta
        $yelC = CenterOfBox $ovColors2.yellow
        $yelScr = @(($ovNow.Left + $yelC[0]), ($ovNow.Top + $yelC[1]))
        $magScr2 = @(($ovNow.Left + $magC[0]), ($ovNow.Top + $magC[1]))
        Invoke-InputDriver "drag $($yelScr[0]) $($yelScr[1]) $($magScr2[0]) $($magScr2[1])"
        Start-Sleep -Milliseconds 900
        $ovHit = FindWin 'WinShellTrayOverflow'
        $ovShot3 = Join-Path $workA '07-overflow-reordered.png'
        if ($ovHit) {
            [void][TrayProbe2]::Capture($ovHit.Hwnd, $ovShot3)
            $ovColors3 = FindColorCenters $ovShot3
            if ($ovColors3.magenta[4] -ge 4 -and $ovColors3.yellow[4] -ge 4) {
                $mx = (CenterOfBox $ovColors3.magenta)[0]
                $yx = (CenterOfBox $ovColors3.yellow)[0]
                $ovReorderOk = $mx -lt $yx
                Log "OVERFLOW_REORDER magenta_x=$mx yellow_x=$yx ok=$ovReorderOk"
            }
        }
    } else {
        Log "OVERFLOW_REORDER skipped missing yellow or magenta in overflow"
    }
    if (-not $ovReorderOk) { Log "OVERFLOW_REORDER failed" }

    # 7) Drag magenta back from overflow to taskbar tray area.
    $backOk = $false; $backVisualOk = $false
    $shot = Join-Path $workA '08-taskbar-before-back.png'
    [void][TrayProbe2]::Capture($taskbar.Hwnd, $shot)
    $c5 = FindColorCenters $shot $trayX0 $tbW
    if ($c5.cyan[4] -ge 4) {
        $cyanBack = CenterOfBox $c5.cyan
        $ovNow = FindWin 'WinShellTrayOverflow'
        if ($ovNow -and $ovNow.Visible) {
            $ovShot4 = Join-Path $workA '09-overflow-before-back.png'
            [void][TrayProbe2]::Capture($ovNow.Hwnd, $ovShot4)
            $ovColors4 = FindColorCenters $ovShot4
            if ($ovColors4.magenta[4] -ge 4) {
                $magInOv = CenterOfBox $ovColors4.magenta
                $magOvScr = @(($ovNow.Left + $magInOv[0]), ($ovNow.Top + $magInOv[1]))
                $dropScr = ScreenOfImage $taskbar $cyanBack[0] $cyanBack[1]
                Invoke-InputDriver "drag $($magOvScr[0]) $($magOvScr[1]) $($dropScr[0]) $($dropScr[1])"
                Start-Sleep -Milliseconds 1000
                $visKeysAfterBack = (Get-Keys $ctx.VisibleFile) -join ','
                $backOk = $visKeysAfterBack -like "*$key100*"
                $shot = Join-Path $workA '10-taskbar-after-back.png'
                [void][TrayProbe2]::Capture($taskbar.Hwnd, $shot)
                $c6 = FindColorCenters $shot $trayX0 $tbW
                $magBackVisible = $c6.magenta[4] -ge 4
                if ($magBackVisible -and $c6.cyan[4] -ge 4) {
                    $backVisualOk = (CenterOfBox $c6.magenta)[0] -lt (CenterOfBox $c6.cyan)[0]
                }
                Log "CROSS_BACK_TO_TASKBAR visible_file=[$visKeysAfterBack] ok=$backOk magenta_visible=$magBackVisible order_ok=$backVisualOk"
            }
        }
    }
    if (-not $backOk) { Log "CROSS_BACK failed or skipped" }

    # 8) Open overflow (if closed) then click cyan tray icon: closes overflow + callback.
    $ovNow = FindWin 'WinShellTrayOverflow'
    if (-not ($ovNow -and $ovNow.Visible)) {
        $shot = Join-Path $workA '11-before-close.png'
        [void][TrayProbe2]::Capture($taskbar.Hwnd, $shot)
        $c7 = FindColorCenters $shot $trayX0 $tbW
        if ($c7.cyan[4] -ge 4) {
            $cb = CenterOfBox $c7.cyan
            for ($x = $cb[0] - 10; $x -ge ($cb[0] - 90); $x -= 4) {
                $pt = ClientOfImage $taskbar.Hwnd $taskbar $x $cb[1]
                [TrayProbe2]::Click($taskbar.Hwnd, $pt[0], $pt[1], $false)
                Start-Sleep -Milliseconds 180
                $ov = FindWin 'WinShellTrayOverflow'
                if ($ov -and $ov.Visible) { $chevronX = $x; break }
            }
            Start-Sleep -Milliseconds 250
        }
    }
    $shot = Join-Path $workA '12-before-close-trayicon.png'
    [void][TrayProbe2]::Capture($taskbar.Hwnd, $shot)
    $c8 = FindColorCenters $shot $trayX0 $tbW
    $trayClickCloses = $false; $trayClickCallback = $false
    if ($c8.cyan[4] -ge 4) {
        $cyanNow = CenterOfBox $c8.cyan
        $cyanClient = ClientOfImage $taskbar.Hwnd $taskbar $cyanNow[0] $cyanNow[1]
        $beforeSel = (Get-Content -LiteralPath $fixtureLog | Select-String 'NIN_SELECT').Count
        [TrayProbe2]::Click($taskbar.Hwnd, $cyanClient[0], $cyanClient[1], $false)
        Start-Sleep -Milliseconds 650
        $ovAfter = FindWin 'WinShellTrayOverflow'
        $trayClickCloses = -not ($ovAfter -and $ovAfter.Visible)
        $trayClickCallback = (Get-Content -LiteralPath $fixtureLog | Select-String 'NIN_SELECT').Count -gt $beforeSel
    }
    Log "OVERFLOW_OPEN_TRAY_CLICK closes=$trayClickCloses callback=$trayClickCallback"

    $orderFinal = (Get-Keys $ctx.OrderFile) -join ','
    $visibleFinal = (Get-Keys $ctx.VisibleFile) -join ','
    Log "FINAL_ORDER=[$orderFinal] FINAL_VISIBLE=[$visibleFinal]"
    if (Test-Path -LiteralPath $ctx.TrayLog) { Log ("TRAY_LOG_FINAL_BEGIN`n" + ((Get-Content -LiteralPath $ctx.TrayLog | Select-String 'drag|flash|overflow' | Select-Object -Last 40) -join "`n") + "`nTRAY_LOG_FINAL_END") }

    # 9) Restart persistence check.
    Stop-HiddenProc $fixtureProc
    Stop-HiddenProc $hostProc
    Start-Sleep -Milliseconds 500
    $ctx2 = Start-Host $workA '__KEEP__' '__KEEP__'
    $hostProc = $ctx2.Proc
    $fixtureLog2 = Join-Path $ctx2.Root 'fixture-restart.log'
    Remove-Item -LiteralPath $fixtureLog2 -ErrorAction SilentlyContinue
    $fixtureProc = Start-HiddenProc $FixtureExe "`"$fixtureLog2`"" (Split-Path -Parent $FixtureExe)
    $added2 = WaitLogCount $fixtureLog2 'ICON_ADD id=' 3 6000
    Start-Sleep -Milliseconds 1000
    $taskbar = FindWin 'WinShellTaskbar:0:0'
    $shot = Join-Path $workA '13-restart-taskbar.png'
    [void][TrayProbe2]::Capture($taskbar.Hwnd, $shot)
    $c9 = FindColorCenters $shot $trayX0 $tbW
    $restartOrderOk = $false
    if ($c9.cyan[4] -ge 4 -and $c9.magenta[4] -ge 4) {
        $restartOrderOk = (CenterOfBox $c9.cyan)[0] -lt (CenterOfBox $c9.magenta)[0]
    }
    Log "RESTART_ICONS_ADDED=$added2 taskbar_order_cyan_then_magenta=$restartOrderOk mag_count=$($c9.magenta[4]) cyan_count=$($c9.cyan[4]) yellow_count=$($c9.yellow[4])"
    if (Test-Path -LiteralPath $ctx2.TrayLog) { Log ("TRAY_LOG_RESTART`n" + ((Get-Content -LiteralPath $ctx2.TrayLog -Tail 15) -join "`n")) }
    if (Test-Path -LiteralPath $fixtureLog2) { Log ("FIXTURE_LOG_RESTART`n" + ((Get-Content -LiteralPath $fixtureLog2 -Tail 12) -join "`n")) }
    Log "TEST_A_SUMMARY init_order=$initOrderOk drag_order=$dragOrderOk suppress_click=$(-not $fixtureClicksAfterDrag) click_callback=$clickOk click_overflow_closed=$ovClosed overflow_has_yellow=$overflowHasYellow blank_closes=$blankCloses cross_to_overflow=$crossOk overflow_reorder=$ovReorderOk cross_back=$backOk back_visual=$backVisualOk tray_click_closes=$trayClickCloses tray_click_callback=$trayClickCallback restart_order=$restartOrderOk"

    # === TEST_B_FLASH ===
    Log "=== TEST_B_FLASH ==="
    Stop-HiddenProc $fixtureProc
    Stop-HiddenProc $hostProc
    Start-Sleep -Milliseconds 500
    $workB = Join-Path $WorkDir 'flash'
    New-Item -ItemType Directory -Force -Path $workB | Out-Null
    $ctxB = Start-Host $workB "$key100`n$key101`n$key102`n" "$key100`n$key101`n$key102`n"
    $hostProc = $ctxB.Proc
    $anchorProc = Start-HiddenProc $AnchorExe '' (Split-Path -Parent $AnchorExe)
    $anchorWin = WaitWin 'TrayFocusAnchor' 4000
    Log "ANCHOR_FOUND=$($null -ne $anchorWin)"
    $fixtureLogB = Join-Path $ctxB.Root 'fixture-flash.log'
    Remove-Item -LiteralPath $fixtureLogB -ErrorAction SilentlyContinue
    $taskbar = FindWin 'WinShellTaskbar:0:0'
    $tbW = $taskbar.Right - $taskbar.Left
    $trayX0 = $tbW - 520
    $baseShot = Join-Path $workB '01-baseline.png'
    [void][TrayProbe2]::Capture($taskbar.Hwnd, $baseShot)
    $baseFull = FindColorCenters $baseShot 0 $tbW
    $baseTray = FindColorCenters $baseShot $trayX0 $tbW
    Log "FLASH_BASELINE orange_full=$($baseFull.orange[4]) orange_tray=$($baseTray.orange[4]) box=$($baseFull.orange -join ',')"

    $fixtureProc = Start-HiddenProc $FixtureExe "`"$fixtureLogB`" --flash-test" (Split-Path -Parent $FixtureExe)
    $addedB = WaitLogCount $fixtureLogB 'ICON_ADD id=' 3 6000
    Log "FLASH_FIXTURE_ADDED=$addedB"
    Start-Sleep -Milliseconds 900
    if (Test-Path -LiteralPath $fixtureLogB) {
        Log ("FLASH_FIXTURE_INIT`n" + ((Get-Content -LiteralPath $fixtureLogB | Select-String 'FLASH_TEST_START|FLASH_EXEC' | Select-Object -First 4) -join "`n"))
    }
    $maxOrangeFull = 0; $maxOrangeTray = 0; $trayOrangeSeen = $false; $taskbarRightOrangeSeen = $false; $firstOrangeShot = ''
    for ($i = 0; $i -lt 28; $i++) {
        Start-Sleep -Milliseconds 170
        $fr = Join-Path $workB ("frame-{0:D2}.png" -f $i)
        [void][TrayProbe2]::Capture($taskbar.Hwnd, $fr)
        $fcFull = FindColorCenters $fr 0 $tbW
        $fcTray = FindColorCenters $fr $trayX0 $tbW
        $cntFull = $fcFull.orange[4]
        $cntTray = $fcTray.orange[4]
        if ($cntFull -gt $maxOrangeFull) { $maxOrangeFull = $cntFull }
        if ($cntTray -gt $maxOrangeTray) { $maxOrangeTray = $cntTray }
        if ($cntFull -ge 12) {
            if (-not $firstOrangeShot) { $firstOrangeShot = $fr }
            $centerX = [int](($fcFull.orange[0] + $fcFull.orange[2]) / 2)
            if ($centerX -gt $trayX0) { $trayOrangeSeen = $true }
            if ($centerX -lt $trayX0) { $taskbarRightOrangeSeen = $true }
            if ($i -lt 4 -or ($i % 4) -eq 0) {
                Log "FRAME $i orange_full=$cntFull orange_tray=$cntTray box=$($fcFull.orange -join ',')"
            }
        }
        if ($i -eq 9 -or $i -eq 19) {
            if (Test-Path -LiteralPath $ctxB.TrayLog) {
                Log ("FLASH_TRAYLOG_$i`n" + ((Get-Content -LiteralPath $ctxB.TrayLog | Select-String 'shellhook|flash' | Select-Object -Last 15) -join "`n"))
            }
        }
    }
    $fixtureRawB = Get-Content -LiteralPath $fixtureLogB -Raw
    $flashExec = ([regex]::Matches($fixtureRawB, 'FLASH_EXEC')).Count
    $iconToggles = ([regex]::Matches($fixtureRawB, 'ICON_MODIFY')).Count
    $trayLogFlash = ''
    if (Test-Path -LiteralPath $ctxB.TrayLog) { $trayLogFlash = Get-Content -LiteralPath $ctxB.TrayLog -Raw }
    $shellhookRegistered = $trayLogFlash -match 'shellhook register .* ok=True'
    $shellhookFlashSeen = $trayLogFlash -match 'shellhook flash hwnd='
    $tbLogFlash = ''
    if (Test-Path -LiteralPath $ctxB.TaskbarLog) { $tbLogFlash = Get-Content -LiteralPath $ctxB.TaskbarLog -Raw }
    $flashActiveLog = $tbLogFlash -match 'flash active='
    Log "FLASH_SUMMARY max_orange_full=$maxOrangeFull max_orange_tray=$maxOrangeTray tray_orange=$trayOrangeSeen taskbar_button_orange=$taskbarRightOrangeSeen flash_exec=$flashExec icon_toggles=$iconToggles shellhook_registered=$shellhookRegistered shellhook_flash_seen=$shellhookFlashSeen flash_active_log=$flashActiveLog first_orange_shot=$firstOrangeShot"

    $mainWin = FindWin 'TrayProbeApp'
    $trayProto = FindWin 'WinShellRsTrayProtocol'
    $injectOk = $false; $btnClickOk = $false
    if ($trayProto -and $mainWin) {
        $shMsg = [TrayProbe2]::RegisterWindowMessageW('SHELLHOOK')
        $posted = [TrayProbe2]::PostMessageW($trayProto.Hwnd, [uint32]$shMsg, [IntPtr]0x8006, [IntPtr]$mainWin.Hwnd)
        $maxBtnOrange = 0; $btnBox = $null; $bestBtnShot = ''
        for ($j = 0; $j -lt 14; $j++) {
            Start-Sleep -Milliseconds 160
            $injShot = Join-Path $workB ("inject-{0:D2}.png" -f $j)
            [void][TrayProbe2]::Capture($taskbar.Hwnd, $injShot)
            $bb = [TrayProbe2]::ColorBox($injShot, 'orange', 1010, ($trayX0 - 10))
            if ($bb[4] -gt $maxBtnOrange) { $maxBtnOrange = $bb[4]; $btnBox = $bb; $bestBtnShot = $injShot }
        }
        $trayLogNow = Get-Content -LiteralPath $ctxB.TrayLog -Raw
        $tbLogNow = if (Test-Path -LiteralPath $ctxB.TaskbarLog) { Get-Content -LiteralPath $ctxB.TaskbarLog -Raw } else { '' }
        $flashActiveNow = $tbLogNow -match 'flash active='
        $injectOk = $posted -and ($maxBtnOrange -ge 80) -and ($trayLogNow -match 'shellhook flash hwnd=') -and $flashActiveNow
        Log "SHELLHOOK_INJECT posted=$posted proto=0x$($trayProto.Hwnd.ToInt64().ToString('X')) main=0x$($mainWin.Hwnd.ToInt64().ToString('X')) max_orange_taskbar=$maxBtnOrange box=$($btnBox -join ',') log_flash=$($trayLogNow -match 'shellhook flash hwnd=') active_log=$flashActiveNow shot=$bestBtnShot ok=$injectOk"
        if ($btnBox -and $maxBtnOrange -ge 80) {
            $bx = [int](($btnBox[0] + $btnBox[2]) / 2)
            $by = [int](($btnBox[1] + $btnBox[3]) / 2)
            $sc = ScreenOfImage $taskbar $bx $by
            Invoke-InputDriver "click $($sc[0]) $($sc[1])"
            Start-Sleep -Milliseconds 1100
            $afterShot2 = Join-Path $workB 'after-taskbar-click.png'
            [void][TrayProbe2]::Capture($taskbar.Hwnd, $afterShot2)
            $after2 = [TrayProbe2]::ColorBox($afterShot2, 'orange', 1010, ($trayX0 - 10))
            $trayLogAfter = if (Test-Path -LiteralPath $ctxB.TaskbarLog) { Get-Content -LiteralPath $ctxB.TaskbarLog -Raw } else { '' }
            $btnClickOk = ($after2[4] -lt 80) -and ($trayLogAfter -match 'flash clear')
            Log "AFTER_TASKBAR_BTN_CLICK orange_taskbar=$($after2[4]) flash_clear=$($trayLogAfter -match 'flash clear') clicked_btn=$bx,$by ok=$btnClickOk"
        }
    } else {
        Log "SHELLHOOK_INJECT skipped proto=$($null -ne $trayProto) main=$($null -ne $mainWin)"
    }
    Log "FLASH_FINAL_SUMMARY inject_ok=$injectOk taskbar_btn_click_ok=$btnClickOk"
    Stop-HiddenProc $anchorProc
} catch {
    Log "ERROR=$($_.Exception.Message) STACK=$($_.ScriptStackTrace)"
} finally {
    Stop-HiddenProc $anchorProc
    Stop-HiddenProc $fixtureProc
    Stop-HiddenProc $hostProc
    [void][TrayProbe2]::SwitchDesktop($script:OrigDesk)
    Start-Sleep -Milliseconds 250
    if ($script:Desk -ne [IntPtr]::Zero) { [void][TrayProbe2]::CloseDesktop($script:Desk) }
    if ($script:OrigDesk -ne [IntPtr]::Zero) { [void][TrayProbe2]::CloseDesktop($script:OrigDesk) }
    Log "DESKTOP_RESTORED"
    if (Test-Path -LiteralPath $script:LogPath) { Log "REPORT_END" }
}