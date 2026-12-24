param([Parameter(Mandatory = $true)][string]$LogPath, [string]$HostExe = '')
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
Add-Type -ReferencedAssemblies 'System.Drawing.dll','System.Windows.Forms.dll' -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;

public class BlackFixProbe {
    public class Info {
        public IntPtr Hwnd;
        public string Title = "";
        public string Class = "";
        public int Pid, Left, Top, Right, Bottom, ClientW, ClientH;
        public bool Visible;
        public override string ToString() {
            return string.Format("hwnd={0} title=\"{1}\" class=\"{2}\" pid={3} rect={4},{5},{6},{7} client={8}x{9} vis={10}",
                Hwnd, Title, Class, Pid, Left, Top, Right, Bottom, ClientW, ClientH, Visible);
        }
    }
    delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr lp);
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr parent, EnumProc cb, IntPtr lp);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsWindow(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    static IntPtr LP(int x, int y) { return (IntPtr)((x & 0xffff) | ((y & 0xffff) << 16)); }
    public static Info Describe(IntPtr h) {
        var t = new StringBuilder(512); GetWindowTextW(h, t, 512);
        var c = new StringBuilder(256); GetClassNameW(h, c, 256);
        RECT r = new RECT(); GetWindowRect(h, out r);
        RECT cr = new RECT(); GetClientRect(h, out cr);
        uint pid; GetWindowThreadProcessId(h, out pid);
        return new Info { Hwnd = h, Title = t.ToString(), Class = c.ToString(), Pid = (int)pid,
            Left = r.L, Top = r.T, Right = r.R, Bottom = r.B,
            ClientW = cr.R - cr.L, ClientH = cr.B - cr.T,
            Visible = IsWindowVisible(h) && IsWindow(h) };
    }
    public static Info Find(string title) {
        Info found = null;
        EnumWindows((h, lp) => { var w = Describe(h); if (w.Title == title) { found = w; return false; } return true; }, IntPtr.Zero);
        return found;
    }
    public static Info FindClassPid(string cls, int pid) {
        Info found = null;
        EnumWindows((h, lp) => { var w = Describe(h); if (w.Class == cls && w.Pid == pid) { found = w; return false; } return true; }, IntPtr.Zero);
        return found;
    }
    public static Info FindChildContaining(IntPtr parent, string needle) {
        Info found = null;
        EnumChildWindows(parent, (h, lp) => { var w = Describe(h); if (w.Title.Contains(needle)) { found = w; return false; } return true; }, IntPtr.Zero);
        return found;
    }
    public static string ListChildren(IntPtr parent) {
        var sb = new StringBuilder();
        EnumChildWindows(parent, (h, lp) => { var w = Describe(h); sb.Append(w.Class).Append("#").Append(w.Title).Append("@").Append(w.Hwnd).Append(";"); return true; }, IntPtr.Zero);
        return sb.ToString();
    }
    public static string ListWindows(int pid) {
        var sb = new StringBuilder();
        EnumWindows((h, lp) => {
            var w = Describe(h);
            if (w.Pid == pid) sb.Append(w.ToString()).Append(" | ");
            return true;
        }, IntPtr.Zero);
        return sb.ToString();
    }
    public static string ListClasses(int pid) {
        var sb = new StringBuilder();
        EnumWindows((h, lp) => {
            var w = Describe(h);
            if (w.Pid == pid) sb.Append(w.Class).Append("#").Append(w.Title).Append("@").Append(w.Hwnd).Append(";");
            return true;
        }, IntPtr.Zero);
        return sb.ToString();
    }
    public static bool Capture(IntPtr hwnd, string path) {
        Info w = Describe(hwnd);
        int width = Math.Max(1, w.Right - w.Left), height = Math.Max(1, w.Bottom - w.Top);
        using (var bmp = new Bitmap(width, height, PixelFormat.Format32bppArgb)) {
            using (var g = Graphics.FromImage(bmp)) {
                IntPtr hdc = g.GetHdc();
                bool ok = PrintWindow(hwnd, hdc, 2);
                g.ReleaseHdc(hdc);
                if (!ok) return false;
            }
            bmp.Save(path, ImageFormat.Png);
        }
        return true;
    }
    public static string BrightRuns(string path, int minX, int maxX) {
        var sb = new StringBuilder();
        using (var bmp = new Bitmap(path)) {
            bool inRun = false; int start = 0;
            for (int x = minX; x < Math.Min(maxX, bmp.Width); x++) {
                int count = 0;
                for (int y = 0; y < bmp.Height; y++) {
                    Color p = bmp.GetPixel(x, y);
                    if ((p.R + p.G + p.B) > 330) count++;
                }
                bool bright = count > 1;
                if (bright && !inRun) { start = x; inRun = true; }
                if (!bright && inRun) { sb.Append(start).Append("..").Append(x - 1).Append(","); inRun = false; }
            }
            if (inRun) sb.Append(start).Append("..").Append(bmp.Width - 1).Append(",");
        }
        return sb.ToString();
    }
    public static int[] ClientOrigin(IntPtr hwnd) {
        POINT p = new POINT(); p.X = 0; p.Y = 0;
        ClientToScreen(hwnd, ref p);
        return new int[] { p.X, p.Y };
    }
    public static void Move(IntPtr hwnd, int x, int y) { PostMessageW(hwnd, 0x0200u, IntPtr.Zero, LP(x, y)); }
    public static void RightClick(IntPtr hwnd, int x, int y) {
        IntPtr lp = LP(x, y);
        PostMessageW(hwnd, 0x0200u, IntPtr.Zero, lp);
        System.Threading.Thread.Sleep(60);
        PostMessageW(hwnd, 0x0204u, (IntPtr)2, lp);
        System.Threading.Thread.Sleep(60);
        PostMessageW(hwnd, 0x0205u, IntPtr.Zero, lp);
    }
    public static void Click(IntPtr hwnd, int x, int y) {
        IntPtr lp = LP(x, y);
        PostMessageW(hwnd, 0x0200u, IntPtr.Zero, lp);
        System.Threading.Thread.Sleep(40);
        PostMessageW(hwnd, 0x0201u, (IntPtr)1, lp);
        System.Threading.Thread.Sleep(60);
        PostMessageW(hwnd, 0x0202u, IntPtr.Zero, lp);
    }
}
'@

$logPath = $LogPath
function Log([string]$m) { Add-Content -LiteralPath $logPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }
function WaitFor([scriptblock]$cond, [int]$timeoutMs = 8000, [int]$stepMs = 80) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($timeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) { if (& $cond) { return $true }; Start-Sleep -Milliseconds $stepMs }
    return $false
}
function WaitLogContains([string]$path, [string]$needle, [int]$timeoutMs = 6000) {
    return WaitFor { (Test-Path -LiteralPath $path) -and ((Get-Content -LiteralPath $path -Raw -ErrorAction SilentlyContinue) -like "*$needle*") } $timeoutMs 80
}
function Write-Utf16Le([string]$path, [string]$text) {
    $enc = [System.Text.Encoding]::Unicode
    [System.IO.File]::WriteAllBytes($path, $enc.GetBytes($text))
}
function New-RecycleFixture([string]$recycleRoot, [string]$id, [string]$content, [string]$origin) {
    New-Item -ItemType Directory -Force -Path $recycleRoot | Out-Null
    Set-Content -LiteralPath (Join-Path $recycleRoot "desktop.ini") -Value "[.ShellClassInfo]`r`n" -Encoding ASCII
    [System.IO.File]::WriteAllBytes((Join-Path $recycleRoot ("`$R" + $id)), [System.Text.Encoding]::UTF8.GetBytes($content))
    # v2 $I record: version(u64)=2, size(u64), FILETIME(u64), path_units(u32), UTF-16LE path + NUL
    $ms = New-Object System.IO.MemoryStream
    $bw = New-Object System.IO.BinaryWriter($ms)
    $pathUnits = [System.Text.Encoding]::Unicode.GetBytes($origin + [char]0)
    $bw.Write([uint64]2)
    $bw.Write([uint64]([System.Text.Encoding]::UTF8.GetByteCount($content)))
    $bw.Write([uint64]133000000000000000)
    $bw.Write([uint32]($pathUnits.Length / 2))
    $bw.Write($pathUnits)
    $bw.Flush()
    [System.IO.File]::WriteAllBytes((Join-Path $recycleRoot ("`$I" + $id)), $ms.ToArray())
    $bw.Dispose(); $ms.Dispose()
}

