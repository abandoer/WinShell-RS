param([Parameter(Mandatory = $true)][string]$LogPath)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies 'System.Drawing.dll' -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;
public static class GroupProbe {
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
    delegate bool EnumProc(IntPtr h, IntPtr lp);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr lp);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] static extern void mouse_event(uint flags, uint dx, uint dy, uint data, UIntPtr extra);
    public static void RealClick(int x, int y) {
        SetCursorPos(x, y);
        System.Threading.Thread.Sleep(90);
        mouse_event(0x0002, 0, 0, 0, UIntPtr.Zero);
        System.Threading.Thread.Sleep(70);
        mouse_event(0x0004, 0, 0, 0, UIntPtr.Zero);
    }
    public class Info {
        public IntPtr Hwnd; public int Pid; public string Class = ""; public string Title = "";
        public int X, Y, W, H; public bool Visible;
        public override string ToString() { return string.Format("hwnd={0} pid={1} class={2} title=\"{3}\" rect={4},{5},{6},{7} vis={8}", Hwnd, Pid, Class, Title, X, Y, W, H, Visible); }
    }
    public static Info Describe(IntPtr h) {
        var cls = new StringBuilder(128); GetClassNameW(h, cls, 128);
        var title = new StringBuilder(512); GetWindowTextW(h, title, 512);
        RECT r; GetWindowRect(h, out r);
        uint pid; GetWindowThreadProcessId(h, out pid);
        return new Info { Hwnd = h, Pid = (int)pid, Class = cls.ToString(), Title = title.ToString(), X = r.L, Y = r.T, W = r.R - r.L, H = r.B - r.T, Visible = IsWindowVisible(h) };
    }
    public static Info[] List() {
        var list = new List<Info>();
        EnumWindows((h, lp) => { list.Add(Describe(h)); return true; }, IntPtr.Zero);
        return list.ToArray();
    }
    public static bool Capture(IntPtr h, string path) {
        Info w = Describe(h);
        int width = Math.Max(1, w.W), height = Math.Max(1, w.H);
        using (var bmp = new Bitmap(width, height, PixelFormat.Format32bppArgb))
        using (var g = Graphics.FromImage(bmp)) {
            IntPtr hdc = g.GetHdc();
            bool ok = PrintWindow(h, hdc, 2);
            g.ReleaseHdc(hdc);
            if (!ok) return false;
            bmp.Save(path, ImageFormat.Png);
        }
        return true;
    }
    static IntPtr LP(int x, int y) { return (IntPtr)((x & 0xffff) | ((y & 0xffff) << 16)); }
    public static void Move(IntPtr h, int x, int y) { PostMessageW(h, 0x0200u, IntPtr.Zero, LP(x, y)); }
    public static void Click(IntPtr h, int x, int y, bool right) {
        IntPtr lp = LP(x, y);
        PostMessageW(h, 0x0200u, IntPtr.Zero, lp);
        System.Threading.Thread.Sleep(30);
        PostMessageW(h, right ? 0x0204u : 0x0201u, right ? (IntPtr)2 : (IntPtr)1, lp);
        System.Threading.Thread.Sleep(50);
        PostMessageW(h, right ? 0x0205u : 0x0202u, IntPtr.Zero, lp);
    }
}
'@
$out = "$(Split-Path -Parent $PSScriptRoot)\target\align-audit"
New-Item -ItemType Directory -Force -Path $out | Out-Null
Set-Content -LiteralPath $LogPath -Value 'taskbar-group-child' -Encoding UTF8
function Log([string]$m) { Add-Content -LiteralPath $LogPath -Value $m -Encoding UTF8 }
function WaitFor([scriptblock]$cond, [int]$timeoutMs = 8000, [int]$stepMs = 100) {
    $deadline = (Get-Date).AddMilliseconds($timeoutMs)
    while ((Get-Date) -lt $deadline) { if (& $cond) { return $true }; Start-Sleep -Milliseconds $stepMs }
    return $false
}
function FindWin([scriptblock]$pred) {
    return @([GroupProbe]::List() | Where-Object $pred | Select-Object -First 1)
}
function Capture-Win($win, [string]$name) {
    $path = Join-Path $out $name
    $ok = [GroupProbe]::Capture($win.Hwnd, $path)
    Log "CAPTURE $name ok=$ok $($win.ToString())"
}

$root = "$(Split-Path -Parent $PSScriptRoot)\verification\align-fixture"
$desktopDir = Join-Path $root 'Desktop'
New-Item -ItemType Directory -Force -Path $desktopDir | Out-Null
Set-Content -LiteralPath (Join-Path $desktopDir 'readme.txt') -Value 'hello' -Encoding UTF8
$pinnedDir = Join-Path $root 'pinned-empty'
if (Test-Path -LiteralPath $pinnedDir) { Remove-Item -LiteralPath $pinnedDir -Recurse -Force }
New-Item -ItemType Directory -Force -Path $pinnedDir | Out-Null
$pinOrder = Join-Path $root 'pin-order.txt'
if (Test-Path -LiteralPath $pinOrder) { Remove-Item -LiteralPath $pinOrder -Force }
$taskbarLog = Join-Path $root 'taskbar.log'
Set-Content -LiteralPath $taskbarLog -Value 'taskbar-log' -Encoding UTF8
$env:WIN_SHELL_DESKTOP_DIRS = $desktopDir
$env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $root 'desktop-pos.tsv'
$env:WIN_SHELL_TRAY_LOG = Join-Path $root 'tray.log'
$env:WIN_SHELL_DESKTOP_LOG = Join-Path $root 'desktop.log'
$env:WIN_SHELL_TASKBAR_LOG = $taskbarLog
$env:WIN_SHELL_PINNED_DIR = $pinnedDir
$env:WIN_SHELL_PIN_ORDER_FILE = $pinOrder
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_THEME = 'dark'

