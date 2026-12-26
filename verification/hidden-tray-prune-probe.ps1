$ErrorActionPreference = 'Stop'
Add-Type @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class D205Desk {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct STARTUPINFO {
        public int cb; public IntPtr lpReserved; public string lpDesktop; public string lpTitle;
        public int dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute;
        public int dwFlags; public short wShowWindow, cbReserved2; public IntPtr lpReserved2;
        public IntPtr hStdInput, hStdOutput, hStdError;
    }
    [StructLayout(LayoutKind.Sequential)] public struct PROCESS_INFORMATION { public IntPtr hProcess, hThread; public int dwProcessId, dwThreadId; }
    [StructLayout(LayoutKind.Sequential)] public struct COPYDATASTRUCT { public IntPtr dwData; public int cbData; public IntPtr lpData; }
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern IntPtr CreateDesktopW(string name, IntPtr device, IntPtr devmode, int flags, uint access, IntPtr sa);
    [DllImport("user32.dll")] public static extern bool CloseDesktop(IntPtr h);
    [DllImport("user32.dll")] public static extern bool EnumDesktopWindows(IntPtr hDesk, EnumProc cb, IntPtr lp);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr SendMessageTimeoutW(IntPtr hWnd, uint msg, IntPtr w, ref COPYDATASTRUCT l, uint flags, uint timeout, out IntPtr result);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
    [DllImport("kernel32.dll")] public static extern uint WaitForSingleObject(IntPtr h, uint ms);
    [DllImport("kernel32.dll")] public static extern bool TerminateProcess(IntPtr h, uint code);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
    public delegate bool EnumProc(IntPtr h, IntPtr lp);
    public class WinInfo { public IntPtr Hwnd; public int Pid; public string Class = ""; public string Title = ""; public bool Visible; }
    public static WinInfo[] ListWindows(IntPtr desk) {
        var list = new List<WinInfo>();
        EnumDesktopWindows(desk, (h, lp) => {
            uint pid; GetWindowThreadProcessId(h, out pid);
            var cls = new StringBuilder(128); GetClassNameW(h, cls, 128);
            list.Add(new WinInfo { Hwnd = h, Pid = (int)pid, Class = cls.ToString(), Visible = IsWindowVisible(h) });
            return true;
        }, IntPtr.Zero);
        return list.ToArray();
    }
    public static byte[] BuildAddPayload(int owner, int id, string tip) {
        const int NID_LEN = 960;
        var data = new byte[8 + NID_LEN];
        WriteU32(data, 0, 0x34753423);
        WriteU32(data, 4, 0); // NIM_ADD
        WriteU32(data, 8, 960);
        WriteU32(data, 12, owner);
        WriteU32(data, 16, id);
        WriteU32(data, 20, 4); // NIF_TIP
        var tb = Encoding.Unicode.GetBytes(tip);
        Array.Copy(tb, 0, data, 8 + 24, Math.Min(tb.Length, 255));
        return data;
    }
    static void WriteU32(byte[] b, int off, int v) {
        b[off] = (byte)(v & 0xFF); b[off + 1] = (byte)((v >> 8) & 0xFF);
        b[off + 2] = (byte)((v >> 16) & 0xFF); b[off + 3] = (byte)((v >> 24) & 0xFF);
    }
    public static int SendTrayPayload(IntPtr hwnd, byte[] payload) {
        IntPtr mem = Marshal.AllocHGlobal(payload.Length);
        try {
            Marshal.Copy(payload, 0, mem, payload.Length);
            var cds = new COPYDATASTRUCT { dwData = (IntPtr)1, cbData = payload.Length, lpData = mem };
            IntPtr result;
            IntPtr ok = SendMessageTimeoutW(hwnd, 0x004A, IntPtr.Zero, ref cds, 0x0002, 3000, out result);
            return ok == IntPtr.Zero ? -1 : result.ToInt32();
        } finally { Marshal.FreeHGlobal(mem); }
    }
}
'@

$outDir = Join-Path "$(Split-Path -Parent $PSScriptRoot)\target" 'tray-prune-probe'
Remove-Item -Recurse -Force -LiteralPath $outDir -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
$logPath = Join-Path $outDir 'probe.log'
function Log([string]$m) { Add-Content -LiteralPath $logPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }

$desktopName = 'WinShellD205-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$desk = [D205Desk]::CreateDesktopW($desktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
if ($desk -eq [IntPtr]::Zero) { throw "CreateDesktopW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }

$fixture = Join-Path $outDir 'fixture-desktop'
New-Item -ItemType Directory -Force -Path $fixture | Out-Null
$trayLog = Join-Path $outDir 'tray.log'
$env:WIN_SHELL_DESKTOP_DIRS = $fixture
$env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $outDir 'desktop-pos.tsv'
$env:WIN_SHELL_DESKTOP_LOG = Join-Path $outDir 'host-desktop.log'
$env:WIN_SHELL_TASKBAR_LOG = Join-Path $outDir 'taskbar.log'
$env:WIN_SHELL_TRAY_LOG = $trayLog
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_THEME = 'dark'
$env:WIN_SHELL_HOST_MUTEX = "Local\WinShellRS.Host.D205.$PID"

$exe = "$(Split-Path -Parent $PSScriptRoot)\target\release\win-shell-host.exe"
if (-not (Test-Path -LiteralPath $exe)) { $exe = "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe" }
$cmdLine = '"' + $exe + '" --dry-run-open'
$si = New-Object D205Desk+STARTUPINFO
$si.cb = [Runtime.InteropServices.Marshal]::SizeOf([type][D205Desk+STARTUPINFO])
$si.lpDesktop = "WinSta0\$desktopName"
$pi = New-Object D205Desk+PROCESS_INFORMATION
$sb = New-Object System.Text.StringBuilder $cmdLine
$ok = [D205Desk]::CreateProcessW($exe, $sb, [IntPtr]::Zero, [IntPtr]::Zero, $false, 0, [IntPtr]::Zero, "$(Split-Path -Parent $PSScriptRoot)", [ref]$si, [ref]$pi)
if (-not $ok) { throw "CreateProcessW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
[void][D205Desk]::CloseHandle($pi.hThread)
$hostProc = [pscustomobject]@{ Handle = $pi.hProcess; Pid = $pi.dwProcessId }
Log "HOST_PID=$($hostProc.Pid) DESKTOP=$desktopName"

try {
    $trayWin = $null
    $deadline = [DateTime]::UtcNow.AddSeconds(30)
    while ([DateTime]::UtcNow -lt $deadline) {
        $w = @([D205Desk]::ListWindows($desk) | Where-Object { $_.Pid -eq $hostProc.Pid -and $_.Class -eq 'Shell_TrayWnd' } | Select-Object -First 1)
        if ($w.Count -gt 0 -and $null -ne $w[0]) { $trayWin = $w[0]; break }
        Start-Sleep -Milliseconds 150
    }
    if (-not $trayWin) { throw 'Shell_TrayWnd for hidden host not found' }
    Log "TRAY_HWND=$($trayWin.Hwnd)"
    Start-Sleep -Milliseconds 800

    # Event 1: register a notification icon whose owner window is already dead.
    $p1 = [D205Desk]::BuildAddPayload(0x7FF0, 7, 'ghost-one')
    $r1 = [D205Desk]::SendTrayPayload($trayWin.Hwnd, $p1)
    Log "SEND1_RESULT=$r1"
    Start-Sleep -Milliseconds 500

    # Event 2: another distinct dead owner. Before applying this event the host
    # must prune the first ghost, so the store ends with exactly 1 icon.
    $p2 = [D205Desk]::BuildAddPayload(0x7FF2, 7, 'ghost-two')
    $r2 = [D205Desk]::SendTrayPayload($trayWin.Hwnd, $p2)
    Log "SEND2_RESULT=$r2"
    Start-Sleep -Milliseconds 800

    # Event 3: dispatch into the live host loop once more to prove the pruned
    # entry stays gone (another distinct dead owner -> still 1 icon).
    $p3 = [D205Desk]::BuildAddPayload(0x7FF4, 7, 'ghost-three')
    $r3 = [D205Desk]::SendTrayPayload($trayWin.Hwnd, $p3)
    Log "SEND3_RESULT=$r3"
    Start-Sleep -Milliseconds 800

    if (-not (Test-Path -LiteralPath $trayLog)) { throw 'tray log missing' }
    Log '--- tray log ---'
    $lines = Get-Content -LiteralPath $trayLog -Encoding UTF8
    foreach ($line in $lines) { Log "TRAYLOG $line" }
    $pruned = @($lines | Where-Object { $_ -match 'pruned=1 stale tray icons before event=0' })
    $iconCounts = @($lines | Where-Object { $_ -match 'message=0 applied=true .*icons=(\d+)' } | ForEach-Object {
        if ($_ -match 'icons=(\d+)') { [int]$Matches[1] }
    })
    Log "PRUNED_LINES=$($pruned.Count) ICON_COUNTS=$($iconCounts -join ',')"
    # Three distinct dead owner HWNDs were registered. Any one of the host's
    # pruning paths (250 ms snapshot tick or the before-event prune) must keep
    # the store at a single entry each time; accumulating ghost icons would
    # produce counts 1,2,3 and leave an unclickable phantom icon.
    if ($iconCounts.Count -lt 3 -or $iconCounts[0] -ne 1 -or $iconCounts[1] -ne 1 -or $iconCounts[2] -ne 1) {
        throw "stale tray entries accumulated: $($iconCounts -join ',')"
    }
    Log 'D205_TRAY_PRUNE_PROBE_OK'
} catch {
    Log "PROBE_ERROR $($_.Exception.Message)"
    throw
} finally {
    if ($hostProc) {
        [void][D205Desk]::TerminateProcess($hostProc.Handle, 0)
        [void][D205Desk]::WaitForSingleObject($hostProc.Handle, 2500)
        [void][D205Desk]::CloseHandle($hostProc.Handle)
    }
    if ($desk -ne [IntPtr]::Zero) { [void][D205Desk]::CloseDesktop($desk) }
}