param(
    [string]$WorkDir = 'D:\WinShell-multipreview-test',
    [string]$HostExe = '',
    [string]$FixtureExe = '',
    [switch]$Inner
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies 'System.dll','System.Drawing.dll' -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;

public static class GalleryDeskProbe {
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] struct POINT { public int X, Y; }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct STARTUPINFO {
        public int cb; public IntPtr lpReserved; public string lpDesktop; public string lpTitle;
        public int dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute;
        public int dwFlags; public short wShowWindow, cbReserved2; public IntPtr lpReserved2;
        public IntPtr hStdInput, hStdOutput, hStdError;
    }
    [StructLayout(LayoutKind.Sequential)] public struct PROCESS_INFORMATION { public IntPtr hProcess, hThread; public int dwProcessId, dwThreadId; }
    delegate bool EnumProc(IntPtr h, IntPtr lp);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern IntPtr CreateDesktopW(string name, IntPtr dev, IntPtr dm, uint flags, uint access, IntPtr sa);
    [DllImport("user32.dll")] public static extern bool CloseDesktop(IntPtr h);
    [DllImport("user32.dll")] public static extern bool SwitchDesktop(IntPtr h);
    [DllImport("user32.dll", SetLastError = true)] public static extern IntPtr OpenInputDesktop(uint flags, bool inherit, uint access);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr lp);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] static extern void mouse_event(uint flags, int dx, int dy, uint data, UIntPtr extra);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string cwd, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);

    public class Info {
        public IntPtr Hwnd; public int Pid; public string Class = ""; public string Title = "";
        public int X, Y, W, H, CW, CH; public bool Visible;
        public override string ToString() { return string.Format("hwnd={0} pid={1} class={2} title=\"{3}\" rect={4},{5},{6},{7} client={8}x{9} vis={10}", Hwnd, Pid, Class, Title, X, Y, W, H, CW, CH, Visible); }
    }
    public static Info Describe(IntPtr h) {
        var cls = new StringBuilder(128); GetClassNameW(h, cls, 128);
        var title = new StringBuilder(512); GetWindowTextW(h, title, 512);
        RECT r; GetWindowRect(h, out r);
        RECT cr; GetClientRect(h, out cr);
        uint pid; GetWindowThreadProcessId(h, out pid);
        return new Info { Hwnd = h, Pid = (int)pid, Class = cls.ToString(), Title = title.ToString(), X = r.L, Y = r.T, W = r.R - r.L, H = r.B - r.T, CW = cr.R - cr.L, CH = cr.B - cr.T, Visible = IsWindowVisible(h) };
    }
    public static Info[] List() {
        var list = new List<Info>();
        EnumWindows((h, lp) => { list.Add(Describe(h)); return true; }, IntPtr.Zero);
        return list.ToArray();
    }
    public static int[] ClientOrigin(IntPtr h) {
        POINT p = new POINT();
        ClientToScreen(h, ref p);
        return new int[] { p.X, p.Y };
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
    public static bool CaptureScreenRect(int x, int y, int w, int h, string path) {
        using (var bmp = new Bitmap(Math.Max(1, w), Math.Max(1, h), PixelFormat.Format32bppArgb))
        using (var g = Graphics.FromImage(bmp)) {
            g.CopyFromScreen(x, y, 0, 0, new Size(Math.Max(1, w), Math.Max(1, h)), CopyPixelOperation.SourceCopy);
            bmp.Save(path, ImageFormat.Png);
        }
        return true;
    }
    public static void PhysicalMove(int x, int y) {
        SetCursorPos(x, y);
        mouse_event(0x0001u, 2, 0, 0, UIntPtr.Zero);
        System.Threading.Thread.Sleep(12);
        mouse_event(0x0001u, -2, 0, 0, UIntPtr.Zero);
    }
    public static void PhysicalClick(int x, int y) {
        PhysicalMove(x, y);
        System.Threading.Thread.Sleep(35);
        mouse_event(0x0002u, 0, 0, 0, UIntPtr.Zero);
        System.Threading.Thread.Sleep(40);
        mouse_event(0x0004u, 0, 0, 0, UIntPtr.Zero);
    }
    public static int StartHidden(string exe, string argsLine, string cwd, string desktopName) {
        string cmd = "\"" + exe + "\" " + argsLine;
        STARTUPINFO si = new STARTUPINFO();
        si.cb = Marshal.SizeOf(typeof(STARTUPINFO));
        si.lpDesktop = "WinSta0\\" + desktopName;
        PROCESS_INFORMATION pi;
        bool ok = CreateProcessW(exe, new StringBuilder(cmd), IntPtr.Zero, IntPtr.Zero, false, 0, IntPtr.Zero, cwd, ref si, out pi);
        if (!ok) throw new Exception("CreateProcessW failed err=" + Marshal.GetLastWin32Error());
        CloseHandle(pi.hThread); CloseHandle(pi.hProcess);
        return pi.dwProcessId;
    }
}
'@

