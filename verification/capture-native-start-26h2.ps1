param(
    [string]$OutputDir = "$(Split-Path -Parent $PSScriptRoot)\target\native-start-26h2",
    [switch]$KeepOpen
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class NativeStart26H2Probe {
    public delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr lp);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hwnd, StringBuilder sb, int max);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
    [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr hdc, uint flags);
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }

    public static void SendKey(byte vk) {
        keybd_event(vk, 0, 0, UIntPtr.Zero);
        System.Threading.Thread.Sleep(70);
        keybd_event(vk, 0, 2, UIntPtr.Zero);
    }

    public static IntPtr ForegroundStartWindow(int[] pids) {
        IntPtr h = GetForegroundWindow();
        if (h == IntPtr.Zero || !IsWindowVisible(h)) return IntPtr.Zero;
        uint pid; GetWindowThreadProcessId(h, out pid);
        bool match = false;
        for (int i = 0; i < pids.Length; i++) { if (pids[i] == (int)pid) { match = true; break; } }
        if (!match) return IntPtr.Zero;
        RECT r; if (!GetWindowRect(h, out r)) return IntPtr.Zero;
        if (r.Right - r.Left < 300 || r.Bottom - r.Top < 300) return IntPtr.Zero;
        return h;
    }
}
'@

function Get-SearchHostPids {
    $session = (Get-Process -Id $PID).SessionId
    return @(Get-Process -Name SearchHost -ErrorAction SilentlyContinue | Where-Object { $_.SessionId -eq $session } | ForEach-Object { $_.Id })
}

if (-not (Test-Path -LiteralPath $OutputDir)) { New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null }
[void][NativeStart26H2Probe]::SetProcessDPIAware()

$pids = @(Get-SearchHostPids)
$hwnd = [IntPtr]::Zero
if ($pids.Count -gt 0) { $hwnd = [NativeStart26H2Probe]::ForegroundStartWindow([int[]]$pids) }
$opened = $false
if ($hwnd -eq [IntPtr]::Zero) {
    $opened = $true
    [NativeStart26H2Probe]::SendKey(0x5B)
    $deadline = [DateTime]::UtcNow.AddMilliseconds(5000)
    while ([DateTime]::UtcNow -lt $deadline) {
        Start-Sleep -Milliseconds 120
        $pids = @(Get-SearchHostPids)
        if ($pids.Count -gt 0) { $hwnd = [NativeStart26H2Probe]::ForegroundStartWindow([int[]]$pids) }
        if ($hwnd -ne [IntPtr]::Zero) { break }
    }
}
if ($hwnd -eq [IntPtr]::Zero) {
    Write-Output ("DIAG pids={0} hwnd={1}" -f ($pids -join ','), $hwnd)
    throw 'SearchHost 开始菜单窗口未出现'
}
Start-Sleep -Milliseconds 1400

$rect = New-Object NativeStart26H2Probe+RECT
if (-not [NativeStart26H2Probe]::GetWindowRect($hwnd, [ref]$rect)) { throw 'GetWindowRect 失败' }
$w = [Math]::Max(1, $rect.Right - $rect.Left)
$h = [Math]::Max(1, $rect.Bottom - $rect.Top)
$bmp = New-Object System.Drawing.Bitmap($w, $h)
$g = [System.Drawing.Graphics]::FromImage($bmp)
$hdc = $g.GetHdc()
$printed = [NativeStart26H2Probe]::PrintWindow($hwnd, $hdc, 2)
$g.ReleaseHdc($hdc)
$g.Dispose()
$fullPath = Join-Path $OutputDir 'home-window-print.png'
$bmp.Save($fullPath, [System.Drawing.Imaging.ImageFormat]::Png)
$bmp.Dispose()

$bmp2 = New-Object System.Drawing.Bitmap($w, $h)
$g2 = [System.Drawing.Graphics]::FromImage($bmp2)
$g2.CopyFromScreen($rect.Left, $rect.Top, 0, 0, (New-Object System.Drawing.Size($w, $h)), [System.Drawing.CopyPixelOperation]::SourceCopy)
$g2.Dispose()
$screenPath = Join-Path $OutputDir 'home-window-screen.png'
$bmp2.Save($screenPath, [System.Drawing.Imaging.ImageFormat]::Png)
$bmp2.Dispose()

$win = [System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
if (-not $win) { throw 'UIA FromHandle 失败' }
$els = $win.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
$lines = New-Object System.Collections.Generic.List[string]
$lines.Add("# hwnd=$hwnd rect=$($rect.Left),$($rect.Top),$($rect.Right),$($rect.Bottom) count=$($els.Count)")
foreach ($el in $els) {
    try {
        $name = (([string]$el.Current.Name) -replace "[`r`n|]", ' ').Trim()
        $ct = [string]$el.Current.ControlType.ProgrammaticName
        $r = $el.Current.BoundingRectangle
        $rectText = if ($r.IsEmpty) { 'empty' } else { "{0},{1},{2},{3}" -f [int]$r.Left, [int]$r.Top, [int]$r.Width, [int]$r.Height }
        $lines.Add(("{0}|{1}|{2}|offscreen={3}|enabled={4}|id={5}" -f $ct, $name, $rectText, $el.Current.IsOffscreen, $el.Current.IsEnabled, $el.Current.AutomationId))
    } catch {}
}
[System.IO.File]::WriteAllLines((Join-Path $OutputDir 'home-uia.txt'), $lines, (New-Object System.Text.UTF8Encoding($false)))
Write-Output ("START_HWND={0} RECT={1},{2},{3},{4} ELEMENTS={5} OPENED={6}" -f $hwnd, $rect.Left, $rect.Top, $rect.Right, $rect.Bottom, $els.Count, $opened)
if (-not $KeepOpen) {
    [NativeStart26H2Probe]::SendKey(0x1B)
}