# 一键恢复：还原整壳设置（文件夹路由、当前用户 Shell、explorer 命令行路由）。
# 用法：
#   pwsh -ExecutionPolicy Bypass -File scripts\restore-shell.ps1
#   pwsh -ExecutionPolicy Bypass -File scripts\restore-shell.ps1 -DryRun
#   pwsh -ExecutionPolicy Bypass -File scripts\restore-shell.ps1 -Apply      # 真实生产恢复（会请求管理员权限）
#   pwsh -ExecutionPolicy Bypass -File scripts\restore-shell.ps1 -DrillRoot p4-drill -Backup C:\temp\b.bak
# 说明：
#   - 默认不带 -Apply 且不带 -DrillRoot 时只展示恢复计划（等价 -DryRun），不会修改注册表。
#   - -Apply 走真实生产恢复（需要管理员权限，旧版备份可能包含 HKLM 项，非管理员时会自动请求 UAC 提权）。
#   - 演练模式（-DrillRoot）会真实恢复隔离在 HKCU\Software\win-shell-rs-drill\<id> 下的注册表值。
param(
    [switch]$DryRun,
    [switch]$Apply,
    [string]$DrillRoot = '',
    [string]$Backup = '',
    [string]$ExeDir = '',
    [switch]$NoElevate
)
$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot

function Test-IsAdmin {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

if ($Apply -and $DrillRoot) {
    Write-Host '-Apply 不能与 -DrillRoot 同时使用。'
    exit 2
}
$realApply = $Apply -and (-not $DryRun)
# Drill mode writes only the isolated HKCU drill container, so it executes
# directly without elevation unless -DryRun was explicitly requested.
$drillApply = (-not $realApply) -and [bool]$DrillRoot -and (-not $DryRun)
$planOnly = (-not $realApply) -and (-not $drillApply)
if ($realApply -and (-not (Test-IsAdmin)) -and (-not $NoElevate)) {
    Write-Host '真实整壳恢复需要管理员权限，正在请求提升（请在 UAC 对话框选择“是”）…'
    $hostExe = (Get-Process -Id $PID).Path
    $argList = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"", '-Apply')
    if ($Backup) { $argList += @('-Backup', "`"$Backup`"") }
    if ($ExeDir) { $argList += @('-ExeDir', "`"$ExeDir`"") }
    try {
        $proc = Start-Process -FilePath $hostExe -ArgumentList $argList -Verb RunAs -PassThru
        if (-not $proc) {
            Write-Host '未能启动提升后的恢复进程。'
            exit 1
        }
        $proc.WaitForExit()
        exit $proc.ExitCode
    } catch {
        Write-Host "未获得管理员权限：$($_.Exception.Message)"
        exit 1
    }
}

$candidates = @(
    (Join-Path $PSScriptRoot 'win-shell-install.exe'),
    (Join-Path $repoRoot 'target\release\win-shell-install.exe'),
    (Join-Path $repoRoot 'target\debug\win-shell-install.exe')
)
$installer = $candidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if (-not $installer) {
    Write-Host '未找到 win-shell-install.exe，尝试编译…'
    $cargoScript = Join-Path $repoRoot 'scripts\cargo.ps1'
    if (Test-Path -LiteralPath $cargoScript) {
        & $cargoScript build -p win-shell-install
        $installer = Join-Path $repoRoot 'target\debug\win-shell-install.exe'
    }
}
if (-not $installer -or -not (Test-Path -LiteralPath $installer)) {
    Write-Host '无法定位 win-shell-install.exe；请先在项目根目录运行 scripts\cargo.ps1 build -p win-shell-install。'
    exit 1
}

Write-Host "使用恢复工具：$installer"
$argsList = @('uninstall')
if ($realApply) {
    $argsList += '--confirm-production'
} elseif ($planOnly) {
    $argsList += '--dry-run'
}
if ($DrillRoot) { $argsList += @('--drill-root', $DrillRoot) }
if ($Backup) { $argsList += @('--backup', $Backup) }
if ($ExeDir) { $argsList += @('--exe-dir', $ExeDir) }
& $installer @argsList
$code = $LASTEXITCODE
if ($code -ne 0) {
    Write-Host "恢复失败（退出码 $code）。"
    exit $code
}
if ($realApply) {
    Write-Host '真实整壳恢复完成（原值已还原，备份文件已移除）。'
} elseif ($drillApply) {
    Write-Host '演练模式恢复完成（隔离注册表键已还原，备份文件已移除）。'
} else {
    Write-Host '当前为只读计划模式：未修改任何系统设置；如需真实恢复请加 -Apply。'
}
exit 0