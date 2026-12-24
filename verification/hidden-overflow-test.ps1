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

public class OverflowProbe {
    public class Info {
        public IntPtr Hwnd;
        public string Title = "";
        public string Class = "";
        public int Pid;
        public int Left, Top, Right, Bottom;
        public int ExStyle, Style;
        public bool Visible;
        public override string ToString() {
            return string.Format("hwnd={0} title=\"{1}\" pid={2} rect={3},{4},{5},{6} vis={7} ex=0x{8:X8}",
                Hwnd, Title, Pid, Left, Top, Right, Bottom, Visible, ExStyle);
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
function WaitFor([scriptblock]$cond, [int]$timeoutMs = 8000, [int]$stepMs = 80) {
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
function GetDelta([int]$before) {
    $now = @(Get-Content -LiteralPath $fixtureLog)
    if ($now.Count -gt $before) { return @($now[$before..($now.Count - 1)]) }
    return @()
}

$root = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-fixture"
$desktopDir = Join-Path $root 'Desktop'
New-Item -ItemType Directory -Force -Path $desktopDir | Out-Null
Set-Content -LiteralPath (Join-Path $desktopDir 'readme.txt') -Value 'hello' -Encoding UTF8
$trayLog = Join-Path $root 'tray.log'
$fixtureLog = Join-Path $root 'tray-fixture.log'
$visibleFile = Join-Path $root 'tray-visible.txt'
Remove-Item -LiteralPath $trayLog,$fixtureLog -ErrorAction SilentlyContinue
# Empty visible list: the fixture icon must start inside the overflow flyout.
Set-Content -LiteralPath $visibleFile -Value '' -Encoding ASCII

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
    $ok = WaitFor { [OverflowProbe]::Find('WinShellTaskbar:0:0') -ne $null } 20000 150
    if (-not $ok) { throw 'host taskbar not found' }
    Start-Sleep -Milliseconds 900
    $taskbar = [OverflowProbe]::Find('WinShellTaskbar:0:0')

    $fixtureProc = Start-Process -FilePath $fixtureExe -ArgumentList "`"$fixtureLog`"" -PassThru
    Log "FIXTURE_PID=$($fixtureProc.Id)"
    $okAdd = WaitLogContains $fixtureLog 'NIM_ADD=True' 5000
    $okVer = WaitLogContains $fixtureLog 'NIM_SETVERSION4=True' 5000
    Log "NIM_ADD_OK=$okAdd NIM_SETVERSION4_OK=$okVer"
    Start-Sleep -Milliseconds 900

    $tbShot = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-overflow-taskbar.png"
    [void][OverflowProbe]::Capture($taskbar.Hwnd, $tbShot)
    $tbMagenta = [OverflowProbe]::FindMagentaBBox($tbShot)
    Log "TASKBAR_MAGENTA_COUNT=$($tbMagenta[4]) (expect 0: icon hidden in overflow)"

    # Locate the chevron by probing tray-band x positions until the flyout opens.
    $tb = [OverflowProbe]::Describe($taskbar.Hwnd)
    $origin = [OverflowProbe]::ClientOrigin($taskbar.Hwnd)
    $chevronX = -1
    $probeY = 24
    for ($x = 1620; $x -le 1710; $x += 4) {
        [OverflowProbe]::Click($taskbar.Hwnd, ($x - 0), $probeY, $false)
        Start-Sleep -Milliseconds 180
        $ov = [OverflowProbe]::Find('WinShellTrayOverflow')
        if ($ov -and $ov.Visible) { $chevronX = $x; break }
        Start-Sleep -Milliseconds 60
    }
    Log "CHEVRON_X=$chevronX"
    if ($chevronX -lt 0) { throw 'overflow flyout did not open from chevron probe' }
    Start-Sleep -Milliseconds 250
    $overflow = [OverflowProbe]::Find('WinShellTrayOverflow')
    Log ("OVERFLOW_OPEN=" + $overflow.ToString())

    $ovShot = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-overflow-open.png"
    [void][OverflowProbe]::Capture($overflow.Hwnd, $ovShot)
    $box = [OverflowProbe]::FindMagentaBBox($ovShot)
    Log "OVERFLOW_MAGENTA_BBOX=$($box -join ',')"
    if ($box[4] -lt 4) { throw 'fixture icon not rendered inside overflow flyout' }
    $ovOrigin = [OverflowProbe]::ClientOrigin($overflow.Hwnd)
    $ix = [int](($box[0] + $box[2]) / 2) + ($overflow.Left - $ovOrigin[0])
    $iy = [int](($box[1] + $box[3]) / 2) + ($overflow.Top - $ovOrigin[1])
    Log "OVERFLOW_ICON_CLIENT=$ix,$iy"

    # 1) Single click inside overflow: app must open and the flyout must auto-hide.
    Start-Sleep -Milliseconds 600
    $before = @(Get-Content -LiteralPath $fixtureLog).Count
    [OverflowProbe]::Click($overflow.Hwnd, $ix, $iy, $false)
    $openOk = WaitLogContains $fixtureLog 'OPEN mainForm visible=True' 4000
    $logDelta = GetDelta $before
    Log ("OVERFLOW_SINGLE_EVENTS`n" + ($logDelta -join "`n"))
    $singleSeqOk = ($logDelta -join '|') -match 'WM_LBUTTONDOWN.*WM_LBUTTONUP.*NIN_SELECT'
    Start-Sleep -Milliseconds 950
    $ovAfter = [OverflowProbe]::Find('WinShellTrayOverflow')
    $hiddenAfterSingle = -not ($ovAfter -and $ovAfter.Visible)
    Log "OVERFLOW_SINGLE_OPEN=$openOk SEQ=$singleSeqOk AUTO_HIDDEN=$hiddenAfterSingle"

    # 2) Re-open and double click: native DOWN/UP/NIN_SELECT + DBLCLK/UP/NIN_SELECT.
    [OverflowProbe]::Click($taskbar.Hwnd, $chevronX, $probeY, $false)
    $reopen1 = WaitFor { $w = [OverflowProbe]::Find('WinShellTrayOverflow'); $w -and $w.Visible } 2500 60
    Log "REOPEN1=$reopen1"
    if (-not $reopen1) { throw 'overflow did not reopen for double-click test' }
    Start-Sleep -Milliseconds 600
    $overflow = [OverflowProbe]::Find('WinShellTrayOverflow')
    $before = @(Get-Content -LiteralPath $fixtureLog).Count
    [OverflowProbe]::DoubleClick($overflow.Hwnd, $ix, $iy)
    Start-Sleep -Milliseconds 600
    $logDelta = GetDelta $before
    Log ("OVERFLOW_DOUBLE_EVENTS`n" + ($logDelta -join "`n"))
    $dblText = $logDelta -join '|'
    $dblSeqOk = ($dblText -match 'WM_LBUTTONDOWN.*WM_LBUTTONUP.*NIN_SELECT') -and ($dblText -match 'WM_LBUTTONDBLCLK.*WM_LBUTTONUP.*NIN_SELECT')
    $ovAfter = [OverflowProbe]::Find('WinShellTrayOverflow')
    $hiddenAfterDouble = -not ($ovAfter -and $ovAfter.Visible)
    Log "OVERFLOW_DOUBLE_OK=$dblSeqOk HIDDEN=$hiddenAfterDouble"

    # 3) Re-open and right click: WM_CONTEXTMENU, menu visible, exit item works.
    [OverflowProbe]::Click($taskbar.Hwnd, $chevronX, $probeY, $false)
    $reopen2 = WaitFor { $w = [OverflowProbe]::Find('WinShellTrayOverflow'); $w -and $w.Visible } 2500 60
    Log "REOPEN2=$reopen2"
    if (-not $reopen2) { throw 'overflow did not reopen for right-click test' }
    Start-Sleep -Milliseconds 500
    $overflow = [OverflowProbe]::Find('WinShellTrayOverflow')
    $before = @(Get-Content -LiteralPath $fixtureLog).Count
    [OverflowProbe]::Click($overflow.Hwnd, $ix, $iy, $true)
    $menuOk = WaitFor { [OverflowProbe]::Find('TrayProbeMenu') -ne $null } 3000 60
    Start-Sleep -Milliseconds 200
    $logDelta = GetDelta $before
    Log ("OVERFLOW_RIGHT_EVENTS`n" + ($logDelta -join "`n"))
    $rightSeqOk = ($logDelta -join '|') -match 'WM_RBUTTONDOWN.*WM_RBUTTONUP.*WM_CONTEXTMENU'
    $menuWin = [OverflowProbe]::Find('TrayProbeMenu')
    Log ("OVERFLOW_RIGHT_MENU=$menuOk SEQ=$rightSeqOk WIN=" + $(if ($menuWin) { $menuWin.ToString() } else { 'MISSING' }))
    $exitOk = $false; $procExited = $false
    if ($menuWin) {
        $exitLabel = ([string][char]0x9000) + ([string][char]0x51FA)
        $children = [OverflowProbe]::Children($menuWin.Hwnd) | Where-Object { $_.Title -eq $exitLabel }
        if ($children) {
            [OverflowProbe]::BmClick($children[0].Hwnd)
            $exitOk = WaitLogContains $fixtureLog 'EXIT_CLICKED' 3000
            $procExited = WaitFor { $fixtureProc.HasExited } 3000 80
        }
    }
    Log "EXIT_CLICKED=$exitOk FIXTURE_EXITED=$procExited"
    Log "RESULT_OVERFLOW_SINGLE=$($openOk -and $singleSeqOk -and $hiddenAfterSingle) DOUBLE=$($dblSeqOk -and $hiddenAfterDouble) MENU=$menuOk RIGHTSEQ=$rightSeqOk EXIT=$exitOk"
} catch {
    Log "ERROR=$($_.Exception.Message)"
} finally {
    if ($fixtureProc -and -not $fixtureProc.HasExited) { Stop-Process -Id $fixtureProc.Id -Force -ErrorAction SilentlyContinue }
    if ($hostProc -and -not $hostProc.HasExited) { Stop-Process -Id $hostProc.Id -Force -ErrorAction SilentlyContinue }
    if (Test-Path -LiteralPath $fixtureLog) { Log ("FIXTURE_LOG_BEGIN`n" + (Get-Content -LiteralPath $fixtureLog -Raw) + "`nFIXTURE_LOG_END") }
}