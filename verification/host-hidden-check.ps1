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

public class WinProbe {
    public class Info {
        public IntPtr Hwnd;
        public string Title = "";
        public string Class = "";
        public int Pid;
        public int Left, Top, Right, Bottom;
        public int ExStyle, Style;
        public bool Visible;
        public override string ToString() {
            return string.Format("hwnd={0} title=\"{1}\" class=\"{2}\" pid={3} rect={4},{5},{6},{7} vis={8} ex=0x{9:X8} style=0x{10:X8}",
                Hwnd, Title, Class, Pid, Left, Top, Right, Bottom, Visible, ExStyle, Style);
        }
    }
    delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr lp);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")] static extern IntPtr GetWindowLongPtr64(IntPtr h, int idx);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
    [DllImport("user32.dll")] static extern IntPtr SendMessageW(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr h, int cmd);
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }

    static int GetXStyle(IntPtr h) {
        return (int)(long)GetWindowLongPtr64(h, -20);
    }
    static int GetStyle(IntPtr h) {
        return (int)(long)GetWindowLongPtr64(h, -16);
    }
    public static List<Info> Windows() {
        var list = new List<Info>();
        EnumWindows((h, lp) => {
            var t = new StringBuilder(512); GetWindowTextW(h, t, 512);
            var c = new StringBuilder(256); GetClassNameW(h, c, 256);
            RECT r; GetWindowRect(h, out r);
            uint pid; GetWindowThreadProcessId(h, out pid);
            list.Add(new Info { Hwnd = h, Title = t.ToString(), Class = c.ToString(), Pid = (int)pid,
                Left = r.L, Top = r.T, Right = r.R, Bottom = r.B,
                ExStyle = GetXStyle(h), Style = GetStyle(h), Visible = IsWindowVisible(h) });
            return true;
        }, IntPtr.Zero);
        return list;
    }
    public static Info Find(string title) {
        foreach (var w in Windows()) if (w.Title == title) return w;
        return null;
    }
    public static bool Capture(IntPtr hwnd, string path) {
        Info w = null;
        foreach (var x in Windows()) if (x.Hwnd == hwnd) { w = x; break; }
        if (w == null) return false;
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
    public static void Click(IntPtr hwnd, int x, int y, bool right) {
        // Screen-to-client conversion via WM_LBUTTONDOWN lParam uses client coords.
        uint down = right ? 0x0204u : 0x0201u;
        uint up = right ? 0x0205u : 0x0202u;
        IntPtr lp = (IntPtr)((x & 0xffff) | ((y & 0xffff) << 16));
        PostMessageW(hwnd, down, right ? (IntPtr)2 : (IntPtr)1, lp);
        System.Threading.Thread.Sleep(60);
        PostMessageW(hwnd, up, IntPtr.Zero, lp);
    }
    public static void DoubleClick(IntPtr hwnd, int x, int y) {
        Click(hwnd, x, y, false);
        System.Threading.Thread.Sleep(80);
        IntPtr lp = (IntPtr)((x & 0xffff) | ((y & 0xffff) << 16));
        PostMessageW(hwnd, 0x0203u, (IntPtr)1, lp);
        System.Threading.Thread.Sleep(60);
        PostMessageW(hwnd, 0x0202u, IntPtr.Zero, lp);
    }
    public static void Move(IntPtr hwnd, int x, int y) {
        IntPtr lp = (IntPtr)((x & 0xffff) | ((y & 0xffff) << 16));
        PostMessageW(hwnd, 0x0200u, IntPtr.Zero, lp);
    }
    public static bool BringToFront(IntPtr hwnd) { ShowWindow(hwnd, 5); return SetForegroundWindow(hwnd); }
}
'@

$log = New-Object System.Collections.Generic.List[string]
function Log([string]$m) { $log.Add($m); $script:log | Out-File -LiteralPath $LogPath -Encoding UTF8 }
function WaitWindow([string]$title, [int]$timeoutMs = 15000) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($timeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) {
        $w = [WinProbe]::Find($title)
        if ($w) { return $w }
        Start-Sleep -Milliseconds 100
    }
    return $null
}

