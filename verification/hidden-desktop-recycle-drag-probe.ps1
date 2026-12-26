param([string]$BinDir = '', [switch]$RealRecycle)
$repoRoot = Split-Path -Parent $PSScriptRoot
if (-not $BinDir) { $BinDir = Join-Path $repoRoot 'target\debug' }
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class DropProbe {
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
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
    [DllImport("kernel32.dll")] public static extern uint WaitForSingleObject(IntPtr h, uint ms);
    [DllImport("kernel32.dll")] public static extern bool TerminateProcess(IntPtr h, uint code);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
    public delegate bool EnumProc(IntPtr h, IntPtr lp);
    public class WinInfo { public IntPtr Hwnd; public int Pid; public string Class = ""; public string Title = ""; public int X, Y, W, H, CW, CH; public bool Visible; }
    public static WinInfo[] ListWindows(IntPtr desk) {
        var list = new List<WinInfo>();
        EnumDesktopWindows(desk, (h, lp) => {
            uint pid; GetWindowThreadProcessId(h, out pid);
            var cls = new StringBuilder(128); GetClassNameW(h, cls, 128);
            var title = new StringBuilder(256); GetWindowTextW(h, title, 256);
            RECT r; GetWindowRect(h, out r);
            RECT c; GetClientRect(h, out c);
            list.Add(new WinInfo { Hwnd = h, Pid = (int)pid, Class = cls.ToString(), Title = title.ToString(), X = r.Left, Y = r.Top, W = r.Right - r.Left, H = r.Bottom - r.Top, CW = c.Right - c.Left, CH = c.Bottom - c.Top, Visible = IsWindowVisible(h) });
            return true;
        }, IntPtr.Zero);
        return list.ToArray();
    }
}
'@

$outDir = Join-Path (Join-Path $repoRoot 'target') 'desktop-recycle-drag-probe'
Remove-Item -Recurse -Force -LiteralPath $outDir -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
$logPath = Join-Path $outDir 'probe.log'
function Log([string]$m) { Add-Content -LiteralPath $logPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }

