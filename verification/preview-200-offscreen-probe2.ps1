param([Parameter(Mandatory = $true)][string]$LogPath, [string]$Exe = '')
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies 'System.Drawing.dll' -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;

public class OffscreenProbe2 {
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
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll")] public static extern int GetSystemMetrics(int index);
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
        var wp = new WINDOWPLACEMENT(); wp.length = Marshal.SizeOf(typeof(WINDOWPLACEMENT));
        wp.flags = 0; wp.showCmd = showCmd;
        wp.rcNormalPosition = new RECT { Left = x, Top = y, Right = x + w, Bottom = y + h };
        return wp;
    }
    public static string Describe(IntPtr h) {
        RECT r; GetWindowRect(h, out r);
        return string.Format("rect=({0},{1},{2},{3}) vis={4} iconic={5}", r.Left, r.Top, r.Right, r.Bottom, IsWindowVisible(h), IsIconic(h));
    }
    public static string CaptureStats(IntPtr hwnd, int width, int height, uint flags) {
        using (var bmp = new Bitmap(Math.Max(1, width), Math.Max(1, height), PixelFormat.Format32bppArgb)) {
            bool ok;
            using (var g = Graphics.FromImage(bmp)) {
                g.Clear(Color.Magenta);
                IntPtr hdc = g.GetHdc(); ok = PrintWindow(hwnd, hdc, flags); g.ReleaseHdc(hdc);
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
Set-Content -LiteralPath $LogPath -Value 'offscreen2' -Encoding UTF8
if ([string]::IsNullOrWhiteSpace($Exe)) { $Exe = "$(Split-Path -Parent $PSScriptRoot)\target\release\win-files.exe" }
$exe = (Resolve-Path -LiteralPath $Exe).Path
$env:WIN_SHELL_SURFACE = 'solid'; $env:WIN_SHELL_THEME = 'dark'
$proc = Start-Process -FilePath $exe -PassThru
try {
    $hwnd = [IntPtr]::Zero
    $deadline = [DateTime]::UtcNow.AddMilliseconds(12000)
    while ([DateTime]::UtcNow -lt $deadline -and $hwnd -eq [IntPtr]::Zero) { $hwnd = [OffscreenProbe2]::FindByPid($proc.Id, 500, 400); if ($hwnd -eq [IntPtr]::Zero) { Start-Sleep -Milliseconds 150 } }
    if ($hwnd -eq [IntPtr]::Zero) { throw 'window missing' }
    Start-Sleep -Milliseconds 900
    $fg0 = [OffscreenProbe2]::GetForegroundWindow()
    [void][OffscreenProbe2]::ShowWindow($hwnd, 6); Start-Sleep -Milliseconds 300
    $orig = [OffscreenProbe2]::Placement($hwnd)
    $nw = $orig.rcNormalPosition.Right - $orig.rcNormalPosition.Left
    $nh = $orig.rcNormalPosition.Bottom - $orig.rcNormalPosition.Top
    $vx = [OffscreenProbe2]::GetSystemMetrics(76); $vy = [OffscreenProbe2]::GetSystemMetrics(77)
    $ox = $vx - $nw - 600; $oy = $vy - $nh - 600
    Log "ORIG normal=($($orig.rcNormalPosition.Left),$($orig.rcNormalPosition.Top),$($orig.rcNormalPosition.Right),$($orig.rcNormalPosition.Bottom)) off=($ox,$oy,$nw,$nh)"
    # A: while still minimized, SetWindowPos offscreen, then ShowWindow(SW_SHOWNOACTIVATE=4)
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $a1 = [OffscreenProbe2]::SetWindowPos($hwnd, [IntPtr]::Zero, $ox, $oy, $nw, $nh, 0x0014) # NOZORDER|NOACTIVATE
    Log "A_SWP_MIN ok=$a1 $( [OffscreenProbe2]::Describe($hwnd) )"
    $a2 = [OffscreenProbe2]::ShowWindow($hwnd, 4)
    Log "A_SHOW4 ok=$a2 t=$($sw.ElapsedMilliseconds) $( [OffscreenProbe2]::Describe($hwnd) ) fg_same=$([OffscreenProbe2]::GetForegroundWindow() -eq $fg0)"
    Start-Sleep -Milliseconds 250
    Log "A_AFTER $( [OffscreenProbe2]::Describe($hwnd) ) $( [OffscreenProbe2]::CaptureStats($hwnd, $nw, $nh, 2) )"
    # restore original
    $r = [OffscreenProbe2]::MakePlacement($orig.rcNormalPosition.Left, $orig.rcNormalPosition.Top, $nw, $nh, 7)
    [void][OffscreenProbe2]::SetWindowPlacement($hwnd, [ref]$r); Start-Sleep -Milliseconds 250
    Log "A_RESTORED $( [OffscreenProbe2]::Describe($hwnd) )"
    # B: SetWindowPlacement showCmd=4 (restores to 0,0) then immediately SetWindowPos offscreen
    $sw.Restart()
    $t = [OffscreenProbe2]::MakePlacement($orig.rcNormalPosition.Left, $orig.rcNormalPosition.Top, $nw, $nh, 4)
    $b1 = [OffscreenProbe2]::SetWindowPlacement($hwnd, [ref]$t)
    $b2 = [OffscreenProbe2]::SetWindowPos($hwnd, [IntPtr]::Zero, $ox, $oy, $nw, $nh, 0x0014)
    Log "B_RESTORE_MOVE ok1=$b1 ok2=$b2 t=$($sw.ElapsedMilliseconds) $( [OffscreenProbe2]::Describe($hwnd) ) fg_same=$([OffscreenProbe2]::GetForegroundWindow() -eq $fg0)"
    $firstValid = $null
    for ($i = 0; $i -lt 35; $i++) {
        Start-Sleep -Milliseconds 20
        $s = [OffscreenProbe2]::CaptureStats($hwnd, $nw, $nh, 2)
        if ($i -lt 2 -or $i % 5 -eq 0) { Log "B_T$($sw.ElapsedMilliseconds) $s" }
        if ($s -match 'nonmagenta=(\d+)/(\d+)' -and [int]$Matches[1] -gt ([int]$Matches[2] * 0.5)) { $firstValid = $sw.ElapsedMilliseconds; break }
    }
    Log "B_FIRST_VALID_MS=$firstValid"
    # restore original minimal
    [void][OffscreenProbe2]::SetWindowPlacement($hwnd, [ref]$r); Start-Sleep -Milliseconds 200
    $after = [OffscreenProbe2]::Placement($hwnd)
    Log "B_RESTORED $( [OffscreenProbe2]::Describe($hwnd) ) normal_same=$($after.rcNormalPosition.Left -eq $orig.rcNormalPosition.Left -and $after.rcNormalPosition.Top -eq $orig.rcNormalPosition.Top) fg_same=$([OffscreenProbe2]::GetForegroundWindow() -eq $fg0)"
    Log 'RESULT_OFFSCREEN2_DONE=True'
} catch { Log "ERROR=$($_.Exception.Message)" } finally { if ($proc -and -not $proc.HasExited) { Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue } }
