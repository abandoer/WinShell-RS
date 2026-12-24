param(
    [Parameter(Mandatory = $true)][string]$LogPath,
    [string]$HostExe = "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe",
    [string]$Theme = $(if ($env:WIN_SHELL_RECYCLE_TEST_THEME) { $env:WIN_SHELL_RECYCLE_TEST_THEME } else { 'dark' })
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

Add-Type -ReferencedAssemblies 'System.Drawing.dll' -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;

public class RecycleDialogProbe {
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
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder sb, int max);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsWindow(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
    [DllImport("user32.dll")] static extern IntPtr SendMessageW(IntPtr h, uint msg, IntPtr wp, IntPtr lp);
    [DllImport("user32.dll")] static extern uint GetMenuState(IntPtr hMenu, uint uId, uint uFlags);
    [DllImport("user32.dll")] static extern int GetMenuItemCount(IntPtr hMenu);
    [DllImport("user32.dll")] static extern bool GetMenuItemRect(IntPtr hwnd, IntPtr hMenu, uint uItem, out RECT r);
    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")] static extern IntPtr GetWindowLongPtr(IntPtr h, int n);
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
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
        EnumWindows((h, lp) => { var w = Describe(h); if (w.Title == title && w.Visible) { found = w; return false; } return true; }, IntPtr.Zero);
        return found;
    }
    public static Info FindByPidTitle(int pid, string title) {
        Info found = null;
        EnumWindows((h, lp) => { var w = Describe(h); if (w.Pid == pid && w.Title == title && w.Visible) { found = w; return false; } return true; }, IntPtr.Zero);
        return found;
    }
    public static Info FindClassPid(string cls, int pid) {
        Info found = null;
        EnumWindows((h, lp) => { var w = Describe(h); if (w.Pid == pid && w.Class == cls && w.Visible) { found = w; return false; } return true; }, IntPtr.Zero);
        return found;
    }
    static IntPtr MenuHandle(IntPtr menuHwnd) {
        return SendMessageW(menuHwnd, 0x01E1u, IntPtr.Zero, IntPtr.Zero);
    }
    public static string MenuInfo(IntPtr menuHwnd) {
        IntPtr hMenu = MenuHandle(menuHwnd);
        int count = hMenu == IntPtr.Zero ? -1 : GetMenuItemCount(hMenu);
        var sb = new StringBuilder();
        sb.Append("hMenu=").Append(hMenu).Append(" count=").Append(count);
        for (int i = 0; i < count; i++) {
            uint st = GetMenuState(hMenu, (uint)i, 0x400u);
            RECT r = new RECT(); GetMenuItemRect(menuHwnd, hMenu, (uint)i, out r);
            sb.Append(";[").Append(i).Append("] state=0x").Append(st.ToString("X"))
              .Append(" rect=").Append(r.L).Append(",").Append(r.T).Append(",").Append(r.R).Append(",").Append(r.B);
        }
        return sb.ToString();
    }
    public static uint MenuItemState(IntPtr menuHwnd, int index) {
        IntPtr hMenu = MenuHandle(menuHwnd);
        if (hMenu == IntPtr.Zero) return 0xFFFFFFFFu;
        return GetMenuState(hMenu, (uint)index, 0x400u);
    }
    public static bool ClickMenuItem(IntPtr menuHwnd, int index) {
        IntPtr hMenu = MenuHandle(menuHwnd);
        if (hMenu == IntPtr.Zero) return false;
        RECT r = new RECT();
        if (!GetMenuItemRect(menuHwnd, hMenu, (uint)index, out r)) return false;
        RECT wr = new RECT(); GetWindowRect(menuHwnd, out wr);
        int x = ((r.L + r.R) / 2) - wr.L;
        int y = ((r.T + r.B) / 2) - wr.T;
        Click(menuHwnd, x, y);
        return true;
    }
    public static void SendKey(IntPtr hwnd, int vk) {
        PostMessageW(hwnd, 0x0100u, (IntPtr)vk, IntPtr.Zero);
        System.Threading.Thread.Sleep(45);
        PostMessageW(hwnd, 0x0101u, (IntPtr)vk, IntPtr.Zero);
        System.Threading.Thread.Sleep(120);
    }
    public static bool IsTopmost(IntPtr hwnd) {
        long ex = GetWindowLongPtr(hwnd, -20).ToInt64();
        return (ex & 0x8L) != 0;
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
    public static string Pixel(string path, int x, int y) {
        using (var bmp = new Bitmap(path)) {
            Color p = bmp.GetPixel(Math.Min(x, bmp.Width - 1), Math.Min(y, bmp.Height - 1));
            return string.Format("#{0:X2}{1:X2}{2:X2}", p.R, p.G, p.B);
        }
    }
    public static void Click(IntPtr hwnd, int x, int y) {
        IntPtr lp = LP(x, y);
        PostMessageW(hwnd, 0x0200u, IntPtr.Zero, lp);
        System.Threading.Thread.Sleep(45);
        PostMessageW(hwnd, 0x0201u, (IntPtr)1, lp);
        System.Threading.Thread.Sleep(60);
        PostMessageW(hwnd, 0x0202u, IntPtr.Zero, lp);
    }
    public static void RightClick(IntPtr hwnd, int x, int y) {
        IntPtr lp = LP(x, y);
        PostMessageW(hwnd, 0x0200u, IntPtr.Zero, lp);
        System.Threading.Thread.Sleep(60);
        PostMessageW(hwnd, 0x0204u, (IntPtr)2, lp);
        System.Threading.Thread.Sleep(60);
        PostMessageW(hwnd, 0x0205u, IntPtr.Zero, lp);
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
function WaitLogCountAtLeast([string]$path, [string]$needle, [int]$expected, [int]$timeoutMs = 6000) {
    return WaitFor {
        if (-not (Test-Path -LiteralPath $path)) { return $false }
        return @(Select-String -LiteralPath $path -SimpleMatch -Pattern $needle -ErrorAction SilentlyContinue).Count -ge $expected
    } $timeoutMs 80
}
function New-RecycleFixture([string]$recycleRoot, [string]$id, [string]$content, [string]$origin) {
    New-Item -ItemType Directory -Force -Path $recycleRoot | Out-Null
    Set-Content -LiteralPath (Join-Path $recycleRoot "desktop.ini") -Value "[.ShellClassInfo]`r`n" -Encoding ASCII
    [System.IO.File]::WriteAllBytes((Join-Path $recycleRoot ("`$R" + $id)), [System.Text.Encoding]::UTF8.GetBytes($content))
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

$root = "$(Split-Path -Parent $PSScriptRoot)\verification\hidden-recycle-dialog-$Theme"
$desktopDir = Join-Path $root 'Desktop'
$recycleRoot = Join-Path $root 'Recycle'
if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue }
New-Item -ItemType Directory -Force -Path $desktopDir,$recycleRoot | Out-Null
Set-Content -LiteralPath (Join-Path $desktopDir 'readme.txt') -Value 'hello' -Encoding UTF8
New-RecycleFixture $recycleRoot 'AAAA' 'payload-one' "$env:USERPROFILE\Desktop\old-one.txt"

$desktopLog = Join-Path $root 'desktop.log'
$posFile = Join-Path $root 'desktop-pos.tsv'
$hostErr = Join-Path $root 'host.err.log'
$hostOut = Join-Path $root 'host.out.log'

$env:WIN_SHELL_DESKTOP_DIRS = $desktopDir
$env:WIN_SHELL_DESKTOP_POS_FILE = $posFile
$env:WIN_SHELL_DESKTOP_LOG = $desktopLog
$env:WIN_SHELL_DESKTOP_VIRTUAL_ITEMS = '1'
$env:WIN_SHELL_RECYCLE_ROOT = $recycleRoot
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_THEME = $Theme
$env:WIN_SHELL_HOST_MUTEX = "Local\WinShellRS.Host.VerifyRecycle.$PID.$Theme"

$hostProc = Start-Process -FilePath $HostExe -ArgumentList '--dry-run-open' -RedirectStandardError $hostErr -RedirectStandardOutput $hostOut -PassThru
function Test-HostAlive { try { $hostProc.Refresh(); return (-not $hostProc.HasExited) } catch { return $false } }
try {
    Log "THEME=$Theme HOST_PID=$($hostProc.Id)"
    if (-not (WaitFor { [RecycleDialogProbe]::FindByPidTitle($hostProc.Id, 'WinShellTaskbar:0:0') -ne $null } 25000 150)) { throw 'host taskbar not found' }
    Start-Sleep -Milliseconds 900
    $desktop = [RecycleDialogProbe]::FindByPidTitle($hostProc.Id, 'WinShellDesktop:0:0')
    if (-not $desktop) { throw 'desktop window not found' }
    Log "DESKTOP=$desktop"

    # 1) Open native desktop menu for the Recycle Bin, choose 清空回收站.
    [RecycleDialogProbe]::RightClick($desktop.Hwnd, 37, 146)
    $menu1 = $null
    if (-not (WaitFor { $script:menu1 = [RecycleDialogProbe]::FindClassPid('#32768', $hostProc.Id); return ($null -ne $script:menu1) } 6000 80)) { throw 'recycle bin native menu window not found' }
    Log "MENU1=$($script:menu1) INFO=$([RecycleDialogProbe]::MenuInfo($script:menu1.Hwnd))"
    [RecycleDialogProbe]::SendKey($script:menu1.Hwnd, 0x28)
    [RecycleDialogProbe]::SendKey($script:menu1.Hwnd, 0x28)
    [RecycleDialogProbe]::SendKey($script:menu1.Hwnd, 0x0D)
    if (-not (WaitLogContains $desktopLog 'action=empty-recycle-bin confirm-shown themed=popup' 5000)) { throw 'themed confirm did not open' }
    $dlg = $null
    if (-not (WaitFor { $script:dlg = [RecycleDialogProbe]::FindByPidTitle($hostProc.Id, 'WinShellRecycleConfirm'); return ($null -ne $script:dlg) } 5000 80)) { throw 'themed dialog window not found' }
    Log "DIALOG=$($script:dlg) TOPMOST=$([RecycleDialogProbe]::IsTopmost($script:dlg.Hwnd))"
    if (-not [RecycleDialogProbe]::IsTopmost($script:dlg.Hwnd)) { throw 'confirm window is not topmost' }
    if ($script:dlg.ClientW -ne 420 -or $script:dlg.ClientH -ne 228) { throw "unexpected dialog client size $($script:dlg.ClientW)x$($script:dlg.ClientH)" }
    Start-Sleep -Milliseconds 300
    $shotConfirm = Join-Path $root 'confirm.png'
    [void][RecycleDialogProbe]::Capture($script:dlg.Hwnd, $shotConfirm)
    $surface = [RecycleDialogProbe]::Pixel($shotConfirm, 8, 8)
    Log "CONFIRM_SHOT=$shotConfirm SURFACE_PIXEL=$surface"
    if ($Theme -eq 'dark' -and $surface -ne '#2B2B2B') { throw "dark surface mismatch: $surface" }
    if ($Theme -eq 'light' -and $surface -ne '#FFFFFF') { throw "light surface mismatch: $surface" }

    # Cancel via the themed Cancel button (bottom-right row, left of confirm).
    [RecycleDialogProbe]::Click($script:dlg.Hwnd, 258, 188)
    if (-not (WaitLogContains $desktopLog 'action=empty-recycle-bin canceled' 4000)) { throw 'cancel was not logged' }
    if (-not (WaitFor { [RecycleDialogProbe]::FindByPidTitle($hostProc.Id, 'WinShellRecycleConfirm') -eq $null } 3000 80)) { throw 'dialog did not close after cancel' }
    $remainAfterCancel = @(Get-ChildItem -LiteralPath $recycleRoot -Filter '$*').Count
    Log "CANCEL_OK REMAIN=$remainAfterCancel ALIVE=$(Test-HostAlive)"
    if ($remainAfterCancel -ne 2) { throw 'cancel removed fixture items' }
    if (-not (Test-HostAlive)) { throw 'host exited after cancel' }

    # 2) Reopen and confirm via the themed destructive button.
    [RecycleDialogProbe]::RightClick($desktop.Hwnd, 37, 146)
    $menu2 = $null
    if (-not (WaitFor { $script:menu2 = [RecycleDialogProbe]::FindClassPid('#32768', $hostProc.Id); return ($null -ne $script:menu2) } 6000 80)) { throw 'recycle bin menu window not found on second attempt' }
    Log "MENU2=$($script:menu2) INFO=$([RecycleDialogProbe]::MenuInfo($script:menu2.Hwnd))"
    [RecycleDialogProbe]::SendKey($script:menu2.Hwnd, 0x28)
    [RecycleDialogProbe]::SendKey($script:menu2.Hwnd, 0x28)
    [RecycleDialogProbe]::SendKey($script:menu2.Hwnd, 0x0D)
    $dlg2 = $null
    if (-not (WaitFor { $script:dlg2 = [RecycleDialogProbe]::FindByPidTitle($hostProc.Id, 'WinShellRecycleConfirm'); return ($null -ne $script:dlg2) } 5000 80)) { throw 'themed dialog not found on second attempt' }
    Start-Sleep -Milliseconds 260
    [RecycleDialogProbe]::Click($script:dlg2.Hwnd, 345, 188)
    if (-not (WaitLogContains $desktopLog 'action=empty-recycle-bin done ok=true' 8000)) { throw 'empty success not logged' }
    if (-not (WaitFor { [RecycleDialogProbe]::FindByPidTitle($hostProc.Id, 'WinShellRecycleConfirm') -eq $null } 3000 80)) { throw 'dialog did not close after completion' }
    $remainAfterDone = @(Get-ChildItem -LiteralPath $recycleRoot -Filter '$*').Count
    $desktopIni = Test-Path -LiteralPath (Join-Path $recycleRoot 'desktop.ini')
    Log "DONE_OK REMAIN_AFTER=$remainAfterDone DESKTOP_INI=$desktopIni ALIVE=$(Test-HostAlive)"
    if ($remainAfterDone -ne 0 -or -not $desktopIni) { throw 'fixture cleanup mismatch' }
    if (-not (Test-HostAlive)) { throw 'host exited after done' }

    # 3) Empty Recycle Bin: right-click menu item must be grayed/non-clickable.
    Start-Sleep -Milliseconds 300
    [RecycleDialogProbe]::RightClick($desktop.Hwnd, 37, 146)
    $menu3 = $null
    if (-not (WaitFor { $script:menu3 = [RecycleDialogProbe]::FindClassPid('#32768', $hostProc.Id); return ($null -ne $script:menu3) } 6000 80)) { throw 'empty recycle bin menu window not found' }
    $menuInfo3 = [RecycleDialogProbe]::MenuInfo($script:menu3.Hwnd)
    $emptyItemState = [RecycleDialogProbe]::MenuItemState($script:menu3.Hwnd, 1)
    Log "EMPTY_MENU=$($script:menu3) INFO=$menuInfo3"
    Log "EMPTY_ITEM_STATE=0x$($emptyItemState.ToString('X'))"
    if (($emptyItemState -band 3) -ne 3) { throw "清空回收站 item is not grayed+disabled: 0x$($emptyItemState.ToString('X'))" }
    $beforeConfirm = @(Select-String -LiteralPath $desktopLog -SimpleMatch -Pattern 'confirm-shown themed=popup').Count
    # Even if a disabled item somehow received Enter/VK_DOWN, it must not fire.
    [RecycleDialogProbe]::SendKey($script:menu3.Hwnd, 0x28)
    [RecycleDialogProbe]::SendKey($script:menu3.Hwnd, 0x28)
    [RecycleDialogProbe]::SendKey($script:menu3.Hwnd, 0x0D)
    Start-Sleep -Milliseconds 500
    $afterConfirm = @(Select-String -LiteralPath $desktopLog -SimpleMatch -Pattern 'confirm-shown themed=popup').Count
    $dlgEmpty = [RecycleDialogProbe]::FindByPidTitle($hostProc.Id, 'WinShellRecycleConfirm')
    Log "EMPTY_MENU_CONFIRM_BEFORE=$beforeConfirm AFTER=$afterConfirm DIALOG=$($dlgEmpty -ne $null)"
    if ($afterConfirm -ne $beforeConfirm -or $null -ne $dlgEmpty) { throw 'disabled empty-bin menu item still triggered confirm dialog' }
    [void][RecycleDialogProbe]::PostMessageW($script:menu3.Hwnd, 0x0100, [IntPtr]0x1B, [IntPtr]::Zero)
    [void][RecycleDialogProbe]::PostMessageW($script:menu3.Hwnd, 0x0101, [IntPtr]0x1B, [IntPtr]::Zero)

    Log ("DESKTOP_LOG=" + ((Get-Content -LiteralPath $desktopLog -Raw) -replace "`r?`n", ' || '))
    Log "RESULT_THEME_RECYCLE_DIALOG=True"
} catch {
    Log "ERROR=$($_.Exception.Message)"
    if ($hostProc -and $hostProc.HasExited) { Log "HOST_EXIT_CODE=$($hostProc.ExitCode)" }
} finally {
    if ($hostProc -and -not $hostProc.HasExited) { Stop-Process -Id $hostProc.Id -Force -ErrorAction SilentlyContinue }
}