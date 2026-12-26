# Builds all WinShell-RS components, stages them as installer payload and builds
# the single-file component-selecting installer:
#   dist\WinShell-Installer.exe        (latest alias)
#   dist\WinShell-Installer-<version>.exe
#   dist\WinShell-<version>.exe
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$cargo = Join-Path $PSScriptRoot 'cargo.ps1'

$cargoToml = Get-Content -LiteralPath (Join-Path $root 'Cargo.toml') -Raw -Encoding UTF8
$versionMatch = [regex]::Match($cargoToml, '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"')
if (-not $versionMatch.Success) { throw 'Cargo.toml 缺少 [workspace.package] version' }
$version = $versionMatch.Groups[1].Value.Trim()
if ($version -notmatch '^\d+\.\d+\.\d+$') {
    throw "版本号必须为 x.y.z 三段式（如 0.1.97），当前为：$version"
}
$manifestPath = Join-Path $root 'apps\win-installer\assets\installer.manifest'
$manifestText = Get-Content -LiteralPath $manifestPath -Raw -Encoding UTF8
$manifestVersion = "$version.0"
if ($manifestText -notmatch ('name="WinShell\.RS\.Installer"\s+version="' + [regex]::Escape($manifestVersion) + '"')) {
    throw "installer.manifest 的 assemblyIdentity 版本必须与 Cargo 版本一致：$manifestVersion"
}
Write-Host "WinShell-RS version: $version"

Write-Host '[1/4] Building release component executables...'
& $cargo build --release -p win-files -p win-taskmgr -p win-start -p win-island -p win-shell-host -p win-shell-install -p win-shell-launcher -p win-shell-watchdog -p win-taskmgr-install -p win-shellhook
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host '[2/4] Building 32-bit WH_SHELL hook bridge (x86 flash support)...'
& (Join-Path $PSScriptRoot 'build-x86-hook.ps1')
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host '[3/4] Staging installer payload...'
$payload = Join-Path $root 'target\installer-payload'
if (Test-Path -LiteralPath $payload) { Remove-Item -LiteralPath $payload -Recurse -Force }
New-Item -ItemType Directory -Force -Path $payload | Out-Null

$exeFiles = @(
    'win-files.exe',
    'win-taskmgr.exe',
    'win-start.exe',
    'win-island.exe',
    'win-shell-host.exe',
    'win-shell-install.exe',
    'win-shell-launcher.exe',
    'win-shell-watchdog.exe',
    'win-taskmgr-install.exe',
    'win_shellhook.dll'
)
foreach ($name in $exeFiles) {
    $src = Join-Path $root "target\release\$name"
    if (-not (Test-Path -LiteralPath $src -PathType Leaf)) { throw "Missing release executable: $src" }
    Copy-Item -LiteralPath $src -Destination (Join-Path $payload $name) -Force
}
foreach ($name in 'win-shellhook32.exe', 'win_shellhook32.dll') {
    $src = Join-Path $root "target\x86\$name"
    if (-not (Test-Path -LiteralPath $src -PathType Leaf)) { throw "Missing 32-bit x86 hook artifact: $src" }
    Copy-Item -LiteralPath $src -Destination (Join-Path $payload $name) -Force
}
foreach ($name in 'restore-shell.ps1', 'restore-shell.cmd', 'restore-taskmgr.ps1', 'restore-taskmgr.cmd') {
    $src = Join-Path $root "scripts\$name"
    if (-not (Test-Path -LiteralPath $src -PathType Leaf)) { throw "Missing restore script: $src" }
    Copy-Item -LiteralPath $src -Destination (Join-Path $payload $name) -Force
}

Write-Host '[4/4] Building embedded-payload installer...'
$env:WINSHELL_INSTALLER_PAYLOAD = $payload
try {
    & $cargo build --release -p win-installer
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Remove-Item Env:WINSHELL_INSTALLER_PAYLOAD -ErrorAction SilentlyContinue
}

$dist = Join-Path $root 'dist'
New-Item -ItemType Directory -Force -Path $dist | Out-Null
$built = Join-Path $root 'target\release\win-installer.exe'
$output = Join-Path $dist 'WinShell-Installer.exe'
$versionedInstaller = Join-Path $dist "WinShell-Installer-$version.exe"
$versionedPackage = Join-Path $dist "WinShell-$version.exe"
Copy-Item -LiteralPath $built -Destination $output -Force
Copy-Item -LiteralPath $built -Destination $versionedInstaller -Force
Copy-Item -LiteralPath $built -Destination $versionedPackage -Force
$item = Get-Item -LiteralPath $versionedInstaller
$hash = (Get-FileHash -LiteralPath $versionedInstaller -Algorithm SHA256).Hash
Write-Host "Version: $version"
Write-Host "Installer: $output"
Write-Host "Versioned installer: $versionedInstaller"
Write-Host "Versioned package: $versionedPackage"
Write-Host "Size: $($item.Length) bytes"
Write-Host "SHA256: $hash"