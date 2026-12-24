$ErrorActionPreference = 'Stop'
. "$(Split-Path -Parent $PSScriptRoot)\target\style-audit\hidden-lib.ps1"
$out = "$(Split-Path -Parent $PSScriptRoot)\target\align-audit"
New-Item -ItemType Directory -Force -Path $out | Out-Null
$log = Join-Path $out 'taskmgr-gpu-audit.log'
Set-Content -LiteralPath $log -Value 'taskmgr-gpu-audit' -Encoding UTF8
function Log([string]$m) { $m | Out-File -LiteralPath $log -Append -Encoding UTF8 }

$env:WIN_SHELL_SURFACE = 'solid'
$env:WIN_SHELL_THEME = 'dark'
$exe = "$(Split-Path -Parent $PSScriptRoot)\target\debug\win-taskmgr.exe"
$p = Start-Hidden $exe ''
try {
    Start-Sleep -Milliseconds 3200
    $wins = @([RhDesk]::ListWindows($desk) | Where-Object { $_.Pid -eq $p.ProcessId -and $_.Visible -and $_.W -gt 500 -and $_.H -gt 400 })
    Log "TASKMGR_WINS=$($wins | ForEach-Object { "$($_.Class):$($_.Title):$($_.W)x$($_.H)" } | Out-String)"
    $tm = $wins | Select-Object -First 1
    if ($tm) {
        $bmp = New-Object System.Drawing.Bitmap($tm.W, $tm.H)
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        $hdc = $g.GetHdc()
        $ok = [RhDesk]::PrintWindow($tm.Hwnd, $hdc, 2)
        $g.ReleaseHdc($hdc); $g.Dispose()
        if ($ok) { $bmp.Save((Join-Path $out 'taskmgr-gpu.png'), [System.Drawing.Imaging.ImageFormat]::Png) }
        $bmp.Dispose()
        Log "CAPTURE ok=$ok rect=$($tm.X),$($tm.Y),$($tm.W),$($tm.H) pid=$($tm.Pid)"
    } else {
        Log 'NO_TASKMGR_WINDOW'
    }
} finally {
    Stop-Hidden $p
    [RhDesk]::CloseDesktop($desk) | Out-Null
}
Get-Content -LiteralPath $log -Raw