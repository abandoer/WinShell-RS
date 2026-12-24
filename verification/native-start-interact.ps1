param(
    [string]$OutputDir = "$(Split-Path -Parent $PSScriptRoot)\target\native-start-26h2",
    [ValidateSet('view-menu','category','category-mouse','category-enter','list','grid','debug-grid','scroll','account','power','context','search','search-query','settings-hover')]
    [string]$Scenario = 'view-menu'
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;

public static class NativeStartInput {
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, int data, UIntPtr extra);
    [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hwnd, StringBuilder sb, int max);
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }

    public static void SendKey(byte vk) {
        keybd_event(vk, 0, 0, UIntPtr.Zero);
        System.Threading.Thread.Sleep(70);
        keybd_event(vk, 0, 2, UIntPtr.Zero);
    }
    public static void ClickAt(int x, int y) {
        SetCursorPos(x, y);
        System.Threading.Thread.Sleep(160);
        mouse_event(0x0001, 0, 0, 0, UIntPtr.Zero);
        System.Threading.Thread.Sleep(120);
        mouse_event(0x0002, 0, 0, 0, UIntPtr.Zero);
        System.Threading.Thread.Sleep(110);
        mouse_event(0x0004, 0, 0, 0, UIntPtr.Zero);
        System.Threading.Thread.Sleep(120);
    }
    public static void RightClickAt(int x, int y) {
        SetCursorPos(x, y);
        System.Threading.Thread.Sleep(150);
        mouse_event(0x0008, 0, 0, 0, UIntPtr.Zero);
        System.Threading.Thread.Sleep(60);
        mouse_event(0x0010, 0, 0, 0, UIntPtr.Zero);
        System.Threading.Thread.Sleep(80);
    }
    public static void WheelAt(int x, int y, int delta) {
        SetCursorPos(x, y);
        System.Threading.Thread.Sleep(100);
        mouse_event(0x0800, 0, 0, delta, UIntPtr.Zero);
    }
    public static void TypeAscii(string s) {
        foreach (char ch in s.ToLowerInvariant()) {
            byte vk = (byte)Char.ToUpperInvariant(ch);
            keybd_event(vk, 0, 0, UIntPtr.Zero);
            System.Threading.Thread.Sleep(35);
            keybd_event(vk, 0, 2, UIntPtr.Zero);
            System.Threading.Thread.Sleep(60);
        }
    }
    public static bool ForegroundInPids(int[] pids) {
        IntPtr h = GetForegroundWindow();
        if (h == IntPtr.Zero) return false;
        uint pid; GetWindowThreadProcessId(h, out pid);
        for (int i = 0; i < pids.Length; i++) { if (pids[i] == (int)pid) return true; }
        return false;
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

if (-not (Test-Path -LiteralPath $OutputDir)) { New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null }
[void][NativeStartInput]::SetProcessDPIAware()

function Get-SearchHostPids {
    $session = (Get-Process -Id $PID).SessionId
    return @(Get-Process -Name SearchHost -ErrorAction SilentlyContinue | Where-Object { $_.SessionId -eq $session } | ForEach-Object { $_.Id })
}

function Get-StartHwnd {
    $pids = @(Get-SearchHostPids)
    if ($pids.Count -eq 0) { return [IntPtr]::Zero }
    return [NativeStartInput]::ForegroundStartWindow([int[]]$pids)
}

function Close-StartMenu {
    for ($i = 0; $i -lt 5; $i++) {
        $pids = @(Get-SearchHostPids)
        if ($pids.Count -eq 0) { return }
        if (-not [NativeStartInput]::ForegroundInPids([int[]]$pids)) { return }
        [NativeStartInput]::SendKey(0x1B)
        Start-Sleep -Milliseconds 240
    }
}

function Save-RegionShot([int]$left, [int]$top, [int]$right, [int]$bottom, [string]$name) {
    $w = $right - $left; $hh = $bottom - $top
    $bmp = New-Object System.Drawing.Bitmap($w, $hh)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($left, $top, 0, 0, (New-Object System.Drawing.Size($w, $hh)), [System.Drawing.CopyPixelOperation]::SourceCopy)
    $g.Dispose()
    $path = Join-Path $OutputDir $name
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    Write-Output "SHOT=$path RECT=$left,$top,$right,$bottom"
}

function Save-WindowShot([IntPtr]$h, [string]$name) {
    $r = New-Object NativeStartInput+RECT
    [void][NativeStartInput]::GetWindowRect($h, [ref]$r)
    $w = $r.Right - $r.Left; $hh = $r.Bottom - $r.Top
    $bmp = New-Object System.Drawing.Bitmap($w, $hh)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($r.Left, $r.Top, 0, 0, (New-Object System.Drawing.Size($w, $hh)), [System.Drawing.CopyPixelOperation]::SourceCopy)
    $g.Dispose()
    $path = Join-Path $OutputDir $name
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    Write-Output "SHOT=$path RECT=$($r.Left),$($r.Top),$($r.Right),$($r.Bottom)"
}

$orig = New-Object NativeStartInput+POINT
[void][NativeStartInput]::GetCursorPos([ref]$orig)
$hwnd = Get-StartHwnd
if ($hwnd -eq [IntPtr]::Zero) {
    for ($attempt = 0; $attempt -lt 2; $attempt++) {
        [NativeStartInput]::SendKey(0x5B)
        $deadline = [DateTime]::UtcNow.AddMilliseconds(2500)
        while ([DateTime]::UtcNow -lt $deadline) {
            Start-Sleep -Milliseconds 120
            $hwnd = Get-StartHwnd
            if ($hwnd -ne [IntPtr]::Zero) { break }
        }
        if ($hwnd -ne [IntPtr]::Zero) { break }
        Start-Sleep -Milliseconds 500
    }
}
if ($hwnd -eq [IntPtr]::Zero) { throw '无法打开原生开始菜单' }
Start-Sleep -Milliseconds 1000
$rect = New-Object NativeStartInput+RECT
[void][NativeStartInput]::GetWindowRect($hwnd, [ref]$rect)

try {
    switch ($Scenario) {
        'view-menu' {
            [NativeStartInput]::ClickAt($rect.Left + 742, $rect.Top + 355)
            Start-Sleep -Milliseconds 600
            Save-WindowShot $hwnd 'view-menu.png'
        }
        'category' {
            [NativeStartInput]::ClickAt($rect.Left + 742, $rect.Top + 355)
            Start-Sleep -Milliseconds 900
            [NativeStartInput]::SendKey(0x26)
            Start-Sleep -Milliseconds 200
            [NativeStartInput]::SendKey(0x26)
            Start-Sleep -Milliseconds 250
            [NativeStartInput]::SendKey(0x0D)
            Start-Sleep -Milliseconds 1200
            Save-WindowShot $hwnd 'view-category.png'
        }
        'category-mouse' {
            [NativeStartInput]::ClickAt($rect.Left + 742, $rect.Top + 355)
            Start-Sleep -Milliseconds 900
            [NativeStartInput]::ClickAt($rect.Left + 750, $rect.Top + 393)
            Start-Sleep -Milliseconds 1200
            Save-WindowShot $hwnd 'view-category-mouse.png'
        }
        'category-enter' {
            [NativeStartInput]::ClickAt($rect.Left + 742, $rect.Top + 355)
            Start-Sleep -Milliseconds 900
            [void][NativeStartInput]::SetCursorPos($rect.Left + 750, $rect.Top + 393)
            Start-Sleep -Milliseconds 500
            [NativeStartInput]::SendKey(0x0D)
            Start-Sleep -Milliseconds 1200
            Save-WindowShot $hwnd 'view-category-enter.png'
        }
        'grid' {
            [NativeStartInput]::ClickAt($rect.Left + 742, $rect.Top + 355)
            Start-Sleep -Milliseconds 900
            [void][NativeStartInput]::SetCursorPos($rect.Left + 750, $rect.Top + 427)
            Start-Sleep -Milliseconds 450
            [NativeStartInput]::SendKey(0x0D)
            Start-Sleep -Milliseconds 1200
            Save-WindowShot $hwnd 'view-grid.png'
        }
        'list' {
            [NativeStartInput]::ClickAt($rect.Left + 742, $rect.Top + 355)
            Start-Sleep -Milliseconds 900
            [NativeStartInput]::SendKey(0x28)
            Start-Sleep -Milliseconds 250
            [NativeStartInput]::SendKey(0x0D)
            Start-Sleep -Milliseconds 1200
            Save-WindowShot $hwnd 'view-list.png'
        }
        'debug-grid' {
            [NativeStartInput]::ClickAt($rect.Left + 742, $rect.Top + 355)
            Start-Sleep -Milliseconds 800
            Save-WindowShot $hwnd 'dbg-grid-1-menu.png'
            [NativeStartInput]::SendKey(0x28)
            Start-Sleep -Milliseconds 500
            Save-WindowShot $hwnd 'dbg-grid-2-down.png'
            [NativeStartInput]::SendKey(0x0D)
            Start-Sleep -Milliseconds 1000
            Save-WindowShot $hwnd 'dbg-grid-3-enter.png'
        }
        'scroll' {
            [NativeStartInput]::WheelAt($rect.Left + 430, $rect.Top + 600, -480)
            Start-Sleep -Milliseconds 500
            Save-WindowShot $hwnd 'scroll-1.png'
            [NativeStartInput]::WheelAt($rect.Left + 430, $rect.Top + 600, -600)
            Start-Sleep -Milliseconds 500
            Save-WindowShot $hwnd 'scroll-2.png'
            [NativeStartInput]::WheelAt($rect.Left + 430, $rect.Top + 600, -800)
            Start-Sleep -Milliseconds 500
            Save-WindowShot $hwnd 'scroll-3.png'
        }
        'account' {
            [NativeStartInput]::ClickAt($rect.Left + 95, $rect.Top + 850)
            Start-Sleep -Milliseconds 900
            $captureLeft = [Math]::Max(0, $rect.Left - 180)
            Save-RegionShot $captureLeft $rect.Top $rect.Right $rect.Bottom 'account-menu.png'
        }
        'power' {
            [NativeStartInput]::ClickAt($rect.Left + 776, $rect.Top + 852)
            Start-Sleep -Milliseconds 600
            Save-WindowShot $hwnd 'power-menu.png'
        }
        'context' {
            [NativeStartInput]::RightClickAt($rect.Left + 188, $rect.Top + 177)
            Start-Sleep -Milliseconds 600
            Save-WindowShot $hwnd 'context-menu.png'
        }
        'search' {
            [NativeStartInput]::ClickAt($rect.Left + 300, $rect.Top + 45)
            Start-Sleep -Milliseconds 400
            Save-WindowShot $hwnd 'search-focus.png'
        }
        'search-query' {
            [NativeStartInput]::ClickAt($rect.Left + 300, $rect.Top + 45)
            Start-Sleep -Milliseconds 400
            [NativeStartInput]::TypeAscii('edge')
            Start-Sleep -Milliseconds 1000
            Save-WindowShot $hwnd 'search-edge.png'
        }
        'settings-hover' {
            [NativeStartInput]::SetCursorPos($rect.Left + 731, $rect.Top + 852)
            Start-Sleep -Milliseconds 500
            Save-WindowShot $hwnd 'footer-hover.png'
        }
    }
} finally {
    [NativeStartInput]::SendKey(0x5B)
    Start-Sleep -Milliseconds 500
    for ($i = 0; $i -lt 3; $i++) {
        $pids = @(Get-SearchHostPids)
        if ($pids.Count -eq 0 -or -not [NativeStartInput]::ForegroundInPids([int[]]$pids)) { break }
        [NativeStartInput]::SendKey(0x1B)
        Start-Sleep -Milliseconds 280
    }
    [void][NativeStartInput]::SetCursorPos($orig.X, $orig.Y)
}