$script:LogFile = Join-Path $WorkDir 'probe.log'
function Log([string]$m) {
    Add-Content -LiteralPath $script:LogFile -Value ("{0:HH:mm:ss.fff} {1}" -f (Get-Date), $m) -Encoding UTF8
}
function WaitFor([scriptblock]$cond, [int]$timeoutMs = 8000, [int]$stepMs = 80) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($timeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) { if (& $cond) { return $true }; Start-Sleep -Milliseconds $stepMs }
    return $false
}
function Read-Log([string]$path) {
    if (Test-Path -LiteralPath $path) { return [string](Get-Content -LiteralPath $path -Raw -Encoding UTF8) }
    return ''
}
function FindWin([scriptblock]$pred) {
    return @([GalleryDeskProbe]::List() | Where-Object $pred | Select-Object -First 1)
}

if ([string]::IsNullOrWhiteSpace($HostExe)) {
    $cand = Join-Path $WorkDir 'win-shell-host.exe'
    $HostExe = if (Test-Path -LiteralPath $cand) { $cand } else { Join-Path (Split-Path -Parent $WorkDir) 'win-shell-host.exe' }
}
if ([string]::IsNullOrWhiteSpace($FixtureExe)) {
    $cand = Join-Path $WorkDir 'multi-window-fixture.exe'
    $FixtureExe = if (Test-Path -LiteralPath $cand) { $cand } else { Join-Path (Split-Path -Parent $WorkDir) 'multi-window-fixture.exe' }
}

if (-not $Inner) {
    $desktopName = 'WinShellGallery-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
    $desk = [GalleryDeskProbe]::CreateDesktopW($desktopName, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0x000F01FF, [IntPtr]::Zero)
    $origDesk = [GalleryDeskProbe]::OpenInputDesktop(0, $false, 0x000F01FF)
    if ($desk -eq [IntPtr]::Zero -or $origDesk -eq [IntPtr]::Zero) { throw 'desktop create/open failed' }
    $sentinel = Join-Path $WorkDir 'inner-result.txt'
    Remove-Item -LiteralPath $sentinel -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $script:LogFile -ErrorAction SilentlyContinue
    $psExe = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    $childPid = 0
    try {
        if (-not [GalleryDeskProbe]::SwitchDesktop($desk)) { throw 'SwitchDesktop failed' }
        Start-Sleep -Milliseconds 550
        $argsLine = '-NoProfile -ExecutionPolicy Bypass -File "' + $PSCommandPath + '" -Inner -WorkDir "' + $WorkDir + '" -HostExe "' + $HostExe + '" -FixtureExe "' + $FixtureExe + '"'
        $childPid = [GalleryDeskProbe]::StartHidden($psExe, $argsLine, $WorkDir, $desktopName)
        $finished = WaitFor { Test-Path -LiteralPath $sentinel } 110000 200
        if (-not $finished) {
            Set-Content -LiteralPath $sentinel -Value 'RESULT_GALLERY=False OUTER_TIMEOUT' -Encoding UTF8
        }
    } catch {
        Set-Content -LiteralPath $sentinel -Value ("RESULT_GALLERY=False OUTER_ERROR=" + $_.Exception.Message) -Encoding UTF8
    } finally {
        if ($childPid -gt 0) {
            try { $p = Get-Process -Id $childPid -ErrorAction SilentlyContinue; if ($p -and -not $p.HasExited) { Stop-Process -Id $childPid -Force -ErrorAction SilentlyContinue } } catch {}
        }
        Start-Sleep -Milliseconds 200
        [void][GalleryDeskProbe]::SwitchDesktop($origDesk)
        Start-Sleep -Milliseconds 450
        [void][GalleryDeskProbe]::CloseDesktop($desk)
        [void][GalleryDeskProbe]::CloseDesktop($origDesk)
    }
    if (Test-Path -LiteralPath $sentinel) {
        Get-Content -LiteralPath $sentinel -Raw -Encoding UTF8
        Get-Content -LiteralPath $script:LogFile -Encoding UTF8 -ErrorAction SilentlyContinue
    }
    exit 0
}

