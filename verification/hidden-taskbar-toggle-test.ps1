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

public class ToggleProbe {
    public class Info {
        public IntPtr Hwnd;
        public string Title = "";
        public int Pid, Left, Top, Right, Bottom;
        public bool Visible, Iconic;
        public override string ToString() {
            return string.Format("hwnd={0} title=\"{1}\" pid={2} rect={3},{4},{5},{6} vis={7} iconic={8}",
                Hwnd, Title, Pid, Left, Top, Right, Bottom, Visible, Iconic);
        }
    }
    delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr lp);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    public static Info Describe(IntPtr h) {
        var t = new StringBuilder(512); GetWindowTextW(h, t, 512);
        RECT r; GetWindowRect(h, out r);
        uint pid; GetWindowThreadProcessId(h, out pid);
        return new Info { Hwnd = h, Title = t.ToString(), Pid = (int)pid,
            Left = r.L, Top = r.T, Right = r.R, Bottom = r.B,
            Visible = IsWindowVisible(h), Iconic = IsIconic(h) };
    }
    public static Info Find(string title) {
        Info found = null;
        EnumWindows((h, lp) => { var w = Describe(h); if (w.Title == title) { found = w; return false; } return true; }, IntPtr.Zero);
        return found;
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
    public static int[] DiffBBox(string pathA, string pathB, int minX, int maxX) {
        using (var a = new Bitmap(pathA))
        using (var b = new Bitmap(pathB)) {
            int w = Math.Min(a.Width, b.Width), h = Math.Min(a.Height, b.Height);
            int bx0 = int.MaxValue, by0 = int.MaxValue, bx1 = -1, by1 = -1, count = 0;
            for (int y = 0; y < h; y++) {
                for (int x = minX; x < Math.Min(maxX, w); x++) {
                    Color p = a.GetPixel(x, y), q = b.GetPixel(x, y);
                    int d = Math.Abs(p.R - q.R) + Math.Abs(p.G - q.G) + Math.Abs(p.B - q.B);
                    if (d > 36) {
                        if (x < bx0) bx0 = x; if (x > bx1) bx1 = x;
                        if (y < by0) by0 = y; if (y > by1) by1 = y;
                        count++;
                    }
                }
            }
            return new int[] { bx0, by0, bx1, by1, count };
        }
    }
    public static int[] ClientOrigin(IntPtr hwnd) {
        POINT p = new POINT(); p.X = 0; p.Y = 0;
        ClientToScreen(hwnd, ref p);
        return new int[] { p.X, p.Y };
    }
    public static void Click(IntPtr hwnd, int x, int y) {
        IntPtr lp = (IntPtr)((x & 0xffff) | ((y & 0xffff) << 16));
        PostMessageW(hwnd, 0x0200u, IntPtr.Zero, lp);
        System.Threading.Thread.Sleep(30);
        PostMessageW(hwnd, 0x0201u, (IntPtr)1, lp);
        System.Threading.Thread.Sleep(50);
        PostMessageW(hwnd, 0x0202u, IntPtr.Zero, lp);
    }
}
'@

$logPath = $LogPath
function Log([string]$m) { Add-Content -LiteralPath $logPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }
function WaitFor([scriptblock]$cond, [int]$timeoutMs = 8000, [int]$stepMs = 80) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($timeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) { if (& $cond) { return $true }; Start-Sleep -Milliseconds $stepMs }
    return $false
}
function WaitLogContains([string]$path, [string]$needle, [int]$timeoutMs = 6000) {
    return WaitFor { (Test-Path -LiteralPath $path) -and ((Get-Content -LiteralPath $path -Raw -ErrorAction SilentlyContinue) -like "*$needle*") } $timeoutMs 80
}

$root = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-fixture"
$desktopDir = Join-Path $root 'Desktop'
New-Item -ItemType Directory -Force -Path $desktopDir | Out-Null
Set-Content -LiteralPath (Join-Path $desktopDir 'readme.txt') -Value 'hello' -Encoding UTF8
$trayLog = Join-Path $root 'tray.log'
$fixtureLog = Join-Path $root 'tray-fixture.log'
$visibleFile = Join-Path $root 'tray-visible.txt'
$taskbarLog = Join-Path $root 'taskbar.log'
Remove-Item -LiteralPath $trayLog,$fixtureLog,$taskbarLog -ErrorAction SilentlyContinue
Set-Content -LiteralPath $visibleFile -Value "exe:hidden-tray-fixture.exe|100`n" -Encoding ASCII

$env:WIN_SHELL_DESKTOP_DIRS = $desktopDir
$env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $root 'desktop-pos.tsv'
$env:WIN_SHELL_TRAY_LOG = $trayLog
$env:WIN_SHELL_TASKBAR_LOG = $taskbarLog
$env:WIN_SHELL_TRAY_VISIBLE_FILE = $visibleFile
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'

