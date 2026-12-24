param([Parameter(Mandatory = $true)][string]$LogPath)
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

public class TrayWinProbe {
    public class Info {
        public IntPtr Hwnd;
        public string Title = "";
        public string Class = "";
        public int Pid;
        public int Left, Top, Right, Bottom;
        public int ExStyle, Style;
        public bool Visible;
        public override string ToString() {
            return string.Format("hwnd={0} title=\"{1}\" class=\"{2}\" pid={3} rect={4},{5},{6},{7} vis={8} ex=0x{9:X8}",
                Hwnd, Title, Class, Pid, Left, Top, Right, Bottom, Visible, ExStyle);
        }
    }
    delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr lp);
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr parent, EnumProc cb, IntPtr lp);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")] static extern IntPtr GetWindowLongPtr64(IntPtr h, int idx);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll", SetLastError = true)] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
    public static string ClickEx(IntPtr hwnd, int x, int y, bool right) {
        uint down = right ? 0x0204u : 0x0201u;
        uint up = right ? 0x0205u : 0x0202u;
        IntPtr lp = (IntPtr)((x & 0xffff) | ((y & 0xffff) << 16));
        bool m = PostMessageW(hwnd, 0x0200u, IntPtr.Zero, lp);
        int em = Marshal.GetLastWin32Error();
        System.Threading.Thread.Sleep(30);
        bool d = PostMessageW(hwnd, down, right ? (IntPtr)2 : (IntPtr)1, lp);
        int ed = Marshal.GetLastWin32Error();
        System.Threading.Thread.Sleep(50);
        bool u = PostMessageW(hwnd, up, IntPtr.Zero, lp);
        int eu = Marshal.GetLastWin32Error();
        return string.Format("move={0}/{1} down={2}/{3} up={4}/{5}", m, em, d, ed, u, eu);
    }
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }

    static int GetXStyle(IntPtr h) { return (int)(long)GetWindowLongPtr64(h, -20); }
    public static Info Describe(IntPtr h) {
        var t = new StringBuilder(512); GetWindowTextW(h, t, 512);
        var c = new StringBuilder(256); GetClassNameW(h, c, 256);
        RECT r; GetWindowRect(h, out r);
        uint pid; GetWindowThreadProcessId(h, out pid);
        return new Info { Hwnd = h, Title = t.ToString(), Class = c.ToString(), Pid = (int)pid,
            Left = r.L, Top = r.T, Right = r.R, Bottom = r.B, ExStyle = GetXStyle(h), Visible = IsWindowVisible(h) };
    }
    public static List<Info> Windows() {
        var list = new List<Info>();
        EnumWindows((h, lp) => { list.Add(Describe(h)); return true; }, IntPtr.Zero);
        return list;
    }
    public static Info Find(string title) {
        foreach (var w in Windows()) if (w.Title == title) return w;
        return null;
    }
    public static List<Info> Children(IntPtr parent) {
        var list = new List<Info>();
        EnumChildWindows(parent, (h, lp) => { list.Add(Describe(h)); return true; }, IntPtr.Zero);
        return list;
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
    public static int[] FindMagentaBBox(string path) {
        using (var bmp = new Bitmap(path)) {
            int minX = int.MaxValue, minY = int.MaxValue, maxX = -1, maxY = -1, count = 0;
            for (int y = 0; y < bmp.Height; y++) {
                for (int x = 0; x < bmp.Width; x++) {
                    Color p = bmp.GetPixel(x, y);
                    if (p.R > 180 && p.G < 90 && p.B > 180) {
                        if (x < minX) minX = x; if (x > maxX) maxX = x;
                        if (y < minY) minY = y; if (y > maxY) maxY = y;
                        count++;
                    }
                }
            }
            return new int[] { minX, minY, maxX, maxY, count };
        }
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
        System.Threading.Thread.Sleep(30);
        PostMessageW(hwnd, down, right ? (IntPtr)2 : (IntPtr)1, lp);
        System.Threading.Thread.Sleep(50);
        PostMessageW(hwnd, up, IntPtr.Zero, lp);
    }
    public static void DoubleClick(IntPtr hwnd, int x, int y) {
        // GPUI counts double clicks from two rapid WM_LBUTTONDOWN/UP pairs.
        Click(hwnd, x, y, false);
        System.Threading.Thread.Sleep(80);
        Click(hwnd, x, y, false);
    }
    public static void BmClick(IntPtr hwnd) { PostMessageW(hwnd, 0x00F5u, IntPtr.Zero, IntPtr.Zero); }
}
'@

