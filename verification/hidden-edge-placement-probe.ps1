param([string]$EdgeExe = 'C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe', [string]$ReportPath = "$(Split-Path -Parent $PSScriptRoot)\target\edge-placement-probe.log")
$ErrorActionPreference = 'Stop'
Add-Type @'
using System; using System.Text; using System.Runtime.InteropServices;
public static class EdgePlacementProbe {
 [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)] public struct STARTUPINFO { public int cb; public string lpReserved, lpDesktop, lpTitle; public int dwX,dwY,dwXSize,dwYSize,dwXCountChars,dwYCountChars,dwFillAttribute,dwFlags; public short wShowWindow,cbReserved2; public IntPtr lpReserved2,hStdInput,hStdOutput,hStdError; }
 [StructLayout(LayoutKind.Sequential)] public struct PROCESS_INFORMATION { public IntPtr hProcess,hThread; public int dwProcessId,dwThreadId; }
 [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L,T,R,B; }
 [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X,Y; }
 [StructLayout(LayoutKind.Sequential)] public struct WINDOWPLACEMENT { public int length,flags,showCmd; public POINT minPos,maxPos; public RECT normal; }
 public delegate bool EnumProc(IntPtr h, IntPtr l);
 [DllImport("user32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern IntPtr CreateDesktopW(string name, IntPtr dev, IntPtr dm, int flags, uint access, IntPtr sa);
 [DllImport("user32.dll")] public static extern bool CloseDesktop(IntPtr d);
 [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
 [DllImport("kernel32.dll")] public static extern bool TerminateProcess(IntPtr h, uint code); [DllImport("kernel32.dll")] public static extern uint WaitForSingleObject(IntPtr h, uint ms); [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
 [DllImport("user32.dll")] public static extern bool EnumDesktopWindows(IntPtr d, EnumProc cb, IntPtr l);
 [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
 [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
 [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr h);
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
 [DllImport("user32.dll")] public static extern bool GetWindowPlacement(IntPtr h, ref WINDOWPLACEMENT p);
 [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
 [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr w, IntPtr l);
 public static string Describe(IntPtr h) {
  RECT r; GetWindowRect(h, out r); WINDOWPLACEMENT p = new WINDOWPLACEMENT(); p.length = Marshal.SizeOf(typeof(WINDOWPLACEMENT)); GetWindowPlacement(h, ref p);
  StringBuilder c = new StringBuilder(128); GetClassNameW(h, c, 128); StringBuilder t = new StringBuilder(256); GetWindowTextW(h, t, 256);
  return String.Format("hwnd={0} class={1} title={2} visible={3} iconic={4} zoomed={5} flags=0x{6:X} showCmd={7} normal={8},{9},{10},{11} rect={12},{13},{14},{15}", h, c, t, IsWindowVisible(h), IsIconic(h), IsZoomed(h), p.flags, p.showCmd, p.normal.L,p.normal.T,p.normal.R,p.normal.B, r.L,r.T,r.R,r.B);
 }
 public static object[] Start(string exe, string argsLine, string desktopName, string cwd) {
  STARTUPINFO si = new STARTUPINFO(); si.cb = Marshal.SizeOf(typeof(STARTUPINFO)); si.lpDesktop = "WinSta0\\" + desktopName;
  PROCESS_INFORMATION pi; string cmd = "\"" + exe + "\" " + argsLine;
  if (!CreateProcessW(exe, new StringBuilder(cmd), IntPtr.Zero, IntPtr.Zero, false, 0, IntPtr.Zero, cwd, ref si, out pi)) throw new Exception("CreateProcessW err=" + Marshal.GetLastWin32Error());
  CloseHandle(pi.hThread); return new object[] { pi.hProcess, pi.dwProcessId };
 }
 public static IntPtr FindWindow(IntPtr desk, int pid) {
  IntPtr found = IntPtr.Zero;
  EnumDesktopWindows(desk, delegate(IntPtr h, IntPtr l) {
   uint wp; GetWindowThreadProcessId(h, out wp); if ((int)wp != pid) return true;
   StringBuilder c = new StringBuilder(128); GetClassNameW(h, c, 128);
   if (c.ToString().StartsWith("Chrome_WidgetWin_1") && IsWindowVisible(h)) { found = h; return false; }
   return true;
  }, IntPtr.Zero); return found;
 }
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
}
'@
$name = 'EdgePlacementProbe' + [Guid]::NewGuid().ToString('N').Substring(0,8)
$desk = [EdgePlacementProbe]::CreateDesktopW($name, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x1FF, [IntPtr]::Zero)
if ($desk -eq [IntPtr]::Zero) { throw "CreateDesktop failed $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
$profile = Join-Path (Split-Path $ReportPath) ('edge-placement-profile-' + $name)
$lines = New-Object System.Collections.Generic.List[string]
try {
  $proc = [EdgePlacementProbe]::Start($EdgeExe, "--user-data-dir=`"$profile`" --no-first-run --no-default-browser-check --disable-features=msEdgeFirstRunExperience about:blank", $name, (Split-Path $EdgeExe))
  $hproc = [IntPtr]$proc[0]; $pidEdge = [int]$proc[1]
  $lines.Add("started pid=$pidEdge desktop=$name")
  $hwnd = [IntPtr]::Zero
  for ($i=0; $i -lt 100 -and $hwnd -eq [IntPtr]::Zero; $i++) { Start-Sleep -Milliseconds 150; $hwnd = [EdgePlacementProbe]::FindWindow($desk, $pidEdge) }
  if ($hwnd -eq [IntPtr]::Zero) { $lines.Add('NO_WINDOW'); throw 'no edge window' }
  Start-Sleep -Milliseconds 800
  $lines.Add('INITIAL ' + [EdgePlacementProbe]::Describe($hwnd))
  [void][EdgePlacementProbe]::ShowWindow($hwnd, 3); Start-Sleep -Milliseconds 700
  $lines.Add('MAXIMIZED ' + [EdgePlacementProbe]::Describe($hwnd))
  [void][EdgePlacementProbe]::ShowWindow($hwnd, 6); Start-Sleep -Milliseconds 500
  $lines.Add('MINIMIZED ' + [EdgePlacementProbe]::Describe($hwnd))
  [void][EdgePlacementProbe]::ShowWindow($hwnd, 9); Start-Sleep -Milliseconds 700
  $lines.Add('RESTORED ' + [EdgePlacementProbe]::Describe($hwnd))
  [void][EdgePlacementProbe]::PostMessageW($hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)
  Start-Sleep -Milliseconds 400
  [void][EdgePlacementProbe]::TerminateProcess($hproc, 0); [void][EdgePlacementProbe]::WaitForSingleObject($hproc, 1500); [void][EdgePlacementProbe]::CloseHandle($hproc)
} catch {
  $lines.Add('ERROR ' + $_.Exception.Message)
} finally {
  $lines | Set-Content -LiteralPath $ReportPath -Encoding UTF8
  [void][EdgePlacementProbe]::CloseDesktop($desk)
  if (Test-Path -LiteralPath $profile) { Remove-Item -LiteralPath $profile -Recurse -Force -ErrorAction SilentlyContinue }
}
$lines