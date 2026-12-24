param(
    [string]$OutDir = "$(Split-Path -Parent $PSScriptRoot)\target\start-26h2",
    [string]$StartExe = "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-start.exe"
)
$ErrorActionPreference = 'Stop'
. "$(Split-Path -Parent $PSScriptRoot)\target\style-audit\hidden-lib.ps1"
Add-Type -AssemblyName System.Drawing

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$logPath = Join-Path $OutDir 'audit.log'
Set-Content -LiteralPath $logPath -Value "START $(Get-Date -Format o)" -Encoding UTF8
function Log([string]$m) { Add-Content -LiteralPath $logPath -Value "$(Get-Date -Format 'HH:mm:ss.fff') $m" -Encoding UTF8 }

# Override the hidden-lib window lookup: the 26H2 Start panel is 858x890,
# narrower than the 1000px threshold used for the old Settings/Explorer probes.
function Get-StartWindow([int]$TargetPid) {
    return @([RhDesk]::ListWindows($desk) | Where-Object {
        $_.Pid -eq $TargetPid -and $_.Visible -and $_.W -ge 700 -and $_.H -ge 700
    } | Select-Object -First 1)
}
function Wait-StartWindow([int]$TargetPid, [int]$TimeoutMs = 15000) {
    $deadline = (Get-Date).AddMilliseconds($TimeoutMs)
    while ((Get-Date) -lt $deadline) {
        $w = Get-StartWindow $TargetPid
        if ($null -ne $w) { return $w }
        Start-Sleep -Milliseconds 120
    }
    return $null
}
function Shot-Start([string]$Name, $Win) {
    $bmp = New-Object System.Drawing.Bitmap($Win.W, $Win.H)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $g.GetHdc()
    $ok = [RhDesk]::PrintWindow($Win.Hwnd, $hdc, 2)
    $g.ReleaseHdc($hdc); $g.Dispose()
    if (-not $ok) { throw "PrintWindow failed for $Name" }
    $path = Join-Path $OutDir "$Name.png"
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    Log "SHOT $Name $($Win.W)x$($Win.H) -> $path"
    return $path
}
function Click-At($Win, [int]$X, [int]$Y, [int]$DelayMs = 300) {
    Click-Client $Win $X $Y $DelayMs
    Start-Sleep -Milliseconds 180
    Log "CLICK $X,$Y"
}
function RightClick-At($Win, [int]$X, [int]$Y, [int]$DelayMs = 350) {
    RightClick-Client $Win $X $Y
    Start-Sleep -Milliseconds $DelayMs
    Log "RIGHTCLICK $X,$Y"
}
function Esc-Key($Win) {
    [RhDesk]::PostMessageW($Win.Hwnd, 0x0100, [IntPtr]0x1B, [IntPtr]0) | Out-Null
    Start-Sleep -Milliseconds 40
    [RhDesk]::PostMessageW($Win.Hwnd, 0x0101, [IntPtr]0x1B, [IntPtr]0) | Out-Null
    Start-Sleep -Milliseconds 250
    Log 'ESC'
}
function Type-Text($Win, [string]$Text) {
    foreach ($ch in $Text.ToCharArray()) {
        [RhDesk]::PostMessageW($Win.Hwnd, 0x0102, [IntPtr][int]$ch, [IntPtr]1) | Out-Null
        Start-Sleep -Milliseconds 45
    }
    Start-Sleep -Milliseconds 350
    Log "TYPE $Text"
}

