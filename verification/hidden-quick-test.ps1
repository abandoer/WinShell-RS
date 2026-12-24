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
    [DllImport("user32.dll")] public static extern IntPtr SendMessageW(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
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
    public static string SendClick(IntPtr hwnd, int x, int y) {
        IntPtr lp = (IntPtr)((x & 0xffff) | ((y & 0xffff) << 16));
        IntPtr m = SendMessageW(hwnd, 0x0200u, IntPtr.Zero, lp);
        IntPtr d = SendMessageW(hwnd, 0x0201u, (IntPtr)1, lp);
        IntPtr u = SendMessageW(hwnd, 0x0202u, IntPtr.Zero, lp);
        return string.Format("move={0} down={1} up={2}", m, d, u);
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
function Log([string]$m) { Add-Content -LiteralPath $logPath -Value ("$(Get-Date -Format 'HH:mm:ss.fff') $m") -Encoding UTF8 }
$root = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-fixture"
$desktopDir = Join-Path $root 'Desktop'
New-Item -ItemType Directory -Force -Path $desktopDir | Out-Null
$env:WIN_SHELL_DESKTOP_DIRS = $desktopDir
$env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $root 'desktop-pos.tsv'
$env:WIN_SHELL_TRAY_LOG = Join-Path $root 'tray.log'
$env:WIN_SHELL_TRAY_VISIBLE_FILE = Join-Path $root 'tray-visible-empty.txt'
$quickLog = Join-Path $root 'quick.log'
Remove-Item -LiteralPath $quickLog -ErrorAction SilentlyContinue
$env:WIN_SHELL_QUICK_LOG = $quickLog
$taskbarLog = Join-Path $root 'taskbar.log'
Remove-Item -LiteralPath $taskbarLog -ErrorAction SilentlyContinue
$env:WIN_SHELL_TASKBAR_LOG = $taskbarLog
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'
Set-Content -LiteralPath $env:WIN_SHELL_TRAY_VISIBLE_FILE -Value '' -Encoding ASCII
$hostErr = Join-Path $root 'host.err.log'
    $hostOut = Join-Path $root 'host.out.log'
    Remove-Item -LiteralPath $hostErr,$hostOut -ErrorAction SilentlyContinue
    $hostProc = Start-Process -FilePath "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe" -ArgumentList '--dry-run-open' -RedirectStandardError $hostErr -RedirectStandardOutput $hostOut -PassThru
try {
    Log "HOST_PID=$($hostProc.Id)"
    for ($i=0; $i -lt 100; $i++) { if ([TrayWinProbe]::Find('WinShellTaskbar:0:0')) { break }; Start-Sleep -Milliseconds 150 }
    Start-Sleep -Milliseconds 1000
    $taskbar = [TrayWinProbe]::Find('WinShellTaskbar:0:0')
    if (-not $taskbar) { throw 'no taskbar' }
    $shot = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-quick.png"
    [void][TrayWinProbe]::Capture($taskbar.Hwnd, $shot)
    $w = [TrayWinProbe]::Describe($taskbar.Hwnd)
    $origin = [TrayWinProbe]::ClientOrigin($taskbar.Hwnd)
    $imgX = 1738; $imgY = 24
    $cx = $w.Left + $imgX - $origin[0]; $cy = $w.Top + $imgY - $origin[1]
    Log "CLICK_X=$cx CLICK_Y=$cy ORIGIN=$($origin -join ',') RECT=$($w.Left),$($w.Top),$($w.Right),$($w.Bottom)"
    Log ("POST=" + [TrayWinProbe]::ClickEx($taskbar.Hwnd, $cx, $cy, $false))
    Start-Sleep -Milliseconds 500
    Log ("POST_QUICK_LOG=" + $(if (Test-Path -LiteralPath $quickLog) { (Get-Content -LiteralPath $quickLog -Raw) } else { 'MISSING' }))
    Log ("SEND=" + [TrayWinProbe]::SendClick($taskbar.Hwnd, $cx, $cy))
    Start-Sleep -Milliseconds 500
    $qp = [TrayWinProbe]::Find('WinShellQuickPanel')
    Log ("QUICK_PANEL=" + $(if ($qp) { $qp.ToString() } else { 'MISSING' }))
    if (Test-Path -LiteralPath $quickLog) { Log ("QUICK_LOG=" + (Get-Content -LiteralPath $quickLog -Raw)) } else { Log 'QUICK_LOG=MISSING' }
    if (Test-Path -LiteralPath $taskbarLog) { Log ("TASKBAR_LOG=" + (Get-Content -LiteralPath $taskbarLog -Raw)) } else { Log 'TASKBAR_LOG=MISSING' }
    if (Test-Path -LiteralPath $hostErr) { Log ("HOST_ERR=" + (Get-Content -LiteralPath $hostErr -Raw)) }
    if (Test-Path -LiteralPath $hostOut) { Log ("HOST_OUT=" + (Get-Content -LiteralPath $hostOut -Raw)) }
    $all = [TrayWinProbe]::Windows() | Where-Object { $_.Pid -eq $hostProc.Id } | ForEach-Object { $_.Title }
    Log ("HOST_WINDOWS=" + ($all -join '|'))
} catch { Log "ERROR=$($_.Exception.Message)" } finally { if ($hostProc -and -not $hostProc.HasExited) { Stop-Process -Id $hostProc.Id -Force -ErrorAction SilentlyContinue } }