# ---------------- Inner test on active isolated desktop ----------------
$runDir = Join-Path $WorkDir ('run-' + [Guid]::NewGuid().ToString('N').Substring(0, 6))
New-Item -ItemType Directory -Force -Path $runDir | Out-Null
$desktopDir = Join-Path $runDir 'Desktop'
New-Item -ItemType Directory -Force -Path $desktopDir | Out-Null
Set-Content -LiteralPath (Join-Path $desktopDir 'readme.txt') -Value 'hello' -Encoding UTF8
$pinnedDir = Join-Path $runDir 'pinned-empty'
New-Item -ItemType Directory -Force -Path $pinnedDir | Out-Null
$previewLog = Join-Path $runDir 'preview.log'
$taskbarLog = Join-Path $runDir 'taskbar.log'
$trayLog = Join-Path $runDir 'tray.log'
$desktopLog = Join-Path $runDir 'desktop.log'
$env:WIN_SHELL_DESKTOP_DIRS = $desktopDir
$env:WIN_SHELL_DESKTOP_POS_FILE = Join-Path $runDir 'desktop-pos.tsv'
$env:WIN_SHELL_PREVIEW_LOG = $previewLog
$env:WIN_SHELL_TASKBAR_LOG = $taskbarLog
$env:WIN_SHELL_TRAY_LOG = $trayLog
$env:WIN_SHELL_DESKTOP_LOG = $desktopLog
$env:WIN_SHELL_PINNED_DIR = $pinnedDir
$env:WIN_SHELL_PIN_ORDER_FILE = Join-Path $runDir 'pin-order.txt'
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_THEME = 'dark'
$env:WIN_SHELL_HOST_MUTEX = "Local\WinShellRS.Host.VerifyGallery.$PID"

