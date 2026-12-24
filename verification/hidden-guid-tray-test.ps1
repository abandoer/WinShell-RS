param([Parameter(Mandatory = $true)][string]$LogPath, [string]$HostExe = '')
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
Add-Type -ReferencedAssemblies 'System.Drawing.dll','System.Windows.Forms.dll' -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;

public class PreviewProbe {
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
    delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr lp);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsWindow(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")] static extern IntPtr GetWindowLongPtr(IntPtr h, int index);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    public static Info Describe(IntPtr h) {
        var t = new StringBuilder(512); GetWindowTextW(h, t, 512);
        RECT r = new RECT(); GetWindowRect(h, out r);
        RECT c = new RECT(); GetClientRect(h, out c);
        long ex = GetWindowLongPtr(h, -20).ToInt64();
        uint pid; GetWindowThreadProcessId(h, out pid);
        return new Info { Hwnd = h, Title = t.ToString(), Pid = (int)pid,
            Left = r.L, Top = r.T, Right = r.R, Bottom = r.B,
            ClientW = c.R - c.L, ClientH = c.B - c.T, ExStyle = unchecked((int)ex),
            Visible = IsWindowVisible(h) && IsWindow(h), Iconic = IsIconic(h) };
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

$root = Join-Path $PSScriptRoot 'guid-tray-fixture'
$desktopDir = Join-Path $root 'Desktop'
New-Item -ItemType Directory -Force -Path $desktopDir | Out-Null
Set-Content -LiteralPath (Join-Path $desktopDir 'readme.txt') -Value 'hello' -Encoding UTF8
$previewLog = Join-Path $root 'preview.log'
$trayLog = Join-Path $root 'tray.log'
$fixtureLog = Join-Path $root 'tray-fixture.log'
$visibleFile = Join-Path $root 'tray-visible.txt'
$taskbarLog = Join-Path $root 'taskbar.log'
Remove-Item -LiteralPath $previewLog,$trayLog,$fixtureLog,$taskbarLog -ErrorAction SilentlyContinue
Set-Content -LiteralPath $visibleFile -Value "guid:949a1b6f6f2d0b4f9d6a3a8f5c7e2101`n" -Encoding ASCII

$env:WIN_SHELL_DESKTOP_DIRS = $desktopDir
$env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $root 'desktop-pos.tsv'
$env:WIN_SHELL_PREVIEW_LOG = $previewLog
$env:WIN_SHELL_TRAY_LOG = $trayLog
$env:WIN_SHELL_TASKBAR_LOG = $taskbarLog
$env:WIN_SHELL_TRAY_VISIBLE_FILE = $visibleFile
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_HOST_MUTEX = "Local\WinShellRS.Host.VerifyPreview.$PID"

if ([string]::IsNullOrWhiteSpace($HostExe)) { $HostExe = "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe" }
$hostExe = $HostExe
$fixtureExe = Join-Path $PSScriptRoot 'guid-tray-fixture.exe'
$hostProc = Start-Process -FilePath $hostExe -ArgumentList '--dry-run-open' -PassThru
$fixtureProc = $null
try {
    Log "HOST_PID=$($hostProc.Id)"
    $ok = WaitFor { [PreviewProbe]::Find('WinShellTaskbar:0:0') -ne $null } 20000 150
    if (-not $ok) { throw 'host taskbar not found' }
    Start-Sleep -Milliseconds 900
    $taskbar = [PreviewProbe]::Find('WinShellTaskbar:0:0')
    $preview = [PreviewProbe]::Find('WinShellTaskbarPreview')
    Log "PREVIEW_WINDOW=$preview"

    $fixtureProc = Start-Process -FilePath $fixtureExe -ArgumentList "`"$fixtureLog`"" -PassThru
    Log "FIXTURE_PID=$($fixtureProc.Id)"
    [void](WaitLogContains $fixtureLog 'NIM_ADD=True' 5000)
    Start-Sleep -Milliseconds 900

    $beforeShot = Join-Path $root 'before.png'
    [void][PreviewProbe]::Capture($taskbar.Hwnd, $beforeShot)
    $box = [PreviewProbe]::FindMagentaBBox($beforeShot)
    Log "TRAY_MAGENTA=$($box -join ',')"
    if ($box[4] -lt 4) { throw 'fixture tray icon not rendered' }
    $tb = [PreviewProbe]::Describe($taskbar.Hwnd)
    $origin = [PreviewProbe]::ClientOrigin($taskbar.Hwnd)
    $tx = [int](($box[0] + $box[2]) / 2) + ($tb.Left - $origin[0])
    $ty = [int](($box[1] + $box[3]) / 2) + ($tb.Top - $origin[1])
    Log "TRAY_CLICK_CLIENT=$tx,$ty"

    [PreviewProbe]::Click($taskbar.Hwnd, $tx, $ty)
    $openOk = WaitLogContains $fixtureLog 'OPEN mainForm visible=True' 4000
    $appWin = $null
    [void](WaitFor { $script:appWin = [PreviewProbe]::Find('GuidTrayProbeApp'); return ($null -ne $script:appWin) } 3000 80)
    Log "APP_OPEN=$openOk WIN=$appWin"
    if (-not $appWin) { throw 'fixture app window did not open' }

    # Right click must be delivered as a v4 WM_CONTEXTMENU callback with cursor coordinates.
    $rlp = [IntPtr](($tx -band 0xffff) -bor (($ty -band 0xffff) -shl 16))
    [PreviewProbe]::PostMessageW($taskbar.Hwnd, 0x0200, [IntPtr]::Zero, $rlp) | Out-Null
    Start-Sleep -Milliseconds 30
    [PreviewProbe]::PostMessageW($taskbar.Hwnd, 0x0204, [IntPtr]2, $rlp) | Out-Null
    Start-Sleep -Milliseconds 50
    [PreviewProbe]::PostMessageW($taskbar.Hwnd, 0x0205, [IntPtr]::Zero, $rlp) | Out-Null
    $ctxOk = WaitLogContains $fixtureLog 'CONTEXT_MENU_SHOWN visible=True' 4000
    $menuWin = $null
    [void](WaitFor { $script:menuWin = [PreviewProbe]::Find('GuidTrayProbeMenu'); return ($null -ne $script:menuWin) } 3000 80)
    Log "CONTEXT_MENU=$ctxOk WIN=$menuWin"
    if (-not $ctxOk -or -not $menuWin) { throw 'GUID tray right click did not show fixture menu' }
    $ctxText = Get-Content -LiteralPath $fixtureLog -Raw
    $ctxV4 = ($ctxText -match 'CALLBACK WM_CONTEXTMENU id=\d+ x=-?\d+ y=-?\d+')
    Log "CONTEXT_V4=$ctxV4"
    if (-not $ctxV4) { throw 'GUID tray right click did not use v4 coordinate callback' }
    [PreviewProbe]::PostMessageW($menuWin.Hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Milliseconds 300
    Start-Sleep -Milliseconds 800

    $afterShot = Join-Path $root 'after-open.png'
    [void][PreviewProbe]::Capture($taskbar.Hwnd, $afterShot)
    $diff = [PreviewProbe]::DiffBBox($beforeShot, $afterShot, 1000, 1700)
    Log "DIFF_BBOX=$($diff -join ',')"
    if ($diff[4] -lt 60) { throw 'new running-window button not detected in taskbar centre' }
    # The running-window button is the right-most icon in the centred strip.
    # Exclude the notification/tray area: on 1920-wide hidden desktops the
    # fixture's magenta tray icon also sits inside x<1700 and must not be
    # mistaken for the taskbar app button.
    $scanMax = [Math]::Min(1699, [int]$box[0] - 60)
    Add-Type -AssemblyName System.Drawing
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
    if ($inRun) { $runs += ,@($start, 1699) }
    $bmp.Dispose()
    Log "ICON_RUNS=$((($runs | ForEach-Object { "$($_[0])..$($_[1])" }) -join ', '))"
    if ($runs.Count -eq 0) { throw 'no taskbar icon runs found' }
    $iconCenter = [int](($runs[-1][0] + $runs[-1][1]) / 2)
    $bx = $iconCenter + ($tb.Left - $origin[0])
    $by = 24 + ($tb.Top - $origin[1])
    Log "BUTTON_HOVER_CLIENT=$bx,$by (iconCenter=$iconCenter)"

    # 1) Hover the running-window taskbar button: preview must appear at the
    #    button anchor, without activation, and never flash at default bounds.
    [PreviewProbe]::Move($taskbar.Hwnd, $bx, $by)
    $hoverOk = WaitLogContains $previewLog 'hover hwnd=' 4000
    $shown = WaitFor { $w = [PreviewProbe]::Find('WinShellTaskbarPreview'); return ($null -ne $w -and $w.Visible) } 4000 80
    Log "HOVER_LOG=$hoverOk PREVIEW_SHOWN=$shown"
    if (-not $hoverOk) { throw 'hover did not create preview target' }
    if (-not $shown) { throw 'preview window did not become visible on hover' }
    Start-Sleep -Milliseconds 120
    $pv = [PreviewProbe]::Find('WinShellTaskbarPreview')
    $pvText = Get-Content -LiteralPath $previewLog -Raw -ErrorAction SilentlyContinue
    $noActOk = (($pvText -like '*no_activate=ready*') -and $pv.HasNoActivate)
    $previewCenterX = ($pv.Left + $pv.Right) / 2.0
    $expectedCenterX = $tb.Left - $origin[0] + $iconCenter
    $posOk = (($pv.Right - $pv.Left) -le 900) -and (($pv.Bottom - $pv.Top) -le 900) -and
             ($pv.Bottom -le ($tb.Bottom + 4)) -and
             ([Math]::Abs($previewCenterX - $expectedCenterX) -le 280)
    Log "PREVIEW=$pv NO_ACTIVATE_OK=$noActOk POS_OK=$posOk CENTER=$previewCenterX/$expectedCenterX"
    if (-not $noActOk) { throw 'preview window is missing WS_EX_NOACTIVATE' }
    if (-not $posOk) { throw 'preview was not positioned at the taskbar button anchor' }
    $scale = if ($pv.ClientW -gt 0) { $pv.ClientW / 300.0 } else { 1.0 }
    Log "PREVIEW_SCALE=$scale"

    # 2) Leave the taskbar (400 ms travel grace), then "move into" the flyout.
    #    The hidden desktop has no physical pointer, so GPUI's TrackMouseEvent
    #    emits WM_MOUSELEAVE shortly after the preview shows; the repeated
    #    moves below emulate the pointer resting in the flyout and exercise
    #    the popup-hover cancel path before the taskbar grace expires.
    [PreviewProbe]::Move($taskbar.Hwnd, 20, 24)
    Start-Sleep -Milliseconds 80
    $pvm = [PreviewProbe]::Find('WinShellTaskbarPreview')
    if ($null -eq $pvm -or -not $pvm.Visible) { throw 'preview hid immediately when leaving button' }
    for ($i = 0; $i -lt 16; $i++) {
        # GPUI ignores synthetic WM_MOUSEMOVE at the exact same logical point,
        # so alternate by 1 px to emulate a resting pointer inside the flyout.
        [PreviewProbe]::Move($pvm.Hwnd, 150 + ($i % 2), 120)
        Start-Sleep -Milliseconds 40
    }
    $pv2 = [PreviewProbe]::Find('WinShellTaskbarPreview')
    $stayOk = ($null -ne $pv2 -and $pv2.Visible)
    Log "MOVE_UP_STAYED=$stayOk PREVIEW=$pv2"
    if (-not $stayOk) { throw 'preview disappeared after pointer moved into it' }
    Start-Sleep -Milliseconds 700
    $pvGone = [PreviewProbe]::Find('WinShellTaskbarPreview')
    $moveOutHidden = ($null -eq $pvGone -or -not $pvGone.Visible)
    Log "MOVE_OUT_HIDDEN=$moveOutHidden PREVIEW=$pvGone"
    if (-not $moveOutHidden) { throw 'preview stayed after pointer left the flyout' }

    # 3) Hover again and click the top-right close button (×) directly.
    [PreviewProbe]::Move($taskbar.Hwnd, $bx, $by)
    $reopen1 = WaitFor { $w = [PreviewProbe]::Find('WinShellTaskbarPreview'); return ($null -ne $w -and $w.Visible) } 4000 60
    if (-not $reopen1) { throw 'preview did not reopen for close test' }
    Start-Sleep -Milliseconds 220
    $pv4 = [PreviewProbe]::Find('WinShellTaskbarPreview')
    $scale = if ($pv4.ClientW -gt 0) { $pv4.ClientW / 300.0 } else { $scale }
    $cx = [int][Math]::Round((300 - 10 - 11) * $scale)
    $cy = [int][Math]::Round((10 + 11) * $scale)
    Log "CLOSE_CLICK_CLIENT=$cx,$cy CLIENT=$($pv4.ClientW)x$($pv4.ClientH) SCALE=$scale"
    [PreviewProbe]::Click($pv4.Hwnd, $cx, $cy)
    $closeLog = WaitLogContains $previewLog 'action=close' 3000
    $appGone = WaitFor { -not [PreviewProbe]::Find('GuidTrayProbeApp') } 4000 100
    $pv5 = [PreviewProbe]::Find('WinShellTaskbarPreview')
    $pvHidden = ($null -eq $pv5 -or -not $pv5.Visible)
    Log "CLOSE_LOG=$closeLog APP_CLOSED=$appGone PREVIEW_HIDDEN=$pvHidden"
    if (-not $closeLog) { throw 'close button did not fire close action' }
    if (-not $appGone) { throw 'close button did not close previewed window' }
    if (-not $pvHidden) { throw 'preview stayed visible after close' }
    Start-Sleep -Milliseconds 500

    # 4) Reopen the fixture, hover its taskbar button and click "结束应用".
    $fixtureProc = Start-Process -FilePath $fixtureExe -ArgumentList "`"$fixtureLog`"" -PassThru
    Log "FIXTURE_PID_2=$($fixtureProc.Id)"
    Start-Sleep -Milliseconds 900
    [PreviewProbe]::Click($taskbar.Hwnd, $tx, $ty)
    $open2 = WaitFor { $script:appWin = [PreviewProbe]::Find('GuidTrayProbeApp'); return ($null -ne $script:appWin) } 4000 100
    Log "APP_REOPEN=$open2 WIN=$($script:appWin)"
    if (-not $open2) { throw 'fixture app did not reopen for end-app test' }
    Start-Sleep -Milliseconds 500
    [PreviewProbe]::Move($taskbar.Hwnd, $bx, $by)
    $reopen2 = WaitFor { $w = [PreviewProbe]::Find('WinShellTaskbarPreview'); return ($null -ne $w -and $w.Visible) } 4000 60
    if (-not $reopen2) { throw 'preview did not open for end-app test' }
    Start-Sleep -Milliseconds 220
    $pvEnd = [PreviewProbe]::Find('WinShellTaskbarPreview')
    $scale = if ($pvEnd.ClientW -gt 0) { $pvEnd.ClientW / 300.0 } else { $scale }
    # "结束应用" button sits immediately left of the 22 px close button (6 px gap).
    $ex = [int][Math]::Round(235 * $scale)
    $ey = [int][Math]::Round(21 * $scale)
    Log "END_CLICK_CLIENT=$ex,$ey CLIENT=$($pvEnd.ClientW)x$($pvEnd.ClientH)"
    [PreviewProbe]::Click($pvEnd.Hwnd, $ex, $ey)
    $endOk = WaitFor {
        $t = Get-Content -LiteralPath $previewLog -Raw -ErrorAction SilentlyContinue
        return ($t -match 'action=end_task[^\r\n]*ok=true')
    } 5000 100
    $fixtureExited = WaitFor {
        try { $script:fixtureProc.Refresh(); return $script:fixtureProc.HasExited } catch { return $true }
    } 4000 100
    $appGone2 = WaitFor { -not [PreviewProbe]::Find('GuidTrayProbeApp') } 3000 100
    $pv6 = [PreviewProbe]::Find('WinShellTaskbarPreview')
    $pvHidden2 = ($null -eq $pv6 -or -not $pv6.Visible)
    Log "END_TASK_LOG=$endOk APP_KILLED=$fixtureExited APP_GONE=$appGone2 PREVIEW_HIDDEN=$pvHidden2"
    if (-not $endOk) { throw 'end-app button did not log a successful end_task' }
    if (-not $fixtureExited) { throw 'end-app button did not terminate the fixture process' }
    if (-not $appGone2) { throw 'end-app window still present' }
    if (-not $pvHidden2) { throw 'preview stayed visible after end-app' }

    if (Test-Path -LiteralPath $previewLog) { Log ("PREVIEW_LOG_BEGIN`n" + (Get-Content -LiteralPath $previewLog -Raw) + "`nPREVIEW_LOG_END") }
    Log "RESULT_PREVIEW_HOVER_CLOSE_END=True"
} catch {
    Log "ERROR=$($_.Exception.Message)"
    if (Test-Path -LiteralPath $previewLog) { Log ("PREVIEW_LOG_BEGIN`n" + (Get-Content -LiteralPath $previewLog -Raw) + "`nPREVIEW_LOG_END") }
} finally {
    if ($fixtureProc -and -not $fixtureProc.HasExited) { Stop-Process -Id $fixtureProc.Id -Force -ErrorAction SilentlyContinue }
    if ($hostProc -and -not $hostProc.HasExited) { Stop-Process -Id $hostProc.Id -Force -ErrorAction SilentlyContinue }
}
