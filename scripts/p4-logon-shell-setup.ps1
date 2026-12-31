#requires -Version 5.1
<#
.SYNOPSIS
  准备一次“真实登录 Shell”验证（HKCU Policies\System\Shell 注销/重登级）。

.DESCRIPTION
  写入 HKCU\Software\Microsoft\Windows\CurrentVersion\Policies\System\Shell（Custom User
  Interface 策略，见 Microsoft Learn ADMX_WinLogon/CustomShell）并注册当前用户登录触发的
  计划任务 WinShellRsLogonVerify。该策略键 ACL 仅 Administrators 可写，因此脚本会自动
  请求 UAC 提权（同一用户 HKCU 不变）。

  重新登录后，计划任务（Highest）会自动：
    1) 记录 win-shell 是否作为登录 Shell 启动并截屏；
    2) 恢复原 HKCU Shell 状态（含原 System 键是否存在；原不存在则删除空键）；
    3) 结束 win-shell 并启动 %WINDIR%\explorer.exe；
    4) 截屏并验证 Shell_TrayWnd，写 target\p4-real-logon.log（PASS/FAIL），删除计划任务。
  如果登录后没有自动恢复，可按 Ctrl+Shift+Esc 打开任务管理器 → 运行新任务：
    powershell -NoProfile -ExecutionPolicy Bypass -File "<repo>\scripts\p4-logon-shell-setup.ps1" -RestoreOnly

.PARAMETER RestoreOnly
  只按备份恢复 HKCU Shell / 空键并删除验证计划任务，不设置登录 Shell（同样自动提权）。
#>
param(
    [switch]$RestoreOnly
)
$ErrorActionPreference = 'Stop'

function Test-IsAdmin {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

if (-not (Test-IsAdmin)) {
    Write-Host 'HKCU Policies\System 仅管理员可写，正在请求 UAC 提权（请在 UAC 对话框选择“是”）…'
    $hostExe = (Get-Process -Id $PID).Path
    $argList = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"")
    if ($RestoreOnly) { $argList += '-RestoreOnly' }
    try {
        $proc = Start-Process -FilePath $hostExe -ArgumentList $argList -Verb RunAs -PassThru
        if ($proc) { $proc.WaitForExit() }
        exit $proc.ExitCode
    } catch {
        Write-Host "未获得管理员权限：$($_.Exception.Message)。未做任何修改。"
        exit 1
    }
}

$repoRoot = Split-Path -Parent $PSScriptRoot
$hostExe = Join-Path $repoRoot 'target\debug\win-shell.exe'
# The logon task runs elevated, so its script and inputs must live in an
# admin-owned directory the normal user cannot write to.
$secureRoot = Join-Path $env:ProgramData 'WinShell-RS'
$secureDir = Join-Path $secureRoot 'p4-logon-verify'
$backupFile = Join-Path $secureDir 'policies-shell-backup.txt'
$repoFile = Join-Path $secureDir 'p4-logon-repo.txt'
$taskName = 'WinShellRsLogonVerify'
$regKeyPath = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Policies\System'
$verifySrc = Join-Path $PSScriptRoot 'p4-logon-shell-verify.ps1'
$verifyDst = Join-Path $secureDir 'p4-logon-shell-verify.ps1'

function Test-Reparse([string]$Path) {
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
    return $item -and (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0)
}

function Test-TrustedOwner([string]$Path) {
    $owner = (Get-Acl -LiteralPath $Path).GetOwner([Security.Principal.SecurityIdentifier]).Value
    return ($owner -eq 'S-1-5-18') -or ($owner -eq 'S-1-5-32-544')
}

function Initialize-SecureDir {
    if ((Test-Path -LiteralPath $secureRoot) -and ((Test-Reparse $secureRoot) -or -not (Test-Path -LiteralPath $secureRoot -PathType Container) -or -not (Test-TrustedOwner $secureRoot))) {
        throw "目录 $secureRoot 已存在但不是管理员拥有的普通目录，拒绝在其中写入以管理员运行的计划任务脚本。未做任何修改。"
    }
    if (-not (Test-Path -LiteralPath $secureRoot)) {
        New-Item -ItemType Directory -Path $secureRoot | Out-Null
        & icacls.exe $secureRoot /setowner '*S-1-5-32-544' | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "无法设置 $secureRoot 的所有者。未做任何修改。" }
    }
    if ((Test-Path -LiteralPath $secureDir) -and ((Test-Reparse $secureDir) -or -not (Test-Path -LiteralPath $secureDir -PathType Container))) {
        throw "目录 $secureDir 不是普通目录，拒绝写入。未做任何修改。"
    }
    New-Item -ItemType Directory -Path $secureDir -Force | Out-Null
    $userSid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    foreach ($dir in @($secureRoot, $secureDir)) {
        & icacls.exe $dir /setowner '*S-1-5-32-544' | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "无法设置 $dir 的所有者。未做任何修改。" }
        & icacls.exe $dir /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' "*$($userSid):(OI)(CI)RX" | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "无法锁定 $dir 的访问权限。未做任何修改。" }
    }
}

