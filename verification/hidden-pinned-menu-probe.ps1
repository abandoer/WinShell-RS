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
public static class PinProbe {
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
    delegate bool EnumProc(IntPtr h, IntPtr lp);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr lp);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    public class Info { public IntPtr Hwnd; public int Pid; public string Class = ""; public string Title = ""; public int X, Y, W, H; public bool Visible;
        public override string ToString() { return string.Format("hwnd={0} pid={1} class={2} title=\"{3}\" rect={4},{5},{6},{7} vis={8}", Hwnd, Pid, Class, Title, X, Y, W, H, Visible); } }
    public static Info Describe(IntPtr h) {
        var cls = new StringBuilder(128); GetClassNameW(h, cls, 128);
        var title = new StringBuilder(512); GetWindowTextW(h, title, 512);
        RECT r; GetWindowRect(h, out r); uint pid; GetWindowThreadProcessId(h, out pid);
        return new Info { Hwnd = h, Pid = (int)pid, Class = cls.ToString(), Title = title.ToString(), X = r.L, Y = r.T, W = r.R - r.L, H = r.B - r.T, Visible = IsWindowVisible(h) };
    }
    public static Info[] List() { var list = new List<Info>(); EnumWindows((h, lp) => { list.Add(Describe(h)); return true; }, IntPtr.Zero); return list.ToArray(); }
    public static bool Capture(IntPtr h, string path) {
        Info w = Describe(h); int width = Math.Max(1, w.W), height = Math.Max(1, w.H);
        using (var bmp = new Bitmap(width, height, PixelFormat.Format32bppArgb)) using (var g = Graphics.FromImage(bmp)) {
            IntPtr hdc = g.GetHdc(); bool ok = PrintWindow(h, hdc, 2); g.ReleaseHdc(hdc);
            if (!ok) return false; bmp.Save(path, ImageFormat.Png);
        } return true;
    }
    static IntPtr LP(int x, int y) { return (IntPtr)((x & 0xffff) | ((y & 0xffff) << 16)); }
    public static void Click(IntPtr h, int x, int y, bool right) {
        IntPtr lp = LP(x, y); PostMessageW(h, 0x0200u, IntPtr.Zero, lp); System.Threading.Thread.Sleep(30);
        PostMessageW(h, right ? 0x0204u : 0x0201u, right ? (IntPtr)2 : (IntPtr)1, lp); System.Threading.Thread.Sleep(50);
        PostMessageW(h, right ? 0x0205u : 0x0202u, IntPtr.Zero, lp);
    }
}
'@
$out = "$(Split-Path -Parent $PSScriptRoot)\target\align-audit"
Set-Content -LiteralPath $LogPath -Value 'pinned-menu-probe' -Encoding UTF8
function Log([string]$m) { Add-Content -LiteralPath $LogPath -Value $m -Encoding UTF8 }
$root = "$(Split-Path -Parent $PSScriptRoot)\verification\align-fixture"
$pinnedDir = Join-Path $root 'pinned-real'
if (Test-Path -LiteralPath $pinnedDir) { Remove-Item -LiteralPath $pinnedDir -Recurse -Force }
New-Item -ItemType Directory -Force -Path $pinnedDir | Out-Null
$realPinned = Join-Path $env:APPDATA 'Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar'
Copy-Item -Path (Join-Path $realPinned '*.lnk') -Destination $pinnedDir -Force
$taskbarLog = Join-Path $root 'taskbar.log'
Set-Content -LiteralPath $taskbarLog -Value 'taskbar-log' -Encoding UTF8
$env:WIN_SHELL_DESKTOP_DIRS = Join-Path $root 'Desktop'
$env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $root 'desktop-pos.tsv'
$env:WIN_SHELL_TRAY_LOG = Join-Path $root 'tray.log'
$env:WIN_SHELL_DESKTOP_LOG = Join-Path $root 'desktop.log'
$env:WIN_SHELL_TASKBAR_LOG = $taskbarLog
$env:WIN_SHELL_PINNED_DIR = $pinnedDir
$env:WIN_SHELL_PIN_ORDER_FILE = Join-Path $root 'pin-order.txt'
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'
$hostProc = $null
try {
    $hostProc = Start-Process -FilePath "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe" -ArgumentList '--dry-run-open' -WorkingDirectory (Split-Path -Parent $PSScriptRoot) -PassThru
    Start-Sleep -Milliseconds 3000
    $taskbar = @([PinProbe]::List() | Where-Object { $_.Pid -eq $hostProc.Id -and $_.Title -like 'WinShellTaskbar*' -and $_.Visible } | Select-Object -First 1)
    if (-not $taskbar) { throw 'taskbar missing' }
    Log "TASKBAR=$($taskbar.ToString())"
    [void][PinProbe]::Capture($taskbar.Hwnd, (Join-Path $out 'pinned-before-menu.png'))
    # Optional: open and dismiss the Win+X native menu first (mirrors hidden-blackfix-test order).
    if ($env:PINPROBE_WINX_FIRST -eq '1') {
        [PinProbe]::Click($taskbar.Hwnd, 862, 24, $true)
        Start-Sleep -Milliseconds 700
        $wx = @([PinProbe]::List() | Where-Object { $_.Class -eq '#32768' } | Select-Object -First 1)
        Log "WINX_MENU=$($wx -join '')"
        if ($wx) {
            [void][PinProbe]::PostMessageW($wx[0].Hwnd, 0x0100, [IntPtr]0x1B, [IntPtr]::Zero)
            [void][PinProbe]::PostMessageW($wx[0].Hwnd, 0x0101, [IntPtr]0x1B, [IntPtr]::Zero)
            Start-Sleep -Milliseconds 500
        }
        Log ('AFTER_WINX=' + ((Get-Content -LiteralPath $taskbarLog -Tail 4) -join ' | '))
    }
    # File Explorer is the first pinned app; compute its centre from the captured strip.
    $clientW = 1920; $total = 6 * 40 + 5 * 4; $left = ($clientW - $total) / 2; $explorerX = [int]($left + 3 * 44 + 20)
    Log "EXPLORER_X=$explorerX"
    [PinProbe]::Click($taskbar.Hwnd, $explorerX, 24, $true)
    Start-Sleep -Milliseconds 900
    $all = @([PinProbe]::List() | Where-Object { $_.Class -eq '#32768' -or $_.Visible })
    Log ("WINDOWS=" + (($all | Where-Object { $_.Pid -eq $hostProc.Id -or $_.Class -eq '#32768' } | ForEach-Object { $_.ToString() }) -join ' | '))
    $menu = @([PinProbe]::List() | Where-Object { $_.Class -eq '#32768' } | Select-Object -First 1)
    if ($menu) {
        $ok = [PinProbe]::Capture($menu.Hwnd, (Join-Path $out 'pinned-menu.png'))
        Log "CAPTURE_MENU=$ok $($menu.ToString())"
    } else { Log 'MENU_NOT_FOUND' }
    Log ('TAIL=' + ((Get-Content -LiteralPath $taskbarLog -Tail 5) -join ' | '))
} catch {
    Log "ERROR=$($_.Exception.Message)"
} finally {
    if ($hostProc -and -not $hostProc.HasExited) { Stop-Process -Id $hostProc.Id -Force -ErrorAction SilentlyContinue }
}
Write-Output 'PIN_PROBE_DONE'