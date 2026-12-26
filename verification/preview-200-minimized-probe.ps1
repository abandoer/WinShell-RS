param([Parameter(Mandatory = $true)][string]$LogPath, [string]$Exe = '', [string]$ArgList = '')
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies 'System.Drawing.dll','System.Windows.Forms.dll' -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;

public class MinThumbProbe {
    public class Info {
        public IntPtr Hwnd;
        public string Title = "";
        public int Pid, Left, Top, Right, Bottom, ClientW, ClientH;
        public bool Visible, Iconic;
        public override string ToString() {
            return string.Format("hwnd={0} title=\"{1}\" pid={2} rect={3},{4},{5},{6} client={7}x{8} vis={9} iconic={10}",
                Hwnd, Title, Pid, Left, Top, Right, Bottom, ClientW, ClientH, Visible, Iconic);
        }
    }
    delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr lp);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsWindow(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")] static extern IntPtr GetWindowLongPtr(IntPtr h, int index);
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
    public static Info Describe(IntPtr h) {
        var t = new StringBuilder(512); GetWindowTextW(h, t, 512);
        RECT r = new RECT(); GetWindowRect(h, out r);
        RECT c = new RECT(); GetClientRect(h, out c);
        uint pid; GetWindowThreadProcessId(h, out pid);
        return new Info { Hwnd = h, Title = t.ToString(), Pid = (int)pid,
            Left = r.L, Top = r.T, Right = r.R, Bottom = r.B,
            ClientW = c.R - c.L, ClientH = c.B - c.T,
            Visible = IsWindowVisible(h) && IsWindow(h), Iconic = IsIconic(h) };
    }
    public static Info FindByPid(int pid, int minW, int minH) {
        Info found = null;
        EnumWindows((h, lp) => {
            var w = Describe(h);
            if (w.Pid == pid && w.Visible && (w.Right - w.Left) >= minW && (w.Bottom - w.Top) >= minH) { found = w; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }
    public static string CaptureStats(IntPtr hwnd, int width, int height, string path, uint flags) {
        using (var bmp = new Bitmap(Math.Max(1, width), Math.Max(1, height), PixelFormat.Format32bppArgb)) {
            bool ok;
            using (var g = Graphics.FromImage(bmp)) {
                g.Clear(Color.Magenta);
                IntPtr hdc = g.GetHdc();
                ok = PrintWindow(hwnd, hdc, flags);
                g.ReleaseHdc(hdc);
            }
            int nonMagenta = 0, bright = 0, dark = 0, samples = 0;
            long sum = 0;
            for (int y = 0; y < bmp.Height; y += 4) {
                for (int x = 0; x < bmp.Width; x += 4) {
                    Color p = bmp.GetPixel(x, y);
                    samples++;
                    sum += (p.R + p.G + p.B) / 3;
                    if (p.R > 180 && p.G < 90 && p.B > 180) { } else { nonMagenta++; if ((p.R + p.G + p.B) > 200) bright++; if ((p.R + p.G + p.B) < 60) dark++; }
                }
            }
            bmp.Save(path, ImageFormat.Png);
            return string.Format("ok={0} size={1}x{2} nonmagenta={3}/{4} bright={5} dark={6} mean={7}",
                ok, bmp.Width, bmp.Height, nonMagenta, samples, bright, dark, samples > 0 ? sum / samples : 0);
        }
    }
}
'@
function Log([string]$m) { Add-Content -LiteralPath $LogPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }
Set-Content -LiteralPath $LogPath -Value 'minthumb' -Encoding UTF8
if ([string]::IsNullOrWhiteSpace($Exe)) { $Exe = "$(Split-Path -Parent $PSScriptRoot)\target\release\win-files.exe" }
$exe = (Resolve-Path -LiteralPath $Exe).Path
$outDir = Join-Path (Split-Path -Parent $LogPath) 'minthumb'
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_THEME = 'dark'
if ([string]::IsNullOrWhiteSpace($ArgList)) { $proc = Start-Process -FilePath $exe -PassThru } else { $proc = Start-Process -FilePath $exe -ArgumentList $ArgList -PassThru }
try {
    $win = $null
    $deadline = [DateTime]::UtcNow.AddMilliseconds(12000)
    while ([DateTime]::UtcNow -lt $deadline -and $null -eq $win) {
        $win = [MinThumbProbe]::FindByPid($proc.Id, 500, 400)
        if ($null -eq $win) { Start-Sleep -Milliseconds 150 }
    }
    if ($null -eq $win) {
        $state = if ($proc.HasExited) { "exited:" + $proc.ExitCode } else { "running" }
        Log "PROC_STATE=$state"
        throw 'taskmgr window missing'
    }
    Log "WINDOW=$win"
    Start-Sleep -Milliseconds 1800
    $w = [MinThumbProbe]::Describe($win.Hwnd)
    $nw = $w.Right - $w.Left; $nh = $w.Bottom - $w.Top
    $p1 = Join-Path $outDir 'normal-pw2.png'
    Log "NORMAL $( [MinThumbProbe]::CaptureStats($win.Hwnd, $nw, $nh, $p1, 2) )"
    [void][MinThumbProbe]::ShowWindow($win.Hwnd, 6)
    Start-Sleep -Milliseconds 1500
    $m = [MinThumbProbe]::Describe($win.Hwnd)
    Log "MINIMIZED=$m"
    $p2 = Join-Path $outDir 'minimized-pw2.png'
    Log "MIN_PW2 $( [MinThumbProbe]::CaptureStats($win.Hwnd, $nw, $nh, $p2, 2) )"
    $p3 = Join-Path $outDir 'minimized-pw0.png'
    Log "MIN_PW0 $( [MinThumbProbe]::CaptureStats($win.Hwnd, $nw, $nh, $p3, 0) )"
    $p4 = Join-Path $outDir 'minimized-pw1.png'
    Log "MIN_PW1 $( [MinThumbProbe]::CaptureStats($win.Hwnd, $nw, $nh, $p4, 1) )"
    Log 'RESULT_MINTHUMB_DONE=True'
} catch {
    Log "ERROR=$($_.Exception.Message)"
} finally {
    if ($proc -and -not $proc.HasExited) { Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue }
}