$root = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-blackfix-fixture"
$desktopDir = Join-Path $root 'Desktop'
$recycleRoot = Join-Path $root 'Recycle'
if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue }
New-Item -ItemType Directory -Force -Path $desktopDir,$recycleRoot | Out-Null
Set-Content -LiteralPath (Join-Path $desktopDir 'readme.txt') -Value 'hello' -Encoding UTF8
New-RecycleFixture $recycleRoot 'AAAA' 'payload-one' "$env:USERPROFILE\Desktop\old-one.txt"

$desktopLog = Join-Path $root 'desktop.log'
$taskbarLog = Join-Path $root 'taskbar.log'
$hostErr = Join-Path $root 'host.err.log'
$hostOut = Join-Path $root 'host.out.log'
$posFile = Join-Path $root 'desktop-pos.tsv'

$env:WIN_SHELL_DESKTOP_DIRS = $desktopDir
$env:WIN_SHELL_DESKTOP_POS_FILE = $posFile
$env:WIN_SHELL_DESKTOP_LOG = $desktopLog
$env:WIN_SHELL_DESKTOP_VIRTUAL_ITEMS = '1'
$env:WIN_SHELL_RECYCLE_ROOT = $recycleRoot
$env:WIN_SHELL_TASKBAR_LOG = $taskbarLog
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_HOST_MUTEX = "Local\WinShellRS.Host.VerifyBlackFix.$PID"