$hostProc = $null
$formOne = $null
$formTwo = $null
try {
    $hostProc = Start-Process -FilePath "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe" -ArgumentList '--dry-run-open' -WorkingDirectory (Split-Path -Parent $PSScriptRoot) -PassThru
    $ok = WaitFor { (FindWin { $_.Title -like 'WinShellTaskbar*' -and $_.Visible }) -ne $null } 15000
    if (-not $ok) { throw 'taskbar missing' }
    Start-Sleep -Milliseconds 800
    $taskbar = FindWin { $_.Pid -eq $hostProc.Id -and $_.Title -like 'WinShellTaskbar*' -and $_.Visible }
    Log "TASKBAR $($taskbar.ToString())"
    Capture-Win $taskbar 'group-taskbar-before.png'

    $formScript = Join-Path $root 'form.ps1'
    $formOne = Start-Process -FilePath 'C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe' -ArgumentList @('-NoProfile','-STA','-WindowStyle','Hidden','-File',"`"$formScript`"",'-Title','"Align Group One"') -PassThru
    $formTwo = Start-Process -FilePath 'C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe' -ArgumentList @('-NoProfile','-STA','-WindowStyle','Hidden','-File',"`"$formScript`"",'-Title','"Align Group Two"') -PassThru
    $formsOk = WaitFor { @([GroupProbe]::List() | Where-Object { ($_.Pid -eq $formOne.Id -or $_.Pid -eq $formTwo.Id) -and $_.Visible -and $_.Title -like 'Align Group*' }).Count -ge 2 } 8000
    $forms = @([GroupProbe]::List() | Where-Object { ($_.Pid -eq $formOne.Id -or $_.Pid -eq $formTwo.Id) -and $_.Visible -and $_.Title -like 'Align Group*' })
    Log ("FORMS_OK=$formsOk FORMS=" + (($forms | ForEach-Object { "$($_.Title):$($_.W)x$($_.H):pid$($_.Pid)" }) -join ' | '))
    Start-Sleep -Milliseconds 1300
    $taskbar = FindWin { $_.Pid -eq $hostProc.Id -and $_.Title -like 'WinShellTaskbar*' -and $_.Visible }
    Capture-Win $taskbar 'group-taskbar-two-windows.png'

    $clientW = 1920
    $total = 4 * 40 + 3 * 4
    $left = ($clientW - $total) / 2
    $groupX = [int]($left + 3 * 44 + 20)
    Log "HOVER_X=$groupX"
    # Repeated WM_MOUSEMOVE helps GPUI register hover inside the hidden desktop.
    for ($i = 0; $i -lt 3; $i++) { [GroupProbe]::Move($taskbar.Hwnd, $groupX, 24); Start-Sleep -Milliseconds 120 }
    $shown = WaitFor { (FindWin { $_.Pid -eq $hostProc.Id -and $_.Title -like 'WinShellTaskbarPreview*' -and $_.Visible }) -ne $null } 3000
    $preview = FindWin { $_.Pid -eq $hostProc.Id -and $_.Title -like 'WinShellTaskbarPreview*' -and $_.Visible }
    if ($preview) { Capture-Win $preview 'group-preview.png' } else { Log 'PREVIEW missing' }

    # Right-click the grouped button: context menu must list both windows.
    [GroupProbe]::Click($taskbar.Hwnd, $groupX, 24, $true)
    $menuShown = WaitFor { (FindWin { $_.Visible -and $_.Class -eq '#32768' }) -ne $null } 3000
    Start-Sleep -Milliseconds 250
    $menu = FindWin { $_.Visible -and $_.Class -eq '#32768' }
    if ($menu) {
        Capture-Win $menu 'group-menu.png'
        Log ("MENU_SHOWN=True rect=$($menu.X),$($menu.Y),$($menu.W)x$($menu.H)")
        # Click “固定到任务栏” (3rd item region, below the two window titles + separator).
        $pinY = [int]($menu.H * 0.62)
        Log "MENU_PIN_CLICK=$pinY"
        [GroupProbe]::RealClick($menu.X + 80, $menu.Y + $pinY)
        Start-Sleep -Milliseconds 900
    } else {
        Log 'MENU_SHOWN=False'
    }
    $tbText = Get-Content -LiteralPath $taskbarLog -Raw
    Log ('HAS_WINDOW_MENU_OPEN=' + ($tbText -match 'window-menu open windows=2'))
    Log ('HAS_PIN_OK=' + ($tbText -match 'window-menu pin ok=true'))
    $pinnedFiles = @(Get-ChildItem -LiteralPath $pinnedDir -Filter *.lnk -ErrorAction SilentlyContinue | ForEach-Object { $_.Name })
    Log ('PINNED_FILES=' + ($pinnedFiles -join ','))
    Start-Sleep -Milliseconds 900
    $taskbar = FindWin { $_.Pid -eq $hostProc.Id -and $_.Title -like 'WinShellTaskbar*' -and $_.Visible }
    if ($taskbar) { Capture-Win $taskbar 'group-taskbar-after-pin.png' }
    Log ('TAIL_LOG=' + ((Get-Content -LiteralPath $taskbarLog -Tail 8) -join ' | '))
} catch {
    Log "ERROR=$($_.Exception.Message)"
} finally {
    foreach ($p in @($formOne, $formTwo, $hostProc)) {
        if ($p -and -not $p.HasExited) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
    }
}
Write-Output 'CHILD_DONE'