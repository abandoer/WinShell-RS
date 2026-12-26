param(
    [string]$Exe = "$(Split-Path -Parent $PSScriptRoot)\target\release\examples\anim_probe.exe",
    [string]$OutDir = "$(Split-Path -Parent $PSScriptRoot)\target\anim-probe-211"
)
$ErrorActionPreference = 'Stop'
if (-not (Test-Path -LiteralPath $Exe)) { throw "probe exe missing: $Exe" }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$report = Join-Path $OutDir 'report.txt'
$animLog = Join-Path $OutDir 'anim.log'
Remove-Item -LiteralPath $report,$animLog -ErrorAction SilentlyContinue
Add-Type @'
using System; using System.Text; using System.Runtime.InteropServices;
public static class AnimProbe211 {
 [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)] public struct STARTUPINFO { public int cb; public string lpReserved, lpDesktop, lpTitle; public int dwX,dwY,dwXSize,dwYSize,dwXCountChars,dwYCountChars,dwFillAttribute,dwFlags; public short wShowWindow,cbReserved2; public IntPtr lpReserved2,hStdInput,hStdOutput,hStdError; }
 [StructLayout(LayoutKind.Sequential)] public struct PROCESS_INFORMATION { public IntPtr hProcess,hThread; public int dwProcessId,dwThreadId; }
 [DllImport("user32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern IntPtr CreateDesktopW(string name, IntPtr dev, IntPtr dm, int flags, uint access, IntPtr sa);
 [DllImport("user32.dll")] public static extern bool CloseDesktop(IntPtr d);
 [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
 [DllImport("kernel32.dll")] public static extern uint WaitForSingleObject(IntPtr h, uint ms);
 [DllImport("kernel32.dll")] public static extern bool TerminateProcess(IntPtr h, uint code);
 [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
 public static object[] Start(string exe, string argsLine, string desktopName, string cwd) {
  STARTUPINFO si = new STARTUPINFO(); si.cb = Marshal.SizeOf(typeof(STARTUPINFO)); si.lpDesktop = "WinSta0\\" + desktopName;
  PROCESS_INFORMATION pi; string cmd = "\"" + exe + "\" " + argsLine;
  if (!CreateProcessW(exe, new StringBuilder(cmd), IntPtr.Zero, IntPtr.Zero, false, 0, IntPtr.Zero, cwd, ref si, out pi)) throw new Exception("CreateProcessW err=" + Marshal.GetLastWin32Error());
  CloseHandle(pi.hThread); return new object[] { pi.hProcess, pi.dwProcessId };
 }
}
'@
$name = 'WinShellAnimProbe' + [Guid]::NewGuid().ToString('N').Substring(0,8)
$desk = [AnimProbe211]::CreateDesktopW($name, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x1FF, [IntPtr]::Zero)
if ($desk -eq [IntPtr]::Zero) { throw "CreateDesktop failed $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
$env:WIN_SHELL_ANIM_LOG = $animLog
$hproc = [IntPtr]::Zero
try {
  $proc = [AnimProbe211]::Start($Exe, "`"$report`"", $name, $OutDir)
  $hproc = [IntPtr]$proc[0]
  $pidProbe = [int]$proc[1]
  "started pid=$pidProbe desktop=$name"
  $waited = [AnimProbe211]::WaitForSingleObject($hproc, 20000)
  "wait=$waited exited=$($waited -eq 0)"
} catch {
  "ERROR $($_.Exception.Message)"
} finally {
  if ($hproc -ne [IntPtr]::Zero) {
    [void][AnimProbe211]::WaitForSingleObject($hproc, 1500)
    [void][AnimProbe211]::TerminateProcess($hproc, 0)
    [void][AnimProbe211]::CloseHandle($hproc)
  }
  [void][AnimProbe211]::CloseDesktop($desk)
}
"---- REPORT ----"
if (Test-Path -LiteralPath $report) { Get-Content -LiteralPath $report -Raw -Encoding UTF8 } else { "NO_REPORT" }
"---- ANIM LOG ----"
if (Test-Path -LiteralPath $animLog) { Get-Content -LiteralPath $animLog -Raw -Encoding UTF8 } else { "NO_ANIM_LOG" }