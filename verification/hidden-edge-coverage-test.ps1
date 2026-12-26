param([Parameter(Mandatory = $true)][string]$LogPath, [string]$HostExe = '')
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;

public static class EdgeProbe {
    delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] struct POINT { public int X, Y; }
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr lp);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll")] static extern int GetSystemMetrics(int index);

    public class Info {
        public IntPtr Hwnd;
        public string Title = "";
        public int Left, Top, Right, Bottom, ClientLeft, ClientTop, ClientW, ClientH;
        public override string ToString() {
            return string.Format("hwnd={0} title=\"{1}\" outer=({2},{3})-({4},{5}) client=({6},{7})+{8}x{9}",
                Hwnd, Title, Left, Top, Right, Bottom, ClientLeft, ClientTop, ClientW, ClientH);
        }
        public bool Covers(int l, int t, int r, int b) {
            return ClientLeft == l && ClientTop == t &&
                ClientLeft + ClientW == r && ClientTop + ClientH == b;
        }
    }
    public static Info Describe(IntPtr h) {
        var t = new StringBuilder(512); GetWindowTextW(h, t, 512);
        RECT r = new RECT(); GetWindowRect(h, out r);
        RECT c = new RECT(); GetClientRect(h, out c);
        POINT p = new POINT(); p.X = 0; p.Y = 0; ClientToScreen(h, ref p);
        return new Info { Hwnd = h, Title = t.ToString(),
            Left = r.L, Top = r.T, Right = r.R, Bottom = r.B,
            ClientLeft = p.X, ClientTop = p.Y,
            ClientW = c.R - c.L, ClientH = c.B - c.T };
    }
    public static Info FindPrefix(string prefix) {
        Info found = null;
        EnumWindows((h, lp) => {
            var w = Describe(h);
            if (w.Title.StartsWith(prefix)) { found = w; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }
    public static int ScreenW() { return GetSystemMetrics(0); }
    public static int ScreenH() { return GetSystemMetrics(1); }
}
'@

if ([string]::IsNullOrWhiteSpace($HostExe)) {
    $HostExe = "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe"
}
$hostExe = $HostExe
$lines = New-Object System.Collections.Generic.List[string]
function Log([string]$m) {
    $lines.Add($m)
    Set-Content -LiteralPath $LogPath -Value $lines -Encoding UTF8
}

$W = [EdgeProbe]::ScreenW()
$H = [EdgeProbe]::ScreenH()
$bar = 48
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'
Log "SCREEN=${W}x${H}"

function WaitWindow([string]$prefix, [int]$timeoutMs = 10000) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $timeoutMs) {
        $w = [EdgeProbe]::FindPrefix($prefix)
        if ($w) { return $w }
        Start-Sleep -Milliseconds 100
    }
    return $null
}

$failed = $false
foreach ($edge in @('bottom', 'top', 'left', 'right')) {
    $proc = $null
    try {
        $env:WIN_SHELL_HOST_MUTEX = "Local\WinShellRS.Host.Edge201.$PID.$edge"
        $env:WIN_SHELL_TASKBAR_LOG = "$LogPath.$edge.taskbar.log"
        $proc = Start-Process -FilePath $hostExe -ArgumentList "--dry-run-open --dock $edge" -PassThru
        $desktop = WaitWindow 'WinShellDesktop:'
        $taskbar = WaitWindow 'WinShellTaskbar:'
        if (-not $desktop -or -not $taskbar) {
            $exitNote = if ($proc.HasExited) { " exited=$($proc.ExitCode)" } else { '' }
            throw "edge=$edge windows missing$exitNote desktop=$desktop taskbar=$taskbar"
        }
        Start-Sleep -Milliseconds 250
        $desktop = [EdgeProbe]::FindPrefix('WinShellDesktop:')
        $taskbar = [EdgeProbe]::FindPrefix('WinShellTaskbar:')
        $exp = switch ($edge) {
            'bottom' { @(0, ($H - $bar), $W, $H) }
            'top'    { @(0, 0, $W, $bar) }
            'left'   { @(0, 0, $bar, $H) }
            'right'  { @(($W - $bar), 0, $W, $H) }
        }
        $desktopOk = $desktop.Covers(0, 0, $W, $H)
        $taskbarOk = $taskbar.Covers($exp[0], $exp[1], $exp[2], $exp[3])
        Log "EDGE=$edge desktop=$desktop DESKTOP_OK=$desktopOk taskbar=$taskbar expected=($($exp -join ',')) TASKBAR_OK=$taskbarOk"
        if (-not ($desktopOk -and $taskbarOk)) { $failed = $true }
    } catch {
        Log "EDGE=$edge ERROR=$($_.Exception.Message)"
        $failed = $true
    } finally {
        if ($proc -and -not $proc.HasExited) {
            Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
            Start-Sleep -Milliseconds 300
        }
    }
}
Log "RESULT_EDGE_COVERAGE=$(-not $failed)"
if ($failed) { exit 1 }