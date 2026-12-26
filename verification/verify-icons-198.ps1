param(
    [Parameter(Mandatory = $true)][string]$ReleaseDir,
    [Parameter(Mandatory = $true)][string]$OutDir
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;

public static class IconCheck198 {
    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    public static extern uint ExtractIconExW(string file, int index, IntPtr[] large, IntPtr[] small, uint count);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern uint PrivateExtractIconsW(string file, int index, int cx, int cy, IntPtr[] icons, uint[] ids, uint count, uint flags);
    [DllImport("user32.dll")]
    public static extern bool DestroyIcon(IntPtr h);
}
'@

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$names = @('win-files','win-taskmgr','win-start','win-island','win-shell-host','win-shell-install','win-shell-launcher','win-shell-watchdog','win-taskmgr-install','win-installer')
$results = @()
foreach ($name in $names) {
    $path = Join-Path $ReleaseDir "$name.exe"
    if (-not (Test-Path -LiteralPath $path)) { throw "Missing $path" }
    $groups = [IconCheck198]::ExtractIconExW($path, -1, $null, $null, 0)
    $large = New-Object IntPtr[] 1
    $small = New-Object IntPtr[] 1
    $extracted = [IconCheck198]::ExtractIconExW($path, 0, $large, $small, 1)
    if ($large[0] -ne [IntPtr]::Zero) { [void][IconCheck198]::DestroyIcon($large[0]) }
    if ($small[0] -ne [IntPtr]::Zero) { [void][IconCheck198]::DestroyIcon($small[0]) }
    foreach ($size in @(256, 48, 16)) {
        $icons = New-Object IntPtr[] 1
        $ids = New-Object UInt32[] 1
        $n = [IconCheck198]::PrivateExtractIconsW($path, 0, $size, $size, $icons, $ids, 1, 0)
        if ($n -gt 0 -and $icons[0] -ne [IntPtr]::Zero) { $bmp = [System.Drawing.Icon]::FromHandle($icons[0]).ToBitmap(); $dims = "$($bmp.Width)x$($bmp.Height)"; $bmp.Dispose(); [void][IconCheck198]::DestroyIcon($icons[0]) } else { $dims = 'MISSING' }
        $results += [pscustomobject]@{ Exe = $name; IconGroups = [int]$groups; Extracted = [int]$extracted; Size = $size; Dims = $dims }
    }
}
$results | Format-Table -AutoSize | Out-String | Write-Output

$cellW = 190; $cellH = 132; $cols = 5; $rows = 2
$sheet = New-Object System.Drawing.Bitmap(($cellW * $cols), ($cellH * $rows))
$g = [System.Drawing.Graphics]::FromImage($sheet)
$g.Clear([System.Drawing.Color]::FromArgb(32, 33, 36))
$g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
$font = New-Object System.Drawing.Font('Segoe UI', 10)
$brush = [System.Drawing.Brushes]::White
for ($i = 0; $i -lt $names.Count; $i++) {
    $name = $names[$i]
    $path = Join-Path $ReleaseDir "$name.exe"
    $icons = New-Object IntPtr[] 1
    $ids = New-Object UInt32[] 1
    $n = [IconCheck198]::PrivateExtractIconsW($path, 0, 64, 64, $icons, $ids, 1, 0)
    $cx = ($i % $cols) * $cellW
    $cy = [Math]::Floor($i / $cols) * $cellH
    if ($n -gt 0 -and $icons[0] -ne [IntPtr]::Zero) {
        $bmp = [System.Drawing.Icon]::FromHandle($icons[0]).ToBitmap()
        $g.DrawImage($bmp, $cx + 63, $cy + 14, 64, 64)
        $bmp.Dispose()
        [void][IconCheck198]::DestroyIcon($icons[0])
    }
    $g.DrawString($name, $font, $brush, $cx + 8, $cy + 92)
}
$g.Dispose(); $font.Dispose()
$sheetPath = Join-Path $OutDir 'embedded-icons-sheet.png'
$sheet.Save($sheetPath, [System.Drawing.Imaging.ImageFormat]::Png)
$sheet.Dispose()
Write-Output "SHEET=$sheetPath"

$bad = $results | Where-Object { $_.IconGroups -lt 1 -or $_.Extracted -lt 1 -or $_.Dims -eq 'MISSING' }
if ($bad) { Write-Output "ICON_CHECK=FAIL"; $bad | Format-Table -AutoSize | Out-String | Write-Output; exit 1 }
Write-Output "ICON_CHECK=PASS"