# Isolated stores so the real user's pinned layout / view preference is never touched.
$fixture = Join-Path $OutDir 'fixture'
if (Test-Path -LiteralPath $fixture) { Remove-Item -LiteralPath $fixture -Recurse -Force }
New-Item -ItemType Directory -Force -Path $fixture | Out-Null
$pins = Join-Path $fixture 'start-pinned.txt'
Copy-Item -LiteralPath "$env:LOCALAPPDATA\win-shell-rs\start-pinned.txt" -Destination $pins -ErrorAction SilentlyContinue
# Keep the 13-pin grid geometry stable but swap the last tile for a real
# long-name shortcut so the screenshot exercises two-line label wrapping.
$longPin = 'C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Accessories\Windows Media Player Legacy.lnk'
if (Test-Path -LiteralPath $longPin) {
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    $pinLines = @([System.IO.File]::ReadAllLines($pins, $utf8NoBom) | Where-Object { $_ -and ($_ -notmatch 'WeGame\.lnk$') })
    $pinLines += $longPin
    [System.IO.File]::WriteAllLines($pins, [string[]]$pinLines, $utf8NoBom)
}
$env:WIN_SHELL_START_PINS = $pins
$env:WIN_SHELL_START_VIEW_FILE = (Join-Path $fixture 'start-view.txt')
$env:WIN_SHELL_START_FOLDERS = (Join-Path $fixture 'start-folders.txt')
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_START_POWER_DRY_RUN = '1'
$env:WIN_START_POWER_LOG = (Join-Path $fixture 'power.log')
$env:WIN_START_SEARCH_INDEX_ACTION_DRY_RUN = '1'
$env:WIN_START_SEARCH_INDEX_LOG = (Join-Path $fixture 'search-index.log')
function Drag-Client($Win, [int]$X1, [int]$Y1, [int]$X2, [int]$Y2) {
    Post-Mouse $Win 0x0200 $X1 $Y1 0
    Start-Sleep -Milliseconds 80
    Post-Mouse $Win 0x0201 $X1 $Y1 1
    Start-Sleep -Milliseconds 100
    for ($i = 1; $i -le 8; $i++) {
        $x = [int]($X1 + ($X2 - $X1) * $i / 8)
        $y = [int]($Y1 + ($Y2 - $Y1) * $i / 8)
        Post-Mouse $Win 0x0200 $x $y 1
        Start-Sleep -Milliseconds 35
    }
    Start-Sleep -Milliseconds 160
    Post-Mouse $Win 0x0202 $X2 $Y2 0
    Start-Sleep -Milliseconds 350
    Log "DRAG $X1,$Y1 -> $X2,$Y2"
}

$proc = $null
try {
    $proc = Start-Hidden $StartExe '--stay-open'
    Log "PID=$($proc.ProcessId)"
    $w = Wait-StartWindow $proc.ProcessId
    if ($null -eq $w) {
        Log "WINDOWS=$([RhDesk]::ListWindows($desk) | Where-Object { $_.Pid -eq $proc.ProcessId } | ConvertTo-Json -Compress)"
        throw 'start window not found'
    }
    Log "WINDOW hwnd=$($w.Hwnd) class=$($w.Class) title=$($w.Title) rect=$($w.X),$($w.Y),$($w.W)x$($w.H)"
    Start-Sleep -Milliseconds 3200
    [void](Shot-Start 'home' $w)

    # The view selector pill sits at the right end of the inline All apps header.
    Click-At $w 766 336
    [void](Shot-Start 'view-menu' $w)

    # Pick 类别 (first row of the dropdown), then reopen and pick 列表 (third row).
    Click-At $w 735 392 550
    [void](Shot-Start 'view-categories' $w)

    # Open a category card (first card top-left, 2x2 preview) and return via Esc.
    Click-At $w 156 500 550
    [void](Shot-Start 'category-open' $w)
    Esc-Key $w
    [void](Shot-Start 'category-back' $w)

    Click-At $w 766 336
    Click-At $w 735 454 550
    [void](Shot-Start 'view-list' $w)

    Click-At $w 766 336
    Click-At $w 735 423 550
    [void](Shot-Start 'view-grid' $w)

    # Account flyout from the footer avatar. The window widens left by 70px so
    # the flyout overflows the panel edge like native 26H2; re-query its rect.
    Click-At $w 88 858 900
    Start-Sleep -Milliseconds 900
    $wExpanded = Wait-StartWindow $proc.ProcessId 2000
    if ($null -ne $wExpanded) {
        $w = $wExpanded
        Log "ACCOUNT_EXPANDED rect=$($w.X),$($w.Y),$($w.W)x$($w.H)"
    }
    [void](Shot-Start 'account-popup' $w)
    Esc-Key $w
    Start-Sleep -Milliseconds 350
    $wBack = Wait-StartWindow $proc.ProcessId 2000
    if ($null -ne $wBack) {
        $w = $wBack
        Log "ACCOUNT_COLLAPSED rect=$($w.X),$($w.Y),$($w.W)x$($w.H)"
    }

    # Power flyout from the footer power glyph.
    Click-At $w 778 858 650
    [void](Shot-Start 'power-menu' $w)
    Esc-Key $w

    # Pin context menu (right-click Microsoft Edge, first pinned tile).
    RightClick-At $w 92 153 500
    [void](Shot-Start 'context-menu' $w)
    # Row 3 creates an app folder containing Edge and opens it.
    Click-At $w 150 239 650
    [void](Shot-Start 'folder-created' $w)
    Esc-Key $w
    [void](Shot-Start 'folder-back' $w)
    $folderFile = $env:WIN_SHELL_START_FOLDERS
    Log "FOLDER_AFTER_CREATE=$(if (Test-Path -LiteralPath $folderFile) { (Get-Content -LiteralPath $folderFile -Encoding UTF8 | Where-Object { $_ -and -not $_.StartsWith('#') }) -join ' | ' } else { '<missing>' })"
    # Drag the second pinned tile (设置) onto the folder tile to add it.
    Drag-Client $w 188 153 92 153
    [void](Shot-Start 'folder-dropped' $w)
    Click-At $w 92 153 650
    [void](Shot-Start 'folder-open-members' $w)
    Esc-Key $w
    Log "FOLDER_AFTER_DROP=$(if (Test-Path -LiteralPath $folderFile) { (Get-Content -LiteralPath $folderFile -Encoding UTF8 | Where-Object { $_ -and -not $_.StartsWith('#') }) -join ' | ' } else { '<missing>' })"
    $firstPins = (Get-Content -LiteralPath $pins -Encoding UTF8 -ErrorAction SilentlyContinue | Where-Object { $_ -and -not $_.StartsWith('#') } | Select-Object -First 4) -join ' | '
    Log "PINS_AFTER_FOLDER=$firstPins"
    # Right-click the remaining second tile (计算器 after 设置 moved into folder)
    # and choose 右移 to verify folder-token aware reorder persistence.
    RightClick-At $w 188 153 500
    [void](Shot-Start 'context-right-menu' $w)
    Click-At $w 245 208 550
    [void](Shot-Start 'context-right-moved' $w)
    $firstPins = (Get-Content -LiteralPath $pins -Encoding UTF8 -ErrorAction SilentlyContinue | Where-Object { $_ -and -not $_.StartsWith('#') } | Select-Object -First 4) -join ' | '
    Log "PINS_AFTER_RIGHT=$firstPins"
    $viewFile = $env:WIN_SHELL_START_VIEW_FILE
    Log "VIEW_FILE=$(if (Test-Path -LiteralPath $viewFile) { (Get-Content -LiteralPath $viewFile -Raw).Trim() } else { '<missing>' })"
} catch {
    Log "ERROR=$($_.Exception.Message)"
    try {
        $all = [RhDesk]::ListWindows($desk) | Where-Object { $proc -and $_.Pid -eq $proc.ProcessId } | ForEach-Object { "hwnd=$($_.Hwnd) cls=$($_.Class) title=$($_.Title) rect=$($_.X),$($_.Y),$($_.W)x$($_.H) vis=$($_.Visible)" }
        Log "WINDOWS=$($all -join ' | ')"
    } catch {}
} finally {
    if ($null -ne $proc) { Stop-Hidden $proc; Log 'STOPPED' }
}

