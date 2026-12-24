param([Parameter(Mandatory = $true)][string]$LogPath, [string]$StartExe = "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-start.exe")
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies 'System.Drawing.dll' -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;

public class StartAuditProbe {
    public class Info {
        public IntPtr Hwnd;
        public string Title = "";
        public string Class = "";
        public int Pid, Left, Top, Right, Bottom, ClientW, ClientH;
        public bool Visible;
        public override string ToString() {
            return string.Format("hwnd={0} title=\"{1}\" class=\"{2}\" pid={3} rect={4},{5},{6},{7} client={8}x{9} vis={10}",
                Hwnd, Title, Class, Pid, Left, Top, Right, Bottom, ClientW, ClientH, Visible);
        }
    }
    delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr lp);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsWindow(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
    static IntPtr LP(int x, int y) { return (IntPtr)((x & 0xffff) | ((y & 0xffff) << 16)); }
    public static Info Describe(IntPtr h) {
        var t = new StringBuilder(512); GetWindowTextW(h, t, 512);
        var c = new StringBuilder(256); GetClassNameW(h, c, 256);
        RECT r = new RECT(); GetWindowRect(h, out r);
        RECT cr = new RECT(); GetClientRect(h, out cr);
        uint pid; GetWindowThreadProcessId(h, out pid);
        return new Info { Hwnd = h, Title = t.ToString(), Class = c.ToString(), Pid = (int)pid,
            Left = r.L, Top = r.T, Right = r.R, Bottom = r.B,
            ClientW = cr.R - cr.L, ClientH = cr.B - cr.T,
            Visible = IsWindowVisible(h) && IsWindow(h) };
    }
    public static Info FindTitlePid(string title, int pid) {
        Info found = null;
        EnumWindows((h, lp) => { var w = Describe(h); if (w.Title == title && w.Pid == pid) { found = w; return false; } return true; }, IntPtr.Zero);
        return found;
    }
    public static Info FindTitle(string title) {
        Info found = null;
        EnumWindows((h, lp) => { var w = Describe(h); if (w.Title == title) { found = w; return false; } return true; }, IntPtr.Zero);
        return found;
    }
    public static string ListWindows(int pid) {
        var sb = new StringBuilder();
        EnumWindows((h, lp) => { var w = Describe(h); if (w.Pid == pid) sb.Append(w.ToString()).Append(" | "); return true; }, IntPtr.Zero);
        return sb.ToString();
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
    public static void Move(IntPtr hwnd, int x, int y) { PostMessageW(hwnd, 0x0200u, IntPtr.Zero, LP(x, y)); }
    public static void Click(IntPtr hwnd, int x, int y) {
        IntPtr lp = LP(x, y);
        PostMessageW(hwnd, 0x0200u, IntPtr.Zero, lp);
        System.Threading.Thread.Sleep(40);
        PostMessageW(hwnd, 0x0201u, (IntPtr)1, lp);
        System.Threading.Thread.Sleep(70);
        PostMessageW(hwnd, 0x0202u, IntPtr.Zero, lp);
    }
}
'@

$logPath = $LogPath
function Log([string]$m) { Add-Content -LiteralPath $logPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }
function WaitFor([scriptblock]$cond, [int]$timeoutMs = 8000, [int]$stepMs = 80) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($timeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) { if (& $cond) { return $true }; Start-Sleep -Milliseconds $stepMs }
    return $false
}

$root = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-start-audit-fixture"
if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue }
New-Item -ItemType Directory -Force -Path $root | Out-Null
$pins = Join-Path $root 'start-pinned.txt'
Copy-Item -LiteralPath "$env:LOCALAPPDATA\win-shell-rs\start-pinned.txt" -Destination $pins -ErrorAction SilentlyContinue
$env:WIN_SHELL_START_PINS = $pins
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_START_POWER_DRY_RUN = '1'
$env:WIN_START_POWER_LOG = (Join-Path $root 'power.log')
$stdout = Join-Path $root 'start.out.log'
$stderr = Join-Path $root 'start.err.log'

