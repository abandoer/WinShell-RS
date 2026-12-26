param([Parameter(Mandatory = $true)][string]$LogPath, [string]$Exe = '')
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies 'System.Drawing.dll' -TypeDefinition @'
using System;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;

public class OffscreenProbe {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)] public struct WINDOWPLACEMENT {
        public int length; public int flags; public int showCmd;
        public POINT ptMinPosition; public POINT ptMaxPosition; public RECT rcNormalPosition;
    }
    delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr lp);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool GetWindowPlacement(IntPtr h, ref WINDOWPLACEMENT wp);
    [DllImport("user32.dll")] public static extern bool SetWindowPlacement(IntPtr h, ref WINDOWPLACEMENT wp);
    [DllImport("user32.dll")] public static extern int GetSystemMetrics(int index);
    [DllImport("user32.dll")] static extern bool GetWindowTextW(IntPtr h, StringBuilder sb, int max);

    public static IntPtr FindByPid(int pid, int minW, int minH) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((h, lp) => {
            uint p; GetWindowThreadProcessId(h, out p);
            RECT r; GetWindowRect(h, out r);
            if (p == pid && IsWindowVisible(h) && (r.Right - r.Left) >= minW && (r.Bottom - r.Top) >= minH) { found = h; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }
    public static WINDOWPLACEMENT Placement(IntPtr h) {
        var wp = new WINDOWPLACEMENT(); wp.length = Marshal.SizeOf(typeof(WINDOWPLACEMENT));
        GetWindowPlacement(h, ref wp); return wp;
    }
    public static WINDOWPLACEMENT MakePlacement(int x, int y, int w, int h, int showCmd) {
        var wp = new WINDOWPLACEMENT();
        wp.length = Marshal.SizeOf(typeof(WINDOWPLACEMENT));
        wp.flags = 0; wp.showCmd = showCmd;
        wp.rcNormalPosition = new RECT { Left = x, Top = y, Right = x + w, Bottom = y + h };
        return wp;
    }
    public static string DescribePlacement(WINDOWPLACEMENT wp) {
        return string.Format("flags={0} showCmd={1} normal=({2},{3},{4},{5})", wp.flags, wp.showCmd,
            wp.rcNormalPosition.Left, wp.rcNormalPosition.Top, wp.rcNormalPosition.Right, wp.rcNormalPosition.Bottom);
    }
    public static string CaptureStats(IntPtr hwnd, int width, int height, uint flags) {
        using (var bmp = new Bitmap(Math.Max(1, width), Math.Max(1, height), PixelFormat.Format32bppArgb)) {
            bool ok;
            using (var g = Graphics.FromImage(bmp)) {
                g.Clear(Color.Magenta);
                IntPtr hdc = g.GetHdc();
                ok = PrintWindow(hwnd, hdc, flags);
                g.ReleaseHdc(hdc);
            }
            int nonMagenta = 0, samples = 0; long sum = 0;
            for (int y = 0; y < bmp.Height; y += 8)
                for (int x = 0; x < bmp.Width; x += 8) {
                    Color p = bmp.GetPixel(x, y); samples++; sum += (p.R + p.G + p.B) / 3;
                    if (!(p.R > 180 && p.G < 90 && p.B > 180)) nonMagenta++;
                }
            return string.Format("ok={0} nonmagenta={1}/{2} mean={3}", ok, nonMagenta, samples, samples > 0 ? sum / samples : 0);
        }
    }
}
'@
function Log([string]$m) { Add-Content -LiteralPath $LogPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }
Set-Content -LiteralPath $LogPath -Value 'offscreen' -Encoding UTF8
if ([string]::IsNullOrWhiteSpace($Exe)) { $Exe = "$(Split-Path -Parent $PSScriptRoot)\target\release\win-files.exe" }
$exe = (Resolve-Path -LiteralPath $Exe).Path
$env:WIN_SHELL_SURFACE = 'solid'; $env:WIN_SHELL_THEME = 'dark'
$proc = Start-Process -FilePath $exe -PassThru
try {
    $hwnd = [IntPtr]::Zero
    $deadline = [DateTime]::UtcNow.AddMilliseconds(12000)
    while ([DateTime]::UtcNow -lt $deadline -and $hwnd -eq [IntPtr]::Zero) {
        $hwnd = [OffscreenProbe]::FindByPid($proc.Id, 500, 400)
        if ($hwnd -eq [IntPtr]::Zero) { Start-Sleep -Milliseconds 150 }
    }
    if ($hwnd -eq [IntPtr]::Zero) { throw 'window missing' }
    Start-Sleep -Milliseconds 1000
    $fg0 = [OffscreenProbe]::GetForegroundWindow()
    [void][OffscreenProbe]::ShowWindow($hwnd, 6)
    Start-Sleep -Milliseconds 300
    $orig = [OffscreenProbe]::Placement($hwnd)
    Log "ORIG $( [OffscreenProbe]::DescribePlacement($orig) ) iconic=$([OffscreenProbe]::IsIconic($hwnd))"
    $nw = $orig.rcNormalPosition.Right - $orig.rcNormalPosition.Left
    $nh = $orig.rcNormalPosition.Bottom - $orig.rcNormalPosition.Top
    $vx = [OffscreenProbe]::GetSystemMetrics(76) # SM_XVIRTUALSCREEN
    $vy = [OffscreenProbe]::GetSystemMetrics(77) # SM_YVIRTUALSCREEN
    $vw = [OffscreenProbe]::GetSystemMetrics(78); $vh = [OffscreenProbe]::GetSystemMetrics(79)
    $ox = $vx - $nw - 600; $oy = $vy - $nh - 600
    $temp = [OffscreenProbe]::MakePlacement($ox, $oy, $nw, $nh, 4)
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $ok = [OffscreenProbe]::SetWindowPlacement($hwnd, [ref]$temp)
    $wr = New-Object OffscreenProbe+RECT
    [void][OffscreenProbe]::GetWindowRect($hwnd, [ref]$wr)
    Log "SET_TEMP ok=$ok offscreen=($ox,$oy,$($nw)x$nh) actual=($($wr.Left),$($wr.Top),$($wr.Right),$($wr.Bottom)) vis=$([OffscreenProbe]::IsWindowVisible($hwnd)) iconic=$([OffscreenProbe]::IsIconic($hwnd)) fg_same=$([OffscreenProbe]::GetForegroundWindow() -eq $fg0)"
    $firstValid = $null
    for ($i = 0; $i -lt 40; $i++) {
        Start-Sleep -Milliseconds 25
        $s = [OffscreenProbe]::CaptureStats($hwnd, $nw, $nh, 2)
        if ($i -lt 3 -or $i % 4 -eq 0) { Log "T$($sw.ElapsedMilliseconds) $s" }
        if ($s -match 'nonmagenta=(\d+)/(\d+)' -and [int]$Matches[1] -gt ([int]$Matches[2] * 0.5)) { $firstValid = $sw.ElapsedMilliseconds; break }
    }
    Log "FIRST_VALID_MS=$firstValid"
    $orig2 = $orig
    $orig2.showCmd = 7 # SW_SHOWMINNOACTIVE
    $ok2 = [OffscreenProbe]::SetWindowPlacement($hwnd, [ref]$orig2)
    Start-Sleep -Milliseconds 200
    $after = [OffscreenProbe]::Placement($hwnd)
    Log "RESTORE ok=$ok2 after=$( [OffscreenProbe]::DescribePlacement($after) ) iconic=$([OffscreenProbe]::IsIconic($hwnd)) fg_same=$([OffscreenProbe]::GetForegroundWindow() -eq $fg0) normal_same=$($after.rcNormalPosition.Left -eq $orig.rcNormalPosition.Left -and $after.rcNormalPosition.Top -eq $orig.rcNormalPosition.Top -and $after.rcNormalPosition.Right -eq $orig.rcNormalPosition.Right -and $after.rcNormalPosition.Bottom -eq $orig.rcNormalPosition.Bottom)"
    Log 'RESULT_OFFSCREEN_DONE=True'
} catch {
    Log "ERROR=$($_.Exception.Message)"
} finally {
    if ($proc -and -not $proc.HasExited) { Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue }
}