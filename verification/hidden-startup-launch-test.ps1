param(
    [Parameter(Mandatory = $true)][string]$LogPath,
    [string]$HostExe = '',
    [string]$FixtureExe = ''
)
$ErrorActionPreference = 'Stop'
if ([string]::IsNullOrWhiteSpace($HostExe)) {
    $envHost = [Environment]::GetEnvironmentVariable('WINSHELL_STARTUP_HOST_EXE')
    if ([string]::IsNullOrWhiteSpace($envHost)) {
        $HostExe = Join-Path (Split-Path -Parent $PSScriptRoot) 'target\debug\win-shell-host.exe'
    } else {
        $HostExe = $envHost
    }
}
if ([string]::IsNullOrWhiteSpace($FixtureExe)) {
    $FixtureExe = Join-Path $PSScriptRoot 'guid-tray-fixture.exe'
}
if (-not (Test-Path -LiteralPath $HostExe)) { throw "HostExe not found: $HostExe" }
if (-not (Test-Path -LiteralPath $FixtureExe)) { throw "FixtureExe not found: $FixtureExe" }

function Log([string]$message) {
    Add-Content -LiteralPath $LogPath -Value $message -Encoding UTF8
}

$outDir = Split-Path -Parent $LogPath
$enabledLog = Join-Path $outDir 'startup-fixture-enabled.log'
$disabledLog = Join-Path $outDir 'startup-fixture-disabled.log'
$startupLog = Join-Path $outDir 'host-startup.log'
$trayLog = Join-Path $outDir 'host-tray.log'
$desktopLog = Join-Path $outDir 'host-desktop.log'
Remove-Item -LiteralPath $enabledLog, $disabledLog, $startupLog, $trayLog, $desktopLog -ErrorAction SilentlyContinue

$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$approvedKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run'
$enabledName = 'WinShellStartupProbeEnabled'
$disabledName = 'WinShellStartupProbeDisabled'
$hadApprovedKey = Test-Path -LiteralPath $approvedKey
if (-not (Test-Path -LiteralPath $runKey)) { New-Item -Path $runKey -Force | Out-Null }
if (-not $hadApprovedKey) { New-Item -Path $approvedKey -Force | Out-Null }

$enabledCmd = "`"$FixtureExe`" `"$enabledLog`""
$disabledCmd = "`"$FixtureExe`" `"$disabledLog`""
$enabledBytes = New-Object byte[] 12
$enabledBytes[0] = 2
$disabledBytes = New-Object byte[] 12
$disabledBytes[0] = 3

Set-ItemProperty -Path $runKey -Name $enabledName -Value $enabledCmd
Set-ItemProperty -Path $runKey -Name $disabledName -Value $disabledCmd
Set-ItemProperty -Path $approvedKey -Name $enabledName -Value $enabledBytes -Type Binary
Set-ItemProperty -Path $approvedKey -Name $disabledName -Value $disabledBytes -Type Binary

$hostProc = $null
$fixturePid = 0
$result = $false
try {
    $env:WIN_SHELL_NO_WATCHDOG = '1'
    $env:WIN_SHELL_SURFACE = 'solid'
    $env:WIN_SHELL_HOST_MUTEX = "Local\WinShellRS.Host.VerifyStartup.$PID"
    $env:WIN_SHELL_STARTUP_LOG = $startupLog
    $env:WIN_SHELL_FORCE_STARTUP_APPS = '1'
    $env:WIN_SHELL_STARTUP_ONLY = 'WinShellStartupProbe'
    $env:WIN_SHELL_TRAY_LOG = $trayLog
    $env:WIN_SHELL_DESKTOP_LOG = $desktopLog
    $hostProc = Start-Process -FilePath $HostExe -ArgumentList '--dry-run-open' -PassThru
    Log "HOST_PID=$($hostProc.Id)"

    $deadline = (Get-Date).AddSeconds(25)
    while ((Get-Date) -lt $deadline) {
        if ((Test-Path -LiteralPath $enabledLog) -and (Test-Path -LiteralPath $startupLog)) {
            if (Select-String -LiteralPath $startupLog -Pattern 'done entries=' -Quiet -ErrorAction SilentlyContinue) { break }
        }
        Start-Sleep -Milliseconds 200
    }
    Start-Sleep -Milliseconds 800

    $startupText = if (Test-Path -LiteralPath $startupLog) { Get-Content -LiteralPath $startupLog -Raw -ErrorAction SilentlyContinue } else { '' }
    $enabledText = if (Test-Path -LiteralPath $enabledLog) { Get-Content -LiteralPath $enabledLog -Raw -ErrorAction SilentlyContinue } else { '' }
    $disabledExists = Test-Path -LiteralPath $disabledLog
    if ($enabledText -match 'FIXTURE_START pid=(\d+)') { $fixturePid = [int]$Matches[1] }

    $enabledLine = $startupText -match 'name="WinShellStartupProbeEnabled".*status=launched'
    $disabledLine = $startupText -match 'name="WinShellStartupProbeDisabled".*status=skipped-disabled'
    $fixtureStarted = $enabledText -match 'FIXTURE_START'
    $trayRegistered = $enabledText -match 'NIM_ADD=True'
    Log "STARTUP_LOG_PRESENT=$(Test-Path -LiteralPath $startupLog)"
    if (Test-Path -LiteralPath $startupLog) {
        Get-Content -LiteralPath $startupLog -ErrorAction SilentlyContinue | ForEach-Object { Log "STARTUP_LOG $_" }
    }
    Log "ENABLED_LAUNCHED=$enabledLine"
    Log "DISABLED_SKIPPED=$disabledLine"
    Log "FIXTURE_STARTED=$fixtureStarted"
    Log "FIXTURE_TRAY_REGISTERED=$trayRegistered"
    Log "DISABLED_FIXTURE_NOT_LAUNCHED=$(-not $disabledExists)"
    Log "FIXTURE_PID=$fixturePid"
    $result = $enabledLine -and $disabledLine -and $fixtureStarted -and $trayRegistered -and (-not $disabledExists)
    Log "RESULT_STARTUP_LOGIN_LAUNCH=$result"
} finally {
    if ($fixturePid -gt 0) {
        Stop-Process -Id $fixturePid -Force -ErrorAction SilentlyContinue
    }
    if ($null -ne $hostProc -and -not $hostProc.HasExited) {
        Stop-Process -Id $hostProc.Id -Force -ErrorAction SilentlyContinue
    }
    # Child fixture inherits the hidden desktop; make sure no orphan probe stays alive.
    Get-Process -Name 'guid-tray-fixture' -ErrorAction SilentlyContinue | ForEach-Object {
        try { if ($_.StartTime -gt (Get-Date).AddMinutes(-5)) { Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue } } catch { }
    }
    Remove-ItemProperty -Path $runKey -Name $enabledName -ErrorAction SilentlyContinue
    Remove-ItemProperty -Path $runKey -Name $disabledName -ErrorAction SilentlyContinue
    Remove-ItemProperty -Path $approvedKey -Name $enabledName -ErrorAction SilentlyContinue
    Remove-ItemProperty -Path $approvedKey -Name $disabledName -ErrorAction SilentlyContinue
    if (-not $hadApprovedKey) {
        Remove-Item -Path $approvedKey -Force -ErrorAction SilentlyContinue
    }
}
if (-not $result) { exit 1 }