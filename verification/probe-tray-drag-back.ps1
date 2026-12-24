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
    Log "DRAG_BACK_DESKTOP[name=$($script:DesktopName) switched=$switched]"
    $workA = Join-Path $WorkDir 'dragback'
    New-Item -ItemType Directory -Force -Path $workA | Out-Null
    $ctx = Start-Host $workA "$key100`n$key101`n" ''
    $hostProc = $ctx.Proc
    $fixtureLog = Join-Path $ctx.Root 'fixture.log'
    Remove-Item -LiteralPath $fixtureLog -ErrorAction SilentlyContinue
    $fixtureProc = Start-HiddenProc $FixtureExe "`"$fixtureLog`"" (Split-Path -Parent $FixtureExe)
    $added = WaitLogCount $fixtureLog 'ICON_ADD id=' 3 6000
    Start-Sleep -Milliseconds 1000
    $taskbar = FindWin 'WinShellTaskbar:0:0'
    $tbW = $taskbar.Right - $taskbar.Left
    $trayX0 = $tbW - 520
    $shot = Join-Path $workA '01-before.png'
    [void][TrayProbe2]::Capture($taskbar.Hwnd, $shot)
    $c = FindColorCenters $shot $trayX0 $tbW
    $cyanCenter = CenterOfBox $c.cyan
    $cyanScr = ScreenOfImage $taskbar $cyanCenter[0] $cyanCenter[1]
    $ovBefore = FindWin 'WinShellTrayOverflow'
    Log "BEFORE added=$added visible=[$((Get-Keys $ctx.VisibleFile) -join ',')] cyan_scr=$($cyanScr -join ',') taskbar_top=$($taskbar.Top) overflow_visible_before=$($ovBefore.Visible)"
    $endX = $cyanScr[0]
    $endY = $taskbar.Top - 38
    Invoke-InputDriver "drag $($cyanScr[0]) $($cyanScr[1]) $endX $endY"
    Start-Sleep -Milliseconds 900
    $visAfter = (Get-Keys $ctx.VisibleFile) -join ','
    $trayLog = if (Test-Path -LiteralPath $ctx.TrayLog) { Get-Content -LiteralPath $ctx.TrayLog -Raw } else { '' }
    $openLog = $trayLog -match 'overflow shown via=drag'
    $dragOpen = $trayLog -match 'tray drag-overflow-open key=exe:tray-interaction-fixture.exe\|101'
    $dragEnd = $trayLog -match 'tray drag-end key=exe:tray-interaction-fixture.exe\|101 .*target_visible=False'
    $hiddenOk = ($visAfter -notmatch [regex]::Escape($key101)) -and ($visAfter -match [regex]::Escape($key100))
    $ovAfter = FindWin 'WinShellTrayOverflow'
    $ovVisibleAfter = ($null -ne $ovAfter) -and $ovAfter.Visible
    Log "AFTER visible=[$visAfter] open_via_drag=$openLog drag_open_event=$dragOpen drag_end_hidden=$dragEnd hidden_ok=$hiddenOk overflow_visible_after=$ovVisibleAfter"
    if (Test-Path -LiteralPath $ctx.TrayLog) { Log ("TRAY_LOG_DRAG`n" + ((Get-Content -LiteralPath $ctx.TrayLog | Select-String 'drag|overflow' | Select-Object -Last 20) -join "`n")) }
    Log "DRAG_BACK_SUMMARY open_via_drag=$openLog drag_open_event=$dragOpen drag_end_hidden=$dragEnd hidden_ok=$hiddenOk"
} catch {
    Log "ERROR=$($_.Exception.Message) STACK=$($_.ScriptStackTrace)"
} finally {
    Stop-HiddenProc $fixtureProc
    Stop-HiddenProc $hostProc
    [void][TrayProbe2]::SwitchDesktop($script:OrigDesk)
    Start-Sleep -Milliseconds 250
    if ($script:Desk -ne [IntPtr]::Zero) { [void][TrayProbe2]::CloseDesktop($script:Desk) }
    if ($script:OrigDesk -ne [IntPtr]::Zero) { [void][TrayProbe2]::CloseDesktop($script:OrigDesk) }
    Log "DESKTOP_RESTORED"
}
