param(
    [string]$LogPath = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-installer-shortcut-ui-test.log",
    [string]$Installer = "$(Split-Path -Parent $PSScriptRoot)\dist\WinShell-Installer.exe",
    [string]$Shot = "$(Split-Path -Parent $PSScriptRoot)\target\installer-shortcut-fix.png"
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class InstallerUiProbe {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowW(string cls, IntPtr title);
    [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr hwnd, int id);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr hwnd, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
    public delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc proc, IntPtr lparam);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr hwnd, System.Text.StringBuilder buf, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hwnd, System.Text.StringBuilder buf, int max);
    public static string ListWindows(uint wantPid) {
        var lines = new System.Collections.Generic.List<string>();
        EnumWindows((h, l) => {
            uint pid; GetWindowThreadProcessId(h, out pid);
            if (wantPid == 0 || pid == wantPid) {
                var c = new System.Text.StringBuilder(256); GetClassNameW(h, c, 256);
                var t = new System.Text.StringBuilder(256); GetWindowTextW(h, t, 256);
                lines.Add(pid + "|" + c + "|" + t);
            }
            return true;
        }, IntPtr.Zero);
        return string.Join("; ", lines);
    }
}
'@
$log = New-Object System.Collections.Generic.List[string]
function Log([string]$line) {
    $log.Add($line)
    Add-Content -LiteralPath $LogPath -Value $line -Encoding UTF8
}
$existing = @(Get-Process -Name 'WinShell-Installer' -ErrorAction SilentlyContinue)
if ($existing.Count -gt 0) {
    Log "SKIP existing WinShell-Installer process running"
    exit 2
}
$proc = Start-Process -FilePath $Installer -PassThru
try {
    $hwnd = [IntPtr]::Zero
    for ($i = 0; $i -lt 100; $i++) {
        Start-Sleep -Milliseconds 100
        $hwnd = [InstallerUiProbe]::FindWindowW('WinShellRsInstallerWindow', [IntPtr]::Zero)
        if ($hwnd -ne [IntPtr]::Zero) { break }
    }
    if ($hwnd -eq [IntPtr]::Zero) {
        Log "PROC_HAS_EXITED=$($proc.HasExited) PID=$($proc.Id)"
        if ($proc.HasExited) { Log "PROC_EXIT_CODE=$($proc.ExitCode)" }
        Log "WINDOWS_ALL=$([InstallerUiProbe]::ListWindows(0))"
        Log "WINDOWS_PID=$([InstallerUiProbe]::ListWindows([uint32]$proc.Id))"
        throw 'installer window not found'
    }
    Start-Sleep -Milliseconds 500
    [void][InstallerUiProbe]::SetForegroundWindow($hwnd)
    Start-Sleep -Milliseconds 300

    $desktopToggle = [InstallerUiProbe]::GetDlgItem($hwnd, 1201)
    $startToggle = [InstallerUiProbe]::GetDlgItem($hwnd, 1202)
    $dirEdit = [InstallerUiProbe]::GetDlgItem($hwnd, 1010)
    Log "DESKTOP_TOGGLE_PRESENT=$($desktopToggle -ne [IntPtr]::Zero)"
    Log "STARTMENU_TOGGLE_PRESENT=$($startToggle -ne [IntPtr]::Zero)"
    Log "DIR_EDIT_PRESENT=$($dirEdit -ne [IntPtr]::Zero)"

    $rect = New-Object InstallerUiProbe+RECT
    [void][InstallerUiProbe]::GetWindowRect($hwnd, [ref]$rect)
    $w = $rect.Right - $rect.Left
    $h = $rect.Bottom - $rect.Top
    Log "WINDOW_RECT=${w}x${h}"
    $bmp = New-Object System.Drawing.Bitmap($w, $h)
    try {
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        try {
            $hdc = $g.GetHdc()
            try {
                $ok = [InstallerUiProbe]::PrintWindow($hwnd, $hdc, 2)
                Log "PRINTWINDOW=$ok"
            } finally { $g.ReleaseHdc($hdc) }
        } finally { $g.Dispose() }
        $bmp.Save($Shot, [System.Drawing.Imaging.ImageFormat]::Png)
        Log "SHOT=$Shot"
    } finally { $bmp.Dispose() }

    [void][InstallerUiProbe]::PostMessageW($hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)
    Start-Sleep -Milliseconds 500
    Log "CLOSED=$(-not [InstallerUiProbe]::IsWindow($hwnd))"
    Log "RESULT_UI_SHORTCUT=$(($desktopToggle -eq [IntPtr]::Zero) -and ($startToggle -eq [IntPtr]::Zero) -and ($dirEdit -ne [IntPtr]::Zero))"
} finally {
    if (-not $proc.HasExited) {
        try { $proc.Kill() } catch {}
    }
}