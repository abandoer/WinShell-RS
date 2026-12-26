param(
    [Parameter(Mandatory = $true)][string]$WorkDir,
    [string]$HostExe = '',
    [string]$EdgeExe = 'C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe',
    [switch]$Inner
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies 'System.dll','System.Drawing.dll' -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;

public class Thumb209Probe {
    public class WinInfo {
        public IntPtr Hwnd;
        public string Title = "";
        public string Class = "";
        public int Pid, Tid, Left, Top, Right, Bottom, ClientW, ClientH, ExStyle;
        public bool Visible, Iconic;
        public IntPtr Owner;
        public override string ToString() {
            return string.Format("hwnd={0} title=\"{1}\" class={2} pid={3} tid={4} rect={5},{6},{7},{8} client={9}x{10} ex=0x{11:x} owner={12} vis={13} iconic={14}",
                Hwnd, Title, Class, Pid, Tid, Left, Top, Right, Bottom, ClientW, ClientH, ExStyle, Owner, Visible, Iconic);
        }
        public bool NoActivate { get { return (ExStyle & 0x08000000) != 0; } }
        public bool ToolWindow { get { return (ExStyle & 0x00000080) != 0; } }
        public bool TopMost { get { return (ExStyle & 0x00000008) != 0; } }
        public bool Layered { get { return (ExStyle & 0x00080000) != 0; } }
    }
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)] public struct WINDOWPLACEMENT {
        public int length; public int flags; public int showCmd;
        public POINT ptMinPosition; public POINT ptMaxPosition; public RECT rcNormalPosition;
    }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct STARTUPINFO {
        public int cb; public IntPtr lpReserved; public string lpDesktop; public string lpTitle;
        public int dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute;
        public int dwFlags; public short wShowWindow, cbReserved2; public IntPtr lpReserved2;
        public IntPtr hStdInput, hStdOutput, hStdError;
    }
    [StructLayout(LayoutKind.Sequential)] public struct PROCESS_INFORMATION { public IntPtr hProcess, hThread; public int dwProcessId, dwThreadId; }
    delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern IntPtr CreateDesktopW(string name, IntPtr device, IntPtr devmode, int flags, uint access, IntPtr sa);
    [DllImport("user32.dll")] public static extern bool CloseDesktop(IntPtr h);
    [DllImport("user32.dll")] public static extern bool SwitchDesktop(IntPtr h);
    [DllImport("user32.dll", SetLastError = true)] public static extern IntPtr OpenInputDesktop(uint flags, bool inherit, uint access);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr lp);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")] static extern IntPtr GetWindowLongPtr(IntPtr h, int index);
    [DllImport("user32.dll")] static extern IntPtr GetWindow(IntPtr h, uint cmd);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool GetWindowPlacement(IntPtr h, ref WINDOWPLACEMENT wp);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int hgt, bool repaint);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("gdi32.dll")] static extern IntPtr CreateRectRgn(int l, int t, int r, int b);
    [DllImport("user32.dll")] static extern int GetWindowRgn(IntPtr h, IntPtr hrgn);
    [DllImport("gdi32.dll")] static extern bool DeleteObject(IntPtr obj);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);

    public static WinInfo Describe(IntPtr h) {
        var t = new StringBuilder(512); GetWindowTextW(h, t, 512);
        var c = new StringBuilder(256); GetClassNameW(h, c, 256);
        RECT r; GetWindowRect(h, out r);
        RECT cr; GetClientRect(h, out cr);
        uint pid; uint tid = GetWindowThreadProcessId(h, out pid);
        long ex = GetWindowLongPtr(h, -20).ToInt64();
        IntPtr owner = GetWindow(h, 4);
        return new WinInfo { Hwnd = h, Title = t.ToString(), Class = c.ToString(), Pid = (int)pid, Tid = (int)tid,
            Left = r.Left, Top = r.Top, Right = r.Right, Bottom = r.Bottom,
            ClientW = cr.Right - cr.Left, ClientH = cr.Bottom - cr.Top, ExStyle = unchecked((int)ex),
            Owner = owner, Visible = IsWindowVisible(h) && IsWindow(h), Iconic = IsIconic(h) };
    }
    public static List<WinInfo> All() {
        var list = new List<WinInfo>();
        EnumWindows((h, lp) => { list.Add(Describe(h)); return true; }, IntPtr.Zero);
        return list;
    }
    public static WinInfo Find(string title) {
        WinInfo found = null;
        EnumWindows((h, lp) => { var w = Describe(h); if (w.Title == title) { found = w; return false; } return true; }, IntPtr.Zero);
        return found;
    }
    public static WinInfo FindContains(string part) {
        WinInfo found = null;
        EnumWindows((h, lp) => { var w = Describe(h); if (w.Title.IndexOf(part, StringComparison.Ordinal) >= 0) { found = w; return false; } return true; }, IntPtr.Zero);
        return found;
    }
    public static WinInfo FindVisibleClass(string cls) {
        WinInfo found = null;
        EnumWindows((h, lp) => { var w = Describe(h); if (w.Visible && w.Class == cls) { found = w; return false; } return true; }, IntPtr.Zero);
        return found;
    }
    public static List<WinInfo> VisibleClass(string cls) {
        var list = new List<WinInfo>();
        EnumWindows((h, lp) => { var w = Describe(h); if (w.Visible && w.Class == cls) list.Add(w); return true; }, IntPtr.Zero);
        return list;
    }
    public static WINDOWPLACEMENT Placement(IntPtr h) {
        var wp = new WINDOWPLACEMENT(); wp.length = Marshal.SizeOf(typeof(WINDOWPLACEMENT));
        GetWindowPlacement(h, ref wp); return wp;
    }
    public static string NormalRect(WINDOWPLACEMENT wp) {
        return string.Format("{0},{1},{2},{3}", wp.rcNormalPosition.Left, wp.rcNormalPosition.Top, wp.rcNormalPosition.Right, wp.rcNormalPosition.Bottom);
    }
    public static int[] ClientOrigin(IntPtr hwnd) {
        POINT p = new POINT(); p.X = 0; p.Y = 0;
        ClientToScreen(hwnd, ref p);
        return new int[] { p.X, p.Y };
    }
    public static int RegionType(IntPtr hwnd) {
        IntPtr rgn = CreateRectRgn(0, 0, 1, 1);
        int kind = GetWindowRgn(hwnd, rgn);
        DeleteObject(rgn);
        return kind;
    }
    public static bool CaptureWindow(IntPtr hwnd, string path, uint flags) {
        WinInfo w = Describe(hwnd);
        int width = Math.Max(1, w.Right - w.Left), height = Math.Max(1, w.Bottom - w.Top);
        using (var bmp = new Bitmap(width, height, PixelFormat.Format32bppArgb)) {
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
    public static int[] DiffBBox(string pathA, string pathB, int minX, int minY, int maxX, int maxY) {
        using (var a = new Bitmap(pathA))
        using (var b = new Bitmap(pathB)) {
            int w = Math.Min(a.Width, b.Width), h = Math.Min(a.Height, b.Height);
            int x0 = Math.Max(0, minX), y0 = Math.Max(0, minY);
            int x1 = Math.Min(w, maxX), y1 = Math.Min(h, maxY);
            int bx0 = int.MaxValue, by0 = int.MaxValue, bx1 = -1, by1 = -1, count = 0;
            for (int y = y0; y < y1; y++) {
                for (int x = x0; x < x1; x++) {
                    Color p = a.GetPixel(x, y), q = b.GetPixel(x, y);
                    int d = Math.Abs(p.R - q.R) + Math.Abs(p.G - q.G) + Math.Abs(p.B - q.B);
                    if (d > 42) {
                        if (x < bx0) bx0 = x; if (x > bx1) bx1 = x;
                        if (y < by0) by0 = y; if (y > by1) by1 = y;
                        count++;
                    }
                }
            }
            return new int[] { bx0, by0, bx1, by1, count };
        }
    }
    public static int[] Stats(string path, int x0, int y0, int x1, int y1) {
        using (var bmp = new Bitmap(path)) {
            int minX = Math.Max(0, x0), minY = Math.Max(0, y0);
            int maxX = Math.Min(bmp.Width, x1), maxY = Math.Min(bmp.Height, y1);
            int bright = 0, nonDark = 0, total = 0;
            var seen = new Dictionary<int, int>();
            for (int y = minY; y < maxY; y++) {
                for (int x = minX; x < maxX; x++) {
                    Color p = bmp.GetPixel(x, y);
                    int sum = p.R + p.G + p.B;
                    total++;
                    if (sum > 330) bright++;
                    if (sum > 45) nonDark++;
                    int key = (p.R >> 4) | ((p.G >> 4) << 4) | ((p.B >> 4) << 8);
                    if (!seen.ContainsKey(key)) seen[key] = 0;
                    seen[key]++;
                }
            }
            int maxBucket = 0; foreach (var kv in seen) if (kv.Value > maxBucket) maxBucket = kv.Value;
            return new int[] { bright, nonDark, total, seen.Count, maxBucket };
        }
    }
    public static int BrightPatch(int x, int y, int w, int h) {
        using (var bmp = new Bitmap(w, h, PixelFormat.Format32bppArgb))
        using (var g = Graphics.FromImage(bmp)) {
            g.CopyFromScreen(x, y, 0, 0, new Size(w, h), CopyPixelOperation.SourceCopy);
            int bright = 0;
            for (int yy = 0; yy < h; yy++)
                for (int xx = 0; xx < w; xx++) {
                    Color p = bmp.GetPixel(xx, yy);
                    if (p.R + p.G + p.B > 330) bright++;
                }
            return bright;
        }
    }
    [StructLayout(LayoutKind.Sequential)] public struct BIHDR {
        public uint biSize; public int biWidth, biHeight; public ushort biPlanes, biBitCount;
        public uint biCompression, biSizeImage; public int biXPelsPerMeter, biYPelsPerMeter;
        public uint biClrUsed, biClrImportant;
    }
    [StructLayout(LayoutKind.Sequential)] public struct BI { public BIHDR h; public uint colors; }
    [DllImport("user32.dll")] static extern IntPtr GetDC(IntPtr h);
    [DllImport("user32.dll")] static extern int ReleaseDC(IntPtr h, IntPtr dc);
    [DllImport("gdi32.dll")] static extern IntPtr CreateCompatibleDC(IntPtr hdc);
    [DllImport("gdi32.dll")] static extern bool DeleteDC(IntPtr hdc);
    [DllImport("gdi32.dll")] static extern IntPtr CreateCompatibleBitmap(IntPtr hdc, int w, int h);
    [DllImport("gdi32.dll")] static extern IntPtr SelectObject(IntPtr hdc, IntPtr obj);
    [DllImport("gdi32.dll")] static extern bool BitBlt(IntPtr dst, int x, int y, int w, int h, IntPtr src, int sx, int sy, uint rop);
    [DllImport("gdi32.dll")] static extern int GetDIBits(IntPtr hdc, IntPtr hbm, uint start, uint cLines, byte[] bits, ref BI bmi, uint usage);
    public static int BrightPatchFast(int x, int y, int w, int h) {
        IntPtr screen = GetDC(IntPtr.Zero);
        IntPtr mem = CreateCompatibleDC(screen);
        IntPtr bmp = CreateCompatibleBitmap(screen, w, h);
        IntPtr old = SelectObject(mem, bmp);
        BitBlt(mem, 0, 0, w, h, screen, x, y, 0x40CC0020u);
        byte[] bits = new byte[w * h * 4];
        BI bi = new BI();
        bi.h.biSize = (uint)Marshal.SizeOf(typeof(BIHDR));
        bi.h.biWidth = w; bi.h.biHeight = -h; bi.h.biPlanes = 1; bi.h.biBitCount = 32; bi.h.biCompression = 0;
        GetDIBits(mem, bmp, 0, (uint)h, bits, ref bi, 0);
        SelectObject(mem, old); DeleteObject(bmp); DeleteDC(mem); ReleaseDC(IntPtr.Zero, screen);
        int bright = 0;
        for (int i = 0; i < bits.Length; i += 4) {
            if (bits[i] + bits[i + 1] + bits[i + 2] > 330) bright++;
        }
        return bright;
    }
    static volatile bool flashRun;
    static System.Threading.Thread flashThread;
    static List<string> flashRows = new List<string>();
    public static void StartFlashSampler(int x, int y, int w, int h) {
        flashRun = true; flashRows.Clear();
        flashThread = new System.Threading.Thread(() => {
            var sw = System.Diagnostics.Stopwatch.StartNew();
            while (flashRun) {
                int b = BrightPatchFast(x, y, w, h);
                flashRows.Add(sw.ElapsedMilliseconds + "=" + b);
                System.Threading.Thread.Sleep(1);
            }
        });
        flashThread.IsBackground = true;
        flashThread.Start();
    }
    public static string StopFlashSampler() {
        flashRun = false;
        var th = flashThread;
        if (th != null) { try { th.Join(1500); } catch {} }
        flashThread = null;
        return string.Join(",", flashRows.ToArray());
    }
    public static void PhysicalClick(int x, int y) {
        SetCursorPos(x, y);
        mouse_event(0x0001u, 7, 0, 0, UIntPtr.Zero);
        System.Threading.Thread.Sleep(20);
        mouse_event(0x0001u, -7, 0, 0, UIntPtr.Zero);
        System.Threading.Thread.Sleep(30);
        mouse_event(0x0002u, 0, 0, 0, UIntPtr.Zero);
        System.Threading.Thread.Sleep(35);
        mouse_event(0x0004u, 0, 0, 0, UIntPtr.Zero);
    }
    static IntPtr LP(int x, int y) { return (IntPtr)((x & 0xffff) | ((y & 0xffff) << 16)); }
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint dwFlags, int dx, int dy, uint dwData, UIntPtr dwExtraInfo);
    public static void PhysicalMove(int x, int y) {
        SetCursorPos(x, y);
        mouse_event(0x0001u, 7, 0, 0, UIntPtr.Zero);
        System.Threading.Thread.Sleep(25);
        mouse_event(0x0001u, -7, 0, 0, UIntPtr.Zero);
    }
    public static void Move(IntPtr hwnd, int x, int y) { PostMessageW(hwnd, 0x0200u, IntPtr.Zero, LP(x, y)); }
    static volatile bool keepAliveRun;
    static System.Threading.Thread keepAliveThread;
    public static void StartKeepAlive(IntPtr hwnd) {
        StopKeepAlive();
        keepAliveRun = true;
        keepAliveThread = new System.Threading.Thread(() => {
            int i = 0;
            while (keepAliveRun) {
                PostMessageW(hwnd, 0x0200u, IntPtr.Zero, LP(120 + (i++ % 2), 96));
                System.Threading.Thread.Sleep(15);
            }
        });
        keepAliveThread.IsBackground = true;
        keepAliveThread.Start();
    }
    public static void StopKeepAlive() {
        keepAliveRun = false;
        var t = keepAliveThread;
        if (t != null) { try { t.Join(200); } catch {} }
        keepAliveThread = null;
    }
    public static void Click(IntPtr hwnd, int x, int y) {
        IntPtr lp = LP(x, y);
        PostMessageW(hwnd, 0x0200u, IntPtr.Zero, lp);
        System.Threading.Thread.Sleep(25);
        PostMessageW(hwnd, 0x0201u, (IntPtr)1, lp);
        System.Threading.Thread.Sleep(40);
        PostMessageW(hwnd, 0x0202u, IntPtr.Zero, lp);
    }
    public static int StartHidden(string exe, string argsLine, string cwd, string desktopName) {
        string cmd = "\"" + exe + "\" " + argsLine;
        STARTUPINFO si = new STARTUPINFO();
        si.cb = Marshal.SizeOf(typeof(STARTUPINFO));
        si.lpDesktop = "WinSta0\\" + desktopName;
        PROCESS_INFORMATION pi;
        bool ok = CreateProcessW(exe, new StringBuilder(cmd), IntPtr.Zero, IntPtr.Zero, false, 0, IntPtr.Zero, cwd, ref si, out pi);
        if (!ok) throw new Exception("CreateProcessW failed err=" + Marshal.GetLastWin32Error());
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
        return pi.dwProcessId;
    }
}
'@