$proc = Start-Process -FilePath $StartExe -ArgumentList '--stay-open' -RedirectStandardOutput $stdout -RedirectStandardError $stderr -PassThru
try {
    Log "START_PID=$($proc.Id)"
    $found = WaitFor { [StartAuditProbe]::FindTitlePid(([string][char]0x5F00 + [char]0x59CB), $proc.Id) -ne $null } 15000 100
    if (-not $found) { Log "WINDOWS=$([StartAuditProbe]::ListWindows($proc.Id))"; throw 'start window not found' }
    $w = [StartAuditProbe]::FindTitlePid(([string][char]0x5F00 + [char]0x59CB), $proc.Id)
    Log "WINDOW=$($w.ToString())"
    Start-Sleep -Milliseconds 900
    [void][StartAuditProbe]::Capture($w.Hwnd, "$(Split-Path -Parent $PSScriptRoot)\target\start-audit-home.png")

    # 1) click all-apps button
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    [StartAuditProbe]::Click($w.Hwnd, 560, 98)
    Start-Sleep -Milliseconds 150
    [void][StartAuditProbe]::Capture($w.Hwnd, "$(Split-Path -Parent $PSScriptRoot)\target\start-audit-allapps-quick.png")
    Start-Sleep -Milliseconds 2500
    $sw.Stop()
    [void][StartAuditProbe]::Capture($w.Hwnd, "$(Split-Path -Parent $PSScriptRoot)\target\start-audit-allapps.png")
    Log "ALLAPPS_CLICK_DONE elapsed_ms=$($sw.ElapsedMilliseconds)"

    # 2) Esc back home, click account button, capture popup
    [StartAuditProbe]::PostMessageW($w.Hwnd, 0x0100, [IntPtr]0x1B, [IntPtr]0) | Out-Null
    [StartAuditProbe]::PostMessageW($w.Hwnd, 0x0101, [IntPtr]0x1B, [IntPtr]0) | Out-Null
    Start-Sleep -Milliseconds 500
    [StartAuditProbe]::Click($w.Hwnd, 90, 692)
    Start-Sleep -Milliseconds 600
    [void][StartAuditProbe]::Capture($w.Hwnd, "$(Split-Path -Parent $PSScriptRoot)\target\start-audit-account-popup.png")
    Log "ACCOUNT_POPUP_CAPTURED alive=$(-not $proc.HasExited)"

    # 3) click "更改账户设置" (account popup header/row)
    $beforeSettings = @(Get-Process SystemSettings -ErrorAction SilentlyContinue | ForEach-Object { $_.Id })
    [StartAuditProbe]::Click($w.Hwnd, 110, 545)
    Start-Sleep -Milliseconds 1200
    [void][StartAuditProbe]::Capture($w.Hwnd, "$(Split-Path -Parent $PSScriptRoot)\target\start-audit-account-clicked.png")
    $newSettings = @(Get-Process SystemSettings -ErrorAction SilentlyContinue | Where-Object { $beforeSettings -notcontains $_.Id } | ForEach-Object { $_.Id })
    Log "ACCOUNT_SETTINGS_CLICKED alive=$(-not $proc.HasExited) launched_settings=$($newSettings -join ',')"
    foreach ($id in $newSettings) { Stop-Process -Id $id -Force -ErrorAction SilentlyContinue }
    Log "STDERR=$((Get-Content -LiteralPath $stderr -Raw -ErrorAction SilentlyContinue))"
    # 4) reopen account popup and click "注销" (dry-run must log action=signout)
    Start-Sleep -Milliseconds 400
    [StartAuditProbe]::Click($w.Hwnd, 90, 692)
    Start-Sleep -Milliseconds 500
    [StartAuditProbe]::Click($w.Hwnd, 110, 629)
    Start-Sleep -Milliseconds 700
    [void][StartAuditProbe]::Capture($w.Hwnd, "$(Split-Path -Parent $PSScriptRoot)\target\start-audit-signout.png")
    Log "SIGNOUT_CLICKED alive=$(-not $proc.HasExited) power_log=$((Get-Content -LiteralPath $env:WIN_START_POWER_LOG -Raw -ErrorAction SilentlyContinue).Trim())"
} catch {
    Log "ERROR=$($_.Exception.Message)"
} finally {
    try { if (-not $proc.HasExited) { $proc.Kill() } } catch {}
}