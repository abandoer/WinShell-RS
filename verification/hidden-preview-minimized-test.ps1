param([Parameter(Mandatory = $true)][string]$LogPath, [string]$HostExe = '')
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies 'System.Drawing.dll' -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;

public class MinPreviewProbe {
    public class Info {
        public IntPtr Hwnd;
        public string Title = "";
        public int Pid, Left, Top, Right, Bottom, ClientW, ClientH, ExStyle;
        public bool Visible, Iconic;
        public override string ToString() {
            return string.Format("hwnd={0} title=\"{1}\" pid={2} rect={3},{4},{5},{6} client={7}x{8} ex=0x{9:x} vis={10} iconic={11}",
                Hwnd, Title, Pid, Left, Top, Right, Bottom, ClientW, ClientH, ExStyle, Visible, Iconic);
        }
        public bool HasNoActivate { get { return (ExStyle & 0x08000000) != 0; } }
    }
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)] public struct WINDOWPLACEMENT {
        public int length; public int flags; public int showCmd;
        public POINT ptMinPosition; public POINT ptMaxPosition; public RECT rcNormalPosition;
    }
    delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr lp);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsWindow(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")] static extern IntPtr GetWindowLongPtr(IntPtr h, int index);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool GetWindowPlacement(IntPtr h, ref WINDOWPLACEMENT wp);

    public static Info Describe(IntPtr h) {
        var t = new StringBuilder(512); GetWindowTextW(h, t, 512);
        RECT r = new RECT(); GetWindowRect(h, out r);
        RECT c = new RECT(); GetClientRect(h, out c);
        long ex = GetWindowLongPtr(h, -20).ToInt64();
        uint pid; GetWindowThreadProcessId(h, out pid);
        return new Info { Hwnd = h, Title = t.ToString(), Pid = (int)pid,
            Left = r.Left, Top = r.Top, Right = r.Right, Bottom = r.Bottom,
            ClientW = c.Right - c.Left, ClientH = c.Bottom - c.Top, ExStyle = unchecked((int)ex),
            Visible = IsWindowVisible(h) && IsWindow(h), Iconic = IsIconic(h) };
    }
    public static Info Find(string title) {
        Info found = null;
        EnumWindows((h, lp) => { var w = Describe(h); if (w.Title == title) { found = w; return false; } return true; }, IntPtr.Zero);
        return found;
    }
    public static Info FindByPid(int pid) {
        Info found = null;
        EnumWindows((h, lp) => {
            var w = Describe(h);
            if (w.Pid == pid && w.Visible && w.Title.Length > 0) { found = w; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }
    public static WINDOWPLACEMENT Placement(IntPtr h) {
        var wp = new WINDOWPLACEMENT(); wp.length = Marshal.SizeOf(typeof(WINDOWPLACEMENT));
        GetWindowPlacement(h, ref wp); return wp;
    }
    public static string NormalRect(WINDOWPLACEMENT wp) {
        return string.Format("{0},{1},{2},{3}", wp.rcNormalPosition.Left, wp.rcNormalPosition.Top, wp.rcNormalPosition.Right, wp.rcNormalPosition.Bottom);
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
    public static bool CaptureScreen(IntPtr hwnd, string path) {
        Info w = Describe(hwnd);
        int width = Math.Max(1, w.Right - w.Left), height = Math.Max(1, w.Bottom - w.Top);
        using (var bmp = new Bitmap(width, height, PixelFormat.Format32bppArgb))
        using (var g = Graphics.FromImage(bmp)) {
            g.CopyFromScreen(w.Left, w.Top, 0, 0, new Size(width, height), CopyPixelOperation.SourceCopy);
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
    public static int DiffPixels(string pathA, string pathB, int threshold) {
        using (var a = new Bitmap(pathA))
        using (var b = new Bitmap(pathB)) {
            if (a.Width != b.Width || a.Height != b.Height) { return int.MaxValue; }
            int diff = 0;
            for (int y = 0; y < a.Height; y++) {
                for (int x = 0; x < a.Width; x++) {
                    Color p = a.GetPixel(x, y), q = b.GetPixel(x, y);
                    int d = Math.Abs(p.R - q.R) + Math.Abs(p.G - q.G) + Math.Abs(p.B - q.B);
                    if (d > threshold) diff++;
                }
            }
            return diff;
        }
    }
    public static int[] BrightStats(string path, int x0, int y0, int x1, int y1) {
        using (var bmp = new Bitmap(path)) {
            int minX = Math.Max(0, x0), minY = Math.Max(0, y0);
            int maxX = Math.Min(bmp.Width, x1), maxY = Math.Min(bmp.Height, y1);
            int bright = 0, total = 0, dark = 0;
            for (int y = minY; y < maxY; y++) {
                for (int x = minX; x < maxX; x++) {
                    Color p = bmp.GetPixel(x, y);
                    int sum = p.R + p.G + p.B;
                    total++;
                    if (sum > 330) bright++;
                    if (sum < 150) dark++;
                }
            }
            return new int[] { bright, total, dark };
        }
    }
    static IntPtr LP(int x, int y) { return (IntPtr)((x & 0xffff) | ((y & 0xffff) << 16)); }
    public static void Move(IntPtr hwnd, int x, int y) { PostMessageW(hwnd, 0x0200u, IntPtr.Zero, LP(x, y)); }
    public static void Click(IntPtr hwnd, int x, int y) {
        IntPtr lp = LP(x, y);
        PostMessageW(hwnd, 0x0200u, IntPtr.Zero, lp);
        System.Threading.Thread.Sleep(30);
        PostMessageW(hwnd, 0x0201u, (IntPtr)1, lp);
        System.Threading.Thread.Sleep(50);
        PostMessageW(hwnd, 0x0202u, IntPtr.Zero, lp);
    }
}
'@

function Log([string]$m) { Add-Content -LiteralPath $LogPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }
function WaitFor([scriptblock]$cond, [int]$timeoutMs = 8000, [int]$stepMs = 80) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($timeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) { if (& $cond) { return $true }; Start-Sleep -Milliseconds $stepMs }
    return $false
}
function WaitLogContains([string]$path, [string]$needle, [int]$timeoutMs = 6000) {
    return WaitFor { (Test-Path -LiteralPath $path) -and ((Get-Content -LiteralPath $path -Raw -ErrorAction SilentlyContinue) -like "*$needle*") } $timeoutMs 80
}

$root = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-preview-fixture"
$desktopDir = Join-Path $root 'Desktop'
New-Item -ItemType Directory -Force -Path $desktopDir | Out-Null
Set-Content -LiteralPath (Join-Path $desktopDir 'readme.txt') -Value 'hello' -Encoding UTF8
$previewLog = Join-Path $root 'minimized-preview.log'
$trayLog = Join-Path $root 'minimized-tray.log'
$fixtureLog = Join-Path $root 'minimized-tray-fixture.log'
$visibleFile = Join-Path $root 'minimized-tray-visible.txt'
$taskbarLog = Join-Path $root 'minimized-taskbar.log'
$dumpDir = Join-Path $root 'minimized-dump'
Remove-Item -LiteralPath $previewLog,$trayLog,$fixtureLog,$taskbarLog -ErrorAction SilentlyContinue
Remove-Item -LiteralPath $dumpDir -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $dumpDir | Out-Null
Set-Content -LiteralPath $visibleFile -Value "exe:hidden-tray-fixture.exe|100`n" -Encoding ASCII

$env:WIN_SHELL_DESKTOP_DIRS = $desktopDir
$env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $root 'desktop-pos.tsv'
$env:WIN_SHELL_PREVIEW_LOG = $previewLog
$env:WIN_SHELL_PREVIEW_DUMP_DIR = $dumpDir
$env:WIN_SHELL_TRAY_LOG = $trayLog
$env:WIN_SHELL_TASKBAR_LOG = $taskbarLog
$env:WIN_SHELL_TRAY_VISIBLE_FILE = $visibleFile
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_THEME = 'dark'
$env:WIN_SHELL_HOST_MUTEX = "Local\WinShellRS.Host.VerifyMinPreview.$PID"

if ([string]::IsNullOrWhiteSpace($HostExe)) { $HostExe = "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe" }
$hostExe = $HostExe
$fixtureExe = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-tray-fixture.exe"
$hostProc = Start-Process -FilePath $hostExe -ArgumentList '--dry-run-open' -PassThru
$fixtureProc = $null
try {
    Log "HOST_PID=$($hostProc.Id)"
    $ok = WaitFor { [MinPreviewProbe]::Find('WinShellTaskbar:0:0') -ne $null } 20000 150
    if (-not $ok) { throw 'host taskbar not found' }
    Start-Sleep -Milliseconds 900
    $taskbar = [MinPreviewProbe]::Find('WinShellTaskbar:0:0')
    $preview = [MinPreviewProbe]::Find('WinShellTaskbarPreview')
    Log "PREVIEW_WINDOW=$preview"

    $fixtureProc = Start-Process -FilePath $fixtureExe -ArgumentList "`"$fixtureLog`"" -PassThru
    Log "FIXTURE_PID=$($fixtureProc.Id)"
    [void](WaitLogContains $fixtureLog 'NIM_ADD=True' 5000)
    Start-Sleep -Milliseconds 900

    $beforeShot = Join-Path $root 'min-before.png'
    [void][MinPreviewProbe]::Capture($taskbar.Hwnd, $beforeShot)
    $box = [MinPreviewProbe]::FindMagentaBBox($beforeShot)
    Log "TRAY_MAGENTA=$($box -join ',')"
    if ($box[4] -lt 4) { throw 'fixture tray icon not rendered' }
    $tb = [MinPreviewProbe]::Describe($taskbar.Hwnd)
    $origin = [MinPreviewProbe]::ClientOrigin($taskbar.Hwnd)
    $tx = [int](($box[0] + $box[2]) / 2) + ($tb.Left - $origin[0])
    $ty = [int](($box[1] + $box[3]) / 2) + ($tb.Top - $origin[1])
    [MinPreviewProbe]::Click($taskbar.Hwnd, $tx, $ty)
    [void](WaitFor { [MinPreviewProbe]::Find('TrayProbeApp') -ne $null } 4000 80)
    $appWin = [MinPreviewProbe]::Find('TrayProbeApp')
    Log "APP=$appWin"
    if (-not $appWin) { throw 'fixture app window did not open' }
    Start-Sleep -Milliseconds 700

    $afterShot = Join-Path $root 'min-after.png'
    [void][MinPreviewProbe]::Capture($taskbar.Hwnd, $afterShot)
    $diff = [MinPreviewProbe]::DiffBBox($beforeShot, $afterShot, 1000, 1700)
    Log "DIFF_BBOX=$($diff -join ',')"
    if ($diff[4] -lt 60) { throw 'running-window button not detected' }
    $scanMax = [Math]::Min(1699, [int]$box[0] - 60)
    $bmp = [System.Drawing.Bitmap]::FromFile($afterShot)
    $runs = @(); $inRun = $false; $start = 0
    for ($x = 1000; $x -lt $scanMax; $x++) {
        $count = 0
        for ($y = 0; $y -lt $bmp.Height; $y++) {
            $p = $bmp.GetPixel($x, $y)
            if (($p.R + $p.G + $p.B) -gt 330) { $count++ }
        }
        $bright = $count -gt 1
        if ($bright -and -not $inRun) { $start = $x; $inRun = $true }
        if (-not $bright -and $inRun) { $runs += ,@($start, ($x - 1)); $inRun = $false }
    }
    if ($inRun) { $runs += ,@($start, $scanMax) }
    $bmp.Dispose()
    Log "ICON_RUNS=$((($runs | ForEach-Object { "$($_[0])..$($_[1])" }) -join ', '))"
    if ($runs.Count -eq 0) { throw 'no taskbar icon runs found' }
    $iconCenter = [int](($runs[-1][0] + $runs[-1][1]) / 2)
    $bx = $iconCenter + ($tb.Left - $origin[0])
    $by = 24 + ($tb.Top - $origin[1])

    # 1) Normal preview baseline before minimizing.
    [MinPreviewProbe]::Move($taskbar.Hwnd, $bx, $by)
    $normalShown = WaitFor { $w = [MinPreviewProbe]::Find('WinShellTaskbarPreview'); return ($null -ne $w -and $w.Visible) } 4000 80
    $normalLog = WaitLogContains $previewLog 'minimized=false' 4000
    Log "NORMAL_SHOWN=$normalShown NORMAL_LOG=$normalLog"
    if (-not $normalShown) { throw 'normal preview did not show' }
    if (-not $normalLog) { throw 'normal capture log missing' }
    [MinPreviewProbe]::Move($taskbar.Hwnd, 20, 24)
    Start-Sleep -Milliseconds 650
    $pvh = [MinPreviewProbe]::Find('WinShellTaskbarPreview')
    Log "NORMAL_HIDDEN=$($null -eq $pvh -or -not $pvh.Visible)"
    if ($null -ne $pvh -and $pvh.Visible) { throw 'normal preview did not hide' }

    # 2) Minimize the app, then hover its taskbar button: preview must still
    #    show the full window content, stay frozen (window stays minimized the
    #    whole time), and restore the exact normal placement afterwards.
    [void][MinPreviewProbe]::ShowWindow($appWin.Hwnd, 6)
    $minOk = WaitFor { [MinPreviewProbe]::IsIconic($appWin.Hwnd) } 3000 80
    Start-Sleep -Milliseconds 250
    $placeBefore = [MinPreviewProbe]::Placement($appWin.Hwnd)
    $normalBefore = [MinPreviewProbe]::NormalRect($placeBefore)
    $fgBefore = [MinPreviewProbe]::GetForegroundWindow()
    Log "MINIMIZED=$minOk NORMAL_RECT=$normalBefore FG=$fgBefore"
    if (-not $minOk) { throw 'fixture app failed to minimize' }

    [MinPreviewProbe]::Move($taskbar.Hwnd, $bx, $by)
    $minShown = WaitFor { $w = [MinPreviewProbe]::Find('WinShellTaskbarPreview'); return ($null -ne $w -and $w.Visible) } 5000 80
    $minLog = WaitLogContains $previewLog 'minimized=true' 5000
    Log "MIN_SHOWN=$minShown MIN_LOG=$minLog"
    if (-not $minShown) { throw 'minimized preview did not show' }
    if (-not $minLog) { throw 'minimized capture log missing' }
    # Move the pointer into the flyout (same as the existing preview test) so
    # the travel grace timer does not hide it while we inspect the frame.
    # The hidden desktop has no physical pointer, so GPUI's TrackMouseEvent
    # emits WM_MOUSELEAVE shortly after hover; alternate synthetic moves keep
    # the popup-hover flag alive, exactly like hidden-preview-test.ps1.
    $pvHold = [MinPreviewProbe]::Find('WinShellTaskbarPreview')
    if ($null -eq $pvHold) { throw 'preview window missing after minimized hover' }
    for ($i = 0; $i -lt 14; $i++) {
        [MinPreviewProbe]::Move($pvHold.Hwnd, 150 + ($i % 2), 120)
        Start-Sleep -Milliseconds 40
    }

    $pvMin = [MinPreviewProbe]::Find('WinShellTaskbarPreview')
    Log "PREVIEW_STILL_VISIBLE=$($null -ne $pvMin -and $pvMin.Visible)"
    if ($null -eq $pvMin -or -not $pvMin.Visible) { throw 'minimized preview hid before restore' }
    $liveDump = Join-Path $dumpDir ("preview-{0}-live.png" -f $appWin.Hwnd.ToInt64())
    $minDump = Join-Path $dumpDir ("preview-{0}-minimized.png" -f $appWin.Hwnd.ToInt64())
    $dumpOk = (Test-Path -LiteralPath $liveDump) -and (Test-Path -LiteralPath $minDump)
    Log "MIN_SCREENSHOT dumps_exist=$dumpOk live=$liveDump min=$minDump previewRect=$($pvMin.Left),$($pvMin.Top),$($pvMin.Right),$($pvMin.Bottom) client=$($pvMin.ClientW)x$($pvMin.ClientH)"
    if (-not $dumpOk) { throw 'preview frame dump missing' }
    $stats = [MinPreviewProbe]::BrightStats($minDump, 2, 2, 278, 131)
    $liveStats = [MinPreviewProbe]::BrightStats($liveDump, 2, 2, 278, 131)
    $normalSum = (Select-String -LiteralPath $previewLog -Pattern 'png_sum=([0-9a-f]+) minimized=false' | Select-Object -Last 1).Matches.Groups[1].Value
    $minSum = (Select-String -LiteralPath $previewLog -Pattern 'png_sum=([0-9a-f]+) minimized=true' | Select-Object -Last 1).Matches.Groups[1].Value
    Copy-Item -LiteralPath $minDump -Destination (Join-Path $root 'minimized-preview.png') -Force
    Copy-Item -LiteralPath $liveDump -Destination (Join-Path $root 'live-preview.png') -Force
    $diffPx = [MinPreviewProbe]::DiffPixels($liveDump, $minDump, 40)
    Log "MIN_SCREENSHOT stats(bright,total,dark)=$($stats -join ',') live=$($liveStats -join ',') sums_equal=$($normalSum -eq $minSum) diff_px=$diffPx liveSum=$normalSum minSum=$minSum"
    if ($stats[0] -lt 10000) { throw "minimized preview thumbnail looks blank (bright=$($stats[0]))" }
    if ($diffPx -gt 150) { throw "minimized frame differs from live frame (diff_px=$diffPx)" }

    # Sample IsIconic for ~1.2 s while keeping the pointer in the flyout: the
    # host must keep the frozen frame instead of briefly restoring the window
    # every 180 ms refresh tick.
    $allIconic = $true
    for ($i = 0; $i -lt 30; $i++) {
        [MinPreviewProbe]::Move($pvMin.Hwnd, 150 + ($i % 2), 120)
        Start-Sleep -Milliseconds 40
        if (-not [MinPreviewProbe]::IsIconic($appWin.Hwnd)) { $allIconic = $false }
    }
    $placeAfter = [MinPreviewProbe]::Placement($appWin.Hwnd)
    $normalAfter = [MinPreviewProbe]::NormalRect($placeAfter)
    $fgAfter = [MinPreviewProbe]::GetForegroundWindow()
    Log "STAYED_ICONIC=$allIconic NORMAL_SAME=$($normalBefore -eq $normalAfter) FG_SAME=$($fgBefore -eq $fgAfter) NORMAL_AFTER=$normalAfter"
    if (-not $allIconic) { throw 'minimized window was revived repeatedly while previewing' }
    if ($normalBefore -ne $normalAfter) { throw "normal placement changed: $normalBefore -> $normalAfter" }
    if ($fgBefore -ne $fgAfter) { throw 'foreground window changed while capturing minimized preview' }

    # 3) Restoring the window must resume live captures while the preview is open.
    [void][MinPreviewProbe]::ShowWindow($appWin.Hwnd, 4)
    $restored = WaitFor { -not [MinPreviewProbe]::IsIconic($appWin.Hwnd) } 3000 80
    $resumeLog = $false
    for ($i = 0; $i -lt 40; $i++) {
        [MinPreviewProbe]::Move($pvMin.Hwnd, 150 + ($i % 2), 120)
        Start-Sleep -Milliseconds 40
        if ((Test-Path -LiteralPath $previewLog) -and ((Get-Content -LiteralPath $previewLog -Raw -ErrorAction SilentlyContinue) -like '*live_resume*')) { $resumeLog = $true; break }
    }
    $pvAfterRestore = [MinPreviewProbe]::Find('WinShellTaskbarPreview')
    Log "RESTORED=$restored RESUME_LOG=$resumeLog PREVIEW_VISIBLE_AFTER_RESTORE=$($null -ne $pvAfterRestore -and $pvAfterRestore.Visible)"
    if (-not $restored) { throw 'fixture app did not restore' }
    if (-not $resumeLog) { throw 'preview did not resume live capture after restore' }
    if ($null -eq $pvAfterRestore -or -not $pvAfterRestore.Visible) { throw 'preview disappeared after window restore' }

    [MinPreviewProbe]::Move($taskbar.Hwnd, 20, 24)
    Start-Sleep -Milliseconds 700
    if (Test-Path -LiteralPath $previewLog) { Log ("PREVIEW_LOG_BEGIN`n" + (Get-Content -LiteralPath $previewLog -Raw) + "`nPREVIEW_LOG_END") }
    Log "RESULT_MINIMIZED_PREVIEW=True"
} catch {
    Log "ERROR=$($_.Exception.Message)"
    if (Test-Path -LiteralPath $previewLog) { Log ("PREVIEW_LOG_BEGIN`n" + (Get-Content -LiteralPath $previewLog -Raw) + "`nPREVIEW_LOG_END") }
} finally {
    if ($fixtureProc -and -not $fixtureProc.HasExited) { Stop-Process -Id $fixtureProc.Id -Force -ErrorAction SilentlyContinue }
    if ($hostProc -and -not $hostProc.HasExited) { Stop-Process -Id $hostProc.Id -Force -ErrorAction SilentlyContinue }
}