$desktopName = 'WinShellDrop-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$desk = [DropProbe]::CreateDesktopW($desktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
if ($desk -eq [IntPtr]::Zero) { throw "CreateDesktopW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }

$fixture = Join-Path $outDir 'fixture-desktop'
$recycleRoot = Join-Path $outDir 'recycle-root'
New-Item -ItemType Directory -Force -Path $fixture | Out-Null
New-Item -ItemType Directory -Force -Path $recycleRoot | Out-Null
$dragFolder = Join-Path $fixture '新建文件夹'
New-Item -ItemType Directory -Force -Path $dragFolder | Out-Null
Set-Content -LiteralPath (Join-Path $dragFolder 'inside.txt') -Value 'dragged' -Encoding UTF8
Set-Content -LiteralPath (Join-Path $fixture 'z-keep.txt') -Value 'keep' -Encoding UTF8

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
$env:WIN_SHELL_HOST_MUTEX = "Local\WinShellRS.Host.Drop.$PID"
if (-not $RealRecycle) {
    $env:WIN_SHELL_RECYCLE_ROOT = $recycleRoot
} else {
    Remove-Item Env:WIN_SHELL_RECYCLE_ROOT -ErrorAction SilentlyContinue
}
$env:WIN_SHELL_RECYCLE_CACHE = Join-Path $outDir 'recycle-cache.bin'

# The fixture lives on D: on the remote test PC, but deleted items are only
# recycled on the fixture volume, so resolve that volume's Recycle.Bin instead
# of assuming the system drive.
$recycleVolumeRoot = [System.IO.Path]::GetPathRoot($fixture)
$realRecycleDir = Join-Path (Join-Path $recycleVolumeRoot '$Recycle.Bin') ([System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value)
function Find-TestRealRecycleEntries {
    $found = @()
    if (-not (Test-Path -LiteralPath $realRecycleDir)) { return $found }
    $prefix = $fixture.TrimEnd('\') + '\'
    foreach ($info in @(Get-ChildItem -LiteralPath $realRecycleDir -File -Filter '$I*' -Force -ErrorAction SilentlyContinue)) {
        try {
            $bytes = [System.IO.File]::ReadAllBytes($info.FullName)
            if ($bytes.Length -lt 28) { continue }
            $version = [BitConverter]::ToInt64($bytes, 0)
            if ($version -ne 2) { continue }
            $chars = [BitConverter]::ToInt32($bytes, 24)
            $byteCount = [Math]::Min($chars * 2, $bytes.Length - 28)
            if ($byteCount -le 0) { continue }
            $original = [System.Text.Encoding]::Unicode.GetString($bytes, 28, $byteCount).TrimEnd([char]0)
            if ($original.StartsWith($prefix, [System.StringComparison]::OrdinalIgnoreCase)) {
                $payload = Join-Path $realRecycleDir ('$R' + $info.Name.Substring(2))
                $found += [pscustomobject]@{ Info = $info.FullName; Payload = $payload; Original = $original; PayloadExists = (Test-Path -LiteralPath $payload) }
            }
        } catch { }
    }
    return $found
}

$exe = Join-Path $BinDir 'win-shell-host.exe'
if (-not (Test-Path -LiteralPath $exe)) { throw "missing $exe" }
$cwd = Split-Path -Parent $exe
$cmdLine = '"' + $exe + '" --dry-run-open'
$si = New-Object DropProbe+STARTUPINFO
$si.cb = [Runtime.InteropServices.Marshal]::SizeOf([type][DropProbe+STARTUPINFO])
$si.lpDesktop = "WinSta0\$desktopName"
$pi = New-Object DropProbe+PROCESS_INFORMATION
$sb = New-Object System.Text.StringBuilder $cmdLine
$ok = [DropProbe]::CreateProcessW($exe, $sb, [IntPtr]::Zero, [IntPtr]::Zero, $false, 0, [IntPtr]::Zero, $cwd, [ref]$si, [ref]$pi)
if (-not $ok) { throw "CreateProcessW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
[void][DropProbe]::CloseHandle($pi.hThread)
$hostProc = [pscustomobject]@{ Handle = $pi.hProcess; Pid = $pi.dwProcessId }
Log "HOST_PID=$($hostProc.Pid) DESKTOP=$desktopName"

function Find-Window([scriptblock]$pred, [int]$timeoutMs = 15000) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($timeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) {
        $w = @([DropProbe]::ListWindows($desk) | Where-Object { & $pred $_ } | Select-Object -First 1)
        if ($w.Count -gt 0 -and $null -ne $w[0]) { return $w[0] }
        Start-Sleep -Milliseconds 100
    }
    return $null
}
function Capture($win, [string]$path) {
    $bmp = New-Object System.Drawing.Bitmap([Math]::Max(1, $win.W), [Math]::Max(1, $win.H))
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $g.GetHdc()
    $ok = [DropProbe]::PrintWindow($win.Hwnd, $hdc, 2)
    $g.ReleaseHdc($hdc); $g.Dispose()
    if ($ok) { $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png) }
    $bmp.Dispose()
    return $ok
}
function LParam([int]$x, [int]$y) { return [IntPtr](((($y -band 0xFFFF)) -shl 16) -bor ($x -band 0xFFFF)) }
function Post-Mouse($win, [int]$msg, [int]$x, [int]$y, [int]$buttons) {
    $lp = LParam $x $y
    [void][DropProbe]::PostMessageW($win.Hwnd, $msg, [IntPtr]$buttons, $lp)
}
function Drag-To($win, [int]$sx, [int]$sy, [int]$tx, [int]$ty) {
    Post-Mouse $win 0x0200 $sx $sy 0
    Start-Sleep -Milliseconds 80
    Post-Mouse $win 0x0201 $sx $sy 1
    Start-Sleep -Milliseconds 120
    for ($i = 1; $i -le 8; $i++) {
        $x = [int]($sx + ($tx - $sx) * $i / 8.0)
        $y = [int]($sy + ($ty - $sy) * $i / 8.0)
        Post-Mouse $win 0x0200 $x $y 1
        Start-Sleep -Milliseconds 45
    }
    Post-Mouse $win 0x0200 $tx $ty 1
    Start-Sleep -Milliseconds 100
    Post-Mouse $win 0x0202 $tx $ty 0
    Start-Sleep -Milliseconds 500
}

try {
    $desktopWin = Find-Window { $_.Pid -eq $hostProc.Pid -and $_.Title -like 'WinShellDesktop*' -and $_.Visible } 20000
    if (-not $desktopWin) { throw 'desktop window missing' }
    Log "DESKTOP_HWND=$($desktopWin.Hwnd) TITLE=$($desktopWin.Title) RECT=$($desktopWin.X),$($desktopWin.Y),$($desktopWin.W),$($desktopWin.H) CLIENT=$($desktopWin.CW)x$($desktopWin.CH)"
    Start-Sleep -Milliseconds 1600
    Log "CAP_START=$(Capture $desktopWin (Join-Path $outDir '01-start.png'))"

    # Medium icon grid (cell 75x92, gap 4, origin y 4): This PC row 0,
    # Recycle Bin row 1 (center y 146), first real item row 2 (center y 242).
    $startX = 37; $startY = 242
    $recycleX = 37; $recycleY = 146
    Drag-To $desktopWin $startX $startY $recycleX $recycleY
    Log "AFTER_DRAG folder_exists=$(Test-Path -LiteralPath $dragFolder) fixture=[$((Get-ChildItem -LiteralPath $fixture -Name) -join ',')] recycle=[$((Get-ChildItem -LiteralPath $recycleRoot -Name) -join ',')] CAP=$(Capture $desktopWin (Join-Path $outDir '02-after-drag.png'))"
    if (Test-Path -LiteralPath $dragFolder) { throw 'folder was not moved to Recycle Bin' }
    if (-not (Test-Path -LiteralPath (Join-Path $fixture 'z-keep.txt'))) { throw 'unrelated desktop item was removed' }
    if ($RealRecycle) {
        $realEntries = @(Find-TestRealRecycleEntries)
        Log "REAL_RECYCLE_AFTER_FOLDER entries=$($realEntries.Count) payloads=$(@($realEntries | Where-Object { $_.PayloadExists }).Count)"
        if (@($realEntries | Where-Object { $_.PayloadExists }).Count -lt 1) { throw 'real Recycle Bin entry missing after folder drag' }
    } else {
        $recyclePayloads = @(Get-ChildItem -LiteralPath $recycleRoot -Directory -Filter '$R*')
        if ($recyclePayloads.Count -lt 1) { throw 'no recycle payload created' }
        $inside = Join-Path $recyclePayloads[0].FullName 'inside.txt'
        if (-not (Test-Path -LiteralPath $inside)) { throw "recycled folder content missing: $inside" }
    }
    if (-not (Select-String -LiteralPath $hostLog -SimpleMatch 'action=drop-recycle source=desktop-icon count=1 failed=0 ok=true' -Quiet)) {
        throw 'host log missing drop-recycle success'
    }
    Log 'FOLDER_DRAG_OK'

    # The remaining file moves up to row 2; drag it to Recycle Bin as well.
    Drag-To $desktopWin $startX $startY $recycleX $recycleY
    $keepFile = Join-Path $fixture 'z-keep.txt'
    Log "AFTER_FILE_DRAG file_exists=$(Test-Path -LiteralPath $keepFile) fixture=[$((Get-ChildItem -LiteralPath $fixture -Name) -join ',')] recycle=[$((Get-ChildItem -LiteralPath $recycleRoot -Name) -join ',')] CAP=$(Capture $desktopWin (Join-Path $outDir '03-after-file-drag.png'))"
    if (Test-Path -LiteralPath $keepFile) { throw 'file was not moved to Recycle Bin' }
    if ($RealRecycle) {
        $realEntries2 = @(Find-TestRealRecycleEntries)
        Log "REAL_RECYCLE_AFTER_FILE entries=$($realEntries2.Count) payloads=$(@($realEntries2 | Where-Object { $_.PayloadExists }).Count)"
        if (@($realEntries2 | Where-Object { $_.PayloadExists }).Count -lt 2) { throw 'expected two real Recycle Bin entries' }
    } else {
        $payloads2 = @(Get-ChildItem -LiteralPath $recycleRoot -Filter '$R*')
        if ($payloads2.Count -lt 2) { throw 'expected two Recycle Bin payloads' }
    }
    Log 'DESKTOP_RECYCLE_DRAG_PROBE_OK'
} catch {
    Log "PROBE_ERROR $($_.Exception.Message)"
    throw
} finally {
    if (Test-Path -LiteralPath $hostLog) {
        Log '--- host desktop log ---'
        Get-Content -LiteralPath $hostLog -Encoding UTF8 | ForEach-Object { Log "HOSTLOG $_" }
    }
    if ($RealRecycle) {
        # Remove only entries created by this probe (matched by original path under
        # this probe's fixture directory), leaving any pre-existing user items intact.
        $cleanup = @(Find-TestRealRecycleEntries)
        foreach ($entry in $cleanup) {
            if (Test-Path -LiteralPath $entry.Payload) { Remove-Item -LiteralPath $entry.Payload -Recurse -Force -ErrorAction SilentlyContinue }
            if (Test-Path -LiteralPath $entry.Info) { Remove-Item -LiteralPath $entry.Info -Force -ErrorAction SilentlyContinue }
        }
        Log "REAL_RECYCLE_CLEANED=$($cleanup.Count)"
    }
    if ($hostProc) {
        [void][DropProbe]::TerminateProcess($hostProc.Handle, 0)
        [void][DropProbe]::WaitForSingleObject($hostProc.Handle, 2500)
        [void][DropProbe]::CloseHandle($hostProc.Handle)
    }
    if ($desk -ne [IntPtr]::Zero) { [void][DropProbe]::CloseDesktop($desk) }
    foreach ($name in 'WIN_SHELL_DESKTOP_DIRS','WIN_SHELL_DESKTOP_VIRTUAL_ITEMS','WIN_SHELL_DESKTOP_POS_FILE','WIN_SHELL_DESKTOP_LOG','WIN_SHELL_TASKBAR_LOG','WIN_SHELL_TRAY_LOG','WIN_SHELL_NO_WATCHDOG','WIN_SHELL_SURFACE','WIN_SHELL_THEME','WIN_SHELL_HOST_MUTEX','WIN_SHELL_RECYCLE_ROOT','WIN_SHELL_RECYCLE_CACHE') {
        Remove-Item "Env:$name" -ErrorAction SilentlyContinue
    }
}