$hostExe = "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe"
$fixtureExe = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-tray-fixture.exe"
$hostProc = Start-Process -FilePath $hostExe -ArgumentList '--dry-run-open' -PassThru
$fixtureProc = $null
try {
    Log "HOST_PID=$($hostProc.Id)"
    $ok = WaitFor { [ToggleProbe]::Find('WinShellTaskbar:0:0') -ne $null } 20000 150
    if (-not $ok) { throw 'host taskbar not found' }
    Start-Sleep -Milliseconds 900
    $taskbar = [ToggleProbe]::Find('WinShellTaskbar:0:0')

    $fixtureProc = Start-Process -FilePath $fixtureExe -ArgumentList "`"$fixtureLog`"" -PassThru
    Log "FIXTURE_PID=$($fixtureProc.Id)"
    [void](WaitLogContains $fixtureLog 'NIM_ADD=True' 5000)
    [void](WaitLogContains $fixtureLog 'NIM_SETVERSION4=True' 5000)
    Start-Sleep -Milliseconds 900

    $beforeShot = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-toggle-before.png"
    [void][ToggleProbe]::Capture($taskbar.Hwnd, $beforeShot)
    $box = [ToggleProbe]::FindMagentaBBox($beforeShot)
    Log "TRAY_MAGENTA=$($box -join ',')"
    if ($box[4] -lt 4) { throw 'fixture tray icon not rendered' }
    $tb = [ToggleProbe]::Describe($taskbar.Hwnd)
    $origin = [ToggleProbe]::ClientOrigin($taskbar.Hwnd)
    $tx = [int](($box[0] + $box[2]) / 2) + ($tb.Left - $origin[0])
    $ty = [int](($box[1] + $box[3]) / 2) + ($tb.Top - $origin[1])
    Log "TRAY_CLICK_CLIENT=$tx,$ty"

    # Single-click tray icon to open the fixture app window.
    [ToggleProbe]::Click($taskbar.Hwnd, $tx, $ty)
    $openOk = WaitLogContains $fixtureLog 'OPEN mainForm visible=True' 4000
    $appWin = $null
    [void](WaitFor { $script:appWin = [ToggleProbe]::Find('TrayProbeApp'); return ($null -ne $script:appWin) } 3000 80)
    Log "APP_OPEN=$openOk WIN=$appWin"
    if (-not $appWin) { throw 'fixture app window did not open' }
    Start-Sleep -Milliseconds 800

    $afterShot = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-toggle-after-open.png"
    [void][ToggleProbe]::Capture($taskbar.Hwnd, $afterShot)
    # Restrict to the centred button strip, ignoring the tray hover highlight.
    $tbWidth = [Math]::Max(1, $tb.Right - $tb.Left)
    $diff = [ToggleProbe]::DiffBBox($beforeShot, $afterShot, 300, [Math]::Max(400, $tbWidth - 400))
    Log "DIFF_BBOX=$($diff -join ',')"
    if ($diff[4] -lt 60) { throw 'new running-window button not detected in taskbar centre' }
    # Adding the running-window button re-centres the whole strip, so the diff
    # spans every pinned icon; the new window button is the rightmost icon.
    $bx = ($diff[2] - 12) + ($tb.Left - $origin[0])
    $by = 24 + ($tb.Top - $origin[1])
    Log "BUTTON_CLICK_CLIENT=$bx,$by"

    $states = @()
    for ($i = 1; $i -le 3; $i++) {
        Start-Sleep -Milliseconds 650
        [ToggleProbe]::Click($taskbar.Hwnd, $bx, $by)
        Start-Sleep -Milliseconds 650
        $w = [ToggleProbe]::Find('TrayProbeApp')
        $iconic = if ($w) { $w.Iconic } else { $null }
        Log "CLICK_$i ICONIC=$iconic WIN=$w"
        if ($null -ne $iconic) { $states += [bool]$iconic }
    }
    Log "STATE_SEQUENCE=$($states -join ',')"
    $toggleOk = ($states.Count -ge 2) -and ($states[0] -ne $states[1])
    if ($states.Count -ge 3) { $toggleOk = $toggleOk -and ($states[1] -ne $states[2]) }
    Log "RESULT_TASKBAR_TOGGLE=$toggleOk STATE_SEQUENCE=$($states -join ',')"

    if (Test-Path -LiteralPath $taskbarLog) {
        $lines = Get-Content -LiteralPath $taskbarLog | Select-String -Pattern 'taskbar windows|pinned-click|status:'
        Log ("TASKBAR_LOG_FILTER`n" + (($lines | Select-Object -Last 12) -join "`n"))
    }
} catch {
    Log "ERROR=$($_.Exception.Message)"
} finally {
    if ($fixtureProc -and -not $fixtureProc.HasExited) { Stop-Process -Id $fixtureProc.Id -Force -ErrorAction SilentlyContinue }
    if ($hostProc -and -not $hostProc.HasExited) { Stop-Process -Id $hostProc.Id -Force -ErrorAction SilentlyContinue }
    if (Test-Path -LiteralPath $fixtureLog) { Log ("FIXTURE_LOG_BEGIN`n" + (Get-Content -LiteralPath $fixtureLog -Raw) + "`nFIXTURE_LOG_END") }
}