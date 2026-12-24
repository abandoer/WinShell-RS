param(
    [Parameter(Mandatory = $true)][string]$ChildScript,
    [Parameter(Mandatory = $true)][string]$LogPath,
    [string]$DesktopName = "WinShell-Verify",
    [int]$TimeoutSec = 120,
    [string[]]$ChildArgs = @()
)
$ErrorActionPreference = 'Stop'
$ChildScript = (Resolve-Path -LiteralPath $ChildScript).Path
$logDir = Split-Path -Parent $LogPath
if (-not (Test-Path -LiteralPath $logDir)) { New-Item -ItemType Directory -Force -Path $logDir | Out-Null }

Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;

public static class HiddenDesktopRunner {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct STARTUPINFO {
        public int cb;
        public string lpReserved;
        public string lpDesktop;
        public string lpTitle;
        public int dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute, dwFlags;
        public short wShowWindow, cbReserved2;
        public IntPtr lpReserved2, hStdInput, hStdOutput, hStdError;
    }
    [StructLayout(LayoutKind.Sequential)]
    public struct PROCESS_INFORMATION {
        public IntPtr hProcess, hThread;
        public int dwProcessId, dwThreadId;
    }
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern IntPtr CreateDesktopW(string name, IntPtr dev, IntPtr dm, uint flags, uint access, IntPtr sa);
    [DllImport("user32.dll", SetLastError = true)]
    public static extern bool CloseDesktop(IntPtr h);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern uint WaitForSingleObject(IntPtr h, uint ms);
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool GetExitCodeProcess(IntPtr h, out uint code);
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool TerminateProcess(IntPtr h, uint code);
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool CloseHandle(IntPtr h);
}
'@

$fullDesktop = "WinSta0\$DesktopName"
$desktop = [HiddenDesktopRunner]::CreateDesktopW($DesktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x10000000, [IntPtr]::Zero)
if ($desktop -eq [IntPtr]::Zero) {
    throw "CreateDesktopW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())"
}
try {
    $stdout = "$LogPath.stdout.txt"
    $cmdExe = 'C:\Windows\System32\cmd.exe'
    $extraArgs = if ($ChildArgs.Count -gt 0) { ' ' + (($ChildArgs | ForEach-Object { "`"$_`"" }) -join ' ') } else { '' }
    $cmdLine = "`"$cmdExe`" /c `"`"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe`" -NoProfile -ExecutionPolicy Bypass -File `"$ChildScript`" -LogPath `"$LogPath`"$extraArgs > `"$stdout`" 2>&1`""
    $si = New-Object HiddenDesktopRunner+STARTUPINFO
    $si.cb = [Runtime.InteropServices.Marshal]::SizeOf([type][HiddenDesktopRunner+STARTUPINFO])
    $si.lpDesktop = $fullDesktop
    $pi = New-Object HiddenDesktopRunner+PROCESS_INFORMATION
    $sb = New-Object System.Text.StringBuilder $cmdLine
    $created = [HiddenDesktopRunner]::CreateProcessW($cmdExe, $sb, [IntPtr]::Zero, [IntPtr]::Zero, $false, 0, [IntPtr]::Zero, "$(Split-Path -Parent $PSScriptRoot)", [ref]$si, [ref]$pi)
    if (-not $created) {
        throw "CreateProcessW failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())"
    }
    $waitMs = [uint32]($TimeoutSec * 1000)
    $wait = [HiddenDesktopRunner]::WaitForSingleObject($pi.hProcess, $waitMs)
    $exitCode = [uint32]0
    if ($wait -eq 0) {
        [void][HiddenDesktopRunner]::GetExitCodeProcess($pi.hProcess, [ref]$exitCode)
    } else {
        [void][HiddenDesktopRunner]::TerminateProcess($pi.hProcess, 124)
        $exitCode = 124
    }
    [void][HiddenDesktopRunner]::CloseHandle($pi.hThread)
    [void][HiddenDesktopRunner]::CloseHandle($pi.hProcess)
    Write-Output "CHILD_EXIT=$exitCode"
    if (Test-Path -LiteralPath $stdout) {
        Write-Output "--- child stdout/stderr ---"
        Get-Content -LiteralPath $stdout -ErrorAction SilentlyContinue
    }
    if (Test-Path -LiteralPath $LogPath) {
        Write-Output "--- child log ---"
        Get-Content -LiteralPath $LogPath -ErrorAction SilentlyContinue
    }
    if ($exitCode -ne 0) { exit 1 }
} finally {
    [void][HiddenDesktopRunner]::CloseDesktop($desktop)
}