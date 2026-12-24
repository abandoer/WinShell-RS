param([Parameter(Mandatory = $true)][string]$LogPath)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies 'System.Drawing.dll' -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;

public class TrayPanelProbe {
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
    public static List<Info> Own(int pid) {
        var list = new List<Info>();
        foreach (var w in Windows()) if (w.Pid == pid && w.Title.StartsWith("WinShell")) list.Add(w);
        return list;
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
function Log([string]$m) { Add-Content -LiteralPath $logPath -Value ("$(Get-Date -Format 'HH:mm:ss.fff') $m") -Encoding UTF8 }
$root = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-fixture"
$desktopDir = Join-Path $root 'Desktop'
New-Item -ItemType Directory -Force -Path $desktopDir | Out-Null
$env:WIN_SHELL_DESKTOP_DIRS = $desktopDir
$env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $root 'desktop-pos.tsv'
$env:WIN_SHELL_TRAY_LOG = Join-Path $root 'tray.log'
$env:WIN_SHELL_TRAY_VISIBLE_FILE = Join-Path $root 'tray-visible-empty.txt'
$quickLog = Join-Path $root 'quick-panel-split.log'
Remove-Item -LiteralPath $quickLog -ErrorAction SilentlyContinue
$env:WIN_SHELL_QUICK_LOG = $quickLog
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'
Set-Content -LiteralPath $env:WIN_SHELL_TRAY_VISIBLE_FILE -Value '' -Encoding ASCII
$hostErr = Join-Path $root 'host-panel-split.err.log'
$hostOut = Join-Path $root 'host-panel-split.out.log'
Remove-Item -LiteralPath $hostErr,$hostOut -ErrorAction SilentlyContinue
$hostProc = Start-Process -FilePath "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe" -ArgumentList '--dry-run-open' -RedirectStandardError $hostErr -RedirectStandardOutput $hostOut -PassThru
try {
    Log "HOST_PID=$($hostProc.Id)"
    for ($i=0; $i -lt 100; $i++) { if ([TrayPanelProbe]::Find('WinShellTaskbar:0:0')) { break }; Start-Sleep -Milliseconds 150 }
    Start-Sleep -Milliseconds 1200
    $taskbar = [TrayPanelProbe]::Find('WinShellTaskbar:0:0')
    if (-not $taskbar) { throw 'no taskbar' }
    $w = $taskbar
    $origin = [TrayPanelProbe]::ClientOrigin($taskbar.Hwnd)
    # Image-space coordinates on the 1926px taskbar capture: wifi ~1738, clock ~1884.
    $wifiX = $w.Left + 1738 - $origin[0]
    $clockX = $w.Left + 1884 - $origin[0]
    $clickY = $w.Top + 24 - $origin[1]
    Log "TASKBAR_RECT=$($w.Left),$($w.Top),$($w.Right),$($w.Bottom) ORIGIN=$($origin -join ',') WIFI_X=$wifiX CLOCK_X=$clockX Y=$clickY"

    [TrayPanelProbe]::Click($taskbar.Hwnd, $wifiX, $clickY)
    Start-Sleep -Milliseconds 600
    $qp = [TrayPanelProbe]::Find('WinShellQuickPanel')
    $cp = [TrayPanelProbe]::Find('WinShellCalendarPanel')
    Log ("AFTER_WIFI QUICK=" + $(if ($qp) { $qp.ToString() } else { 'MISSING' }))
    Log ("AFTER_WIFI CALENDAR=" + $(if ($cp) { $cp.ToString() } else { 'MISSING' }))
    if ($qp -and $qp.Visible) { [void][TrayPanelProbe]::Capture($qp.Hwnd, "$(Split-Path -Parent $PSScriptRoot)\target\quick-settings-batch2.png") }

    [TrayPanelProbe]::Click($taskbar.Hwnd, $clockX, $clickY)
    Start-Sleep -Milliseconds 700
    $qp = [TrayPanelProbe]::Find('WinShellQuickPanel')
    $cp = [TrayPanelProbe]::Find('WinShellCalendarPanel')
    Log ("AFTER_CLOCK QUICK=" + $(if ($qp) { $qp.ToString() } else { 'MISSING' }))
    Log ("AFTER_CLOCK CALENDAR=" + $(if ($cp) { $cp.ToString() } else { 'MISSING' }))
    if ($cp -and $cp.Visible) { [void][TrayPanelProbe]::Capture($cp.Hwnd, "$(Split-Path -Parent $PSScriptRoot)\target\calendar-panel-batch2.png") }

    [TrayPanelProbe]::Click($taskbar.Hwnd, $clockX, $clickY)
    Start-Sleep -Milliseconds 600
    $cp = [TrayPanelProbe]::Find('WinShellCalendarPanel')
    Log ("AFTER_CLOCK_TOGGLE CALENDAR=" + $(if ($cp) { $cp.ToString() } else { 'MISSING' }))

    if (Test-Path -LiteralPath $quickLog) { Log ("QUICK_LOG=" + ((Get-Content -LiteralPath $quickLog) -join ' | ')) } else { Log 'QUICK_LOG=MISSING' }
    if (Test-Path -LiteralPath $hostErr) { $err = Get-Content -LiteralPath $hostErr -Raw; if ($err) { Log ("HOST_ERR=" + $err) } }
    Log ("HOST_WINDOWS=" + (([TrayPanelProbe]::Own($hostProc.Id) | ForEach-Object { $_.Title }) -join '|'))
    $ok = ($qp -and -not $qp.Visible) -and ($cp -and -not $cp.Visible) -and (Test-Path -LiteralPath "$(Split-Path -Parent $PSScriptRoot)\target\quick-settings-batch2.png") -and (Test-Path -LiteralPath "$(Split-Path -Parent $PSScriptRoot)\target\calendar-panel-batch2.png")
    Log "RESULT_PANEL_SPLIT_OK=$ok"
} catch { Log "ERROR=$($_.Exception.Message)" } finally { if ($hostProc -and -not $hostProc.HasExited) { Stop-Process -Id $hostProc.Id -Force -ErrorAction SilentlyContinue } }