if ([string]::IsNullOrWhiteSpace($HostExe)) { $HostExe = "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe" }
$hostProc = Start-Process -FilePath $HostExe -ArgumentList '--dry-run-open' -RedirectStandardError $hostErr -RedirectStandardOutput $hostOut -PassThru
function Test-HostAlive { try { $hostProc.Refresh(); return (-not $hostProc.HasExited) } catch { return $false } }
try {
    Log "HOST_PID=$($hostProc.Id)"
    $ok = WaitFor { [BlackFixProbe]::Find('WinShellTaskbar:0:0') -ne $null } 20000 150
    if (-not $ok) { throw 'host taskbar not found' }
    Start-Sleep -Milliseconds 1000
    $desktop = [BlackFixProbe]::Find('WinShellDesktop:0:0')
    $taskbar = [BlackFixProbe]::Find('WinShellTaskbar:0:0')
    Log "DESKTOP=$desktop"
    Log "TASKBAR=$taskbar"
    if (-not $desktop) { throw 'desktop window not found' }
    $shotDesktop = Join-Path $root 'desktop.png'
    [void][BlackFixProbe]::Capture($desktop.Hwnd, $shotDesktop)
    Log ("DESKTOP_LOG_INIT=" + $(if (Test-Path -LiteralPath $desktopLog) { (Get-Content -LiteralPath $desktopLog -Raw) -replace "`r?`n", ' || ' } else { 'MISSING' }))

    # 1) Right-click Recycle Bin (second desktop slot, 75x92 grid) -> menu -> 清空回收站.
    [BlackFixProbe]::RightClick($desktop.Hwnd, 37, 146)
    $menuOk = WaitLogContains $desktopLog 'menu=icon path=' 3000
    Log "RECYCLE_MENU_LOG=$menuOk"
    if (-not $menuOk) { throw 'recycle bin context menu did not open' }
    Start-Sleep -Milliseconds 250
    $shotMenu = Join-Path $root 'recycle-menu.png'
    [void][BlackFixProbe]::Capture($desktop.Hwnd, $shotMenu)
    # Context menu is placed at the click point (37,146), 4px padding, first item 32px tall.
    [BlackFixProbe]::Click($desktop.Hwnd, 37 + 98, 146 + 20)
    $confirmShown = WaitLogContains $desktopLog 'action=empty-recycle-bin confirm-shown' 4000
    Log "CONFIRM_SHOWN_LOG=$confirmShown"
    if (-not $confirmShown) { throw 'empty recycle bin confirm did not start' }
    $dlg = $null
    $dlgFound = WaitFor {
        $script:dlg = [BlackFixProbe]::FindClassPid('#32770', $hostProc.Id)
        return ($null -ne $script:dlg -and $script:dlg.Title -eq '清空回收站')
    } 5000 80
    Log "DIALOG_FOUND=$dlgFound DIALOG=$($script:dlg)"
    if (-not $dlgFound) {
        Log ("HOST_WINDOWS_PID=" + [BlackFixProbe]::ListClasses($hostProc.Id))
        Log ("HOST_ERR=" + $(if (Test-Path -LiteralPath $hostErr) { (Get-Content -LiteralPath $hostErr -Raw) } else { '' }))
        throw 'native confirm dialog not found'
    }
    # While the native modal is open on a worker thread, synthetic input sent to
    # the GPUI desktop window must be handled without re-entering a borrowed App
    # or crashing the host (the previous MessageBox-on-UI-thread abort).
    for ($i = 0; $i -lt 6; $i++) {
        [BlackFixProbe]::Move($desktop.Hwnd, 300 + $i * 2, 300 + $i)
        Start-Sleep -Milliseconds 40
    }
    $aliveDuringDialog = Test-HostAlive
    Log "HOST_ALIVE_DURING_DIALOG=$aliveDuringDialog"
    if (-not $aliveDuringDialog) { throw 'host crashed while native confirm dialog was open' }
    # Cancel first (IDNO=7 / "否(N)" button): fixture must remain untouched, host must survive.
    $noBtn = [BlackFixProbe]::FindChildContaining($script:dlg.Hwnd, '否')
    Log "CANCEL_BUTTON=$noBtn CHILDREN=$([BlackFixProbe]::ListChildren($script:dlg.Hwnd))"
    if ($noBtn) {
        [void][BlackFixProbe]::PostMessageW($noBtn.Hwnd, 0x00F5, [IntPtr]::Zero, [IntPtr]::Zero)
    } else {
        [void][BlackFixProbe]::PostMessageW($script:dlg.Hwnd, 0x0111, [IntPtr]7, [IntPtr]::Zero)
    }
    $cancelLog = WaitLogContains $desktopLog 'action=empty-recycle-bin canceled native=topmost' 4000
    $dlgGone = WaitFor { [BlackFixProbe]::FindClassPid('#32770', $hostProc.Id) -eq $null } 3000 80
    $remainAfterCancel = @(Get-ChildItem -LiteralPath $recycleRoot -Filter '$*').Count
    Log "CANCEL_LOG=$cancelLog DIALOG_GONE=$dlgGone REMAIN=$remainAfterCancel ALIVE=$(Test-HostAlive)"
    if (-not $cancelLog) { throw 'cancel was not logged' }
    if ($remainAfterCancel -ne 2) { throw 'cancel removed recycle bin fixture items' }
    if (-not (Test-HostAlive)) { throw 'host exited after cancel' }
    Start-Sleep -Milliseconds 250

    # 2) Confirm (IDYES=6): log must report success, fixture entries gone, desktop.ini kept.
    [BlackFixProbe]::RightClick($desktop.Hwnd, 37, 146)
    Start-Sleep -Milliseconds 250
    # menu after cancel: the desktop context menu was reset by cancel_empty_recycle_bin.
    [BlackFixProbe]::Click($desktop.Hwnd, 37 + 98, 146 + 20)
    $dlgFound2 = WaitFor {
        $script:dlg = [BlackFixProbe]::FindClassPid('#32770', $hostProc.Id)
        return ($null -ne $script:dlg -and $script:dlg.Title -eq '清空回收站')
    } 5000 80
    Log "DIALOG_FOUND_2=$dlgFound2 DIALOG=$($script:dlg)"
    if (-not $dlgFound2) { throw 'native confirm dialog not found on second attempt' }
    [BlackFixProbe]::Move($desktop.Hwnd, 500, 500)
    [BlackFixProbe]::Move($desktop.Hwnd, 502, 502)
    Start-Sleep -Milliseconds 120
    if (-not (Test-HostAlive)) { throw 'host crashed before confirming second dialog' }
    $yesBtn = [BlackFixProbe]::FindChildContaining($script:dlg.Hwnd, '是')
    Log "YES_BUTTON=$yesBtn CHILDREN=$([BlackFixProbe]::ListChildren($script:dlg.Hwnd))"
    if ($yesBtn) {
        [void][BlackFixProbe]::PostMessageW($yesBtn.Hwnd, 0x00F5, [IntPtr]::Zero, [IntPtr]::Zero)
    } else {
        [void][BlackFixProbe]::PostMessageW($script:dlg.Hwnd, 0x0111, [IntPtr]6, [IntPtr]::Zero)
    }
    $doneLog = WaitLogContains $desktopLog 'action=empty-recycle-bin done ok=true' 8000
    $remainAfterDone = @(Get-ChildItem -LiteralPath $recycleRoot -Filter '$*').Count
    $desktopIni = Test-Path -LiteralPath (Join-Path $recycleRoot 'desktop.ini')
    Log "DONE_LOG=$doneLog REMAIN_AFTER=$remainAfterDone DESKTOP_INI=$desktopIni ALIVE=$(Test-HostAlive)"
    $dlgGone2 = WaitFor { [BlackFixProbe]::FindClassPid('#32770', $hostProc.Id) -eq $null } 3000 80
    Log "DIALOG_GONE_2=$dlgGone2"
    if (-not $doneLog) { throw 'empty recycle bin success not logged' }
    if ($remainAfterDone -ne 0) { throw 'recycle bin fixture still has entries after confirm' }
    if (-not $desktopIni) { throw 'desktop.ini was removed' }
    if (-not (Test-HostAlive)) { throw 'host exited after empty' }
    Log ("DESKTOP_LOG=" + ((Get-Content -LiteralPath $desktopLog -Raw) -replace "`r?`n", ' || '))

    # 3) Right-click Start -> Win+X native menu on worker thread; dismiss with Esc.
    $shotTaskbar = Join-Path $root 'taskbar.png'
    [void][BlackFixProbe]::Capture($taskbar.Hwnd, $shotTaskbar)
    $runs = [BlackFixProbe]::BrightRuns($shotTaskbar, 0, 2560)
    Log "TASKBAR_BRIGHT_RUNS=$runs"
    $first = ($runs -split ',')[0]
    if ($first -notmatch '^(\d+)\.\.(\d+)$') { throw "cannot find start button run: $runs" }
    $startX = [int](([int]$Matches[1] + [int]$Matches[2]) / 2)
    $startY = 24
    Log "START_RIGHT_CLICK=$startX,$startY"
    [BlackFixProbe]::RightClick($taskbar.Hwnd, $startX, $startY)
    $winxOpen = WaitLogContains $taskbarLog 'start-context-menu open' 4000
    Log "WINX_OPEN_LOG=$winxOpen"
    if (-not $winxOpen) { throw 'Win+X menu did not open' }
    Start-Sleep -Milliseconds 500
    Log ("WINDOWS_AFTER_WINX=" + [BlackFixProbe]::ListClasses($hostProc.Id))
    $aliveWinx = Test-HostAlive
    Log "HOST_ALIVE_WITH_WINX=$aliveWinx"
    if (-not $aliveWinx) { throw 'host crashed while Win+X menu was open' }
    # Find the native menu window created on the hidden desktop.
    $script:winxMenu = $null
    # Hidden-desktop background scheduling can delay the native popup creation by
    # a few seconds; wait for the actual #32768 window before dismissing it.
    $menuFound = WaitFor {
        $script:winxMenu = [BlackFixProbe]::FindClassPid('#32768', $hostProc.Id)
        return ($null -ne $script:winxMenu)
    } 8000 100
    Log "WINX_MENU_WINDOW=$menuFound $($script:winxMenu)"
    if ($menuFound) {
        [void][BlackFixProbe]::PostMessageW($script:winxMenu.Hwnd, 0x0100, [IntPtr]0x1B, [IntPtr]::Zero)
        [void][BlackFixProbe]::PostMessageW($script:winxMenu.Hwnd, 0x0101, [IntPtr]0x1B, [IntPtr]::Zero)
        $winxClosed = WaitLogContains $taskbarLog 'start-context-menu selected=None' 3000
        Log "WINX_ESC_CLOSED=$winxClosed"
    } else {
        $owners = [BlackFixProbe]::ListClasses($hostProc.Id)
        Log "NO_MENU_WINDOW; classes=$owners"
    }
    Start-Sleep -Milliseconds 300
    Log ("ALIVE_AFTER_WINX=$(Test-HostAlive) TASKBAR_LOG=" + $(if (Test-Path -LiteralPath $taskbarLog) { ((Get-Content -LiteralPath $taskbarLog -Raw) -replace "`r?`n", ' || ') } else { 'MISSING' }))
    if (-not (Test-HostAlive)) { throw 'host exited after Win+X menu test' }

    # 4) Right-click a pinned taskbar app (File Explorer entry) -> native
    #    pinned-app menu shown on a worker thread; dismiss with Esc.
    $runList = @($runs -split ',' | Where-Object { $_ -match '^\d+\.\.\d+$' })
    Log "RUN_LIST=$($runList -join ';')"
    if ($runList.Count -lt 6) { throw 'cannot locate pinned taskbar icon runs' }
    # Runs: start-logo halves (0,1), search (2), task view (3), File Explorer (4), Edge (5).
    if ($runList[4] -notmatch '^(\d+)\.\.(\d+)$') { throw 'bad pinned run' }
    $pinX = [int](([int]$Matches[1] + [int]$Matches[2]) / 2)
    Log "PINNED_RIGHT_CLICK=$pinX,24 RUN=$($runList[4])"
    [BlackFixProbe]::RightClick($taskbar.Hwnd, $pinX, 24)
    $pinOpen = WaitLogContains $taskbarLog 'pinned-menu open' 4000
    Log "PINNED_OPEN_LOG=$pinOpen"
    if (-not $pinOpen) { throw 'pinned taskbar menu did not open' }
    Start-Sleep -Milliseconds 450
    $alivePin = Test-HostAlive
    Log "HOST_ALIVE_WITH_PINNED_MENU=$alivePin"
    if (-not $alivePin) { throw 'host crashed while pinned menu was open' }
    $script:pinMenu = $null
    $pinMenuFound = WaitFor {
        $script:pinMenu = [BlackFixProbe]::FindClassPid('#32768', $hostProc.Id)
        return ($null -ne $script:pinMenu)
    } 6000 100
    Log "PINNED_MENU_WINDOW=$pinMenuFound $($script:pinMenu)"
    if (-not $pinMenuFound) {
        Log ("PINNED_MENU_MISSING_CLASSES=" + [BlackFixProbe]::ListClasses($hostProc.Id))
        Log ("PINNED_MENU_MISSING_VISIBLE=" + [BlackFixProbe]::ListWindows($hostProc.Id))
    }
    if ($pinMenuFound) {
        [void][BlackFixProbe]::PostMessageW($script:pinMenu.Hwnd, 0x0100, [IntPtr]0x1B, [IntPtr]::Zero)
        [void][BlackFixProbe]::PostMessageW($script:pinMenu.Hwnd, 0x0101, [IntPtr]0x1B, [IntPtr]::Zero)
        $pinClosed = WaitLogContains $taskbarLog 'pinned-menu closed cancelled=true' 3000
        Log "PINNED_ESC_CLOSED=$pinClosed"
        if (-not $pinClosed) { throw 'pinned menu did not close on Esc' }
    }
    Start-Sleep -Milliseconds 300
    $aliveFinal = Test-HostAlive
    Log "ALIVE_FINAL=$aliveFinal"
    if (-not $aliveFinal) { throw 'host exited after pinned menu test' }
    Log "RESULT_BLACKFIX_RECYCLE_CANCEL_CONFIRM=True WINX_TRUE=True PINNED_MENU=$pinMenuFound"
} catch {
    Log "ERROR=$($_.Exception.Message)"
    if ($hostProc -and $hostProc.HasExited) { Log "HOST_EXIT_CODE=$($hostProc.ExitCode)" }
} finally {
    if ($hostProc -and -not $hostProc.HasExited) { Stop-Process -Id $hostProc.Id -Force -ErrorAction SilentlyContinue }
}