#requires -Version 5.1
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [Parameter(Mandatory = $true)]
    [ValidateScript({ Test-Path -LiteralPath $_ -PathType Leaf })]
    [string]$IsoPath,

    [string]$VmName = 'win-shell-rs-baseline',
    [string]$VmRoot = 'C:\ProgramData\Microsoft\Windows\Hyper-V\win-shell-rs',
    [long]$MemoryBytes = 8GB,
    [int]$ProcessorCount = 4,
    [long]$DiskSizeBytes = 80GB
)

# Phase 0 基线 VM 模板脚本（需在已安装 Hyper-V 的管理员 PowerShell 中运行）。
# 当前机器没有 Windows 安装镜像，因此只提供可复现的模板定义，未实际创建 VM/快照。
$ErrorActionPreference = 'Stop'
Import-Module Hyper-V -ErrorAction Stop
$principal = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw '需要管理员权限（Hyper-V 管理）；未做任何修改。'
}
if (Get-VM -Name $VmName -ErrorAction SilentlyContinue) {
    throw "已存在同名虚拟机 $VmName；未做任何修改。"
}
$switch = Get-VMSwitch | Where-Object { $_.SwitchType -in @('External', 'Internal') } | Select-Object -First 1
if (-not $switch) {
    throw '未找到可用的 Hyper-V 虚拟交换机；未做任何修改。'
}
$iso = (Resolve-Path -LiteralPath $IsoPath).Path
if ($PSCmdlet.ShouldProcess($VmName, "创建基线 VM（ISO: $iso）与 clean-base 快照")) {
    New-Item -ItemType Directory -Path $VmRoot -Force | Out-Null
    $vhdPath = Join-Path $VmRoot "$VmName.vhdx"
    New-VM -Name $VmName -Generation 2 -MemoryStartupBytes $MemoryBytes -SwitchName $switch.Name -NewVHDPath $vhdPath -NewVHDSizeBytes $DiskSizeBytes | Out-Null
    Set-VM -Name $VmName -ProcessorCount $ProcessorCount -DynamicMemory -MemoryMinimumBytes 4GB -MemoryMaximumBytes 12GB
    Set-VMFirmware -VmName $VmName -EnableSecureBoot On -SecureBootTemplate 'MicrosoftWindows'
    Add-VMDvdDrive -VmName $VmName -Path $iso
    $dvd = Get-VMDvdDrive -VmName $VmName
    Set-VMFirmware -VmName $VmName -FirstBootDevice $dvd
    Checkpoint-VM -Name $VmName -SnapshotName 'clean-base'
    Get-VM -Name $VmName | Select-Object Name,State,Generation,ProcessorCount,MemoryStartup
    Get-VMSnapshot -VMName $VmName | Select-Object Name,SnapshotType,CreationTime
}