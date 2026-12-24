param([string]$LogPath = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-native-start-probe.log")
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class NativeStartProbe {
    public delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc proc, IntPtr lparam);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr hwnd, StringBuilder buf, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hwnd, StringBuilder buf, int max);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
    public static string ListWindows() {
        var lines = new System.Collections.Generic.List<string>();
        EnumWindows((h, l) => {
            uint pid; GetWindowThreadProcessId(h, out pid);
            if (IsWindowVisible(h)) {
                var c = new StringBuilder(256); GetClassNameW(h, c, 256);
                var t = new StringBuilder(256); GetWindowTextW(h, t, 256);
                lines.Add(pid + "|" + c + "|" + t);
            }
            return true;
        }, IntPtr.Zero);
        return string.Join("; ", lines);
    }
}
'@
function Log([string]$line) { Add-Content -LiteralPath $LogPath -Value $line -Encoding UTF8 }
Remove-Item -LiteralPath $LogPath -ErrorAction SilentlyContinue
try {
    $explorer = Start-Process -FilePath 'explorer.exe' -ArgumentList '/separate' -PassThru
    Start-Sleep -Seconds 4
    Log "EXPLORER_LAUNCHED_ID=$($explorer.Id) EXITED=$($explorer.HasExited)"
    Log "EXPLORER_PROCS=$((Get-Process -Name explorer -ErrorAction SilentlyContinue | ForEach-Object { $_.Id }) -join ',')"
    [NativeStartProbe]::keybd_event(0x5B, 0, 0, [UIntPtr]::Zero)
    Start-Sleep -Milliseconds 80
    [NativeStartProbe]::keybd_event(0x5B, 0, 2, [UIntPtr]::Zero)
    Start-Sleep -Seconds 3
    Log "AFTER_WIN=$([NativeStartProbe]::ListWindows())"
    Log "START_PROCESSES=$((Get-Process -Name StartMenuExperienceHost -ErrorAction SilentlyContinue | ForEach-Object { $_.Id }) -join ',')"
} catch {
    Log "ERROR=$($_.Exception.Message)"
}