function Remove-SecureDir {
    if (Test-Path -LiteralPath $secureDir) {
        if ((Test-Reparse $secureDir) -or -not (Test-TrustedOwner $secureDir)) {
            Write-Host "警告：$secureDir 不是管理员拥有的普通目录，未自动删除，请手动检查。"
        } else {
            Remove-Item -LiteralPath $secureDir -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
}

function Remove-EmptyPolicyKey {
    if (-not (Test-Path -LiteralPath $regKeyPath)) { return }
    $key = Get-Item -LiteralPath $regKeyPath -ErrorAction SilentlyContinue
    $subs = @(Get-ChildItem -LiteralPath $regKeyPath -ErrorAction SilentlyContinue)
    if ($key -and ($key.Property.Count -eq 0) -and ($subs.Count -eq 0)) {
        Remove-Item -LiteralPath $regKeyPath -Force -ErrorAction SilentlyContinue
    }
}

function Restore-PreviousState {
    if (Test-Path -LiteralPath $backupFile) {
        $bak = (Get-Content -LiteralPath $backupFile -Raw) | ConvertFrom-Json
        $keyPresent = $true
        if ($bak.PSObject.Properties.Name -contains 'key_present') { $keyPresent = [bool]$bak.key_present }
        if (-not $keyPresent) {
            Remove-ItemProperty -LiteralPath $regKeyPath -Name 'Shell' -ErrorAction SilentlyContinue
            Remove-EmptyPolicyKey
            Write-Host '已恢复原状态：HKCU Policies\System\Shell 未设置且 System 键不存在'
        } elseif ($bak.present) {
            if (-not (Test-Path -LiteralPath $regKeyPath)) { New-Item -Path $regKeyPath -Force | Out-Null }
            Set-ItemProperty -LiteralPath $regKeyPath -Name 'Shell' -Value ([string]$bak.value) -Type String
            Write-Host "已恢复 HKCU Shell = $($bak.value)"
        } else {
            Remove-ItemProperty -LiteralPath $regKeyPath -Name 'Shell' -ErrorAction SilentlyContinue
            Write-Host '已恢复原状态：HKCU Shell 未设置（保留原 System 键）'
        }
        Remove-Item -LiteralPath $backupFile -Force -ErrorAction SilentlyContinue
    } else {
        Write-Host '未找到备份文件；未改动注册表。'
    }
    $task = Get-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue
    if ($task) {
        Unregister-ScheduledTask -TaskName $taskName -Confirm:$false -ErrorAction SilentlyContinue
        Write-Host "已删除计划任务 $taskName"
    }
    Remove-SecureDir
}

if ($RestoreOnly) {
    Restore-PreviousState
    exit 0
}

if (-not (Test-Path -LiteralPath $hostExe)) {
    throw "未找到 $hostExe；请先构建 win-shell（scripts\cargo.ps1 build -p win-shell）。未做任何修改。"
}
if (-not (Test-Path -LiteralPath $verifySrc)) {
    throw "未找到 $verifySrc；未做任何修改。"
}
if (Test-Path -LiteralPath $backupFile) {
    Write-Host '检测到上次未清理的备份文件；请先运行本脚本加 -RestoreOnly 撤销后再重试。未做任何修改。'
    exit 1
}
Initialize-SecureDir

# 保存原始 HKCU Shell 状态（含 System 键是否存在，便于完全恢复）.
$keyPresent = Test-Path -LiteralPath $regKeyPath
$item = Get-ItemProperty -LiteralPath $regKeyPath -Name 'Shell' -ErrorAction SilentlyContinue
$bak = [ordered]@{
    key_present = [bool]$keyPresent
    present     = [bool]($null -ne $item)
    value       = if ($item) { [string]$item.Shell } else { '' }
}
[System.IO.File]::WriteAllText($backupFile, ($bak | ConvertTo-Json -Compress), [System.Text.UTF8Encoding]::new($false))
Write-Host "已备份原始 HKCU Shell 状态：$($bak | ConvertTo-Json -Compress)"
Copy-Item -LiteralPath $verifySrc -Destination $verifyDst -Force
[System.IO.File]::WriteAllText($repoFile, $repoRoot, [System.Text.UTF8Encoding]::new($false))

$task = Get-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue
if ($task) { Unregister-ScheduledTask -TaskName $taskName -Confirm:$false }

$action = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument "-NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File `"$verifyDst`""
$trigger = New-ScheduledTaskTrigger -AtLogOn -User "$env:USERDOMAIN\$env:USERNAME"
$trigger.Delay = 'PT3S'
$principal = New-ScheduledTaskPrincipal -UserId "$env:USERDOMAIN\$env:USERNAME" -LogonType Interactive -RunLevel Highest
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Minutes 5)
Register-ScheduledTask -TaskName $taskName -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Description 'win-shell-rs P4 real logon shell verification (auto-restores explorer)' -Force | Out-Null

try {
    if (-not (Test-Path -LiteralPath $regKeyPath)) { New-Item -Path $regKeyPath -Force | Out-Null }
    Set-ItemProperty -LiteralPath $regKeyPath -Name 'Shell' -Value $hostExe -Type String
    $actual = (Get-ItemProperty -LiteralPath $regKeyPath -Name 'Shell' -ErrorAction Stop).Shell
    if ($actual -ne $hostExe) { throw "写入校验失败：实际值为 '$actual'" }
} catch {
    Write-Host "设置 HKCU Shell 失败：$($_.Exception.Message)；正在回滚…"
    Restore-PreviousState
    exit 1
}

Write-Host "已配置真实登录 Shell 验证：HKCU Policies\System\Shell = $hostExe"
Write-Host "计划任务 $taskName（登录后 3 秒、Highest）将自动采集证据、恢复注册表并启动 explorer.exe。"
Write-Host '完成后请注销并重新登录一次；返回后查看 target\p4-real-logon.log。'
Write-Host '撤销配置（不注销）：pwsh -ExecutionPolicy Bypass -File scripts\p4-logon-shell-setup.ps1 -RestoreOnly'