$root = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-fixture"
$desktopDir = Join-Path $root 'Desktop'
New-Item -ItemType Directory -Force -Path $desktopDir | Out-Null
Set-Content -LiteralPath (Join-Path $desktopDir 'readme.txt') -Value 'hello' -Encoding UTF8
$env:WIN_SHELL_DESKTOP_DIRS = $desktopDir
$env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $root 'desktop-pos.tsv'
$env:WIN_SHELL_TRAY_LOG = Join-Path $root 'tray.log'
$env:WIN_SHELL_DESKTOP_LOG = Join-Path $root 'desktop.log'
$env:WIN_SHELL_TASKBAR_LOG = Join-Path $root 'taskbar.log'
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'

$hostExe = "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe"
$hostProc = Start-Process -FilePath $hostExe -ArgumentList '--dry-run-open' -PassThru
Log "HOST_PID=$($hostProc.Id)"

try {
    $desktop = WaitWindow 'WinShellDesktop:0:0' 20000
    $taskbar = WaitWindow 'WinShellTaskbar:0:0' 20000
    Log ("DESKTOP_WIN=" + $(if ($desktop) { $desktop.ToString() } else { 'MISSING' }))
    Log ("TASKBAR_WIN=" + $(if ($taskbar) { $taskbar.ToString() } else { 'MISSING' }))
    if (-not $desktop -or -not $taskbar) { throw 'host windows missing' }
    Start-Sleep -Milliseconds 1200
    $desktop = [WinProbe]::Find('WinShellDesktop:0:0')
    $taskbar = [WinProbe]::Find('WinShellTaskbar:0:0')
    Log ("DESKTOP_AFTER=" + $desktop.ToString())
    Log ("TASKBAR_AFTER=" + $taskbar.ToString())
    $desktopTopmost = (($desktop.ExStyle -band 0x8) -ne 0)
    $taskbarTopmost = (($taskbar.ExStyle -band 0x8) -ne 0)
    Log "DESKTOP_TOPMOST=$desktopTopmost TASKBAR_TOPMOST=$taskbarTopmost"
    $all = [WinProbe]::Windows() | Where-Object { $_.Pid -eq $hostProc.Id }
    foreach ($w in $all) { Log ("HOSTWND " + $w.ToString()) }
    # In EnumWindows output, top-level windows are in Z order (top to bottom).
    $order = @()
    foreach ($w in $all) { if ($w.Title -like 'WinShellDesktop*' -or $w.Title -like 'WinShellTaskbar*') { $order += $w.Title } }
    Log ("ZORDER=" + ($order -join ' > '))
    $shotTaskbar = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-taskbar.png"
    $shotDesktop = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-desktop.png"
    $ok1 = [WinProbe]::Capture($taskbar.Hwnd, $shotTaskbar)
    $ok2 = [WinProbe]::Capture($desktop.Hwnd, $shotDesktop)
    Log "CAPTURE_TASKBAR=$ok1 CAPTURE_DESKTOP=$ok2"
    if ($ok1) {
        $bmp = [System.Drawing.Bitmap]::FromFile($shotTaskbar)
        $nonBlack = 0; $samples = 0
        for ($x = 0; $x -lt $bmp.Width; $x += 16) {
            for ($y = 0; $y -lt $bmp.Height; $y += 8) {
                $p = $bmp.GetPixel($x, $y); $samples++
                if ($p.R -gt 12 -or $p.G -gt 12 -or $p.B -gt 12) { $nonBlack++ }
            }
        }
        Log "TASKBAR_PIXELS width=$($bmp.Width) height=$($bmp.Height) samples=$samples nonblack=$nonBlack"
        $bmp.Dispose()
    }
    Log 'HIDDEN_STARTUP_OK=True'
} catch {
    Log "ERROR=$($_.Exception.Message)"
} finally {
    if ($hostProc -and -not $hostProc.HasExited) { Stop-Process -Id $hostProc.Id -Force -ErrorAction SilentlyContinue }
}