$logPath = $LogPath
function Log([string]$m) {
    $line = "$(Get-Date -Format 'HH:mm:ss.fff') $m"
    Add-Content -LiteralPath $logPath -Value $line -Encoding UTF8
}
function WaitFor([scriptblock]$cond, [int]$timeoutMs = 8000, [int]$stepMs = 100) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($timeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) {
        if (& $cond) { return $true }
        Start-Sleep -Milliseconds $stepMs
    }
    return $false
}
function WaitLogContains([string]$path, [string]$needle, [int]$timeoutMs = 6000) {
    return WaitFor { (Test-Path -LiteralPath $path) -and ((Get-Content -LiteralPath $path -Raw -ErrorAction SilentlyContinue) -like "*$needle*") } $timeoutMs 80
}
function GetClientPointFromImage([IntPtr]$hwnd, [int]$imageX, [int]$imageY) {
    $w = [TrayWinProbe]::Describe($hwnd)
    $origin = [TrayWinProbe]::ClientOrigin($hwnd)
    $screenX = $w.Left + $imageX
    $screenY = $w.Top + $imageY
    return @(($screenX - $origin[0]), ($screenY - $origin[1]))
}

$root = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-fixture"
$desktopDir = Join-Path $root 'Desktop'
New-Item -ItemType Directory -Force -Path $desktopDir | Out-Null
Set-Content -LiteralPath (Join-Path $desktopDir 'readme.txt') -Value 'hello' -Encoding UTF8
$trayLog = Join-Path $root 'tray.log'
$fixtureLog = Join-Path $root 'tray-fixture.log'
$visibleFile = Join-Path $root 'tray-visible.txt'
Remove-Item -LiteralPath $trayLog,$fixtureLog -ErrorAction SilentlyContinue
# Our fixture has no GUID, so the key is exe:<lowercase exe name>|<uID>.
Set-Content -LiteralPath $visibleFile -Value "exe:hidden-tray-fixture.exe|100`n" -Encoding ASCII

$env:WIN_SHELL_DESKTOP_DIRS = $desktopDir
$env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $root 'desktop-pos.tsv'
$env:WIN_SHELL_TRAY_LOG = $trayLog
$env:WIN_SHELL_TRAY_VISIBLE_FILE = $visibleFile
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'

