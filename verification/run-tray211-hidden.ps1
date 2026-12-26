param(
    [Parameter(Mandatory = $true)][string]$ScriptPath,
    [Parameter(Mandatory = $true)][string]$HostExe,
    [Parameter(Mandatory = $true)][string]$FixtureExe,
    [Parameter(Mandatory = $true)][string]$WorkDir
)
$ErrorActionPreference = 'Stop'
Add-Type -ReferencedAssemblies 'System.dll' -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Threading;
public static class OuterDesk211 {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct STARTUPINFO { public int cb; public string lpReserved, lpDesktop, lpTitle; public int dwX,dwY,dwXSize,dwYSize,dwXCountChars,dwYSizeC,dwXCountChars2,dwYCountChars2,dwFillAttribute,dwFlags; public short wShowWindow,cbReserved2; public IntPtr lpReserved2,hStdInput,hStdOutput,hStdError; }
    [StructLayout(LayoutKind.Sequential)] public struct PROCESS_INFORMATION { public IntPtr hProcess, hThread; public int dwProcessId, dwThreadId; }
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern IntPtr CreateDesktopW(string name, IntPtr dev, IntPtr dm, int flags, uint access, IntPtr sa);
    [DllImport("user32.dll", SetLastError = true)] public static extern IntPtr OpenInputDesktop(uint flags, bool inherit, uint access);
    [DllImport("user32.dll")] public static extern bool SwitchDesktop(IntPtr h);
    [DllImport("user32.dll")] public static extern bool CloseDesktop(IntPtr h);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool CreateProcessW(string app, System.Text.StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
    [DllImport("kernel32.dll")] public static extern bool TerminateProcess(IntPtr h, uint code);
    public static int StartOnDesktop(string exe, string argsLine, string cwd, string desktop) {
        STARTUPINFO si = new STARTUPINFO(); si.cb = Marshal.SizeOf(typeof(STARTUPINFO)); si.lpDesktop = "WinSta0\\" + desktop;
        PROCESS_INFORMATION pi;
        string cmd = "\"" + exe + "\" " + argsLine;
        if (!CreateProcessW(exe, new System.Text.StringBuilder(cmd), IntPtr.Zero, IntPtr.Zero, false, 0, IntPtr.Zero, cwd, ref si, out pi)) throw new Exception("CreateProcessW err=" + Marshal.GetLastWin32Error());
        CloseHandle(pi.hThread); CloseHandle(pi.hProcess); return pi.dwProcessId;
    }
}
'@
New-Item -ItemType Directory -Force -Path $WorkDir | Out-Null
$sentinel = Join-Path $WorkDir 'inner-done.txt'
Remove-Item -LiteralPath $sentinel -ErrorAction SilentlyContinue
$name = 'WinShellTrayOuter' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$desk = [OuterDesk211]::CreateDesktopW($name, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
$orig = [OuterDesk211]::OpenInputDesktop(0, $false, 0x000F01FF)
if ($desk -eq [IntPtr]::Zero -or $orig -eq [IntPtr]::Zero) { throw 'desktop create/open failed' }
$childPid = 0
try {
    if (-not [OuterDesk211]::SwitchDesktop($desk)) { throw 'SwitchDesktop failed' }
    Start-Sleep -Milliseconds 500
    $psExe = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    $report = Join-Path $WorkDir 'report.txt'
    $argLine = '-NoProfile -ExecutionPolicy Bypass -File "' + $ScriptPath + '" -InnerMode -InnerDesktopName "' + $name + '" -HostExe "' + $HostExe + '" -FixtureExe "' + $FixtureExe + '" -WorkDir "' + $WorkDir + '" -ReportPath "' + $report + '"'
    $childPid = [OuterDesk211]::StartOnDesktop($psExe, $argLine, $WorkDir, $name)
    $deadline = [DateTime]::UtcNow.AddSeconds(150)
    while ([DateTime]::UtcNow -lt $deadline -and -not (Test-Path -LiteralPath $sentinel)) { Start-Sleep -Milliseconds 250 }
    Start-Sleep -Milliseconds 300
    if (Test-Path -LiteralPath (Join-Path $WorkDir 'report.txt')) {
        Write-Output '---- REPORT ----'
        Get-Content -LiteralPath (Join-Path $WorkDir 'report.txt') -Encoding UTF8
    }
    $res = if (Test-Path -LiteralPath $sentinel) { (Get-Content -LiteralPath $sentinel -Raw).Trim() } else { 'TIMEOUT' }
    Write-Output "OUTER_RESULT=$res"
    if ($res -eq 'True') { exit 0 } else { exit 1 }
} finally {
    if ($childPid -gt 0) { try { Stop-Process -Id $childPid -Force -ErrorAction SilentlyContinue } catch {} }
    [void][OuterDesk211]::SwitchDesktop($orig)
    Start-Sleep -Milliseconds 400
    [void][OuterDesk211]::CloseDesktop($desk)
    [void][OuterDesk211]::CloseDesktop($orig)
}