# Second launch: taskbar-search form pre-filled with "edge" so the two-column
# results page can be captured without driving the IME.
try {
    $proc = Start-Hidden $StartExe '--search --query edge --stay-open'
    Log "SEARCH_PID=$($proc.ProcessId)"
    $w = Wait-StartWindow $proc.ProcessId
    if ($null -eq $w) { throw 'search window not found' }
    Start-Sleep -Milliseconds 2200
    [void](Shot-Start 'search-edge' $w)
    # Click “重新打开索引” (dry-run switch records the request without UAC).
    Click-At $w 208 801 500
    $indexLog = $env:WIN_START_SEARCH_INDEX_LOG
    Log "SEARCH_INDEX_ACTION=$(if (Test-Path -LiteralPath $indexLog) { (Get-Content -LiteralPath $indexLog -Encoding UTF8) -join ' | ' } else { '<missing>' })"
    [void](Shot-Start 'search-index-clicked' $w)
    # Empty-query search mode shows the native "输入以搜索" hint.
    Esc-Key $w
    [void](Shot-Start 'search-empty' $w)
} catch {
    Log "SEARCH_ERROR=$($_.Exception.Message)"
} finally {
    if ($null -ne $proc) { Stop-Hidden $proc; Log 'SEARCH_STOPPED' }
}

# Third launch: a 1366x768 @100% taskbar monitor must shrink the panel to
# 858x720 (available work area above the 48px taskbar) instead of overflowing.
try {
    $proc = Start-Hidden $StartExe '--stay-open --monitor 0,0,1366,768,1.0 --view grid'
    Log "SMALL_PID=$($proc.ProcessId)"
    $w = Wait-StartWindow $proc.ProcessId
    if ($null -eq $w) { throw 'small-monitor window not found' }
    Log "SMALL_WINDOW rect=$($w.X),$($w.Y),$($w.W)x$($w.H)"
    Start-Sleep -Milliseconds 2600
    [void](Shot-Start 'small-768-home' $w)
    # View selector stays reachable at the bottom of the shorter panel.
    Click-At $w 778 690 450
    [void](Shot-Start 'small-768-power' $w)
} catch {
    Log "SMALL_ERROR=$($_.Exception.Message)"
} finally {
    if ($null -ne $proc) { Stop-Hidden $proc; Log 'SMALL_STOPPED' }
}