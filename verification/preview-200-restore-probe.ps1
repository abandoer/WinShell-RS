param([Parameter(Mandatory = $true)][string]$LogPath, [string]$Exe = '')
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies 'System.Drawing.dll' -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;

public class RestoreProbe {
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
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool GetWindowPlacement(IntPtr h, ref WINDOWPLACEMENT wp);
    [DllImport("user32.dll")] public static extern bool SetWindowPlacement(IntPtr h, ref WINDOWPLACEMENT wp);
    [DllImport("user32.dll")] public static extern bool RedrawWindow(IntPtr h, IntPtr rect, IntPtr rgn, uint flags);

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
            return string.Format("nonmagenta={0}/{1} mean={2}", nonMagenta, samples, samples > 0 ? sum / samples : 0);
        }
    }
}
'@
function Log([string]$m) { Add-Content -LiteralPath $LogPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }
Set-Content -LiteralPath $LogPath -Value 'restore' -Encoding UTF8
if ([string]::IsNullOrWhiteSpace($Exe)) { $Exe = "$(Split-Path -Parent $PSScriptRoot)\target\release\win-files.exe" }
$exe = (Resolve-Path -LiteralPath $Exe).Path
$env:WIN_SHELL_SURFACE = 'solid'; $env:WIN_SHELL_THEME = 'dark'
$proc = Start-Process -FilePath $exe -PassThru
try {
    $hwnd = [IntPtr]::Zero
    $deadline = [DateTime]::UtcNow.AddMilliseconds(12000)
    while ([DateTime]::UtcNow -lt $deadline -and $hwnd -eq [IntPtr]::Zero) { $hwnd = [RestoreProbe]::FindByPid($proc.Id, 500, 400); if ($hwnd -eq [IntPtr]::Zero) { Start-Sleep -Milliseconds 150 } }
    if ($hwnd -eq [IntPtr]::Zero) { throw 'window missing' }
    Start-Sleep -Milliseconds 1000
    $w = New-Object RestoreProbe+RECT; [void][RestoreProbe]::GetWindowRect($hwnd, [ref]$w)
    $nw = $w.Right - $w.Left; $nh = $w.Bottom - $w.Top
    Log "NORMAL $( [RestoreProbe]::CaptureStats($hwnd, $nw, $nh, 2) )"
    [void][RestoreProbe]::ShowWindow($hwnd, 6); Start-Sleep -Milliseconds 400
    $wp = New-Object RestoreProbe+WINDOWPLACEMENT; $wp.length = [Runtime.InteropServices.Marshal]::SizeOf([type][RestoreProbe+WINDOWPLACEMENT]); [void][RestoreProbe]::GetWindowPlacement($hwnd, [ref]$wp)
    Log "MINIMIZED iconic=$([RestoreProbe]::IsIconic($hwnd)) vis=$([RestoreProbe]::IsWindowVisible($hwnd))"
    # Variant A: standard ShowWindow(SW_RESTORE)
    $r = [RestoreProbe]::ShowWindow($hwnd, 9); Start-Sleep -Milliseconds 500
    $w2 = New-Object RestoreProbe+RECT; [void][RestoreProbe]::GetWindowRect($hwnd, [ref]$w2)
    Log "A_SHOWRESTORE ret=$r iconic=$([RestoreProbe]::IsIconic($hwnd)) vis=$([RestoreProbe]::IsWindowVisible($hwnd)) rect=$($w2.Left),$($w2.Top),$($w2.Right),$($w2.Bottom) $( [RestoreProbe]::CaptureStats($hwnd, $nw, $nh, 2) )"
    [void][RestoreProbe]::ShowWindow($hwnd, 6); Start-Sleep -Milliseconds 300
    # Variant B: SetWindowPlacement showCmd=SW_SHOWNORMAL (1)
    $t = New-Object RestoreProbe+WINDOWPLACEMENT; $t.length = $wp.length; $t.flags = 0; $t.showCmd = 1; $t.rcNormalPosition = $wp.rcNormalPosition
    $r = [RestoreProbe]::SetWindowPlacement($hwnd, [ref]$t); Start-Sleep -Milliseconds 500
    Log "B_PLACE_NORMAL ret=$r iconic=$([RestoreProbe]::IsIconic($hwnd)) vis=$([RestoreProbe]::IsWindowVisible($hwnd)) $( [RestoreProbe]::CaptureStats($hwnd, $nw, $nh, 2) )"
    [void][RestoreProbe]::ShowWindow($hwnd, 6); Start-Sleep -Milliseconds 300
    # Variant C: restore then SetForeground + Redraw
    [void][RestoreProbe]::SetWindowPlacement($hwnd, [ref]$t); [void][RestoreProbe]::SetForegroundWindow($hwnd); [void][RestoreProbe]::RedrawWindow($hwnd, [IntPtr]::Zero, [IntPtr]::Zero, 0x0085); Start-Sleep -Milliseconds 500
    Log "C_FG_REDRAW iconic=$([RestoreProbe]::IsIconic($hwnd)) vis=$([RestoreProbe]::IsWindowVisible($hwnd)) $( [RestoreProbe]::CaptureStats($hwnd, $nw, $nh, 2) )"
    # Variant D: PrintWindow flags 0 / 1 after restore
    Log "D_PW0 $( [RestoreProbe]::CaptureStats($hwnd, $nw, $nh, 0) )"
    Log 'RESULT_RESTORE_DONE=True'
} catch { Log "ERROR=$($_.Exception.Message)" } finally { if ($proc -and -not $proc.HasExited) { Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue } }