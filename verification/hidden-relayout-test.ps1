$ErrorActionPreference = 'Stop'
. "$(Split-Path -Parent $PSScriptRoot)\target\style-audit\hidden-lib.ps1"
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class RhDisp {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Ansi)]
    public struct DEVMODE {
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmDeviceName;
        public short dmSpecVersion, dmDriverVersion, dmSize, dmDriverExtra;
        public int dmFields, dmPositionX, dmPositionY, dmDisplayOrientation, dmDisplayFixedOutput;
        public short dmColor, dmDuplex, dmYResolution, dmTTOption, dmCollate;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmFormName;
        public short dmLogPixels;
        public int dmBitsPerPel, dmPelsWidth, dmPelsHeight, dmDisplayFlags, dmDisplayFrequency;
        public int dmICMMethod, dmICMIntent, dmMediaType, dmDitherType, dmReserved1, dmReserved2, dmPanningWidth, dmPanningHeight;
    }
    [DllImport("user32.dll", EntryPoint = "EnumDisplaySettingsA", CharSet = CharSet.Ansi, SetLastError = true)]
    public static extern bool EnumDisplaySettingsA(string deviceName, int modeNum, ref DEVMODE dm);
    [DllImport("user32.dll", EntryPoint = "ChangeDisplaySettingsExA", CharSet = CharSet.Ansi, SetLastError = true)]
    public static extern int ChangeDisplaySettingsExA(string deviceName, ref DEVMODE dm, IntPtr hwnd, uint flags, IntPtr lParam);
    public static DEVMODE Current() {
        var dm = new DEVMODE();
        dm.dmSize = (short)Marshal.SizeOf(typeof(DEVMODE));
        if (!EnumDisplaySettingsA(null, -1, ref dm)) throw new Exception("EnumDisplaySettingsA(current) failed: " + Marshal.GetLastWin32Error());
        return dm;
    }
    public static int Apply(string device, int width, int height, uint flags) {
        var dm = new DEVMODE();
        dm.dmSize = (short)Marshal.SizeOf(typeof(DEVMODE));
        if (!EnumDisplaySettingsA(null, -1, ref dm)) throw new Exception("EnumDisplaySettingsA(current) failed: " + Marshal.GetLastWin32Error());
        dm.dmFields = 0x80000 | 0x100000; // DM_PELSWIDTH | DM_PELSHEIGHT
        dm.dmPelsWidth = width;
        dm.dmPelsHeight = height;
        return ChangeDisplaySettingsExA(device, ref dm, IntPtr.Zero, flags, IntPtr.Zero);
    }
    public static int Restore(string device, DEVMODE original) {
        original.dmFields = 0x80000 | 0x100000 | 0x40000 | 0x400000; // size + bpp + frequency
        return ChangeDisplaySettingsExA(device, ref original, IntPtr.Zero, 0, IntPtr.Zero);
    }
}
"@

$root = "$(Split-Path -Parent $PSScriptRoot)\target\relayout-test"
if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
New-Item -ItemType Directory -Force -Path $root | Out-Null
$local = Join-Path $root 'localappdata'
$stateDir = Join-Path $local 'win-shell-rs'
New-Item -ItemType Directory -Force -Path $stateDir | Out-Null
# Presence of shell-backup.txt makes the host take the production watchdog
# path (confirm-production-restore), matching a real takeover.
Set-Content -LiteralPath (Join-Path $stateDir 'shell-backup.txt') -Value 'relayout-test-fixture' -Encoding ASCII
$desktopDir = Join-Path $root 'Desktop'
New-Item -ItemType Directory -Force -Path $desktopDir | Out-Null
Set-Content -LiteralPath (Join-Path $desktopDir 'readme.txt') -Value 'relayout test' -Encoding UTF8
$logPath = Join-Path $root 'run.log'
function Log([string]$m) { $m | Out-File -LiteralPath $logPath -Append -Encoding UTF8 }
Set-Content -LiteralPath $logPath -Value 'relayout-test'

$env:LOCALAPPDATA = $local
$env:WIN_SHELL_DESKTOP_DIRS = $desktopDir
$env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $root 'desktop-pos.tsv'
$env:WIN_SHELL_TRAY_LOG = Join-Path $root 'tray.log'
$env:WIN_SHELL_DESKTOP_LOG = Join-Path $root 'desktop.log'
$env:WIN_SHELL_TASKBAR_LOG = Join-Path $root 'taskbar.log'
$env:WIN_SHELL_HOST_MUTEX = 'Local\WinShellRS.Host.RelayoutTest'
$env:WIN_SHELL_NO_WATCHDOG = $null
$env:WIN_SHELL_AUTO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_THEME = 'dark'

Add-Type -AssemblyName System.Windows.Forms
$original = [RhDisp]::Current()
Log ("ORIGINAL_MODE=" + $original.dmPelsWidth + "x" + $original.dmPelsHeight + " dmname=" + $original.dmDeviceName + " freq=" + $original.dmDisplayFrequency)
$device = [System.Windows.Forms.Screen]::PrimaryScreen.DeviceName
Log ("PRIMARY_DEVICE=" + $device)

function Get-TaskbarWindows([int]$ExcludePid = 0) {
    $wins = @([RhDesk]::ListWindows($desk) | Where-Object {
        $_.Class -eq 'Zed::Window' -and $_.Title -like 'WinShellTaskbar*' -and $_.Visible -and $_.Pid -ne $ExcludePid
    })
    return $wins
}
function Get-HostPids {
    $pids = @([RhDesk]::ListWindows($desk) | Where-Object { $_.Class -eq 'Zed::Window' -and ($_.Title -like 'WinShellTaskbar*' -or $_.Title -like 'WinShellDesktop*') } | ForEach-Object { $_.Pid } | Sort-Object -Unique)
    return $pids
}
function Wait-NewTaskbar([int]$OldPid, [int]$ExpectWidth, [int]$TimeoutSec) {
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while ((Get-Date) -lt $deadline) {
        $wins = @(Get-TaskbarWindows)
        $old = @($wins | Where-Object { $_.Pid -eq $OldPid })
        $fresh = @($wins | Where-Object { $_.Pid -ne $OldPid })
        if ($old.Count -eq 0 -and $fresh.Count -gt 0) {
            $tb = $fresh | Select-Object -First 1
            if ([Math]::Abs($tb.W - $ExpectWidth) -lt 40) { return $tb }
        }
        Start-Sleep -Milliseconds 300
    }
    return $null
}

function Stop-TestProcesses {
    try {
        Get-CimInstance Win32_Process -Filter "Name='win-shell-host.exe'" -ErrorAction SilentlyContinue |
            Where-Object { $_.CommandLine -match '--dry-run-open' } |
            ForEach-Object { try { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue } catch {} }
    } catch {}
    try {
        Get-CimInstance Win32_Process -Filter "Name='win-shell-watchdog.exe'" -ErrorAction SilentlyContinue |
            Where-Object { $_.CommandLine -like "*$root*" -or $_.CommandLine -like '*WinShellRS.Host.RelayoutTest*' } |
            ForEach-Object { try { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue } catch {} }
    } catch {}
}

$p = $null
$exitCode = 1
$changed = $false
try {
    $p = Start-Hidden "$(Split-Path -Parent $PSScriptRoot)\target\release\win-shell-host.exe" '--dry-run-open'
    $pidA = $p.ProcessId
    Log "HOST_A_PID=$pidA"
    $deadline = (Get-Date).AddSeconds(25)
    $tbA = $null
    while ((Get-Date) -lt $deadline) {
        $tbA = @(Get-TaskbarWindows | Where-Object { $_.Pid -eq $pidA }) | Select-Object -First 1
        if ($null -ne $tbA) { break }
        Start-Sleep -Milliseconds 300
    }
    if ($null -eq $tbA) { throw 'host A taskbar window did not appear' }
    Log ("A_TASKBAR=" + $tbA.X + "," + $tbA.Y + "," + $tbA.W + "," + $tbA.H)
    $wdA = @(Get-CimInstance Win32_Process -Filter "Name='win-shell-watchdog.exe'" -ErrorAction SilentlyContinue | Where-Object { $_.CommandLine -match "--pid $pidA" })
    Log ("A_WATCHDOG_COUNT=" + $wdA.Count)

    # Switch resolution to 1600x900 (CDS_TEST first, then apply dynamically).
    $test = [RhDisp]::Apply($device, 1600, 900, [uint32]2)
    Log "CDS_TEST_1600x900=$test"
    if ($test -ne 0) { throw "mode 1600x900 not testable: $test" }
    $apply = [RhDisp]::Apply($device, 1600, 900, 0)
    Log "APPLY_1600x900=$apply"
    if ($apply -ne 0) { throw "ChangeDisplaySettingsEx to 1600x900 failed: $apply" }
    $changed = $true

    Start-Sleep -Milliseconds 500
    $tbB = Wait-NewTaskbar $pidA 1600 30
    if ($null -eq $tbB) { throw 'no replacement host after switching to 1600x900' }
    $pidB = $tbB.Pid
    Log ("B_PID=$pidB B_TASKBAR=" + $tbB.X + "," + $tbB.Y + "," + $tbB.W + "," + $tbB.H)
    $dsB = @([RhDesk]::ListWindows($desk) | Where-Object { $_.Pid -eq $pidB -and $_.Title -like 'WinShellDesktop*' -and $_.Visible }) | Select-Object -First 1
    if ($dsB) { Log ("B_DESKTOP=" + $dsB.X + "," + $dsB.Y + "," + $dsB.W + "," + $dsB.H) }
    $wdB = @(Get-CimInstance Win32_Process -Filter "Name='win-shell-watchdog.exe'" -ErrorAction SilentlyContinue)
    Log ("B_WATCHDOG_PIDS=" + (($wdB | ForEach-Object { $_.ProcessId.ToString() + ':' + $_.CommandLine }) -join ' | '))
    $relayoutB = Get-Content -LiteralPath (Join-Path $stateDir 'relayout.log') -ErrorAction SilentlyContinue
    Log ("RELAYOUT_LOG_AFTER_B=" + ($relayoutB -join ' << '))

    # Restore original resolution and expect another relayout handoff.
    $restore = [RhDisp]::Restore($device, $original)
    Log "RESTORE_RESULT=$restore"
    if ($restore -ne 0) { throw "restore display settings failed: $restore" }
    $changed = $false
    Start-Sleep -Milliseconds 500
    $tbC = Wait-NewTaskbar $pidB $original.dmPelsWidth 30
    if ($null -eq $tbC) { throw 'no replacement host after restoring resolution' }
    $pidC = $tbC.Pid
    Log ("C_PID=$pidC C_TASKBAR=" + $tbC.X + "," + $tbC.Y + "," + $tbC.W + "," + $tbC.H)
    $dsC = @([RhDesk]::ListWindows($desk) | Where-Object { $_.Pid -eq $pidC -and $_.Title -like 'WinShellDesktop*' -and $_.Visible }) | Select-Object -First 1
    if ($dsC) { Log ("C_DESKTOP=" + $dsC.X + "," + $dsC.Y + "," + $dsC.W + "," + $dsC.H) }
    $wdC = @(Get-CimInstance Win32_Process -Filter "Name='win-shell-watchdog.exe'" -ErrorAction SilentlyContinue | Where-Object { $_.CommandLine -match "--pid $pidC" })
    Log ("C_WATCHDOG_FOR_NEW_PID=" + $wdC.Count)
    $wdAll = @(Get-CimInstance Win32_Process -Filter "Name='win-shell-watchdog.exe'" -ErrorAction SilentlyContinue)
    Log ("C_ALL_WATCHDOG_COUNT=" + $wdAll.Count)
    $relayoutC = Get-Content -LiteralPath (Join-Path $stateDir 'relayout.log') -ErrorAction SilentlyContinue
    Log ("RELAYOUT_LOG_AFTER_C=" + ($relayoutC -join ' << '))

    $after = [RhDisp]::Current()
    Log ("FINAL_MODE=" + $after.dmPelsWidth + "x" + $after.dmPelsHeight)
    if ($after.dmPelsWidth -eq $original.dmPelsWidth -and $after.dmPelsHeight -eq $original.dmPelsHeight -and
        $tbB.H -gt 0 -and ($tbB.Y + $tbB.H) -ge 880 -and ($tbB.Y + $tbB.H) -le 920 -and
        $tbC.W -ge 1900 -and $tbC.W -le 1930 -and
        $wdC.Count -ge 1) {
        $exitCode = 0
    }
} catch {
    Log ("ERROR=" + $_.Exception.Message)
} finally {
    if ($changed) {
        try { $r = [RhDisp]::Restore($device, $original); Log "FINALLY_RESTORE=$r" } catch { Log ("FINALLY_RESTORE_ERROR=" + $_.Exception.Message) }
    }
    Stop-TestProcesses
    Start-Sleep -Milliseconds 400
}
Get-Content -LiteralPath $logPath
exit $exitCode