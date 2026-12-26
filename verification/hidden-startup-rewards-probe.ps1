param([string]$BinDir = '')
$repoRoot = Split-Path -Parent $PSScriptRoot
if (-not $BinDir) { $BinDir = Join-Path $repoRoot 'target\debug' }
$ErrorActionPreference = 'Stop'
Add-Type @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class StartupRewardsProbe {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct STARTUPINFO {
        public int cb; public IntPtr lpReserved; public string lpDesktop; public string lpTitle;
        public int dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute;
        public int dwFlags; public short wShowWindow, cbReserved2; public IntPtr lpReserved2;
        public IntPtr hStdInput, hStdOutput, hStdError;
    }
    [StructLayout(LayoutKind.Sequential)] public struct PROCESS_INFORMATION { public IntPtr hProcess, hThread; public int dwProcessId, dwThreadId; }
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern IntPtr CreateDesktopW(string name, IntPtr device, IntPtr devmode, int flags, uint access, IntPtr sa);
    [DllImport("user32.dll")] public static extern bool CloseDesktop(IntPtr h);
    [DllImport("user32.dll")] public static extern bool EnumDesktopWindows(IntPtr hDesk, EnumProc cb, IntPtr lp);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr lp);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
    [DllImport("kernel32.dll")] public static extern uint WaitForSingleObject(IntPtr h, uint ms);
    [DllImport("kernel32.dll")] public static extern bool TerminateProcess(IntPtr h, uint code);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
    public delegate bool EnumProc(IntPtr h, IntPtr lp);
    public class WinInfo { public IntPtr Hwnd; public int Pid; public string Class = ""; public string Title = ""; public int X, Y, W, H; public bool Visible; }
    static void Collect(IntPtr h, IntPtr lp, List<WinInfo> list) {
        uint pid; GetWindowThreadProcessId(h, out pid);
        var cls = new StringBuilder(128); GetClassNameW(h, cls, 128);
        var title = new StringBuilder(256); GetWindowTextW(h, title, 256);
        RECT r; GetWindowRect(h, out r);
        list.Add(new WinInfo { Hwnd = h, Pid = (int)pid, Class = cls.ToString(), Title = title.ToString(), X = r.Left, Y = r.Top, W = r.Right - r.Left, H = r.Bottom - r.Top, Visible = IsWindowVisible(h) });
    }
    public static WinInfo[] ListWindows(IntPtr desk) {
        var list = new List<WinInfo>();
        if (desk != IntPtr.Zero) EnumDesktopWindows(desk, (h, lp) => { Collect(h, lp, list); return true; }, IntPtr.Zero);
        else EnumWindows((h, lp) => { Collect(h, lp, list); return true; }, IntPtr.Zero);
        return list.ToArray();
    }
    public static IntPtr StartHiddenProcess(string exe, string args, string desktopName, string cwd, out int pid) {
        var si = new STARTUPINFO();
        si.cb = Marshal.SizeOf(typeof(STARTUPINFO));
        si.lpDesktop = "WinSta0\\" + desktopName;
        var pi = new PROCESS_INFORMATION();
        var cmd = new StringBuilder("\"" + exe + "\" " + args);
        bool ok = CreateProcessW(exe, cmd, IntPtr.Zero, IntPtr.Zero, false, 0, IntPtr.Zero, cwd, ref si, out pi);
        if (!ok) throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
        CloseHandle(pi.hThread);
        pid = pi.dwProcessId;
        return pi.hProcess;
    }
}
'@

$outDir = Join-Path (Join-Path $repoRoot 'target') 'startup-rewards-probe'
Remove-Item -Recurse -Force -LiteralPath $outDir -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
$logPath = Join-Path $outDir 'probe.log'
function Log([string]$m) { Add-Content -LiteralPath $logPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }

