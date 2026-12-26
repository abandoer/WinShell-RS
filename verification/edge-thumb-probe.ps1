param(
    [Parameter(Mandatory = $true)][string]$WorkDir,
    [string]$EdgeExe = 'C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe'
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
Add-Type -ReferencedAssemblies 'System.dll','System.Drawing.dll','System.Windows.Forms.dll' -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public class EdgeThumbProbe {
    public class Info {
        public IntPtr Hwnd;
        public string Title = "";
        public string Class = "";
        public int Pid, Left, Top, Right, Bottom, W, H;
        public bool Visible, Iconic;
        public override string ToString() {
            return string.Format("hwnd={0} title=\"{1}\" class={2} rect={3},{4},{5},{6} size={7}x{8} vis={9} iconic={10}",
                Hwnd, Title, Class, Left, Top, Right, Bottom, W, H, Visible, Iconic);
        }
    }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct STARTUPINFO {
        public int cb; public IntPtr lpReserved; public string lpDesktop; public string lpTitle;
        public int dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute;
        public int dwFlags; public short wShowWindow, cbReserved2; public IntPtr lpReserved2;
        public IntPtr hStdInput, hStdOutput, hStdError;
    }
    [StructLayout(LayoutKind.Sequential)] public struct PROCESS_INFORMATION { public IntPtr hProcess, hThread; public int dwProcessId, dwThreadId; }
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    public struct DWM_THUMBNAIL_PROPERTIES {
        public uint dwFlags;
        public RECT rcDestination;
        public RECT rcSource;
        public byte opacity;
        [MarshalAs(UnmanagedType.Bool)] public bool fVisible;
        [MarshalAs(UnmanagedType.Bool)] public bool fSourceClientAreaOnly;
    }
    delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern IntPtr CreateDesktopW(string name, IntPtr device, IntPtr devmode, int flags, uint access, IntPtr sa);
    [DllImport("user32.dll")] public static extern bool CloseDesktop(IntPtr h);
    [DllImport("user32.dll")] public static extern bool SwitchDesktop(IntPtr h);
    [DllImport("user32.dll", SetLastError = true)] public static extern IntPtr OpenInputDesktop(uint flags, bool inherit, uint access);
    [DllImport("user32.dll", SetLastError = true)] static extern bool EnumDesktopWindows(IntPtr desk, EnumProc cb, IntPtr lp);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int hgt, bool repaint);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
    [DllImport("dwmapi.dll")] public static extern int DwmRegisterThumbnail(IntPtr hwndDestination, IntPtr hwndSource, out IntPtr phThumbnailId);
    [DllImport("dwmapi.dll")] public static extern int DwmUnregisterThumbnail(IntPtr hThumbnailId);
    [DllImport("dwmapi.dll")] public static extern int DwmUpdateThumbnailProperties(IntPtr hThumbnailId, ref DWM_THUMBNAIL_PROPERTIES props);

    public static Info Describe(IntPtr h) {
        var t = new StringBuilder(512); GetWindowTextW(h, t, 512);
        var c = new StringBuilder(256); GetClassNameW(h, c, 256);
        RECT r; GetWindowRect(h, out r);
        uint pid; GetWindowThreadProcessId(h, out pid);
        return new Info { Hwnd = h, Title = t.ToString(), Class = c.ToString(), Pid = (int)pid,
            Left = r.Left, Top = r.Top, Right = r.Right, Bottom = r.Bottom,
            W = r.Right - r.Left, H = r.Bottom - r.Top,
            Visible = IsWindowVisible(h), Iconic = IsIconic(h) };
    }
    public static List<Info> Windows(IntPtr desk) {
        var list = new List<Info>();
        EnumDesktopWindows(desk, (h, lp) => { list.Add(Describe(h)); return true; }, IntPtr.Zero);
        return list;
    }
    public static object[] StartHidden(string exe, string argsLine, string cwd, string desktopName) {
        string cmd = "\"" + exe + "\" " + argsLine;
        STARTUPINFO si = new STARTUPINFO();
        si.cb = Marshal.SizeOf(typeof(STARTUPINFO));
        si.lpDesktop = "WinSta0\\" + desktopName;
        PROCESS_INFORMATION pi;
        bool ok = CreateProcessW(exe, new StringBuilder(cmd), IntPtr.Zero, IntPtr.Zero, false, 0, IntPtr.Zero, cwd, ref si, out pi);
        if (!ok) throw new Exception("CreateProcessW failed");
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
        return new object[] { pi.dwProcessId };
    }
    public static bool CaptureWindow(IntPtr hwnd, string path, uint flags) {
        RECT r; GetWindowRect(hwnd, out r);
        int w = Math.Max(1, r.Right - r.Left), h = Math.Max(1, r.Bottom - r.Top);
        using (var bmp = new Bitmap(w, h, PixelFormat.Format32bppArgb)) {
            using (var g = Graphics.FromImage(bmp)) {
                IntPtr hdc = g.GetHdc();
                bool ok = PrintWindow(hwnd, hdc, flags);
                g.ReleaseHdc(hdc);
                if (!ok) return false;
            }
            bmp.Save(path, ImageFormat.Png);
        }
        return true;
    }
    public static bool CaptureScreenRect(int x, int y, int w, int h, string path) {
        using (var bmp = new Bitmap(w, h, PixelFormat.Format32bppArgb))
        using (var g = Graphics.FromImage(bmp)) {
            g.CopyFromScreen(x, y, 0, 0, new Size(w, h), CopyPixelOperation.SourceCopy);
            bmp.Save(path, ImageFormat.Png);
        }
        return true;
    }
    public static int[] Stats(string path) {
        using (var bmp = new Bitmap(path)) {
            int nonBlack = 0, unique = 0;
            var seen = new Dictionary<int, int>();
            for (int y = 0; y < bmp.Height; y += 3) {
                for (int x = 0; x < bmp.Width; x += 3) {
                    Color p = bmp.GetPixel(x, y);
                    if (p.R + p.G + p.B > 30) nonBlack++;
                    int key = (p.R >> 4) | ((p.G >> 4) << 4) | ((p.B >> 4) << 8);
                    if (!seen.ContainsKey(key)) { seen[key] = 0; unique++; }
                    seen[key]++;
                }
            }
            int maxBucket = 0; foreach (var kv in seen) if (kv.Value > maxBucket) maxBucket = kv.Value;
            return new int[] { bmp.Width, bmp.Height, nonBlack, unique, maxBucket };
        }
    }
}
'@