$hostProc = $null
$fixtureProc = $null
$passed = $false
$sentinel = Join-Path $WorkDir 'inner-result.txt'
function Finish([bool]$ok, [string]$message) {
    $script:passed = $ok
    $text = if ($ok) { 'RESULT_GALLERY=True' } else { 'RESULT_GALLERY=False ' + $message }
    Set-Content -LiteralPath $sentinel -Value $text -Encoding UTF8
    Log $text
}
try {
    $hostProc = Start-Process -FilePath $HostExe -ArgumentList '--dry-run-open' -WorkingDirectory $WorkDir -PassThru
    $taskbarOk = WaitFor { (FindWin { $_.Pid -eq $hostProc.Id -and $_.Title -eq 'WinShellTaskbar:0:0' -and $_.Visible }) -ne $null } 15000
    if (-not $taskbarOk) { throw 'host taskbar not found' }
    Start-Sleep -Milliseconds 1200
    $taskbar = FindWin { $_.Pid -eq $hostProc.Id -and $_.Title -eq 'WinShellTaskbar:0:0' -and $_.Visible }
    $taskbarOrigin = [GalleryDeskProbe]::ClientOrigin($taskbar.Hwnd)
    Log "TASKBAR=$($taskbar.ToString()) CLIENT_ORIGIN=$($taskbarOrigin[0]),$($taskbarOrigin[1])"

    $fixtureProc = Start-Process -FilePath $FixtureExe -ArgumentList @('3', 'MultiPreview') -WorkingDirectory $WorkDir -PassThru
    $fixtureOk = WaitFor {
        @([GalleryDeskProbe]::List() | Where-Object { $_.Pid -eq $fixtureProc.Id -and $_.Visible -and $_.Title -like 'MultiPreview *' }).Count -ge 3
    } 10000
    if (-not $fixtureOk) { throw 'fixture windows not found' }
    $forms = @([GalleryDeskProbe]::List() | Where-Object { $_.Pid -eq $fixtureProc.Id -and $_.Visible -and $_.Title -like 'MultiPreview *' } | Sort-Object Title)
    Log ("FORMS=" + (($forms | ForEach-Object { "$($_.Title):$($_.Hwnd)" }) -join ' | '))
    Start-Sleep -Milliseconds 1200

    $anchorY = $taskbarOrigin[1] + 24
    $anchorX = $taskbarOrigin[0] + 996
    $hoverOk = $false
    for ($attempt = 0; $attempt -lt 8 -and -not $hoverOk; $attempt++) {
        for ($i = 0; $i -lt 4; $i++) {
            [GalleryDeskProbe]::PhysicalMove($anchorX + ($i % 2), $anchorY)
            Start-Sleep -Milliseconds 55
        }
        $hoverOk = WaitFor { (FindWin { $_.Pid -eq $hostProc.Id -and $_.Title -eq 'WinShellTaskbarPreview' -and $_.Visible }) -ne $null } 900
    }
    if (-not $hoverOk) { throw 'multi-window preview did not appear on taskbar hover' }
    Log "HOVER_SCREEN=$anchorX,$anchorY"
    $shownWindows = WaitFor { (Read-Log $previewLog) -match 'shown target=\d+.*windows=3' } 4000
    $moveSettled = WaitFor { (Read-Log $previewLog) -match 'move target=.* windows=3' } 2500
    $threeThumbs = WaitFor {
        $t = Read-Log $previewLog
        $m = [regex]::Matches($t, 'dwm_thumb shown hwnd=(\d+)')
        $u = @($m | ForEach-Object { $_.Groups[1].Value } | Select-Object -Unique)
        $u.Count -ge 3
    } 5000
    Start-Sleep -Milliseconds 120

    # Move the real pointer directly from the taskbar button into the gallery
    # footer (a natural mouse crosses the 6px gap in under one frame, so avoid
    # sleeping between intermediate points).
    $preview = FindWin { $_.Pid -eq $hostProc.Id -and $_.Title -eq 'WinShellTaskbarPreview' -and $_.Visible }
    if ($preview -eq $null) { throw 'preview vanished while still hovering taskbar' }
    $markHover = (Read-Log $previewLog).Length
    $footerX = [int](($preview.X + $preview.W) / 2)
    $footerY = [int]($preview.Y + $preview.H - 14)
    [GalleryDeskProbe]::PhysicalMove($footerX, $footerY)
    $popupHover = WaitFor {
        $t = Read-Log $previewLog
        if ($t.Length -gt $markHover) { $t = $t.Substring($markHover) }
        $t -match 'popup_hover=true'
    } 1000
    Start-Sleep -Milliseconds 200
    $preview = FindWin { $_.Pid -eq $hostProc.Id -and $_.Title -eq 'WinShellTaskbarPreview' -and $_.Visible }
    Log "POPUP_HOVER=$popupHover FOOTER=$footerX,$footerY MOVE_SETTLED=$moveSettled PREVIEW_AFTER_HOVER=$($preview -ne $null)"
    if (-not $popupHover) { throw 'moving real pointer into gallery did not mark popup hovered' }
    if ($preview -eq $null) { throw 'preview closed when pointer moved from taskbar into gallery' }
    $helpers = @([GalleryDeskProbe]::List() | Where-Object { $_.Pid -eq $hostProc.Id -and $_.Class -eq 'WinShellDwmThumbHost' -and $_.Visible } | Sort-Object X)
    $clientOrigin = [GalleryDeskProbe]::ClientOrigin($preview.Hwnd)
    $shot = Join-Path $runDir 'preview-gallery.png'
    [void][GalleryDeskProbe]::CaptureScreenRect($preview.X, $preview.Y, $preview.W, $preview.H, $shot)
    Log "PREVIEW=$($preview.ToString()) CLIENT_ORIGIN=$($clientOrigin[0]),$($clientOrigin[1]) SCREENSHOT=$shot"
    Log "SHOWN_WINDOWS_3=$shownWindows THREE_THUMBS=$threeThumbs HELPER_COUNT=$($helpers.Count)"
    for ($i = 0; $i -lt $helpers.Count; $i++) { Log "HELPER[$i]=$($helpers[$i].ToString())" }

    $registerHwnds = @()
    $regMatches = [regex]::Matches((Read-Log $previewLog), 'dwm_thumb register hwnd=(\d+)')
    foreach ($m in $regMatches) {
        $h = $m.Groups[1].Value
        if ($registerHwnds -notcontains $h) { $registerHwnds += $h }
    }
    Log ("REGISTER_ORDER=" + ($registerHwnds -join ','))
    if ($registerHwnds.Count -lt 3) { throw "expected 3 registered thumbnails, got $($registerHwnds.Count)" }
    if ($helpers.Count -ne 3) { throw "expected 3 visible DWM thumbnail hosts, got $($helpers.Count)" }
    if ($preview.W -lt 850 -or $preview.W -gt 900) { throw "preview width not gallery width: $($preview.W)" }
    if ($preview.H -lt 208 -or $preview.H -gt 232) { throw "preview height not single-row height: $($preview.H)" }
    $expectedXs = @(11, 299, 587)
    for ($i = 0; $i -lt 3; $i++) {
        $relX = $helpers[$i].X - $clientOrigin[0]
        $relY = $helpers[$i].Y - $clientOrigin[1]
        Log "HELPER_REL[$i]=$relX,$relY $($helpers[$i].W)x$($helpers[$i].H)"
        if ($relX -ne $expectedXs[$i] -or $relY -ne 39) { throw "helper[$i] misplaced: rel=$relX,$relY" }
        if ($helpers[$i].W -ne 280 -or $helpers[$i].H -ne 150) { throw "helper[$i] wrong size: $($helpers[$i].W)x$($helpers[$i].H)" }
    }

    # Click card 2's live thumbnail center: activates the second window immediately.
    $secondHwnd = $registerHwnds[1]
    $click2X = [int](($helpers[1].X + $helpers[1].X + $helpers[1].W) / 2)
    $click2Y = [int](($helpers[1].Y + $helpers[1].Y + $helpers[1].H) / 2)
    Log "CLICK_CARD2 screen=$click2X,$click2Y hwnd=$secondHwnd"
    [GalleryDeskProbe]::PhysicalClick($click2X, $click2Y)
    $activateLogged = WaitFor { (Read-Log $previewLog) -match ("action=activate hwnd=" + [regex]::Escape($secondHwnd) + " .*ok=true") } 4000
    Start-Sleep -Milliseconds 250
    $afterClick = FindWin { $_.Pid -eq $hostProc.Id -and $_.Title -eq 'WinShellTaskbarPreview' }
    $fg = [GalleryDeskProbe]::GetForegroundWindow()
    Log "ACTIVATE_LOGGED=$activateLogged PREVIEW_VISIBLE_AFTER=$($afterClick -ne $null -and $afterClick.Visible) FG=$fg SECOND=$secondHwnd"
    if (-not $activateLogged) { throw 'clicking card 2 did not activate second window' }
    if ($afterClick -ne $null -and $afterClick.Visible) { throw 'preview remained visible after card activation' }
    if ($fg.ToInt64() -ne [int64]$secondHwnd) { throw "second window not foreground after card click: fg=$fg expected=$secondHwnd" }

    function Open-Gallery([int]$expectWindows) {
        [GalleryDeskProbe]::PhysicalMove(300, 300)
        Start-Sleep -Milliseconds 260
        $mark = (Read-Log $previewLog).Length
        $tb = FindWin { $_.Pid -eq $hostProc.Id -and $_.Title -eq 'WinShellTaskbar:0:0' -and $_.Visible }
        $tbOrigin = [GalleryDeskProbe]::ClientOrigin($tb.Hwnd)
        $hx = $tbOrigin[0] + 996
        $hy = $tbOrigin[1] + 24
        $opened = $false
        for ($attempt = 0; $attempt -lt 6 -and -not $opened; $attempt++) {
            for ($i = 0; $i -lt 4; $i++) {
                [GalleryDeskProbe]::PhysicalMove($hx + ($i % 2), $hy)
                Start-Sleep -Milliseconds 55
            }
            $opened = WaitFor { (FindWin { $_.Pid -eq $hostProc.Id -and $_.Title -eq 'WinShellTaskbarPreview' -and $_.Visible }) -ne $null } 900
        }
        if (-not $opened) { throw "gallery did not reopen for windows=$expectWindows" }
        $logged = WaitFor {
            $t = Read-Log $previewLog
            if ($t.Length -gt $mark) { $t = $t.Substring($mark) }
            $t -match ("shown target=\d+.*windows=" + $expectWindows)
        } 4000
        if (-not $logged) { throw "gallery shown log missing windows=$expectWindows" }
        $settled = WaitFor {
            $t = Read-Log $previewLog
            if ($t.Length -gt $mark) { $t = $t.Substring($mark) }
            $t -match ("move target=.* windows=" + $expectWindows)
        } 2500
        Start-Sleep -Milliseconds 100
        $pv = FindWin { $_.Pid -eq $hostProc.Id -and $_.Title -eq 'WinShellTaskbarPreview' -and $_.Visible }
        if ($pv -eq $null) { throw 'gallery vanished before moving into it' }
        $markHover = (Read-Log $previewLog).Length
        $footerX = [int]($pv.X + 40)
        $footerY = [int]($pv.Y + 24)
        [GalleryDeskProbe]::PhysicalMove($footerX, $footerY)
        $ph = WaitFor {
            $t = Read-Log $previewLog
            if ($t.Length -gt $markHover) { $t = $t.Substring($markHover) }
            $t -match 'popup_hover=true'
        } 1000
        Start-Sleep -Milliseconds 180
        if (-not $ph) {
            $hs = @([GalleryDeskProbe]::List() | Where-Object { $_.Class -eq 'WinShellDwmThumbHost' } | ForEach-Object { $_.ToString() }) -join ' ; '
            Log "FAIL_HOVER pv=$($pv.ToString()) point=$footerX,$footerY helpers=$hs tail=$((Read-Log $previewLog).Substring($markHover))"
            throw "gallery hover not registered (windows=$expectWindows settled=$settled)"
        }
        $pv = FindWin { $_.Pid -eq $hostProc.Id -and $_.Title -eq 'WinShellTaskbarPreview' -and $_.Visible }
        if ($pv -eq $null) { throw 'gallery closed while moving pointer into cards' }
        return $pv
    }

    # Re-hover, close card 3 via its per-card X button.
    $preview2 = Open-Gallery 3
    $markClose = (Read-Log $previewLog).Length
    $thirdHwnd = $registerHwnds[2]
    $origin2 = [GalleryDeskProbe]::ClientOrigin($preview2.Hwnd)
    $close3X = $origin2[0] + 856
    $close3Y = $origin2[1] + 22
    Log "CLICK_CARD3_CLOSE screen=$close3X,$close3Y hwnd=$thirdHwnd"
    [GalleryDeskProbe]::PhysicalClick($close3X, $close3Y)
    $closeLogged = WaitFor {
        $t = Read-Log $previewLog
        if ($t.Length -gt $markClose) { $t = $t.Substring($markClose) }
        $t -match ("action=close hwnd=" + [regex]::Escape($thirdHwnd) + " .*ok=true")
    } 4000
    $twoRemaining = WaitFor { @([GalleryDeskProbe]::List() | Where-Object { $_.Pid -eq $fixtureProc.Id -and $_.Visible -and $_.Title -like 'MultiPreview *' }).Count -eq 2 } 2500
    $remaining = @([GalleryDeskProbe]::List() | Where-Object { $_.Pid -eq $fixtureProc.Id -and $_.Visible -and $_.Title -like 'MultiPreview *' })
    Log "CLOSE_LOGGED=$closeLogged REMAINING_WINDOWS=$($remaining.Count)"
    if (-not $closeLogged) { throw 'card 3 close button did not close its window' }
    if (-not $twoRemaining -or $remaining.Count -ne 2) { throw "expected 2 windows after card 3 close, got $($remaining.Count)" }

    # Re-hover: gallery now shows two cards side by side with trimmed width.
    $preview3 = Open-Gallery 2
    $origin3 = [GalleryDeskProbe]::ClientOrigin($preview3.Hwnd)
    $helpers2 = @([GalleryDeskProbe]::List() | Where-Object { $_.Pid -eq $hostProc.Id -and $_.Class -eq 'WinShellDwmThumbHost' -and $_.Visible } | Sort-Object X)
    $shot2 = Join-Path $runDir 'preview-gallery-two.png'
    [void][GalleryDeskProbe]::CaptureScreenRect($preview3.X, $preview3.Y, $preview3.W, $preview3.H, $shot2)
    Log "REOPEN_TWO=$($preview3.ToString()) HELPERS=$($helpers2.Count) SCREENSHOT=$shot2"
    if ($preview3.W -lt 570 -or $preview3.W -gt 610) { throw "two-card gallery width wrong: $($preview3.W)" }
    if ($helpers2.Count -ne 2) { throw "expected 2 visible thumbnail hosts after close, got $($helpers2.Count)" }

    # End the app from card 1's header button.
    $markEnd = (Read-Log $previewLog).Length
    $end1X = $origin3[0] + 235
    $end1Y = $origin3[1] + 22
    Log "CLICK_CARD1_END screen=$end1X,$end1Y"
    [GalleryDeskProbe]::PhysicalClick($end1X, $end1Y)
    $endLogged = WaitFor {
        $t = Read-Log $previewLog
        if ($t.Length -gt $markEnd) { $t = $t.Substring($markEnd) }
        $t -match 'action=end_task .*ok=true'
    } 4000
    $fixtureGone = WaitFor { $fixtureProc.HasExited } 4000
    Log "END_TASK_LOGGED=$endLogged FIXTURE_EXITED=$fixtureGone"
    if (-not $endLogged) { throw 'end app button on card 1 did not log end_task ok=true' }
    if (-not $fixtureGone) { throw 'fixture process did not exit after end app' }

    Finish $true ''
} catch {
    Log "ERROR=$($_.Exception.Message)"
    Finish $false $_.Exception.Message
} finally {
    [GalleryDeskProbe]::PhysicalMove(500, 300)
    foreach ($p in @($fixtureProc, $hostProc)) {
        if ($p -and -not $p.HasExited) { try { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue } catch {} }
    }
    Log 'CHILD_DONE'
}
if ($passed) { exit 0 } else { exit 1 }