function Log([string]$m) { Add-Content -LiteralPath (Join-Path $WorkDir 'probe.log') -Value ("{0:HH:mm:ss.fff} {1}" -f (Get-Date), $m) -Encoding UTF8 }
function WaitFor([scriptblock]$cond, [int]$timeoutMs = 8000, [int]$stepMs = 80) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($timeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) { if (& $cond) { return $true }; Start-Sleep -Milliseconds $stepMs }
    return $false
}
function Read-Log([string]$path) { if (Test-Path -LiteralPath $path) { return [string](Get-Content -LiteralPath $path -Raw -Encoding UTF8) }; return '' }
function WaitLog([string]$path, [string]$needle, [int]$timeoutMs = 6000) {
    return WaitFor { (Read-Log $path).Contains($needle) } $timeoutMs 60
}
function LastMatch([string]$text, [string]$pattern) {
    $m = [regex]::Matches($text, $pattern)
    if ($m.Count -eq 0) { return $null }
    return $m[$m.Count - 1]
}

if (-not $Inner) {
    if ([string]::IsNullOrWhiteSpace($HostExe)) { $HostExe = Join-Path $WorkDir 'win-shell-host.exe' }
    $desktopName = 'WinShellThumb209-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
    $desk = [Thumb209Probe]::CreateDesktopW($desktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
    $origDesk = [Thumb209Probe]::OpenInputDesktop(0, $false, 0x000F01FF)
    if ($desk -eq [IntPtr]::Zero -or $origDesk -eq [IntPtr]::Zero) { throw 'desktop create/open failed' }
    $childPid = 0
    $sentinel = Join-Path $WorkDir 'inner-result.txt'
    Remove-Item -LiteralPath $sentinel -ErrorAction SilentlyContinue
    $psExe = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    try {
        if (-not [Thumb209Probe]::SwitchDesktop($desk)) { throw 'SwitchDesktop failed' }
        Start-Sleep -Milliseconds 500
        $argsLine = '-NoProfile -ExecutionPolicy Bypass -File "' + $PSCommandPath + '" -Inner -WorkDir "' + $WorkDir + '" -HostExe "' + $HostExe + '" -EdgeExe "' + $EdgeExe + '"'
        $childPid = [Thumb209Probe]::StartHidden($psExe, $argsLine, $WorkDir, $desktopName)
        $finished = WaitFor { Test-Path -LiteralPath $sentinel } 180000 250
        if (-not $finished) { Log 'OUTER_TIMEOUT child did not write sentinel' }
    } catch {
        Log "OUTER_ERROR=$($_.Exception.Message)"
    } finally {
    try { [Thumb209Probe]::StopKeepAlive() } catch {}
        if ($childPid -gt 0) {
            try { $p = Get-Process -Id $childPid -ErrorAction SilentlyContinue; if ($p -and -not $p.HasExited) { Stop-Process -Id $childPid -Force -ErrorAction SilentlyContinue } } catch {}
        }
        Start-Sleep -Milliseconds 250
        [void][Thumb209Probe]::SwitchDesktop($origDesk)
        Start-Sleep -Milliseconds 400
        [void][Thumb209Probe]::CloseDesktop($desk)
        [void][Thumb209Probe]::CloseDesktop($origDesk)
    }
    if (Test-Path -LiteralPath $sentinel) { Get-Content -LiteralPath $sentinel -Raw -Encoding UTF8 }
    else { 'RESULT_THUMB209=False NO_SENTINEL' }
    exit 0
}

# ---------------- inner test running on the active isolated desktop ----------------
if ([string]::IsNullOrWhiteSpace($HostExe)) { $HostExe = Join-Path $WorkDir 'win-shell-host.exe' }
$runDir = Join-Path $WorkDir 'run'
$profile = Join-Path $runDir 'edge-profile'
# Stop any Edge instance left over from an earlier probe run: a surviving
# msedge.exe bound to the same user-data-dir would reuse the old (now closed)
# desktop and never show its window on the new isolated desktop.
Get-CimInstance Win32_Process -Filter "name='msedge.exe'" | Where-Object { $_.CommandLine -like "*$profile*" } | ForEach-Object {
    try { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue } catch {}
}
Start-Sleep -Milliseconds 500
Remove-Item -LiteralPath $runDir -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $runDir | Out-Null
$desktopDir = Join-Path $runDir 'Desktop'
New-Item -ItemType Directory -Force -Path $desktopDir | Out-Null
Set-Content -LiteralPath (Join-Path $desktopDir 'readme.txt') -Value 'hello' -Encoding UTF8

$html = @'
<!doctype html><html><head><meta charset="utf-8"><title>WinShell Thumb 209 Probe</title>
<style>
body{margin:0;font-family:Segoe UI,Arial;background:#f4f6fb;color:#14213d}
header{height:86px;background:#0b5fff;color:#fff;font-size:30px;font-weight:700;display:flex;align-items:center;padding:0 32px}
.grid{display:grid;grid-template-columns:repeat(4,1fr);gap:18px;padding:26px}
.card{height:150px;border-radius:16px;padding:18px;color:#fff;font:700 26px Segoe UI}
.red{background:#e63946}.green{background:#2a9d8f}.orange{background:#f4a261}.purple{background:#7b2cbf}
p{font-size:22px;padding:0 30px;line-height:1.5}
</style></head><body><header>WinShell Thumb 209 — Full Page</header>
<div class="grid"><div class="card red">ONE 红色</div><div class="card green">TWO 绿色</div><div class="card orange">THREE 橙色</div><div class="card purple">FOUR 紫色</div></div>
<p id="line">This page verifies that a minimized Microsoft Edge window shows its complete scaled page in the taskbar preview.</p>
</body></html>
'@
$htmlPath = Join-Path $runDir 'probe.html'
Set-Content -LiteralPath $htmlPath -Value $html -Encoding UTF8
$url = 'file:///' + ($htmlPath -replace '\\','/')

$previewLog = Join-Path $runDir 'preview.log'
$animLog = Join-Path $runDir 'anim.log'
$trayLog = Join-Path $runDir 'tray.log'
$taskbarLog = Join-Path $runDir 'taskbar.log'
$fixtureLog = Join-Path $runDir 'fixture.log'
$visibleFile = Join-Path $runDir 'tray-visible.txt'
Set-Content -LiteralPath $visibleFile -Value "exe:hidden-tray-fixture.exe|100`n" -Encoding ASCII
$env:WIN_SHELL_DESKTOP_DIRS = $desktopDir
$env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $runDir 'desktop-pos.tsv'
$env:WIN_SHELL_PREVIEW_LOG = $previewLog
$env:WIN_SHELL_ANIM_LOG = $animLog
$env:WIN_SHELL_TRAY_LOG = $trayLog
$env:WIN_SHELL_TASKBAR_LOG = $taskbarLog
$env:WIN_SHELL_TRAY_VISIBLE_FILE = $visibleFile
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_THEME = 'dark'
$env:WIN_SHELL_HOST_MUTEX = "Local\WinShellRS.Host.VerifyThumb209.$PID"

$hostProc = $null
$edgePid = 0
$passed = $false
try {
    $hostProc = Start-Process -FilePath $HostExe -ArgumentList '--dry-run-open' -WorkingDirectory $WorkDir -PassThru
    Log "HOST_PID=$($hostProc.Id)"
    $tasksFound = WaitFor { [Thumb209Probe]::Find('WinShellTaskbar:0:0') -ne $null } 20000 150
    if (-not $tasksFound) { throw 'host taskbar not found' }
    Start-Sleep -Milliseconds 1200
    $taskbar = [Thumb209Probe]::Find('WinShellTaskbar:0:0')
    $previewWin = [Thumb209Probe]::Find('WinShellTaskbarPreview')
    Log "TASKBAR=$taskbar"
    Log "PREVIEW_INITIAL=$previewWin"
    if ($previewWin -eq $null) { throw 'preview window not created' }
    if ($previewWin.Visible) { throw 'preview window should start hidden' }

    # Baseline taskbar screenshot on the active isolated desktop.
    $tb0 = Join-Path $runDir 'taskbar-before.png'
    [void][Thumb209Probe]::CaptureScreenRect($taskbar.Left, $taskbar.Top, ($taskbar.Right - $taskbar.Left), ($taskbar.Bottom - $taskbar.Top), $tb0)

    $args = "--user-data-dir=`"$profile`" --no-first-run --no-default-browser-check --disable-features=msEdgeFirstRunExperience,msEdgeSidebarV2 --disable-sync --window-size=1100,760 --window-position=120,70 --new-window `"$url`""
    $ep = Start-Process -FilePath $EdgeExe -ArgumentList $args -WorkingDirectory $WorkDir -PassThru
    $edgePid = $ep.Id
    Log "EDGE_PID=$edgePid url=$url"
    $edgeWin = $null
    $foundEdge = WaitFor {
        $script:edgeCandidates = [Thumb209Probe]::VisibleClass('Chrome_WidgetWin_1') | Where-Object { $_.ClientW -gt 500 -and $_.ClientH -gt 300 }
        if ($script:edgeCandidates.Count -gt 0) { $script:edgeWin = $script:edgeCandidates[0]; return $true }
        return $false
    } 25000 250
    if (-not $foundEdge) { throw 'Edge window not found' }
    $edgeHwnd = $script:edgeWin.Hwnd
    [void][Thumb209Probe]::ShowWindow($edgeHwnd, 9)
    [void][Thumb209Probe]::MoveWindow($edgeHwnd, 120, 70, 1100, 760, $true)
    Start-Sleep -Milliseconds 2500
    Log "EDGE_LIVE=$([Thumb209Probe]::Describe($edgeHwnd))"

    # Find the new taskbar button by diffing the taskbar strip before/after Edge launch.
    $taskbarReady = $false
    $buttonClientX = 0
    $buttonClientY = 0
    for ($attempt = 0; $attempt -lt 12 -and -not $taskbarReady; $attempt++) {
        $tb1 = Join-Path $runDir 'taskbar-after.png'
        [void][Thumb209Probe]::CaptureScreenRect($taskbar.Left, $taskbar.Top, ($taskbar.Right - $taskbar.Left), ($taskbar.Bottom - $taskbar.Top), $tb1)
        $diff = [Thumb209Probe]::DiffBBox($tb0, $tb1, 120, 2, [Math]::Max(200, ($taskbar.Right - $taskbar.Left) - 420), ($taskbar.Bottom - $taskbar.Top) - 2)
        Log "TASKBAR_DIFF attempt=$attempt bbox=$($diff -join ',')"
        if ($diff[4] -gt 80) {
            $midX = [int](($diff[0] + $diff[2]) / 2)
            $midY = [int](($diff[1] + $diff[3]) / 2)
            $origin = [Thumb209Probe]::ClientOrigin($taskbar.Hwnd)
            $buttonClientX = ($taskbar.Left + $midX) - $origin[0]
            $buttonClientY = ($taskbar.Top + $midY) - $origin[1]
            $taskbarReady = $true
        } else { Start-Sleep -Milliseconds 350 }
    }
    if (-not $taskbarReady) { throw 'Edge taskbar button not detected' }
    $buttonScreenX = $taskbar.Left + [int](($diff[0] + $diff[2]) / 2)
    $buttonScreenY = $taskbar.Top + [int](($diff[1] + $diff[3]) / 2)
    Log "BUTTON screen=($buttonScreenX,$buttonScreenY) client=($buttonClientX,$buttonClientY) taskbar=($($taskbar.Left),$($taskbar.Top),$($taskbar.Right),$($taskbar.Bottom))"

    function Hold-Preview([int]$count = 8) {
        $pv = [Thumb209Probe]::Find('WinShellTaskbarPreview')
        if ($pv -eq $null) { return }
        $hx = [int](($pv.Left + $pv.Right) / 2)
        $hy = [int](($pv.Top + $pv.Bottom) / 2)
        for ($i = 0; $i -lt $count; $i++) {
            [Thumb209Probe]::PhysicalMove($hx + ($i % 2), $hy)
            Start-Sleep -Milliseconds 35
        }
    }

    # ---------- 1) Visible Edge hover: DWM thumbnail must show the complete page live ----------
    $logStart = (Read-Log $previewLog).Length
    $normalShown = $false
    for ($i = 0; $i -lt 70; $i++) {
        [Thumb209Probe]::PhysicalMove($buttonScreenX + ($i % 2), $buttonScreenY)
        Start-Sleep -Milliseconds 55
        $pv = [Thumb209Probe]::Find('WinShellTaskbarPreview')
        $slice = (Read-Log $previewLog)
        if ($slice.Length -gt $logStart) { $slice = $slice.Substring($logStart) }
        if ($pv -ne $null -and $pv.Visible -and $slice.Contains('dwm_thumb shown hwnd=' + $edgeHwnd)) { $normalShown = $true; break }
    }
    if (-not $normalShown) { throw 'normal DWM preview did not show' }
    $holdX = [int](($pv.Left + $pv.Right) / 2)
    $holdY = [int](($pv.Top + $pv.Bottom) / 2)
    [Thumb209Probe]::PhysicalMove($holdX, $holdY)
    Start-Sleep -Milliseconds 150
    [Thumb209Probe]::PhysicalMove($holdX + 3, $holdY + 2)
    $pv = [Thumb209Probe]::Find('WinShellTaskbarPreview')
    $helper = [Thumb209Probe]::Find('WinShellTaskbarPreviewThumb')
    $sliceNormal = (Read-Log $previewLog).Substring($logStart)
    $regNormal = LastMatch $sliceNormal 'dwm_thumb register hwnd=(\d+) host=(\d+) size=(\d+x\d+) iconic=(\w+) visible=(\w+)'
    $curNormal = LastMatch $sliceNormal 'dwm_thumb shown hwnd=(\d+) bounds=\(([-\d, ]+)\) dest=\(([-\d,]+)\)'
    Log "NORMAL_PREVIEW pv=$pv helper=$helper reg=$($regNormal.Value) shown=$($curNormal.Value)"
    if ($helper -eq $null -or -not $helper.Visible) { throw 'DWM helper window not visible during normal preview' }
    if (-not $helper.NoActivate -or -not $helper.ToolWindow -or -not $helper.TopMost -or $helper.Layered) {
        throw "DWM helper style invalid: $helper"
    }
    if ($helper.Owner -ne $pv.Hwnd) { throw "DWM helper owner $($helper.Owner) != preview $($pv.Hwnd)" }
    if ($helper.Tid -ne $pv.Tid) { throw "DWM helper thread $($helper.Tid) != preview UI thread $($pv.Tid)" }
    $insetX = $helper.Left - $pv.Left
    $insetY = $helper.Top - $pv.Top
    Log "HELPER_INSET x=$insetX y=$insetY helper=$($helper.Left),$($helper.Top),$($helper.Right),$($helper.Bottom) preview=$($pv.Left),$($pv.Top),$($pv.Right),$($pv.Bottom) scaleHint=clientW/$($pv.ClientW)"
    if ($helper.Right -gt $pv.Right -or $helper.Bottom -gt $pv.Bottom -or $helper.Left -lt $pv.Left -or $helper.Top -lt $pv.Top) {
        throw 'DWM helper outside preview card bounds'
    }
    if ($regNormal -eq $null -or -not $regNormal.Value.Contains('iconic=false')) { throw 'normal register log missing iconic=false' }
    $normalPng = Join-Path $WorkDir '01-edge-normal-preview.png'
    [void][Thumb209Probe]::CaptureScreenRect($pv.Left, $pv.Top, ($pv.Right - $pv.Left), ($pv.Bottom - $pv.Top), $normalPng)
    Hold-Preview 2
    $hx = $helper.Left - $pv.Left; $hy = $helper.Top - $pv.Top
    $normalStats = [Thumb209Probe]::Stats($normalPng, $hx + 3, $hy + 3, ($helper.Right - $pv.Left) - 3, ($helper.Bottom - $pv.Top) - 3)
    $normalWhole = [Thumb209Probe]::Stats($normalPng, 0, 0, ($pv.Right - $pv.Left), ($pv.Bottom - $pv.Top))
    Log "NORMAL_SCREENSHOT helperStats(bright,nonDark,total,colors,maxBucket)=$($normalStats -join ',') whole=$($normalWhole -join ',')"

    # Leave hover (real pointer away from the preview card) and measure hide latency.
    [Thumb209Probe]::PhysicalMove(960, 500)
    $awaySw = [System.Diagnostics.Stopwatch]::StartNew()
    $pvAway = $null; $helperAway = $null
    for ($i = 0; $i -lt 150; $i++) {
        $pvAway = [Thumb209Probe]::Find('WinShellTaskbarPreview')
        $helperAway = [Thumb209Probe]::Find('WinShellTaskbarPreviewThumb')
        $pvVis = $pvAway -ne $null -and $pvAway.Visible
        $helperVis = $helperAway -ne $null -and $helperAway.Visible
        if (-not $pvVis -and -not $helperVis) { break }
        Start-Sleep -Milliseconds 8
    }
    $awaySw.Stop()
    Log "AWAY previewVisible=$($pvAway -ne $null -and $pvAway.Visible) helperVisible=$($helperAway -ne $null -and $helperAway.Visible) hideMs=$($awaySw.ElapsedMilliseconds)"
    if ($pvAway -ne $null -and $pvAway.Visible) { throw 'preview did not hide after leaving' }
    if ($helperAway -ne $null -and $helperAway.Visible) { throw 'DWM helper did not hide after leaving' }
    if ($awaySw.ElapsedMilliseconds -gt 230) { throw "preview hide too slow after physical popup leave: $($awaySw.ElapsedMilliseconds)ms" }

    # ---------- 1b) Real pointer hover: move from taskbar button into the DWM helper ----------
    # The DWM thumbnail helper covers the preview's thumbnail area; it must stay
    # click/hover-through (HTTRANSPARENT to the same-thread GPUI preview window)
    # or the card would close as soon as the pointer enters it.
    [Thumb209Probe]::PhysicalMove($buttonScreenX, $buttonScreenY)
    $physShown = $false
    for ($i = 0; $i -lt 50; $i++) {
        Start-Sleep -Milliseconds 50
        $pvP = [Thumb209Probe]::Find('WinShellTaskbarPreview')
        $helperP = [Thumb209Probe]::Find('WinShellTaskbarPreviewThumb')
        if ($pvP -ne $null -and $pvP.Visible -and $helperP -ne $null -and $helperP.Visible) { $physShown = $true; break }
        [Thumb209Probe]::PhysicalMove($buttonScreenX + ($i % 2), $buttonScreenY)
    }
    Log "PHYSICAL_HOVER shown=$physShown"
    if (-not $physShown) { throw 'physical pointer hover did not open preview' }
    $cx = [int](($helperP.Left + $helperP.Right) / 2)
    $cy = [int](($helperP.Top + $helperP.Bottom) / 2)
    [Thumb209Probe]::PhysicalMove($cx, $cy)
    Start-Sleep -Milliseconds 450
    [Thumb209Probe]::PhysicalMove($cx + 5, $cy + 4)
    Start-Sleep -Milliseconds 450
    $pvIn = [Thumb209Probe]::Find('WinShellTaskbarPreview')
    $helperIn = [Thumb209Probe]::Find('WinShellTaskbarPreviewThumb')
    $previewLogIn = Read-Log $previewLog
    Log "PHYSICAL_HOVER_INTO_THUMB previewVisible=$($pvIn -ne $null -and $pvIn.Visible) helperVisible=$($helperIn -ne $null -and $helperIn.Visible) popupHoverSeen=$($previewLogIn.Contains('popup_hover=true'))"
    if ($pvIn -eq $null -or -not $pvIn.Visible) { throw 'preview closed when pointer entered DWM helper' }
    if ($helperIn -eq $null -or -not $helperIn.Visible) { throw 'DWM helper hid when pointer entered it' }
    [Thumb209Probe]::PhysicalMove(20, 200)
    $physAwaySw = [System.Diagnostics.Stopwatch]::StartNew()
    $pvPhysAway = $null; $helperPhysAway = $null
    for ($i = 0; $i -lt 150; $i++) {
        $pvPhysAway = [Thumb209Probe]::Find('WinShellTaskbarPreview')
        $helperPhysAway = [Thumb209Probe]::Find('WinShellTaskbarPreviewThumb')
        $pvVis = $pvPhysAway -ne $null -and $pvPhysAway.Visible
        $helperVis = $helperPhysAway -ne $null -and $helperPhysAway.Visible
        if (-not $pvVis -and -not $helperVis) { break }
        Start-Sleep -Milliseconds 8
    }
    $physAwaySw.Stop()
    Log "PHYSICAL_AWAY previewVisible=$($pvPhysAway -ne $null -and $pvPhysAway.Visible) helperVisible=$($helperPhysAway -ne $null -and $helperPhysAway.Visible) hideMs=$($physAwaySw.ElapsedMilliseconds)"
    if ($pvPhysAway -ne $null -and $pvPhysAway.Visible) { throw 'preview did not hide after physical leave' }
    if ($physAwaySw.ElapsedMilliseconds -gt 230) { throw "preview hide too slow after popup leave: $($physAwaySw.ElapsedMilliseconds)ms" }

    # ---------- 2) Minimized Edge preview: full source size, window stays iconic, no revival ----------
    $animBeforeNativeMin = (Read-Log $animLog).Length
    [void][Thumb209Probe]::ShowWindow($edgeHwnd, 6)
    $minOk = WaitFor { [Thumb209Probe]::IsIconic($edgeHwnd) } 3000 80
    if (-not $minOk) { throw 'Edge failed to minimize' }
    $nativeMinLine = $null
    for ($i = 0; $i -lt 20 -and $nativeMinLine -eq $null; $i++) {
        Start-Sleep -Milliseconds 50
        $sliceNativeMin = Read-Log $animLog
        if ($sliceNativeMin.Length -gt $animBeforeNativeMin) { $sliceNativeMin = $sliceNativeMin.Substring($animBeforeNativeMin) }
        $nativeMinLine = LastMatch $sliceNativeMin 'minimize_event hwnd=(\d+) [^\r\n]+'
    }
    Log "MINIMIZE_EVENT line=$($nativeMinLine.Value)"
    if ($nativeMinLine -eq $null -or $nativeMinLine.Value -notmatch "hwnd=$edgeHwnd ") { throw 'WinEvent minimize snapshot hook log missing for native minimize' }
    if ($nativeMinLine.Value.Contains('snapshot=') -and -not $nativeMinLine.Value.Contains('skipped=')) {
        $brightBp = [int]$nativeMinLine.Groups[7].Value
        if ($brightBp -lt 50) { throw "minimize hook cached blank snapshot: bright_bp=$brightBp" }
    } else {
        Log 'MINIMIZE_EVENT_SAFE_SKIP native minimize completed before hook delivery; desktop capture intentionally skipped'
    }
    Start-Sleep -Milliseconds 400
    $placeBefore = [Thumb209Probe]::Placement($edgeHwnd)
    $normalBefore = [Thumb209Probe]::NormalRect($placeBefore)
    $fgBefore = [Thumb209Probe]::GetForegroundWindow()
    Log "EDGE_MINIMIZED iconic=True normal=$normalBefore fg=$fgBefore"

    $logStart2 = (Read-Log $previewLog).Length
    $minShown = $false
    for ($i = 0; $i -lt 80; $i++) {
        [Thumb209Probe]::PhysicalMove($buttonScreenX + ($i % 2), $buttonScreenY)
        Start-Sleep -Milliseconds 55
        $pv = [Thumb209Probe]::Find('WinShellTaskbarPreview')
        $slice = (Read-Log $previewLog)
        if ($slice.Length -gt $logStart2) { $slice = $slice.Substring($logStart2) }
        if ($pv -ne $null -and $pv.Visible -and $slice.Contains('dwm_thumb shown hwnd=' + $edgeHwnd)) { $minShown = $true; break }
    }
    if (-not $minShown) { throw 'minimized DWM preview did not show' }
    $holdX2 = [int](($pv.Left + $pv.Right) / 2)
    $holdY2 = [int](($pv.Top + $pv.Bottom) / 2)
    [Thumb209Probe]::PhysicalMove($holdX2, $holdY2)
    Start-Sleep -Milliseconds 100
    [Thumb209Probe]::PhysicalMove($holdX2 + 3, $holdY2 + 2)
    $pvMin = [Thumb209Probe]::Find('WinShellTaskbarPreview')
    $helperMin = [Thumb209Probe]::Find('WinShellTaskbarPreviewThumb')
    $sliceMin = (Read-Log $previewLog).Substring($logStart2)
    $regMin = LastMatch $sliceMin 'dwm_thumb register hwnd=(\d+) host=(\d+) size=(\d+x\d+) iconic=(\w+) visible=(\w+)'
    $shownMin = LastMatch $sliceMin 'dwm_thumb shown hwnd=(\d+) bounds=\(([-\d, ]+)\) dest=\(([-\d,]+)\)'
    Log "MIN_PREVIEW pv=$pvMin helper=$helperMin reg=$($regMin.Value) shown=$($shownMin.Value)"
    if ($regMin -eq $null) { throw 'minimized register log missing' }
    if (-not $regMin.Value.Contains('iconic=true')) { throw 'minimized register did not report iconic=true' }
    $sizeMatch = [regex]::Match($regMin.Value, 'size=(\d+)x(\d+)')
    if (-not $sizeMatch.Success) { throw 'minimized register source size missing' }
    $sw = [int]$sizeMatch.Groups[1].Value; $sh = [int]$sizeMatch.Groups[2].Value
    if ($sw -lt 900 -or $sh -lt 600) { throw "minimized DWM source size not full page: ${sw}x${sh}" }
    if ($helperMin -eq $null -or -not $helperMin.Visible) { throw 'helper not visible during minimized preview' }
    if ($helperMin.Owner -ne $pvMin.Hwnd) { throw 'helper owner mismatch during minimized preview' }

    $minPng = Join-Path $WorkDir '02-edge-minimized-preview.png'
    [Thumb209Probe]::Move($pvMin.Hwnd, 120, 96)
    [void][Thumb209Probe]::CaptureScreenRect($pvMin.Left, $pvMin.Top, ($pvMin.Right - $pvMin.Left), ($pvMin.Bottom - $pvMin.Top), $minPng)
    $hx2 = $helperMin.Left - $pvMin.Left; $hy2 = $helperMin.Top - $pvMin.Top
    $minStats = [Thumb209Probe]::Stats($minPng, $hx2 + 3, $hy2 + 3, ($helperMin.Right - $pvMin.Left) - 3, ($helperMin.Bottom - $pvMin.Top) - 3)
    $minWhole = [Thumb209Probe]::Stats($minPng, 0, 0, ($pvMin.Right - $pvMin.Left), ($pvMin.Bottom - $pvMin.Top))
    Log "MIN_SCREENSHOT helperStats(bright,nonDark,total,colors,maxBucket)=$($minStats -join ',') whole=$($minWhole -join ',')"

    $allIconic = $true
    for ($i = 0; $i -lt 28; $i++) {
        [Thumb209Probe]::PhysicalMove([int](($pvMin.Left + $pvMin.Right) / 2) + ($i % 2), [int](($pvMin.Top + $pvMin.Bottom) / 2))
        Start-Sleep -Milliseconds 35
        if (-not [Thumb209Probe]::IsIconic($edgeHwnd)) { $allIconic = $false }
    }
    [Thumb209Probe]::Move($pvMin.Hwnd, 120, 96)
    $placeAfter = [Thumb209Probe]::Placement($edgeHwnd)
    [Thumb209Probe]::Move($pvMin.Hwnd, 121, 96)
    $normalAfter = [Thumb209Probe]::NormalRect($placeAfter)
    [Thumb209Probe]::Move($pvMin.Hwnd, 120, 96)
    $fgAfter = [Thumb209Probe]::GetForegroundWindow()
    [Thumb209Probe]::Move($pvMin.Hwnd, 121, 96)
    Log "STAY_ICONIC=$allIconic NORMAL_SAME=$($normalBefore -eq $normalAfter) FG_SAME=$($fgBefore -eq $fgAfter) normalAfter=$normalAfter fgAfter=$fgAfter"
    if (-not $allIconic) { throw 'minimized window was revived while previewing' }
    if ($normalBefore -ne $normalAfter) { throw "normal placement changed: $normalBefore -> $normalAfter" }
    if ($fgBefore -ne $fgAfter) { throw 'foreground changed while previewing minimized window' }

    # ---------- 3) Click the preview thumbnail: taskbar-anchored restore with hidden real window ----------
    [Thumb209Probe]::Move($pvMin.Hwnd, 120, 96)
    $animStart = (Read-Log $animLog).Length
    [Thumb209Probe]::StopKeepAlive()
    [Thumb209Probe]::Move($pvMin.Hwnd, 121, 96)
    # Start the fast frame sampler first, then click the preview card with the real
    # pointer (same path as a user) and poll the window region concurrently.
    [Thumb209Probe]::StartFlashSampler(200, 100, 64, 48)
    Start-Sleep -Milliseconds 60
    $clickCx = [int](($helperMin.Left + $helperMin.Right) / 2)
    $clickCy = [int](($helperMin.Top + $helperMin.Bottom) / 2)
    $t0 = [DateTime]::UtcNow
    [Thumb209Probe]::PhysicalClick($clickCx, $clickCy)
    $regionSeen = @()
    $nonIconicAt = -1
    for ($i = 0; $i -lt 130; $i++) {
        $rt = [Thumb209Probe]::RegionType($edgeHwnd)
        $regionSeen += [string]$rt
        if ($nonIconicAt -lt 0 -and -not [Thumb209Probe]::IsIconic($edgeHwnd)) { $nonIconicAt = [int]([DateTime]::UtcNow - $t0).TotalMilliseconds }
        Start-Sleep -Milliseconds 4
    }
    $flashSeries = [Thumb209Probe]::StopFlashSampler()
    Log "RESTORE_FLASH series=$flashSeries"
    $restored1 = WaitFor { -not [Thumb209Probe]::IsIconic($edgeHwnd) } 2000 40
    $reveal1 = WaitLog $animLog 'action=reveal hwnd=' 3000
    Start-Sleep -Milliseconds 250
    $sliceRestore1 = Read-Log $animLog
    if ($sliceRestore1.Length -gt $animStart) { $sliceRestore1 = $sliceRestore1.Substring($animStart) }
    $restoreLine = LastMatch $sliceRestore1 'action=restore hwnd=(\d+) button=\(([^)]+)\) dest=\(([^)]+)\) snapshot=(\S+)(?: region_hidden=(\w+))?'
    $revealLine = LastMatch $sliceRestore1 'action=reveal hwnd=(\d+) epoch=(\d+)'
    $regionFinal = [Thumb209Probe]::RegionType($edgeHwnd)
    $placeRestored = [Thumb209Probe]::Placement($edgeHwnd)
    $normalRestored = [Thumb209Probe]::NormalRect($placeRestored)
    $fgRestored = [Thumb209Probe]::GetForegroundWindow()
    $uniqRegion = ($regionSeen | Select-Object -Unique) -join '|'
    $sawEmpty = ($regionSeen -contains '1')
    Log "RESTORE_PREVIEW restored=$restored1 nonIconicAtMs=$nonIconicAt regionSeq=$uniqRegion sawEmptyRegion=$sawEmpty regionFinal=$regionFinal revealLog=$reveal1 line=$($restoreLine.Value) reveal=$($revealLine.Value) normalSame=$($normalBefore -eq $normalRestored) fg=$fgRestored edge=$edgeHwnd normal=$normalRestored"
    if (-not $restored1) { throw 'preview click did not restore Edge' }
    if ($restoreLine -eq $null -and -not $sliceRestore1.Contains('snapshot=none') -and -not $sliceRestore1.Contains('snapshot=stale')) { throw 'restore log missing' }
    if ($restoreLine -ne $null -and $restoreLine.Value -match 'snapshot=\d+x\d+') {
        if (-not $restoreLine.Value.Contains('region_hidden=true')) { throw "snapshot restore did not hide real window: $($restoreLine.Value)" }
        if ($revealLine -eq $null) { throw 'reveal log missing' }
        if (-not $sawEmpty) { throw "real window was never clipped empty during restore animation: seq=$uniqRegion" }
    }
    if ($regionFinal -ne 0) { throw "window region not cleared after reveal: $regionFinal" }
    if ($normalBefore -ne $normalRestored) { throw "restored placement changed: $normalBefore -> $normalRestored" }
    if ($fgRestored -ne $edgeHwnd) { throw "Edge not foreground after restore: $fgRestored" }
    $restoredPng = Join-Path $WorkDir '03-edge-restored.png'
    [void][Thumb209Probe]::CaptureScreenRect(110, 60, 1120, 780, $restoredPng)

    # Verify restore button rect lies on the taskbar button area.
    $bMatch = [regex]::Match($restoreLine.Value, 'button=\(([-\d]+),([-\d]+),([-\d]+),([-\d]+)\)')
    if ($bMatch.Success) {
        $bl = [int]$bMatch.Groups[1].Value; $bt = [int]$bMatch.Groups[2].Value; $br = [int]$bMatch.Groups[3].Value; $bb = [int]$bMatch.Groups[4].Value
        $bcx = ($bl + $br) / 2; $bcy = ($bt + $bb) / 2
        Log "RESTORE_BUTTON rect=$bl,$bt,$br,$bb center=$bcx,$bcy expectedNear=$buttonScreenX,$buttonScreenY"
        if ([Math]::Abs($bcx - $buttonScreenX) -gt 28 -or [Math]::Abs($bcy - $buttonScreenY) -gt 28) { throw "restore button anchor far from taskbar button: $bcx,$bcy vs $buttonScreenX,$buttonScreenY" }
    } else { throw 'restore button rect unparsable' }

    # ---------- 4) Taskbar click minimizes with taskbar-anchored animation ----------
    Start-Sleep -Milliseconds 300
    $animStart2 = (Read-Log $animLog).Length
    [Thumb209Probe]::Click($taskbar.Hwnd, $buttonClientX, $buttonClientY)
    $minByClick = WaitFor { [Thumb209Probe]::IsIconic($edgeHwnd) } 3000 40
    Start-Sleep -Milliseconds 450
    $sliceMinAnim = Read-Log $animLog
    if ($sliceMinAnim.Length -gt $animStart2) { $sliceMinAnim = $sliceMinAnim.Substring($animStart2) }
    $minLine = LastMatch $sliceMinAnim 'action=minimize hwnd=(\d+) from=\(([^)]+)\) button=\(([^)]+)\) snapshot=(\d+)x(\d+)'
    Log "MIN_BY_TASKBAR iconic=$minByClick line=$($minLine.Value)"
    if (-not $minByClick) { throw 'taskbar click did not minimize Edge' }
    if ($minLine -eq $null) { throw 'minimize animation log missing' }
    $pvAfterMin = [Thumb209Probe]::Find('WinShellTaskbarPreview')
    $helperAfterMin = [Thumb209Probe]::Find('WinShellTaskbarPreviewThumb')
    Log "AFTER_TASKBAR_MIN previewVisible=$($pvAfterMin -ne $null -and $pvAfterMin.Visible) helperVisible=$($helperAfterMin -ne $null -and $helperAfterMin.Visible)"
    if ($pvAfterMin -ne $null -and $pvAfterMin.Visible) { throw 'preview still visible after taskbar minimize' }
    if ($helperAfterMin -ne $null -and $helperAfterMin.Visible) { throw 'helper still visible after taskbar minimize' }

    # ---------- 5) Hover minimized again, then taskbar click restores with hidden-region animation ----------
    Start-Sleep -Milliseconds 250
    $logStart3 = (Read-Log $previewLog).Length
    $minShown2 = $false
    for ($i = 0; $i -lt 80; $i++) {
        [Thumb209Probe]::PhysicalMove($buttonScreenX + ($i % 2), $buttonScreenY)
        Start-Sleep -Milliseconds 55
        $pv = [Thumb209Probe]::Find('WinShellTaskbarPreview')
        $slice = (Read-Log $previewLog)
        if ($slice.Length -gt $logStart3) { $slice = $slice.Substring($logStart3) }
        if ($pv -ne $null -and $pv.Visible -and $slice.Contains('dwm_thumb shown hwnd=' + $edgeHwnd)) { $minShown2 = $true; break }
    }
    if (-not $minShown2) { throw 'second minimized DWM preview did not show' }
    Hold-Preview 3
    [Thumb209Probe]::Move($pv.Hwnd, 121, 96)
    $pvMin2 = [Thumb209Probe]::Find('WinShellTaskbarPreview')
    [Thumb209Probe]::Move($pv.Hwnd, 120, 96)

    $animStart3 = (Read-Log $animLog).Length
    [Thumb209Probe]::Click($taskbar.Hwnd, $buttonClientX, $buttonClientY)
    $regionSeen2 = @()
    $t0b = [DateTime]::UtcNow
    for ($i = 0; $i -lt 80; $i++) {
        $regionSeen2 += [string][Thumb209Probe]::RegionType($edgeHwnd)
        Start-Sleep -Milliseconds 8
    }
    $restored2 = WaitFor { -not [Thumb209Probe]::IsIconic($edgeHwnd) } 2000 40
    Start-Sleep -Milliseconds 450
    $sliceRestore2 = Read-Log $animLog
    if ($sliceRestore2.Length -gt $animStart3) { $sliceRestore2 = $sliceRestore2.Substring($animStart3) }
    $restoreLine2 = LastMatch $sliceRestore2 'action=restore hwnd=(\d+) button=\(([^)]+)\) dest=\(([^)]+)\) snapshot=(\d+)x(\d+) region_hidden=(\w+)'
    $revealLine2 = LastMatch $sliceRestore2 'action=reveal hwnd=(\d+) epoch=(\d+)'
    $regionFinal2 = [Thumb209Probe]::RegionType($edgeHwnd)
    $fgRestored2 = [Thumb209Probe]::GetForegroundWindow()
    $uniqRegion2 = ($regionSeen2 | Select-Object -Unique) -join '|'
    $sawEmpty2 = ($regionSeen2 -contains '1')
    Log "RESTORE_TASKBAR restored=$restored2 regionSeq=$uniqRegion2 sawEmptyRegion=$sawEmpty2 regionFinal=$regionFinal2 line=$($restoreLine2.Value) reveal=$($revealLine2.Value) fg=$fgRestored2 edge=$edgeHwnd"
    if (-not $restored2) { throw 'taskbar click did not restore Edge' }
    if ($restoreLine2 -eq $null -or -not $restoreLine2.Value.Contains('region_hidden=true')) { throw 'taskbar restore animation log invalid' }
    if ($revealLine2 -eq $null) { throw 'taskbar restore reveal log missing' }
    if (-not $sawEmpty2) { throw "taskbar restore never clipped window: seq=$uniqRegion2" }
    if ($regionFinal2 -ne 0) { throw "taskbar restore region not cleared: $regionFinal2" }
    if ($fgRestored2 -ne $edgeHwnd) { throw "Edge not foreground after taskbar restore: $fgRestored2" }

    # ---------- 6) Real physical leave from taskbar button: hide latency ----------
    Start-Sleep -Milliseconds 250
    [Thumb209Probe]::PhysicalMove($buttonScreenX, $buttonScreenY)
    $physOpen = $false
    for ($i = 0; $i -lt 60; $i++) {
        Start-Sleep -Milliseconds 40
        $pvOpen = [Thumb209Probe]::Find('WinShellTaskbarPreview')
        $hOpen = [Thumb209Probe]::Find('WinShellTaskbarPreviewThumb')
        if ($pvOpen -ne $null -and $pvOpen.Visible -and $hOpen -ne $null -and $hOpen.Visible) { $physOpen = $true; break }
        [Thumb209Probe]::PhysicalMove($buttonScreenX + ($i % 2), $buttonScreenY)
    }
    if (-not $physOpen) { throw 'physical hover did not reopen preview for leave timing' }
    [Thumb209Probe]::PhysicalMove(960, 500)
    $leaveSw = [System.Diagnostics.Stopwatch]::StartNew()
    $pvLeft = $null; $hLeft = $null
    for ($i = 0; $i -lt 150; $i++) {
        $pvLeft = [Thumb209Probe]::Find('WinShellTaskbarPreview')
        $hLeft = [Thumb209Probe]::Find('WinShellTaskbarPreviewThumb')
        if (-not ($pvLeft -ne $null -and $pvLeft.Visible) -and -not ($hLeft -ne $null -and $hLeft.Visible)) { break }
        Start-Sleep -Milliseconds 8
    }
    $leaveSw.Stop()
    Log "PHYSICAL_TASKBAR_LEAVE previewVisible=$($pvLeft -ne $null -and $pvLeft.Visible) helperVisible=$($hLeft -ne $null -and $hLeft.Visible) hideMs=$($leaveSw.ElapsedMilliseconds)"
    if ($pvLeft -ne $null -and $pvLeft.Visible) { throw 'preview did not hide after physical taskbar leave' }
    if ($leaveSw.ElapsedMilliseconds -gt 280) { throw "preview hide too slow after physical taskbar leave: $($leaveSw.ElapsedMilliseconds)ms" }

    $passed = $true
    Log 'RESULT_THUMB209=True'
} catch {
    Log "ERROR=$($_.Exception.Message)"
    try {
        Log ("PREVIEW_LOG_BEGIN`n" + (Read-Log $previewLog) + "`nPREVIEW_LOG_END")
        Log ("ANIM_LOG_BEGIN`n" + (Read-Log $animLog) + "`nANIM_LOG_END")
    } catch {}
    Log 'RESULT_THUMB209=False'
} finally {
    try { [Thumb209Probe]::StopKeepAlive() } catch {}
    if ($edgePid -gt 0) { try { & taskkill.exe /F /T /PID $edgePid *> $null } catch {} }
    Get-CimInstance Win32_Process -Filter "name='msedge.exe'" | Where-Object { $_.CommandLine -like "*$profile*" } | ForEach-Object {
        try { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue } catch {}
    }
    if ($hostProc -and -not $hostProc.HasExited) { try { Stop-Process -Id $hostProc.Id -Force -ErrorAction SilentlyContinue } catch {} }
    $resultText = 'RESULT_THUMB209=False'
    if ($passed) { $resultText = 'RESULT_THUMB209=True' }
    Set-Content -LiteralPath (Join-Path $WorkDir 'inner-result.txt') -Value $resultText -Encoding ASCII
}