function Log([string]$m) { Add-Content -LiteralPath (Join-Path $WorkDir 'probe.log') -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }
function WaitFor([scriptblock]$cond, [int]$timeoutMs = 8000, [int]$stepMs = 100) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($timeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) { if (& $cond) { return $true }; Start-Sleep -Milliseconds $stepMs }
    return $false
}

New-Item -ItemType Directory -Force -Path $WorkDir | Out-Null
$html = @'
<!doctype html><html><head><meta charset="utf-8"><title>WinShell Edge Probe</title>
<style>
body{margin:0;font-family:Segoe UI,Arial;background:#f4f6fb;color:#14213d}
header{height:86px;background:#0b5fff;color:#fff;font-size:30px;font-weight:700;display:flex;align-items:center;padding:0 32px}
.grid{display:grid;grid-template-columns:repeat(4,1fr);gap:18px;padding:26px}
.card{height:150px;border-radius:16px;padding:18px;color:#fff;font:700 26px Segoe UI}
.red{background:#e63946}.green{background:#2a9d8f}.orange{background:#f4a261}.purple{background:#7b2cbf}
p{font-size:22px;padding:0 30px;line-height:1.5}
</style></head><body><header>WinShell Edge Probe — Full Page</header>
<div class="grid"><div class="card red">ONE 红色</div><div class="card green">TWO 绿色</div><div class="card orange">THREE 橙色</div><div class="card purple">FOUR 紫色</div></div>
<p id="line">This page verifies that a minimized Microsoft Edge window still produces a complete scaled thumbnail.</p>
</body></html>
'@
$htmlPath = Join-Path $WorkDir 'probe.html'
Set-Content -LiteralPath $htmlPath -Value $html -Encoding UTF8
$profile = Join-Path $WorkDir 'edge-profile'
$url = 'file:///' + ($htmlPath -replace '\\','/')

$desktopName = 'WinShellEdgeThumb-' + [Guid]::NewGuid().ToString('N').Substring(0,8)
$desk = [EdgeThumbProbe]::CreateDesktopW($desktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
$origDesk = [EdgeThumbProbe]::OpenInputDesktop(0, $false, 0x000F01FF)
if ($desk -eq [IntPtr]::Zero -or $origDesk -eq [IntPtr]::Zero) { throw 'desktop create/open failed' }
if (-not [EdgeThumbProbe]::SwitchDesktop($desk)) { throw 'SwitchDesktop failed' }
Start-Sleep -Milliseconds 400
$edgePid = 0; $form = $null; $thumb = [IntPtr]::Zero
try {
    Log "DESKTOP=$desktopName"
    $args = "--user-data-dir=`"$profile`" --no-first-run --no-default-browser-check --disable-features=msEdgeFirstRunExperience,msEdgeSidebarV2 --disable-sync --window-size=1100,760 --window-position=140,80 --new-window `"$url`""
    $r = [EdgeThumbProbe]::StartHidden($EdgeExe, $args, $WorkDir, $desktopName)
    $edgePid = [int]$r[0]
    Log "EDGE_LAUNCH pid=$edgePid url=$url"
    $edgeWin = $null
    $found = WaitFor {
        $script:candidates = [EdgeThumbProbe]::Windows($desk) | Where-Object { $_.Visible -and $_.Class -eq 'Chrome_WidgetWin_1' -and $_.W -gt 500 -and $_.H -gt 300 }
        if ($script:candidates.Count -gt 0) { $script:edgeWin = $script:candidates[0]; return $true }
        return $false
    } 25000 250
    Log "EDGE_WINDOW_FOUND=$found window=$($script:edgeWin)"
    if (-not $found) { throw 'Edge window not found' }
    $hwnd = $script:edgeWin.Hwnd
    [void][EdgeThumbProbe]::ShowWindow($hwnd, 9)
    [void][EdgeThumbProbe]::MoveWindow($hwnd, 120, 70, 1100, 760, $true)
    Start-Sleep -Milliseconds 2500
    Log "LIVE window=$([EdgeThumbProbe]::Describe($hwnd))"
    $live = Join-Path $WorkDir '01-live.png'
    $ok = [EdgeThumbProbe]::CaptureWindow($hwnd, $live, 2)
    Log "LIVE_CAPTURE ok=$ok stats=$(([EdgeThumbProbe]::Stats($live)) -join ',')"

    # Minimize and try direct PrintWindow without restoring.
    [void][EdgeThumbProbe]::ShowWindow($hwnd, 6)
    Start-Sleep -Milliseconds 700
    Log "MINIMIZED window=$([EdgeThumbProbe]::Describe($hwnd))"
    $minPw2 = Join-Path $WorkDir '02-minimized-direct-pw2.png'
    $ok2 = [EdgeThumbProbe]::CaptureWindow($hwnd, $minPw2, 2)
    Log "DIRECT_PW2 ok=$ok2 stats=$(([EdgeThumbProbe]::Stats($minPw2)) -join ',')"
    $minPw0 = Join-Path $WorkDir '03-minimized-direct-pw0.png'
    $ok0 = [EdgeThumbProbe]::CaptureWindow($hwnd, $minPw0, 0)
    Log "DIRECT_PW0 ok=$ok0 stats=$(([EdgeThumbProbe]::Stats($minPw0)) -join ',')"

    # Show a destination form and register a DWM thumbnail of the minimized Edge window.
    Add-Type -AssemblyName System.Windows.Forms
    $form = New-Object System.Windows.Forms.Form
    $form.Text = 'EdgeThumbDest'
    $form.StartPosition = 'Manual'
    $form.Location = New-Object System.Drawing.Point(260, 220)
    $form.ClientSize = New-Object System.Drawing.Size(640, 420)
    $form.BackColor = [System.Drawing.Color]::FromArgb(16, 20, 28)
    $form.TopMost = $true
    $form.Show()
    [System.Windows.Forms.Application]::DoEvents()
    $hr = [EdgeThumbProbe]::DwmRegisterThumbnail($form.Handle, $hwnd, [ref]$thumb)
    Log "DWM_REGISTER hr=$hr thumb=$thumb dest=$($form.Handle)"
    if ($hr -eq 0 -and $thumb -ne [IntPtr]::Zero) {
        $props = New-Object EdgeThumbProbe+DWM_THUMBNAIL_PROPERTIES
        $props.dwFlags = 0x1 -bor 0x4 -bor 0x8 -bor 0x10
        $props.rcDestination = New-Object EdgeThumbProbe+RECT
        $props.rcDestination.Left = 20; $props.rcDestination.Top = 20; $props.rcDestination.Right = 620; $props.rcDestination.Bottom = 420
        $props.opacity = 255
        $props.fVisible = $true
        $props.fSourceClientAreaOnly = $false
        $uhr = [EdgeThumbProbe]::DwmUpdateThumbnailProperties($thumb, [ref]$props)
        Log "DWM_UPDATE hr=$uhr"
        Start-Sleep -Milliseconds 900
        [System.Windows.Forms.Application]::DoEvents()
        try {
            $screenShot = Join-Path $WorkDir '04-dwm-minimized-screen.png'
            [void][EdgeThumbProbe]::CaptureScreenRect(240, 195, 680, 460, $screenShot)
            Log "DWM_SCREEN_SHOT stats=$(([EdgeThumbProbe]::Stats($screenShot)) -join ',')"
        } catch { Log "DWM_SCREEN_SHOT_ERR $($_.Exception.Message)" }
        $pwShot = Join-Path $WorkDir '05-dwm-minimized-pw2.png'
        $pwr = [EdgeThumbProbe]::CaptureWindow($form.Handle, $pwShot, 2)
        Log "DWM_PW2 ok=$pwr stats=$(([EdgeThumbProbe]::Stats($pwShot)) -join ',')"
        $pwShot0 = Join-Path $WorkDir '05-dwm-minimized-pw0.png'
        $pwr0 = [EdgeThumbProbe]::CaptureWindow($form.Handle, $pwShot0, 0)
        Log "DWM_PW0 ok=$pwr0 stats=$(([EdgeThumbProbe]::Stats($pwShot0)) -join ',')"
    }

    # Restore Edge and verify its real (restored) rect still intact.
    [void][EdgeThumbProbe]::ShowWindow($hwnd, 9)
    Start-Sleep -Milliseconds 900
    Log "RESTORED window=$([EdgeThumbProbe]::Describe($hwnd))"
    $restored = Join-Path $WorkDir '06-restored.png'
    $okr = [EdgeThumbProbe]::CaptureWindow($hwnd, $restored, 2)
    Log "RESTORED_CAPTURE ok=$okr stats=$(([EdgeThumbProbe]::Stats($restored)) -join ',')"
}
catch { Log "ERROR $($_.Exception.Message)" }
finally {
    if ($thumb -ne [IntPtr]::Zero) { try { [void][EdgeThumbProbe]::DwmUnregisterThumbnail($thumb) } catch {} }
    if ($form) { try { $form.Close(); $form.Dispose() } catch {} }
    if ($edgePid -gt 0) { & taskkill.exe /F /T /PID $edgePid *> $null }
    Start-Sleep -Milliseconds 300
    [void][EdgeThumbProbe]::SwitchDesktop($origDesk)
    Start-Sleep -Milliseconds 300
    [void][EdgeThumbProbe]::CloseDesktop($desk)
    [void][EdgeThumbProbe]::CloseDesktop($origDesk)
}