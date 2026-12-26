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
$realDir = "$(Split-Path -Parent $PSScriptRoot)\verification\notifications-196\real-runtime"
New-Item -ItemType Directory -Force -Path $realDir | Out-Null
$state = Join-Path $realDir 'dismissed.txt'
$notifyLog = Join-Path $realDir 'notifications.log'
$quickLog = Join-Path $realDir 'quick.log'
Remove-Item -LiteralPath $state,$notifyLog,$quickLog -ErrorAction SilentlyContinue

function Start-RealHost {
    $desktopDir = Join-Path $realDir 'Desktop'
    New-Item -ItemType Directory -Force -Path $desktopDir | Out-Null
    $env:WIN_SHELL_DESKTOP_DIRS = $desktopDir
    $env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $realDir 'desktop-pos.tsv'
    $env:WIN_SHELL_TRAY_LOG = Join-Path $realDir 'tray.log'
    $env:WIN_SHELL_TRAY_VISIBLE_FILE = Join-Path $realDir 'tray-visible-empty.txt'
    Set-Content -LiteralPath $env:WIN_SHELL_TRAY_VISIBLE_FILE -Value '' -Encoding ASCII
    $env:WIN_SHELL_QUICK_LOG = $quickLog
    $env:WIN_SHELL_NOTIFICATION_LOG = $notifyLog
    $env:WIN_SHELL_NOTIFICATION_STATE_FILE = $state
    Remove-Item Env:WIN_SHELL_WPN_DB -ErrorAction SilentlyContinue
    $env:WIN_SHELL_NOTIFICATION_DND = '0'
    $env:WIN_SHELL_SYSTEM_TOASTS_ENABLED = '1'
    $env:WIN_SHELL_HOST_MUTEX = 'Local\WinShellRS.NotifyRealProbe196'
    $env:WIN_SHELL_NO_WATCHDOG = '1'
    $env:WIN_SHELL_SURFACE = 'solid'
    $exe = "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe"
    return Start-Process -FilePath $exe -ArgumentList '--dry-run-open' -RedirectStandardError (Join-Path $realDir 'host.err.log') -RedirectStandardOutput (Join-Path $realDir 'host.out.log') -PassThru
}

function Send-WinRtToast {
    [void][Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime]
    [void][Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime]
    $xmlText = '<toast duration="short"><visual><binding template="ToastGeneric"><text>WinShell 真实 Toast 验证</text><text>由 Windows PowerShell 5.1 WinRT 原生发送，WinShell 应显示横幅并在通知中心列出</text></binding></visual><audio silent="true"/></toast>'
    $xml = New-Object Windows.Data.Xml.Dom.XmlDocument
    $xml.LoadXml($xmlText)
    $toast = New-Object Windows.UI.Notifications.ToastNotification $xml
    [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('WinShell.NotifyTest').Show($toast)
}

$hostProc = $null
try {
    $hostProc = Start-RealHost
    Log "REAL_HOST_PID=$($hostProc.Id)"
    $taskbar = $null
    for ($i = 0; $i -lt 100; $i++) {
        $taskbar = [NotifyProbe]::FindPrefix('WinShellTaskbar:')
        if ($taskbar) { break }
        Start-Sleep -Milliseconds 150
    }
    if (-not $taskbar) { throw 'taskbar window missing' }
    Start-Sleep -Milliseconds 1600
    $banner0 = [NotifyProbe]::Find('WinShellToastBanner')
    Log ("REAL_BASELINE_BANNER=" + $(if ($banner0) { $banner0.ToString() } else { 'MISSING' }))
    Send-WinRtToast
    Log "WINRT_TOAST_SENT=True"
    Start-Sleep -Milliseconds 600
    $banner = Wait-Visible 'WinShellToastBanner' $true 5000
    $bannerShown = ($banner -and $banner.Visible)
    Log ("REAL_BANNER=" + $(if ($banner) { $banner.ToString() } else { 'MISSING' }))
    if ($bannerShown) {
        $png = Join-Path $outDir 'real-banner.png'
        [void][NotifyProbe]::Capture($banner.Hwnd, $png)
        Log "REAL_BANNER_CAPTURE=$png"
    }
    $taskbar = [NotifyProbe]::FindPrefix('WinShellTaskbar:')
    $origin = [NotifyProbe]::ClientOrigin($taskbar.Hwnd)
    $clockX = $taskbar.Right - 48 - $origin[0]
    $clickY = $taskbar.Top + [int](($taskbar.Bottom - $taskbar.Top) / 2) - $origin[1]
    [NotifyProbe]::Click($taskbar.Hwnd, $clockX, $clickY)
    $panel = Wait-Visible 'WinShellCalendarPanel' $true 2500
    Start-Sleep -Milliseconds 700
    Log ("REAL_PANEL=" + $(if ($panel) { $panel.ToString() } else { 'MISSING' }))
    if ($panel -and $panel.Visible) {
        $ppng = Join-Path $outDir 'real-panel.png'
        [void][NotifyProbe]::Capture($panel.Hwnd, $ppng)
        Log "REAL_PANEL_CAPTURE=$ppng"
    }
    if ($taskbar) { [NotifyProbe]::Click($taskbar.Hwnd, $clockX, $clickY) }
    Start-Sleep -Milliseconds 500
    $banner = [NotifyProbe]::Find('WinShellToastBanner')
    $closeOk = $false
    $sizeOk = $false
    if ($banner -and $banner.Visible) {
        $size = [NotifyProbe]::ClientSize($banner.Hwnd)
        $sizeOk = ($size[0] -ge 360 -and $size[0] -le 420)
        [NotifyProbe]::Click($banner.Hwnd, $size[0] - 25, 23)
        $gone = Wait-Visible 'WinShellToastBanner' $false 2500
        $closeOk = ($gone -and -not $gone.Visible)
    }
    Start-Sleep -Milliseconds 400
    $notifyText = if (Test-Path -LiteralPath $notifyLog) { Get-Content -LiteralPath $notifyLog -Raw } else { '' }
    Log ("REAL_NOTIFY_LOG=" + (($notifyText.Trim() -split "`r?`n") -join ' | '))
    $closeNoActivate = $notifyText -match 'dismiss id=win:\d+ activate=false'
    $ok = ($bannerShown -and $sizeOk -and $closeOk -and $closeNoActivate -and $panel -and $panel.Visible)
    Log "RESULT_NOTIFICATIONS_196_REAL_OK=$ok banner=$bannerShown size_ok=$sizeOk close_ok=$closeOk close_no_activate=$closeNoActivate panel=$($panel -and $panel.Visible)"
} catch {
    Log "REAL_PROBE_ERROR=$($_.Exception.Message)"
} finally {
    Stop-ProbeHost $hostProc
}