$desktopName = 'WinShellStartup-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$desk = [StartupRewardsProbe]::CreateDesktopW($desktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
if ($desk -eq [IntPtr]::Zero) { throw "CreateDesktopW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }

$fixture = Join-Path $outDir 'fixture-desktop'
New-Item -ItemType Directory -Force -Path $fixture | Out-Null
$startupLog = Join-Path $outDir 'startup.log'
$hostLog = Join-Path $outDir 'host-desktop.log'
$env:WIN_SHELL_DESKTOP_DIRS = $fixture
$env:WIN_SHELL_DESKTOP_VIRTUAL_ITEMS = '1'
$env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $outDir 'desktop-pos.tsv'
$env:WIN_SHELL_DESKTOP_LOG = $hostLog
$env:WIN_SHELL_TASKBAR_LOG = Join-Path $outDir 'taskbar.log'
$env:WIN_SHELL_TRAY_LOG = Join-Path $outDir 'tray.log'
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_THEME = 'dark'
$env:WIN_SHELL_HOST_MUTEX = "Local\WinShellRS.Host.StartupRewards.$PID"
$env:WIN_SHELL_RECYCLE_CACHE = Join-Path $outDir 'recycle-cache.bin'
$env:WIN_SHELL_STARTUP_LOG = $startupLog
$env:WIN_SHELL_FORCE_STARTUP_APPS = '1'
$env:WIN_SHELL_STARTUP_ONLY = 'Microsoft Rewards'
Remove-Item Env:WIN_SHELL_NO_STARTUP_APPS -ErrorAction SilentlyContinue

$beforeRewards = @(Get-CimInstance Win32_Process -Filter "Name='microsoft-rewards-desktop.exe'" -ErrorAction SilentlyContinue | Select-Object -ExpandProperty ProcessId)
$beforeWebView = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -ErrorAction SilentlyContinue | Select-Object -ExpandProperty ProcessId)

