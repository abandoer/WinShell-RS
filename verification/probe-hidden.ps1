param([string]$Exe, [string]$LogPath, [switch]$SetShell)
$ErrorActionPreference='Stop'
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class DeskProbe {
  [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)] public struct SI { public int cb; public IntPtr r; public string desktop; public string title; public int a,b,c,d,e,f,g,h; public short i,j; public IntPtr k,l,m,n; }
  [StructLayout(LayoutKind.Sequential)] public struct PI { public IntPtr hp, ht; public int pid, tid; }
  [DllImport("user32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern IntPtr CreateDesktopW(string name, IntPtr dev, IntPtr dm, int flags, uint access, IntPtr sa);
  [DllImport("user32.dll")] public static extern bool SwitchDesktop(IntPtr h);
  [DllImport("user32.dll", SetLastError=true)] public static extern IntPtr OpenInputDesktop(uint flags, bool inherit, uint access);
  [DllImport("user32.dll")] public static extern bool CloseDesktop(IntPtr h);
  [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern bool CreateProcessW(string app, System.Text.StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref SI si, out PI pi);
  [DllImport("kernel32.dll")] public static extern uint WaitForSingleObject(IntPtr h, uint ms);
  [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
  public static bool Launch(string desktop, string exe, string args, string cwd, out IntPtr hp) {
    string cmd = "\"" + exe + "\" " + args;
    SI si = new SI(); si.cb = Marshal.SizeOf(typeof(SI)); si.desktop = "WinSta0\\" + desktop;
    PI pi;
    bool ok = CreateProcessW(exe, new System.Text.StringBuilder(cmd), IntPtr.Zero, IntPtr.Zero, false, 0, IntPtr.Zero, cwd, ref si, out pi);
    CloseHandle(pi.ht); hp = pi.hp; return ok;
  }
}
'@
$name='ProbeDesk-'+[Guid]::NewGuid().ToString('N').Substring(0,8)
$desk=[DeskProbe]::CreateDesktopW($name,[IntPtr]::Zero,[IntPtr]::Zero,0,0x000F01FF,[IntPtr]::Zero)
$orig=[DeskProbe]::OpenInputDesktop(0,$false,0x000F01FF)
try {
  [void][DeskProbe]::SwitchDesktop($desk); Start-Sleep -Milliseconds 400
  $hp=[IntPtr]::Zero
  $argsLine = "`"$LogPath`"" + $(if($SetShell){' --set-shell'}else{''})
  $ok=[DeskProbe]::Launch($name,$Exe,$argsLine,(Split-Path -Parent $Exe), [ref]$hp)
  Write-Output "launch=$ok"
  [void][DeskProbe]::WaitForSingleObject($hp,5000)
  [void][DeskProbe]::CloseHandle($hp)
} finally {
  [void][DeskProbe]::SwitchDesktop($orig); Start-Sleep -Milliseconds 200
  [void][DeskProbe]::CloseDesktop($desk); [void][DeskProbe]::CloseDesktop($orig)
}
if(Test-Path $LogPath){ Get-Content $LogPath -Raw }