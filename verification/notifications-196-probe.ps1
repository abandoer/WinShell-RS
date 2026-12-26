param(
    [Parameter(Mandatory = $true)][string]$LogPath,
    [string]$PythonExe = "python"
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies 'System.Drawing.dll' -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;

public class NotifyProbe {
    public class Info {
        public IntPtr Hwnd;
        public string Title = "";
        public int Pid;
        public int Left, Top, Right, Bottom;
        public bool Visible;
        public override string ToString() {
            return string.Format("hwnd={0} title=\"{1}\" pid={2} rect={3},{4},{5},{6} size={7}x{8} vis={9}",
                Hwnd, Title, Pid, Left, Top, Right, Bottom, Right - Left, Bottom - Top, Visible);
        }
    }
    delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr lp);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    public static Info Describe(IntPtr h) {
        var t = new StringBuilder(512); GetWindowTextW(h, t, 512);
        RECT r; GetWindowRect(h, out r);
        uint pid; GetWindowThreadProcessId(h, out pid);
        return new Info { Hwnd = h, Title = t.ToString(), Pid = (int)pid, Left = r.L, Top = r.T,
            Right = r.R, Bottom = r.B, Visible = IsWindowVisible(h) };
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
    public static Info FindPrefix(string prefix) {
        foreach (var w in Windows()) if (w.Title.StartsWith(prefix)) return w;
        return null;
    }
    public static int[] ClientSize(IntPtr hwnd) {
        RECT r; GetClientRect(hwnd, out r);
        return new int[] { r.R - r.L, r.B - r.T };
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
}
'@

$logPath = $LogPath
Remove-Item -LiteralPath $logPath -ErrorAction SilentlyContinue
function Log([string]$m) { Add-Content -LiteralPath $logPath -Value ("$(Get-Date -Format 'HH:mm:ss.fff') $m") -Encoding UTF8 }
function Run-Fixture([string[]]$FixtureArgs) {
    $output = & $PythonExe "$(Split-Path -Parent $PSScriptRoot)\verification\notifications-196\make_fixture.py" @FixtureArgs 2>&1
    if ($LASTEXITCODE -ne 0) { throw "fixture failed: $($output -join ' | ')" }
    Log ("FIXTURE=" + ($output -join ' | '))
}
function Wait-Visible([string]$Title, [bool]$WantVisible, [int]$TimeoutMs) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($TimeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) {
        $w = [NotifyProbe]::Find($Title)
        if ($w -and ($w.Visible -eq $WantVisible)) { return $w }
        Start-Sleep -Milliseconds 120
    }
    return [NotifyProbe]::Find($Title)
}
function Start-ProbeHost([string]$Db, [string]$StateFile, [string]$NotifyLog, [string]$QuickLog, [string]$Dnd) {
    $root = "$(Split-Path -Parent $PSScriptRoot)\verification\notifications-196\runtime"
    New-Item -ItemType Directory -Force -Path $root | Out-Null
    $desktopDir = Join-Path $root 'Desktop'
    New-Item -ItemType Directory -Force -Path $desktopDir | Out-Null
    $env:WIN_SHELL_DESKTOP_DIRS = $desktopDir
    $env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $root 'desktop-pos.tsv'
    $env:WIN_SHELL_TRAY_LOG = Join-Path $root 'tray.log'
    $env:WIN_SHELL_TRAY_VISIBLE_FILE = Join-Path $root 'tray-visible-empty.txt'
    Set-Content -LiteralPath $env:WIN_SHELL_TRAY_VISIBLE_FILE -Value '' -Encoding ASCII
    $env:WIN_SHELL_QUICK_LOG = $QuickLog
    $env:WIN_SHELL_NOTIFICATION_LOG = $NotifyLog
    $env:WIN_SHELL_NOTIFICATION_STATE_FILE = $StateFile
    $env:WIN_SHELL_WPN_DB = $Db
    $env:WIN_SHELL_NOTIFICATION_DND = $Dnd
    $env:WIN_SHELL_SYSTEM_TOASTS_ENABLED = '1'
    $env:WIN_SHELL_HOST_MUTEX = 'Local\WinShellRS.NotifyProbe196'
    $env:WIN_SHELL_NO_WATCHDOG = '1'
    $env:WIN_SHELL_SURFACE = 'solid'
    $hostErr = Join-Path $root 'host.err.log'
    $hostOut = Join-Path $root 'host.out.log'
    Remove-Item -LiteralPath $hostErr,$hostOut -ErrorAction SilentlyContinue
    $exe = "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe"
    return Start-Process -FilePath $exe -ArgumentList '--dry-run-open' -RedirectStandardError $hostErr -RedirectStandardOutput $hostOut -PassThru
}
function Stop-ProbeHost($Process) {
    if ($Process -and -not $Process.HasExited) {
        Stop-Process -Id $Process.Id -Force -ErrorAction SilentlyContinue
        Start-Sleep -Milliseconds 500
    }
}

$outDir = "$(Split-Path -Parent $PSScriptRoot)\target\notifications-196"
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
$fixtureDir = "$(Split-Path -Parent $PSScriptRoot)\verification\notifications-196\runtime"
New-Item -ItemType Directory -Force -Path $fixtureDir | Out-Null
$db = Join-Path $fixtureDir 'fixture.db'
$state = Join-Path $fixtureDir 'dismissed.txt'
$notifyLog = Join-Path $fixtureDir 'notifications.log'
$quickLog = Join-Path $fixtureDir 'quick.log'
Remove-Item -LiteralPath $state,$notifyLog,$quickLog -ErrorAction SilentlyContinue
Run-Fixture @('--db', $db, '--init')

$hostProc = $null
try {
    $hostProc = Start-ProbeHost $db $state $notifyLog $quickLog '0'
    Log "HOST1_PID=$($hostProc.Id)"
    $taskbar = $null
    for ($i = 0; $i -lt 100; $i++) {
        $taskbar = [NotifyProbe]::FindPrefix('WinShellTaskbar:')
        if ($taskbar) { break }
        Start-Sleep -Milliseconds 150
    }
    if (-not $taskbar) { throw 'taskbar window missing' }
    Log ("TASKBAR=" + $taskbar.ToString())
    Start-Sleep -Milliseconds 1600

    $banner0 = [NotifyProbe]::Find('WinShellToastBanner')
    Log ("BASELINE_BANNER=" + $(if ($banner0) { $banner0.ToString() } else { 'MISSING' }))
    $baselineHidden = ($banner0 -and -not $banner0.Visible)

    Run-Fixture @('--db', $db, '--insert', '--id', '1002', '--aumid', 'WorkBuddy.WorkBuddyAI',
        '--title', '任务已完成', '--body', 'Windows 原生 Toast 已接入 WinShell 通知中心，点击可打开任务',
        '--launch', 'workbuddy-ai://task-notification?sessionId=196', '--activation', 'protocol', '--order', '100')
    $banner = Wait-Visible 'WinShellToastBanner' $true 4000
    Log ("AFTER_INSERT_BANNER=" + $(if ($banner) { $banner.ToString() } else { 'MISSING' }))
    $bannerShown = ($banner -and $banner.Visible)
    if ($bannerShown) {
        $bannerPng = Join-Path $outDir 'banner.png'
        $captured = [NotifyProbe]::Capture($banner.Hwnd, $bannerPng)
        Log "BANNER_CAPTURE=$captured path=$bannerPng"
    }

    # Open calendar/notification center from the taskbar clock.
    $taskbar = [NotifyProbe]::FindPrefix('WinShellTaskbar:')
    $origin = [NotifyProbe]::ClientOrigin($taskbar.Hwnd)
    $clockX = $taskbar.Right - 48 - $origin[0]
    $clickY = $taskbar.Top + [int](($taskbar.Bottom - $taskbar.Top) / 2) - $origin[1]
    Log "CLOCK_X=$clockX Y=$clickY"
    [NotifyProbe]::Click($taskbar.Hwnd, $clockX, $clickY)
    $panel = Wait-Visible 'WinShellCalendarPanel' $true 2500
    Log ("PANEL1=" + $(if ($panel) { $panel.ToString() } else { 'MISSING' }))
    Start-Sleep -Milliseconds 500
    if ($panel -and $panel.Visible) {
        $panelPng = Join-Path $outDir 'panel-with-native.png'
        $captured = [NotifyProbe]::Capture($panel.Hwnd, $panelPng)
        Log "PANEL_CAPTURE=$captured path=$panelPng"
    }
    if ($taskbar) { [NotifyProbe]::Click($taskbar.Hwnd, $clockX, $clickY) }
    Start-Sleep -Milliseconds 500

    # Close the banner with its X button and verify persistent dismissal.
    Start-Sleep -Milliseconds 300
    $banner = [NotifyProbe]::Find('WinShellToastBanner')
    $dismissedByClick = $false
    if ($banner -and $banner.Visible) {
        $settledPng = Join-Path $outDir 'banner-settled.png'
        [void][NotifyProbe]::Capture($banner.Hwnd, $settledPng)
        Log "SETTLED_CAPTURE=$settledPng"
        $size = [NotifyProbe]::ClientSize($banner.Hwnd)
        $scale = if ($size[0] -gt 0) { $size[0] / 382.0 } else { 1.0 }
        $closeX = $size[0] - [int][Math]::Round(25.0 * $scale)
        $closeY = [int][Math]::Round(23.0 * $scale)
        Log "CLOSE_CLICK client=$($size -join 'x') scale=$scale x=$closeX y=$closeY"
        $bannerSizeOk = ($size[0] -ge 360 -and $size[0] -le 420)
        [NotifyProbe]::Click($banner.Hwnd, $closeX, $closeY)
        $bannerAfter = Wait-Visible 'WinShellToastBanner' $false 2500
        Log ("AFTER_CLOSE_BANNER=" + $(if ($bannerAfter) { $bannerAfter.ToString() } else { 'MISSING' }))
        $dismissedByClick = ($bannerAfter -and -not $bannerAfter.Visible)
    } else {
        $bannerSizeOk = $false
    }
    Start-Sleep -Milliseconds 400
    $notifyLogText = if (Test-Path -LiteralPath $notifyLog) { (Get-Content -LiteralPath $notifyLog -Raw) } else { '' }
    $dismissedByCloseButton = $notifyLogText -match 'dismiss id=win:1002 activate=false'
    if ($notifyLogText) { Log ("NOTIFY_LOG1=" + (($notifyLogText.Trim() -split "`r?`n") -join ' | ')) }
    $stateText = if (Test-Path -LiteralPath $state) { (Get-Content -LiteralPath $state -Raw).Trim() } else { '' }
    Log "STATE_AFTER_CLOSE=$stateText"
    $persisted = $stateText -match '(^|\s)1002(\s|$)'
    if (Test-Path -LiteralPath $notifyLog) { Log ("NOTIFY_LOG1=" + ((Get-Content -LiteralPath $notifyLog) -join ' | ')) }
    if (Test-Path -LiteralPath $quickLog) { Log ("QUICK_LOG1=" + ((Get-Content -LiteralPath $quickLog) -join ' | ')) }
    $hostErrPath = Join-Path $fixtureDir 'host.err.log'
    if (Test-Path -LiteralPath $hostErrPath) {
        $err = Get-Content -LiteralPath $hostErrPath -Raw
        if ($err) { Log ("HOST1_ERR=" + $err) }
    }
    Stop-ProbeHost $hostProc
    $hostProc = $null

    # Second session: Do Not Disturb must suppress banner but keep the center entry.
    $notifyLog2 = Join-Path $fixtureDir 'notifications-dnd.log'
    $quickLog2 = Join-Path $fixtureDir 'quick-dnd.log'
    Remove-Item -LiteralPath $notifyLog2,$quickLog2 -ErrorAction SilentlyContinue
    $hostProc = Start-ProbeHost $db $state $notifyLog2 $quickLog2 '1'
    Log "HOST2_PID=$($hostProc.Id)"
    for ($i = 0; $i -lt 100; $i++) {
        $taskbar = [NotifyProbe]::FindPrefix('WinShellTaskbar:')
        if ($taskbar) { break }
        Start-Sleep -Milliseconds 150
    }
    Start-Sleep -Milliseconds 1500
    Run-Fixture @('--db', $db, '--insert', '--id', '1003', '--aumid', 'WorkBuddy.WorkBuddyAI',
        '--title', '勿扰期间通知', '--body', '不应弹出横幅，但通知中心仍应显示',
        '--launch', 'workbuddy-ai://task-notification?sessionId=196-dnd', '--activation', 'protocol', '--order', '101')
    Start-Sleep -Milliseconds 2200
    $bannerDnd = [NotifyProbe]::Find('WinShellToastBanner')
    Log ("DND_BANNER=" + $(if ($bannerDnd) { $bannerDnd.ToString() } else { 'MISSING' }))
    $dndSuppressed = ($bannerDnd -and -not $bannerDnd.Visible)
    $taskbar = [NotifyProbe]::FindPrefix('WinShellTaskbar:')
    $origin = [NotifyProbe]::ClientOrigin($taskbar.Hwnd)
    $clockX = $taskbar.Right - 48 - $origin[0]
    $clickY = $taskbar.Top + [int](($taskbar.Bottom - $taskbar.Top) / 2) - $origin[1]
    [NotifyProbe]::Click($taskbar.Hwnd, $clockX, $clickY)
    $panel2 = Wait-Visible 'WinShellCalendarPanel' $true 2500
    Log ("PANEL2=" + $(if ($panel2) { $panel2.ToString() } else { 'MISSING' }))
    Start-Sleep -Milliseconds 500
    if ($panel2 -and $panel2.Visible) {
        $panelPng2 = Join-Path $outDir 'panel-dnd.png'
        $captured = [NotifyProbe]::Capture($panel2.Hwnd, $panelPng2)
        Log "PANEL_DND_CAPTURE=$captured path=$panelPng2"
    }
    if (Test-Path -LiteralPath $quickLog2) { Log ("QUICK_LOG2=" + ((Get-Content -LiteralPath $quickLog2) -join ' | ')) }
    if (Test-Path -LiteralPath $notifyLog2) { Log ("NOTIFY_LOG2=" + ((Get-Content -LiteralPath $notifyLog2) -join ' | ')) }
    Stop-ProbeHost $hostProc
    $hostProc = $null

    $bannerPng = Join-Path $outDir 'banner.png'
    $panelPng = Join-Path $outDir 'panel-with-native.png'
    $panelDndPng = Join-Path $outDir 'panel-dnd.png'
    $ok = $baselineHidden -and $bannerShown -and $bannerSizeOk -and (Test-Path -LiteralPath $bannerPng) -and
          (Test-Path -LiteralPath $panelPng) -and $dismissedByClick -and $dismissedByCloseButton -and $persisted -and
          $dndSuppressed -and (Test-Path -LiteralPath $panelDndPng) -and
          ($panel -and $panel.Visible) -and ($panel2 -and $panel2.Visible)
    Log "RESULT_NOTIFICATIONS_196_OK=$ok baseline_hidden=$baselineHidden banner_shown=$bannerShown size_ok=$bannerSizeOk dismissed=$dismissedByClick close_button=$dismissedByCloseButton persisted=$persisted dnd_suppressed=$dndSuppressed"
} catch {
    Log "ERROR=$($_.Exception.Message)"
    Log "ERROR_STACK=$($_.ScriptStackTrace)"
} finally {
    Stop-ProbeHost $hostProc
}