$exe = Join-Path $BinDir 'win-shell-host.exe'
if (-not (Test-Path -LiteralPath $exe)) { throw "missing $exe" }
$cwd = Split-Path -Parent $exe
$hostHandle = [IntPtr]::Zero
$hostPid = 0
$newRewards = @()
try {
    $hostHandle = [StartupRewardsProbe]::StartHiddenProcess($exe, '--dry-run-open', $desktopName, $cwd, [ref]$hostPid)
    Log "HOST_PID=$hostPid DESKTOP=$desktopName"
    $deadline = [DateTime]::UtcNow.AddSeconds(45)
    while ([DateTime]::UtcNow -lt $deadline) {
        $newRewards = @(Get-CimInstance Win32_Process -Filter "Name='microsoft-rewards-desktop.exe'" -ErrorAction SilentlyContinue | Where-Object { $beforeRewards -notcontains $_.ProcessId })
        if ((Test-Path -LiteralPath $startupLog) -and (Select-String -LiteralPath $startupLog -SimpleMatch 'done entries=' -Quiet)) { break }
        Start-Sleep -Milliseconds 250
    }
    Start-Sleep -Seconds 8
    if (Test-Path -LiteralPath $startupLog) {
        Get-Content -LiteralPath $startupLog -Encoding UTF8 | ForEach-Object { Log "STARTUPLOG $_" }
    }
    if (-not (Test-Path -LiteralPath $startupLog)) { throw 'startup log missing' }
    if (-not (Select-String -LiteralPath $startupLog -SimpleMatch 'name="Microsoft Rewards"' -Quiet)) { throw 'startup log missing Microsoft Rewards entry' }
    if (-not (Select-String -LiteralPath $startupLog -SimpleMatch 'location="应用商店 · 启动任务" status=launched' -Quiet)) { throw 'startup log missing launched status' }
    $newRewards = @(Get-CimInstance Win32_Process -Filter "Name='microsoft-rewards-desktop.exe'" -ErrorAction SilentlyContinue | Where-Object { $beforeRewards -notcontains $_.ProcessId })
    if ($newRewards.Count -lt 1) { throw 'Microsoft Rewards process was not launched' }
    foreach ($proc in $newRewards) {
        $cmd = [string]$proc.CommandLine
        Log "REWARDS_PID=$($proc.ProcessId) CMD=[$cmd]"
        if ($cmd -notmatch '(^|\s)--hidden(\s|$)') { throw "Rewards process missing --hidden: $cmd" }
        $wins = @()
        $winDeadline = [DateTime]::UtcNow.AddSeconds(10)
        while ([DateTime]::UtcNow -lt $winDeadline) {
            $wins = @([StartupRewardsProbe]::ListWindows($desk) + [StartupRewardsProbe]::ListWindows([IntPtr]::Zero) | Where-Object { $_.Pid -eq $proc.ProcessId })
            if ($wins.Count -gt 0) { break }
            Start-Sleep -Milliseconds 250
        }
        if ($wins.Count -lt 1) { throw 'Rewards created no top-level windows to inspect' }
        $mainVisible = @($wins | Where-Object { $_.Visible -and ($_.Title -eq 'Microsoft Rewards' -or $_.Class -eq 'Tauri Window') })
        foreach ($win in $wins) {
            Log "WINDOW HWND=$($win.Hwnd) visible=$($win.Visible) class=[$($win.Class)] title=[$($win.Title)] rect=$($win.X),$($win.Y),$($win.W),$($win.H)"
        }
        if ($mainVisible.Count -gt 0) { throw 'Rewards main window is visible despite --hidden' }
    }
    Log 'STARTUP_REWARDS_PROBE_OK'
} catch {
    Log "PROBE_ERROR $($_.Exception.Message)"
    throw
} finally {
    if (Test-Path -LiteralPath $hostLog) {
        Log '--- host desktop log ---'
        Get-Content -LiteralPath $hostLog -Encoding UTF8 | ForEach-Object { Log "HOSTLOG $_" }
    }
    if ($hostHandle -ne [IntPtr]::Zero) {
        [void][StartupRewardsProbe]::TerminateProcess($hostHandle, 0)
        [void][StartupRewardsProbe]::WaitForSingleObject($hostHandle, 2500)
        [void][StartupRewardsProbe]::CloseHandle($hostHandle)
    }
    $toStop = @(Get-CimInstance Win32_Process -Filter "Name='microsoft-rewards-desktop.exe'" -ErrorAction SilentlyContinue | Where-Object { $beforeRewards -notcontains $_.ProcessId } | Select-Object -ExpandProperty ProcessId)
    foreach ($rewardPid in $toStop) {
        $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$rewardPid" -ErrorAction SilentlyContinue | Where-Object { $beforeWebView -notcontains $_.ProcessId } | Select-Object -ExpandProperty ProcessId)
        foreach ($childPid in $children) { Stop-Process -Id $childPid -Force -ErrorAction SilentlyContinue }
        Stop-Process -Id $rewardPid -Force -ErrorAction SilentlyContinue
    }
    if ($desk -ne [IntPtr]::Zero) { [void][StartupRewardsProbe]::CloseDesktop($desk) }
    foreach ($name in 'WIN_SHELL_DESKTOP_DIRS','WIN_SHELL_DESKTOP_VIRTUAL_ITEMS','WIN_SHELL_DESKTOP_POS_FILE','WIN_SHELL_DESKTOP_LOG','WIN_SHELL_TASKBAR_LOG','WIN_SHELL_TRAY_LOG','WIN_SHELL_NO_WATCHDOG','WIN_SHELL_SURFACE','WIN_SHELL_THEME','WIN_SHELL_HOST_MUTEX','WIN_SHELL_RECYCLE_CACHE','WIN_SHELL_STARTUP_LOG','WIN_SHELL_FORCE_STARTUP_APPS','WIN_SHELL_STARTUP_ONLY') {
        Remove-Item "Env:$name" -ErrorAction SilentlyContinue
    }
}