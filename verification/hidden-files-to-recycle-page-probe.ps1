param([string]$BinDir = '')
$repoRoot = Split-Path -Parent $PSScriptRoot
if (-not $BinDir) { $BinDir = Join-Path $repoRoot 'target\debug' }
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class RecyclePageProbe {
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
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern IntPtr CreateDesktopW(string name, IntPtr device, IntPtr devmode, int flags, uint access, IntPtr sa);
    [DllImport("user32.dll")] public static extern bool SwitchDesktop(IntPtr h);
    [DllImport("user32.dll", SetLastError = true)] public static extern IntPtr OpenInputDesktop(uint flags, bool inherit, uint access);
    [DllImport("user32.dll")] public static extern bool CloseDesktop(IntPtr h);
    [DllImport("user32.dll")] public static extern bool EnumDesktopWindows(IntPtr hDesk, EnumProc cb, IntPtr lp);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int hgt, bool repaint);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
    [DllImport("kernel32.dll")] public static extern uint WaitForSingleObject(IntPtr h, uint ms);
    [DllImport("kernel32.dll")] public static extern bool TerminateProcess(IntPtr h, uint code);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
    public delegate bool EnumProc(IntPtr h, IntPtr lp);
    public class WinInfo { public IntPtr Hwnd; public int Pid; public string Class = ""; public string Title = ""; public int X, Y, W, H; public bool Visible; }
    public static WinInfo[] ListWindows(IntPtr desk) {
        var list = new List<WinInfo>();
        EnumDesktopWindows(desk, (h, lp) => {
            uint pid; GetWindowThreadProcessId(h, out pid);
            var cls = new StringBuilder(128); GetClassNameW(h, cls, 128);
            var title = new StringBuilder(256); GetWindowTextW(h, title, 256);
            RECT r; GetWindowRect(h, out r);
            list.Add(new WinInfo { Hwnd = h, Pid = (int)pid, Class = cls.ToString(), Title = title.ToString(), X = r.Left, Y = r.Top, W = r.Right - r.Left, H = r.Bottom - r.Top, Visible = IsWindowVisible(h) });
            return true;
        }, IntPtr.Zero);
        return list.ToArray();
    }
    public static string ClientPoint(IntPtr h, int x, int y) {
        POINT p; p.X = x; p.Y = y;
        ClientToScreen(h, ref p);
        return p.X + "," + p.Y;
    }
}
'@

$outDir = Join-Path (Join-Path $repoRoot 'target') 'files-to-recycle-page-probe'
Remove-Item -Recurse -Force -LiteralPath $outDir -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
$logPath = Join-Path $outDir 'probe.log'
function Log([string]$m) { Add-Content -LiteralPath $logPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }

$desktopName = 'WinShellRecPage-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$desk = [RecyclePageProbe]::CreateDesktopW($desktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
if ($desk -eq [IntPtr]::Zero) { throw "CreateDesktopW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
$origDesk = [RecyclePageProbe]::OpenInputDesktop(0, $false, 0x000F01FF)

$sourceFixture = Join-Path $outDir 'fixture-source'
$recycleRoot = Join-Path $outDir 'recycle-root'
New-Item -ItemType Directory -Force -Path $sourceFixture | Out-Null
New-Item -ItemType Directory -Force -Path $recycleRoot | Out-Null
$sourceFolder = Join-Path $sourceFixture '新建文件夹'
New-Item -ItemType Directory -Force -Path $sourceFolder | Out-Null
Set-Content -LiteralPath (Join-Path $sourceFolder 'inside.txt') -Value 'recycle-page' -Encoding UTF8

$env:WIN_SHELL_RECYCLE_ROOT = $recycleRoot
$env:WIN_SHELL_RECYCLE_CACHE = Join-Path $outDir 'recycle-cache.bin'
$env:WIN_SHELL_VIEW_PREFS = Join-Path $outDir 'view-prefs.txt'
Set-Content -LiteralPath $env:WIN_SHELL_VIEW_PREFS -Value "mode=details`r`nzoom=2" -Encoding UTF8

function Start-Hidden([string]$exe, [string]$argsLine, [string]$cwd) {
    $cmd = '"' + $exe + '" ' + $argsLine
    $si = New-Object RecyclePageProbe+STARTUPINFO
    $si.cb = [Runtime.InteropServices.Marshal]::SizeOf([type][RecyclePageProbe+STARTUPINFO])
    $si.lpDesktop = "WinSta0\$desktopName"
    $pi = New-Object RecyclePageProbe+PROCESS_INFORMATION
    $sb = New-Object System.Text.StringBuilder $cmd
    $ok = [RecyclePageProbe]::CreateProcessW($exe, $sb, [IntPtr]::Zero, [IntPtr]::Zero, $false, 0, [IntPtr]::Zero, $cwd, [ref]$si, [ref]$pi)
    if (-not $ok) { throw "CreateProcessW failed for $exe : $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    [void][RecyclePageProbe]::CloseHandle($pi.hThread)
    return [pscustomobject]@{ Handle = $pi.hProcess; Pid = $pi.dwProcessId }
}
function Stop-Hidden($proc) {
    if ($null -eq $proc) { return }
    [void][RecyclePageProbe]::TerminateProcess($proc.Handle, 0)
    [void][RecyclePageProbe]::WaitForSingleObject($proc.Handle, 2500)
    [void][RecyclePageProbe]::CloseHandle($proc.Handle)
}
function Find-Window([scriptblock]$pred, [int]$timeoutMs = 15000) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($timeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) {
        $w = @([RecyclePageProbe]::ListWindows($desk) | Where-Object { & $pred $_ } | Select-Object -First 1)
        if ($w.Count -gt 0 -and $null -ne $w[0]) { return $w[0] }
        Start-Sleep -Milliseconds 100
    }
    return $null
}
function Capture($win, [string]$path) {
    $bmp = New-Object System.Drawing.Bitmap([Math]::Max(1, $win.W), [Math]::Max(1, $win.H))
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $g.GetHdc()
    $ok = [RecyclePageProbe]::PrintWindow($win.Hwnd, $hdc, 2)
    $g.ReleaseHdc($hdc); $g.Dispose()
    if ($ok) { $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png) }
    $bmp.Dispose()
    return $ok
}

