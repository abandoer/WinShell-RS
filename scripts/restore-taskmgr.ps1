# 一键恢复：移除当前用户的任务管理器接管（App Paths\taskmgr.exe → win-taskmgr-launcher.exe），
# 还原原设置并清理旧版全机 IFEO（如有）。
# 用法（普通方式双击 restore-taskmgr.cmd 即可）：
#   pwsh -ExecutionPolicy Bypass -File scripts\restore-taskmgr.ps1
# 参数：
#   -NoElevate  当前不是管理员时不弹 UAC，直接执行并展示结果（用于自测）
#   -Launch     恢复后立即启动系统 taskmgr.exe
param(
    [switch]$NoElevate,
    [switch]$Launch
)
$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot

function Test-IsAdmin {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

if (-not (Test-IsAdmin) -and -not $NoElevate) {
    Write-Host '需要管理员权限以恢复任务管理器设置并清理旧版全机 IFEO（如有），正在请求提升（请在 UAC 对话框选择“是”）…'
    $hostExe = (Get-Process -Id $PID).Path
    $argList = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"")
    if ($Launch) { $argList += '-Launch' }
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
        Write-Host '请右键 restore-taskmgr.cmd →“以管理员身份运行”，或稍后重试。'
        exit 1
    }
}

# 优先使用 release 构建，其次 debug 构建，再退回源码目录里 cargo 编译。
$candidates = @(
    (Join-Path $PSScriptRoot 'win-taskmgr-install.exe'),
    (Join-Path $repoRoot 'target\release\win-taskmgr-install.exe'),
    (Join-Path $repoRoot 'target\debug\win-taskmgr-install.exe')
)
$installer = $candidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if (-not $installer) {
    Write-Host '未找到 win-taskmgr-install.exe，尝试编译…'
    $cargoScript = Join-Path $repoRoot 'scripts\cargo.ps1'
    if (Test-Path -LiteralPath $cargoScript) {
        & $cargoScript build -p win-taskmgr-install --release
        $installer = Join-Path $repoRoot 'target\release\win-taskmgr-install.exe'
    }
}
if (-not $installer -or -not (Test-Path -LiteralPath $installer)) {
    Write-Host '无法定位 win-taskmgr-install.exe；请先在项目根目录运行 scripts\cargo.ps1 build -p win-taskmgr-install。'
    exit 1
}

Write-Host "使用恢复工具：$installer"
& $installer uninstall
$code = $LASTEXITCODE
if ($code -ne 0) {
    Write-Host "恢复失败（退出码 $code）。请确认以管理员身份运行后重试。"
    exit $code
}
Write-Host '已恢复系统原版任务管理器（按用户 App Paths 已清除/还原，旧版 IFEO 已清理，备份文件已移除）。'
if ($Launch) {
    $systemTaskmgr = Join-Path $env:SystemRoot 'System32\taskmgr.exe'
    if (-not (Test-Path -LiteralPath $systemTaskmgr)) {
        Write-Host "未找到系统任务管理器：$systemTaskmgr"
        exit 1
    }
    Start-Process -FilePath $systemTaskmgr
}
exit 0