$hostExe = "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe"
$fixtureExe = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-tray-fixture.exe"
$hostProc = Start-Process -FilePath $hostExe -ArgumentList '--dry-run-open' -PassThru
$fixtureProc = $null
try {
    Log "HOST_PID=$($hostProc.Id)"
    $ok = WaitFor { [TrayWinProbe]::Find('WinShellTaskbar:0:0') -ne $null } 20000 150
    if (-not $ok) { throw 'host taskbar not found' }
    Start-Sleep -Milliseconds 900
    $taskbar = [TrayWinProbe]::Find('WinShellTaskbar:0:0')

    $fixtureProc = Start-Process -FilePath $fixtureExe -ArgumentList "`"$fixtureLog`"" -PassThru
    Log "FIXTURE_PID=$($fixtureProc.Id)"
    $okAdd = WaitLogContains $fixtureLog 'NIM_ADD=True' 5000
    $okVer = WaitLogContains $fixtureLog 'NIM_SETVERSION4=True' 5000
    Log "NIM_ADD_OK=$okAdd NIM_SETVERSION4_OK=$okVer"
    Start-Sleep -Milliseconds 900
    if (Test-Path -LiteralPath $trayLog) { Log ("TRAY_LOG_BEGIN`n" + (Get-Content -LiteralPath $trayLog -Raw) + "`nTRAY_LOG_END") }

    $shot = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-tray-visible.png"
    $cap = [TrayWinProbe]::Capture($taskbar.Hwnd, $shot)
    $box = [TrayWinProbe]::FindMagentaBBox($shot)
    Log "MAGENTA_CAPTURE=$cap bbox=($($box -join ','))"
    if ($box[4] -lt 4) { throw 'fixture icon not rendered on taskbar' }
    $imgX = [int](($box[0] + $box[2]) / 2)
    $imgY = [int](($box[1] + $box[3]) / 2)
    $pt = GetClientPointFromImage $taskbar.Hwnd $imgX $imgY
    $cx = $pt[0]; $cy = $pt[1]
    $originDbg = [TrayWinProbe]::ClientOrigin($taskbar.Hwnd)
    $tbDbg = [TrayWinProbe]::Describe($taskbar.Hwnd)
    Log ("TASKBAR_RECT=" + $tbDbg.Left + "," + $tbDbg.Top + "," + $tbDbg.Right + "," + $tbDbg.Bottom + " CLIENT_ORIGIN=" + $originDbg[0] + "," + $originDbg[1] + " IMG_CENTER=" + $imgX + "," + $imgY)
    Log "ICON_CLIENT_CENTER=$cx,$cy"

    # 1) Single left click must open the app (NIN_SELECT + app window visible).
    $before = @(Get-Content -LiteralPath $fixtureLog).Count
    $postInfo = [TrayWinProbe]::ClickEx($taskbar.Hwnd, $cx, $cy, $false)
    Log "POST_RESULT=$postInfo"
    $openOk = WaitLogContains $fixtureLog 'OPEN mainForm visible=True' 4000
    Start-Sleep -Milliseconds 250
    $appWin = [TrayWinProbe]::Find('TrayProbeApp')
    $logNow = Get-Content -LiteralPath $fixtureLog
    $delta = if ($logNow.Count -gt $before) { $logNow[$before..($logNow.Count - 1)] } else { @() }
    Log ("SINGLE_CLICK_OPEN=$openOk APP_WIN=" + $(if ($appWin) { $appWin.ToString() } else { 'MISSING' }))
    Log ("SINGLE_CLICK_EVENTS`n" + ($delta -join "`n"))
    $singleSeqOk = ($delta -join '|') -match 'WM_LBUTTONDOWN.*WM_LBUTTONUP.*NIN_SELECT'
    Log "SINGLE_CLICK_SEQUENCE_OK=$singleSeqOk"
    [void][TrayWinProbe]::Capture($taskbar.Hwnd, "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-tray-after-single.png")

    # 2) Double click must deliver WM_LBUTTONDBLCLK and a second NIN_SELECT.
    # Wait out the system double-click interval (500 ms) so the first click of
    # this gesture is counted as click 1 rather than a continuation of the
    # preceding single-click test.
    Start-Sleep -Milliseconds 600
    $before = @(Get-Content -LiteralPath $fixtureLog).Count
    [TrayWinProbe]::DoubleClick($taskbar.Hwnd, $cx, $cy)
    Start-Sleep -Milliseconds 600
    $logNow = Get-Content -LiteralPath $fixtureLog
    $delta = if ($logNow.Count -gt $before) { $logNow[$before..($logNow.Count - 1)] } else { @() }
    Log ("DOUBLE_CLICK_EVENTS`n" + ($delta -join "`n"))
    $dblText = $delta -join '|'
    $dblSeqOk = ($dblText -match 'WM_LBUTTONDOWN.*WM_LBUTTONUP.*NIN_SELECT') -and ($dblText -match 'WM_LBUTTONDBLCLK.*WM_LBUTTONUP.*NIN_SELECT')
    Log "DOUBLE_CLICK_SEQUENCE_OK=$dblSeqOk"

    # 3) Right click must deliver WM_CONTEXTMENU and let the app show its menu.
    $before = @(Get-Content -LiteralPath $fixtureLog).Count
    [TrayWinProbe]::Click($taskbar.Hwnd, $cx, $cy, $true)
    $menuOk = WaitFor { [TrayWinProbe]::Find('TrayProbeMenu') -ne $null } 3000 60
    Start-Sleep -Milliseconds 200
    $menuWin = [TrayWinProbe]::Find('TrayProbeMenu')
    $logNow = Get-Content -LiteralPath $fixtureLog
    $delta = if ($logNow.Count -gt $before) { $logNow[$before..($logNow.Count - 1)] } else { @() }
    Log ("RIGHT_CLICK_MENU_VISIBLE=$menuOk WIN=" + $(if ($menuWin) { $menuWin.ToString() } else { 'MISSING' }))
    Log ("RIGHT_CLICK_EVENTS`n" + ($delta -join "`n"))
    $rightSeqOk = ($delta -join '|') -match 'WM_RBUTTONDOWN.*WM_RBUTTONUP.*WM_CONTEXTMENU'
    Log "RIGHT_CLICK_SEQUENCE_OK=$rightSeqOk"
    if ($menuWin) {
        [void][TrayWinProbe]::Capture($menuWin.Hwnd, "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-tray-menu.png")
        $exitLabel = ([string][char]0x9000) + ([string][char]0x51FA)
        $children = [TrayWinProbe]::Children($menuWin.Hwnd) | Where-Object { $_.Title -eq $exitLabel }
        Log ("EXIT_BUTTON_FOUND=" + ($null -ne $children))
        if ($children) {
            [TrayWinProbe]::BmClick($children[0].Hwnd)
            $exitOk = WaitLogContains $fixtureLog 'EXIT_CLICKED' 3000
            $procExited = WaitFor { $fixtureProc.HasExited } 3000 80
            Log "EXIT_CLICKED=$exitOk FIXTURE_EXITED=$procExited"
        }
    }
    Log "RESULT_SINGLE=$openOk RESULT_SINGLE_SEQ=$singleSeqOk RESULT_DOUBLE_SEQ=$dblSeqOk RESULT_MENU=$menuOk RESULT_RIGHT_SEQ=$rightSeqOk"
} catch {
    Log "ERROR=$($_.Exception.Message)"
} finally {
    if ($fixtureProc -and -not $fixtureProc.HasExited) { Stop-Process -Id $fixtureProc.Id -Force -ErrorAction SilentlyContinue }
    if ($hostProc -and -not $hostProc.HasExited) { Stop-Process -Id $hostProc.Id -Force -ErrorAction SilentlyContinue }
    if (Test-Path -LiteralPath $fixtureLog) { Log ("FIXTURE_LOG_BEGIN`n" + (Get-Content -LiteralPath $fixtureLog -Raw) + "`nFIXTURE_LOG_END") }
}