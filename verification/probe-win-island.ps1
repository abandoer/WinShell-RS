$ErrorActionPreference = 'Stop'
. "$(Split-Path -Parent $PSScriptRoot)\target\style-audit\hidden-lib.ps1"
$exe = if ($env:WIN_ISLAND_EXE) { $env:WIN_ISLAND_EXE } else { "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-island.exe" }
$report = if ($env:WIN_ISLAND_REPORT) { $env:WIN_ISLAND_REPORT } else { "$(Split-Path -Parent $PSScriptRoot)\target\island-probe-report.txt" }
$dataDir = "$(Split-Path -Parent $PSScriptRoot)\target\island-probe-data"
Remove-Item -LiteralPath $dataDir -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $dataDir | Out-Null
$env:WIN_SHELL_ISLAND_DIR = $dataDir
$env:WIN_SHELL_ISLAND_LOG = Join-Path $dataDir 'island.log'
$env:WIN_SHELL_ISLAND_FULLSCREEN_HWND_FILE = $null
$cursorFile = Join-Path $dataDir 'cursor.txt'
$env:WIN_SHELL_ISLAND_CURSOR_FILE = $cursorFile
function Wait-Island([int]$TargetPid, [int]$TimeoutMs = 15000) {
    $deadline = (Get-Date).AddMilliseconds($TimeoutMs)
    while ((Get-Date) -lt $deadline) {
        $w = @([RhDesk]::ListWindows($desk) | Where-Object { $_.Pid -eq $TargetPid -and $_.Class -eq 'Zed::Window' -and $_.W -gt 100 } | Select-Object -First 1)[0]
        if ($null -ne $w -and $w.Visible) { return $w }
        Start-Sleep -Milliseconds 100
    }
    return $null
}
function Wait-IslandOpened([int]$TargetPid, [int]$TimeoutMs = 6000) {
    $deadline = (Get-Date).AddMilliseconds($TimeoutMs)
    $last = $null
    while ((Get-Date) -lt $deadline) {
        $w = @([RhDesk]::ListWindows($desk) | Where-Object { $_.Pid -eq $TargetPid -and $_.Class -eq 'Zed::Window' -and $_.W -gt 100 } | Select-Object -First 1)[0]
        if ($null -ne $w) {
            $last = $w
            if ($w.W -ge 700 -and $w.W -le 800 -and $w.H -le 600) { return $w }
        }
        Start-Sleep -Milliseconds 100
    }
    return $last
}
function Shot-Island([string]$Name, $Win) {
    $bmp = New-Object System.Drawing.Bitmap($Win.W, $Win.H)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $g.GetHdc()
    $ok = [RhDesk]::PrintWindow($Win.Hwnd, $hdc, 2)
    $g.ReleaseHdc($hdc); $g.Dispose()
    if (-not $ok) { throw "PrintWindow failed for $Name" }
    $path = Join-Path $ws ("target\island-probe-$Name.png")
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    return $path
}
function Log-Lines { if (Test-Path $env:WIN_SHELL_ISLAND_LOG) { Get-Content -LiteralPath $env:WIN_SHELL_ISLAND_LOG } else { @() } }
$lines = New-Object System.Collections.Generic.List[string]
$tabs = @('music', 'search', 'calendar', 'notes', 'shelf', 'controls', 'tasks', 'tools')
$proc = $null
$fixture = $null
try {
    # 1. Collapsed capsule, hover expand and leave auto-collapse.
    $proc = Start-Hidden $exe ''
    $w = Wait-Island $proc.ProcessId
    if ($null -eq $w) { throw 'collapsed island window not found' }
    Start-Sleep -Milliseconds 1000
    Set-Content -LiteralPath $cursorFile -Value 'inside' -Encoding ASCII
    $shot0 = Shot-Island 'collapsed' $w
    $lines.Add("COLLAPSED size=$($w.W)x$($w.H) shot=$shot0")
    foreach ($x in 100, 120, 140, 160, 180) {
        Post-Mouse $w 0x0200 $x 20 0
        Start-Sleep -Milliseconds 120
    }
    $w2 = Wait-IslandOpened $proc.ProcessId 4000
    Start-Sleep -Milliseconds 500
    $shot1 = Shot-Island 'hover-open' $w2
    $lines.Add("HOVER_EXPAND size=$($w2.W)x$($w2.H) opened=$($w2.W -ge 700 -and $w2.W -le 800 -and $w2.H -le 600) shot=$shot1")
    Set-Content -LiteralPath $cursorFile -Value 'outside' -Encoding ASCII
    Start-Sleep -Milliseconds 1500
    $w3 = Wait-Island $proc.ProcessId 2000
    $shot2 = Shot-Island 'hover-collapsed' $w3
    $lines.Add("HOVER_COLLAPSE size=$($w3.W)x$($w3.H) collapsed=$($w3.W -lt 400) shot=$shot2")
    Stop-Hidden $proc
    $proc = $null
    Start-Sleep -Milliseconds 400

    # 2. Every tab renders at the expanded size.
    foreach ($tab in $tabs) {
        $proc = Start-Hidden $exe "--tab $tab"
        $w = Wait-IslandOpened $proc.ProcessId 8000
        if ($null -eq $w) { $lines.Add("TAB $tab window=missing"); continue }
        Start-Sleep -Milliseconds 600
        $shot = Shot-Island "tab-$tab" $w
        $log = @(Log-Lines)
        $boot = @($log | Where-Object { $_ -match "boot open=true tab=" }).Count -gt 0
        $lines.Add("TAB $tab size=$($w.W)x$($w.H) opened=$($w.W -ge 700 -and $w.W -le 800 -and $w.H -le 600) boot_log=$boot shot=$shot")
        Stop-Hidden $proc
        $proc = $null
        Start-Sleep -Milliseconds 350
    }

    # 3. Persistence contract: seeded data survives launch of the notes tab.
    $seed = '{"notes":"probe-note-持久化","reminders":[{"id":1,"text":"probe","due":1,"done":false,"fired":false}],"shelf":[],"clipboard":[],"recent":[],"clipboard_enabled":true,"shelf_copy":true,"lyrics_enabled":false,"hide_fullscreen":true,"collapsed_hidden":false}'
    [System.IO.File]::WriteAllText((Join-Path $dataDir 'data.json'), $seed, [System.Text.UTF8Encoding]::new($false))
    $proc = Start-Hidden $exe '--tab notes'
    $w = Wait-IslandOpened $proc.ProcessId 8000
    Start-Sleep -Milliseconds 700
    $shotNotes = Shot-Island 'tab-notes-seeded' $w
    $kept = (Get-Content -LiteralPath (Join-Path $dataDir 'data.json') -Raw -Encoding UTF8).Contains('probe-note-持久化')
    $lines.Add("NOTES_SEEDED opened=$($w.W -ge 700) data_kept=$kept shot=$shotNotes")
    Stop-Hidden $proc
    $proc = $null
    Start-Sleep -Milliseconds 400

    # 4. Fullscreen auto-hide / restore via isolated desktop fixture seam.
    $ready = Join-Path $dataDir 'fullscreen-ready.txt'
    $hwndFile = Join-Path $dataDir 'fullscreen-hwnd.txt'
    $psExe = (Get-Command pwsh.exe -ErrorAction SilentlyContinue).Source
    if (-not $psExe) { $psExe = (Get-Command powershell.exe).Source }
    $fixture = Start-Hidden $psExe "-NoProfile -STA -ExecutionPolicy Bypass -File `"$(Split-Path -Parent $PSScriptRoot)\target\style-audit\fullscreen-fixture.ps1`" -Mode fullscreen -ReadyPath `"$ready`""
    $deadline = (Get-Date).AddSeconds(10)
    while (-not (Test-Path $ready) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 150 }
    if (-not (Test-Path $ready)) { throw 'fullscreen fixture did not become ready' }
    $fixtureHwnd = (Get-Content -LiteralPath $ready -Raw).Trim()
    Set-Content -LiteralPath $hwndFile -Value $fixtureHwnd -Encoding ASCII
    $env:WIN_SHELL_ISLAND_FULLSCREEN_HWND_FILE = $hwndFile
    $proc = Start-Hidden $exe '--tab tools'
    $w = Wait-IslandOpened $proc.ProcessId 8000
    $hiddenOk = $false
    $deadline = (Get-Date).AddSeconds(5)
    while ((Get-Date) -lt $deadline) {
        $cur = @([RhDesk]::ListWindows($desk) | Where-Object { $_.Pid -eq $proc.ProcessId -and $_.Class -eq 'Zed::Window' } | Select-Object -First 1)[0]
        if ($null -ne $cur -and -not $cur.Visible) { $hiddenOk = $true; break }
        Start-Sleep -Milliseconds 100
    }
    Stop-Hidden $fixture
    $fixture = $null
    $restoredOk = $false
    $deadline = (Get-Date).AddSeconds(5)
    while ((Get-Date) -lt $deadline) {
        $cur = @([RhDesk]::ListWindows($desk) | Where-Object { $_.Pid -eq $proc.ProcessId -and $_.Class -eq 'Zed::Window' } | Select-Object -First 1)[0]
        if ($null -ne $cur -and $cur.Visible) { $restoredOk = $true; break }
        Start-Sleep -Milliseconds 100
    }
    $log = @(Log-Lines)
    $hiddenLog = @($log | Where-Object { $_ -match '^fullscreen hidden$' }).Count -gt 0
    $restoredLog = @($log | Where-Object { $_ -match '^fullscreen restored$' }).Count -gt 0
    $lines.Add("FULLSCREEN hidden=$hiddenOk hidden_log=$hiddenLog restored=$restoredOk restored_log=$restoredLog")
    Stop-Hidden $proc
    $proc = $null

    $all = @(Log-Lines)
    $lines.Add("LOG_LINES=$($all.Count)")
    $lines.AddRange([string[]]($all | Where-Object { $_ -match '^(fullscreen|save_error)' } | Select-Object -First 10))
    $lines.Add("SUMMARY tabs=$($tabs.Count) data_dir=$dataDir")
} finally {
    Remove-Item Env:\WIN_SHELL_ISLAND_FULLSCREEN_HWND_FILE -ErrorAction SilentlyContinue
    Remove-Item Env:\WIN_SHELL_ISLAND_CURSOR_FILE -ErrorAction SilentlyContinue
    if ($null -ne $proc) { Stop-Hidden $proc }
    if ($null -ne $fixture) { Stop-Hidden $fixture }
    [System.IO.File]::WriteAllLines($report, $lines, [System.Text.UTF8Encoding]::new($false))
    $lines | ForEach-Object { Write-Output $_ }
}