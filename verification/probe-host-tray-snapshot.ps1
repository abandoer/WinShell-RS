$ErrorActionPreference = 'Stop'
. "$(Split-Path -Parent $PSScriptRoot)\target\style-audit\hidden-lib.ps1"
$exe = "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-shell-host.exe"
$fx = "$(Split-Path -Parent $PSScriptRoot)\target\tray-icons-fixture"
$snap = Join-Path $fx 'host-tray-icons.tsv'
$vis = Join-Path $fx 'host-tray-visible.txt'
$ord = Join-Path $fx 'host-tray-order.txt'
foreach ($f in @($snap, $vis, $ord)) { Remove-Item -LiteralPath $f -ErrorAction SilentlyContinue }
$utf8 = New-Object Text.UTF8Encoding($false)
[IO.File]::WriteAllText($vis, '', $utf8)
[IO.File]::WriteAllText($ord, '', $utf8)
$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_NO_WATCHDOG = '1'
$env:WIN_SHELL_HOST_MUTEX = 'Local\WinShellRS.HiddenTraySnapshotProbe'
$env:WIN_SHELL_TRAY_SNAPSHOT_FILE = $snap
$env:WIN_SHELL_TRAY_VISIBLE_FILE = $vis
$env:WIN_SHELL_TRAY_ORDER_FILE = $ord
$env:WIN_SHELL_TASKBAR_LOG = "$(Split-Path -Parent $PSScriptRoot)\target\tray-snapshot-taskbar.log"
$env:WIN_SHELL_TRAY_LOG = "$(Split-Path -Parent $PSScriptRoot)\target\tray-snapshot-tray.log"
$proc = $null
try {
    $proc = Start-Hidden $exe '--dry-run-open'
    Start-Sleep -Milliseconds 3200
    if (Test-Path -LiteralPath $snap) {
        $content = [IO.File]::ReadAllText($snap, [Text.Encoding]::UTF8)
        $lines = @($content -split "`r?`n" | Where-Object { $_ -ne '' })
        Write-Output "SNAPSHOT_EXISTS=true LINES=$($lines.Count)"
        $lines | Select-Object -First 5 | ForEach-Object { Write-Output "SNAPSHOT_LINE=$_" }
    } else {
        Write-Output 'SNAPSHOT_EXISTS=false'
    }
} finally {
    if ($null -ne $proc) { Stop-Hidden $proc }
}