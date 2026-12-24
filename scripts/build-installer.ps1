# Builds all WinShell-RS components, stages them as installer payload and builds
# the single-file component-selecting installer: dist\WinShell-Installer.exe
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$cargo = Join-Path $PSScriptRoot 'cargo.ps1'

Write-Host '[1/3] Building release component executables...'
& $cargo build --release -p win-files -p win-taskmgr -p win-start -p win-island -p win-shell-host -p win-shell-install -p win-shell-launcher -p win-shell-watchdog -p win-taskmgr-install
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host '[2/3] Staging installer payload...'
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
    'win-taskmgr-install.exe'
)
foreach ($name in $exeFiles) {
    $src = Join-Path $root "target\release\$name"
    if (-not (Test-Path -LiteralPath $src -PathType Leaf)) { throw "Missing release executable: $src" }
    Copy-Item -LiteralPath $src -Destination (Join-Path $payload $name) -Force
}
foreach ($name in 'restore-shell.ps1', 'restore-shell.cmd', 'restore-taskmgr.ps1', 'restore-taskmgr.cmd') {
    $src = Join-Path $root "scripts\$name"
    if (-not (Test-Path -LiteralPath $src -PathType Leaf)) { throw "Missing restore script: $src" }
    Copy-Item -LiteralPath $src -Destination (Join-Path $payload $name) -Force
}

Write-Host '[3/3] Building embedded-payload installer...'
$env:WINSHELL_INSTALLER_PAYLOAD = $payload
try {
    & $cargo build --release -p win-installer
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Remove-Item Env:WINSHELL_INSTALLER_PAYLOAD -ErrorAction SilentlyContinue
}

$dist = Join-Path $root 'dist'
New-Item -ItemType Directory -Force -Path $dist | Out-Null
$output = Join-Path $dist 'WinShell-Installer.exe'
Copy-Item -LiteralPath (Join-Path $root 'target\release\win-installer.exe') -Destination $output -Force
$item = Get-Item -LiteralPath $output
$hash = (Get-FileHash -LiteralPath $output -Algorithm SHA256).Hash
Write-Host "Installer: $output"
Write-Host "Size: $($item.Length) bytes"
Write-Host "SHA256: $hash"