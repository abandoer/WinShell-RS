# Builds the 32-bit WH_SHELL bridge used for x86 applications' flash support:
#   target\x86\win_shellhook32.dll   (no_std cdylib loaded by the helper)
#   target\x86\win-shellhook32.exe   (i686 helper process started by the host)
#
# The 32-bit std landed with the installed Rust GNU toolchain is used together
# with w64devkit's i686-w64-mingw32-gcc linker/import libraries. The DLL has no
# CRT dependency beyond system imports (KERNEL32/USER32/msvcrt).
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$bin = if ($env:W64DEVKIT_BIN) {
    $env:W64DEVKIT_BIN
} else {
    @(
        (Join-Path $env:USERPROFILE 'w64devkit\w64devkit\bin'),
        'C:\w64devkit\bin',
        'C:\msys64\ucrt64\bin'
    ) | Where-Object { Test-Path -LiteralPath (Join-Path $_ 'i686-w64-mingw32-gcc.exe') } | Select-Object -First 1
}
if (-not $bin) {
    throw '未找到 w64devkit 32 位工具链；请设置 W64DEVKIT_BIN 指向包含 i686-w64-mingw32-gcc.exe 的 bin 目录'
}
$devkit = Split-Path -Parent $bin
$gcc = Join-Path $bin 'i686-w64-mingw32-gcc.exe'
if (-not (Test-Path -LiteralPath $gcc -PathType Leaf)) {
    throw "缺少 32 位链接器：$gcc"
}

$rustc = if ($env:RUSTC) { $env:RUSTC } else { (Get-Command rustc -ErrorAction Stop).Source }
$env:PATH = "$bin;$env:PATH"

$outDir = Join-Path $root 'target\x86'
New-Item -ItemType Directory -Force -Path $outDir | Out-Null

$linkArgs = @(
    '-lwinpthread',
    '-lgcc_eh',
    '-lgcc',
    '-lmingwex',
    '-lmingw32',
    '-lmsvcrt',
    '-lkernel32',
    '-luser32'
)
$common = @('--edition=2024', '--target', 'i686-pc-windows-gnu', '-C', 'opt-level=2', '-C', 'panic=abort',
    '-C', "linker=$gcc", '-L', "native=$(Join-Path $devkit 'lib32')")
foreach ($arg in $linkArgs) { $common += @('-C', "link-arg=$arg") }

$dll = Join-Path $outDir 'win_shellhook32.dll'
$helper = Join-Path $outDir 'win-shellhook32.exe'

Write-Host '[x86 1/2] Building win_shellhook32.dll...'
& $rustc @common --crate-type=cdylib --crate-name win_shellhook -o $dll (Join-Path $root 'crates\win-shellhook\src\lib.rs')
if ($LASTEXITCODE -ne 0) { throw "32 位 win_shellhook32.dll 构建失败（exit $LASTEXITCODE）" }

Write-Host '[x86 2/2] Building win-shellhook32.exe...'
& $gcc -O2 -s -Wall -Wextra -DUNICODE -D_UNICODE -municode -mwindows -o $helper (Join-Path $root 'apps\win-shellhook32\main.c') -lshell32
if ($LASTEXITCODE -ne 0) { throw "32 位 win-shellhook32.exe 构建失败（exit $LASTEXITCODE）" }

function Assert-PeI386([string]$path) {
    $bytes = [IO.File]::ReadAllBytes($path)
    if ($bytes.Length -lt 0x40) { throw "PE 文件过小：$path" }
    $pe = [BitConverter]::ToInt32($bytes, 0x3c)
    $machine = [BitConverter]::ToUInt16($bytes, $pe + 4)
    if ($machine -ne 0x014c) {
        throw "PE machine 不是 i386：$path (0x$($machine.ToString('X4')))"
    }
    return $bytes.Length
}
$dllSize = Assert-PeI386 $dll
$exeSize = Assert-PeI386 $helper
Write-Host "x86 hook ready: win_shellhook32.dll=$dllSize bytes, win-shellhook32.exe=$exeSize bytes"