$srcProc = $null
$recycleProc = $null
$switched = $false
try {
    $filesExe = Join-Path $BinDir 'win-files.exe'
    $cwd = Split-Path -Parent $filesExe
    $recycleProc = Start-Hidden $filesExe '--recycle-bin' $cwd
    $srcProc = Start-Hidden $filesExe ('--path "' + $sourceFixture + '"') $cwd
    Log "SRC_PID=$($srcProc.Pid) RECYCLE_PID=$($recycleProc.Pid) DESKTOP=$desktopName"

    $srcWin = Find-Window { $_.Pid -eq $srcProc.Pid -and $_.Visible -and $_.W -gt 500 -and $_.H -gt 400 } 20000
    $recycleWin = Find-Window { $_.Pid -eq $recycleProc.Pid -and $_.Visible -and $_.W -gt 500 -and $_.H -gt 400 } 20000
    if (-not $srcWin) { throw 'source win-files window missing' }
    if (-not $recycleWin) { throw 'recycle-bin win-files window missing' }
    Start-Sleep -Milliseconds 1600
    [void][RecyclePageProbe]::MoveWindow($srcWin.Hwnd, 30, 70, 800, 760, $true)
    [void][RecyclePageProbe]::MoveWindow($recycleWin.Hwnd, 870, 70, 880, 760, $true)
    Start-Sleep -Milliseconds 700
    $srcWin = @([RecyclePageProbe]::ListWindows($desk) | Where-Object { $_.Pid -eq $srcProc.Pid -and $_.Class -eq 'Zed::Window' -and $_.Visible -and $_.Title -eq '文件资源管理器' } | Select-Object -First 1)[0]
    $recycleWin = @([RecyclePageProbe]::ListWindows($desk) | Where-Object { $_.Pid -eq $recycleProc.Pid -and $_.Class -eq 'Zed::Window' -and $_.Visible -and $_.Title -eq '文件资源管理器' } | Select-Object -First 1)[0]
    Log "SRC_HWND=$($srcWin.Hwnd) RECT=$($srcWin.X),$($srcWin.Y),$($srcWin.W),$($srcWin.H) RECYCLE_HWND=$($recycleWin.Hwnd) RECT=$($recycleWin.X),$($recycleWin.Y),$($recycleWin.W),$($recycleWin.H)"
    Log "CAP_START_SRC=$(Capture $srcWin (Join-Path $outDir '01-source-start.png')) CAP_START_RECYCLE=$(Capture $recycleWin (Join-Path $outDir '02-recycle-start.png'))"

    $switched = [RecyclePageProbe]::SwitchDesktop($desk)
    if (-not $switched) { throw "SwitchDesktop failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
    Start-Sleep -Milliseconds 500
    # The window is already visible after SwitchDesktop. Calling ShowWindow(SW_SHOW)
    # here makes the GPUI window hide itself on this build, so leave its state alone.
    Start-Sleep -Milliseconds 300

    $src = [RecyclePageProbe]::ClientPoint($srcWin.Hwnd, 250, 180)
    $dst = [RecyclePageProbe]::ClientPoint($recycleWin.Hwnd, 420, 320)
    $sx, $sy = $src.Split(',') | ForEach-Object { [int]$_ }
    $tx, $ty = $dst.Split(',') | ForEach-Object { [int]$_ }
    Log "DRAG_FROM=$sx,$sy TO=$tx,$ty"

    $dragDriver = Join-Path $PSScriptRoot 'tray-input-driver.exe'
    $driverProc = Start-Hidden $dragDriver "drag $sx $sy $tx $ty" (Split-Path -Parent $dragDriver)
    [void][RecyclePageProbe]::WaitForSingleObject($driverProc.Handle, 15000)
    [void][RecyclePageProbe]::CloseHandle($driverProc.Handle)
    Start-Sleep -Milliseconds 1800

    Log "AFTER_DRAG source_exists=$(Test-Path -LiteralPath $sourceFolder) source_fixture=[$((Get-ChildItem -LiteralPath $sourceFixture -Name) -join ',')] recycle=[$((Get-ChildItem -LiteralPath $recycleRoot -Name) -join ',')]"
    Log "CAP_AFTER_SRC=$(Capture $srcWin (Join-Path $outDir '03-source-after.png')) CAP_AFTER_RECYCLE=$(Capture $recycleWin (Join-Path $outDir '04-recycle-after.png'))"
    if (Test-Path -LiteralPath $sourceFolder) { throw 'source folder still exists after drop onto Recycle Bin page' }
    $payloads = @(Get-ChildItem -LiteralPath $recycleRoot -Directory -Filter '$R*')
    if ($payloads.Count -lt 1) { throw 'no Recycle Bin payload after page drop' }
    if (-not (Test-Path -LiteralPath (Join-Path $payloads[0].FullName 'inside.txt'))) { throw 'recycled folder content missing after page drop' }
    Log 'FILES_TO_RECYCLE_PAGE_PROBE_OK'
} catch {
    Log "PROBE_ERROR $($_.Exception.Message)"
    throw
} finally {
    if ($switched -and $origDesk -ne [IntPtr]::Zero) {
        [void][RecyclePageProbe]::SwitchDesktop($origDesk)
        Start-Sleep -Milliseconds 300
    }
    Stop-Hidden $srcProc
    Stop-Hidden $recycleProc
    if ($origDesk -ne [IntPtr]::Zero) { [void][RecyclePageProbe]::CloseDesktop($origDesk) }
    if ($desk -ne [IntPtr]::Zero) { [void][RecyclePageProbe]::CloseDesktop($desk) }
    foreach ($name in 'WIN_SHELL_RECYCLE_ROOT','WIN_SHELL_RECYCLE_CACHE','WIN_SHELL_VIEW_PREFS') {
        Remove-Item "Env:$name" -ErrorAction SilentlyContinue
    }
}