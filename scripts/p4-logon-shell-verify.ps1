#requires -Version 5.1
# 由计划任务 WinShellRsLogonVerify（AtLogOn + 3s + Highest）在用户登录后运行：
# 记录 win-shell 是否作为登录 Shell 启动、截屏、完整恢复 HKCU Policies\System 状态、
# 结束宿主、启动 explorer.exe、验证 Shell_TrayWnd 并写 target\p4-real-logon.log。
$ErrorActionPreference = 'Continue'
$secureDir = Join-Path $env:ProgramData 'WinShell-RS\p4-logon-verify'
$backupFile = Join-Path $secureDir 'policies-shell-backup.txt'
$repoFile = Join-Path $secureDir 'p4-logon-repo.txt'
$repoRoot = if (Test-Path -LiteralPath $repoFile) { (Get-Content -LiteralPath $repoFile -Raw).Trim() } else { '' }
if (-not $repoRoot) { $repoRoot = Split-Path -Parent $PSScriptRoot }
$targetDir = Join-Path $repoRoot 'target'
New-Item -ItemType Directory -Path $targetDir -Force | Out-Null
$log = Join-Path $targetDir 'p4-real-logon.log'
$regKeyPath = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Policies\System'
$hostExe = Join-Path $repoRoot 'target\debug\win-shell.exe'

function Log([string]$line) {
    $stamp = Get-Date -Format 'yyyy-MM-dd HH:mm:ss.fff'
    "$stamp $line" | Add-Content -LiteralPath $log -Encoding UTF8
}

function Test-Elevated {
    try {
        $id = [Security.Principal.WindowsIdentity]::GetCurrent()
        $p = New-Object Security.Principal.WindowsPrincipal($id)
        return $p.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    } catch { return $false }
}

function Get-PolicyShell {
    try {
        return (Get-ItemProperty -LiteralPath $regKeyPath -Name 'Shell' -ErrorAction Stop).Shell
    } catch { return $null }
}

Log "verify_start user=$env:USERNAME session=$env:SESSIONNAME elevated=$(Test-Elevated) powershell=$($PSVersionTable.PSVersion)"
$seen = $false
$hostPids = @()
for ($i = 0; $i -lt 30; $i++) {
    $procs = @(Get-Process -Name 'win-shell' -ErrorAction SilentlyContinue)
    if ($procs.Count -gt 0) {
        $seen = $true
        $hostPids = @($procs | Select-Object -ExpandProperty Id)
        break
    }
    Start-Sleep -Milliseconds 500
}
Log "host_seen=$seen pids=$($hostPids -join ',')"
Start-Sleep -Seconds 3

try {
    Add-Type -AssemblyName System.Windows.Forms
    Add-Type -AssemblyName System.Drawing
    $bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bmp = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
    $shot = Join-Path $targetDir 'p4-logon-shell-screen.png'
    $bmp.Save($shot, [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
    Log "screenshot=$shot"
} catch {
    Log "screenshot_error=$($_.Exception.Message)"
}

$current = Get-PolicyShell
Log "policy_shell_at_logon=$current"

$restored = $false
try {
    if (Test-Path -LiteralPath $backupFile) {
        $bak = (Get-Content -LiteralPath $backupFile -Raw) | ConvertFrom-Json
        $keyPresent = $true
        if ($bak.PSObject.Properties.Name -contains 'key_present') { $keyPresent = [bool]$bak.key_present }
        if (-not $keyPresent) {
            Remove-ItemProperty -LiteralPath $regKeyPath -Name 'Shell' -ErrorAction SilentlyContinue
            if (Test-Path -LiteralPath $regKeyPath) {
                $key = Get-Item -LiteralPath $regKeyPath -ErrorAction SilentlyContinue
                $subs = @(Get-ChildItem -LiteralPath $regKeyPath -ErrorAction SilentlyContinue)
                if ($key -and ($key.Property.Count -eq 0) -and ($subs.Count -eq 0)) {
                    Remove-Item -LiteralPath $regKeyPath -Force -ErrorAction SilentlyContinue
                }
            }
            $restored = (-not (Test-Path -LiteralPath $regKeyPath)) -and ($null -eq (Get-PolicyShell))
            Log "registry_restored=absent key_exists=$(Test-Path -LiteralPath $regKeyPath)"
        } elseif ($bak.present) {
            if (-not (Test-Path -LiteralPath $regKeyPath)) { New-Item -Path $regKeyPath -Force | Out-Null }
            Set-ItemProperty -LiteralPath $regKeyPath -Name 'Shell' -Value ([string]$bak.value) -Type String
            $restored = ((Get-PolicyShell) -eq ([string]$bak.value))
            Log "registry_restored=original value=$($bak.value) actual=$(Get-PolicyShell)"
        } else {
            Remove-ItemProperty -LiteralPath $regKeyPath -Name 'Shell' -ErrorAction SilentlyContinue
            $restored = ($null -eq (Get-PolicyShell))
            Log "registry_restored=absent_keep_key shell=$(Get-PolicyShell)"
        }
        Remove-Item -LiteralPath $backupFile -Force -ErrorAction SilentlyContinue
    } else {
        Remove-ItemProperty -LiteralPath $regKeyPath -Name 'Shell' -ErrorAction SilentlyContinue
        $restored = ($null -eq (Get-PolicyShell))
        Log 'registry_restored=no_backup_force_absent'
    }
} catch {
    Log "registry_restore_error=$($_.Exception.Message)"
}

$stopped = 0
foreach ($proc in @(Get-Process -Name 'win-shell' -ErrorAction SilentlyContinue)) {
    try {
        $path = $proc.Path
        if ($path -and ([IO.Path]::GetFullPath($path) -ieq [IO.Path]::GetFullPath($hostExe))) {
            Stop-Process -Id $proc.Id -Force -ErrorAction Stop
            $stopped++
        }
    } catch {
        Log "stop_host_error pid=$($proc.Id) $($_.Exception.Message)"
    }
}
Log "host_stopped=$stopped"

try {
    Start-Process -FilePath (Join-Path $env:WINDIR 'explorer.exe')
    Log 'explorer_start_requested=true'
} catch {
    Log "explorer_start_error=$($_.Exception.Message)"
}
Start-Sleep -Seconds 8

$shellReady = $false
try {
    if (-not ('P4LogonNative' -as [type])) {
        Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class P4LogonNative {
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern IntPtr FindWindow(string lpClassName, string lpWindowName);
}
'@
    }
    $shellReady = ([P4LogonNative]::FindWindow('Shell_TrayWnd', $null) -ne [IntPtr]::Zero)
} catch {
    Log "shell_check_error=$($_.Exception.Message)"
}
$explorerRunning = @(Get-Process -Name 'explorer' -ErrorAction SilentlyContinue).Count
Log "shell_tray=$shellReady explorer_processes=$explorerRunning"

try {
    $bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bmp = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
    $shot2 = Join-Path $targetDir 'p4-logon-shell-restored.png'
    $bmp.Save($shot2, [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
    Log "screenshot_restored=$shot2"
} catch {
    Log "screenshot_restored_error=$($_.Exception.Message)"
}

if ($seen -and $restored -and $shellReady) {
    Log 'P4_REAL_LOGON_RESULT=PASS'
} else {
    Log "P4_REAL_LOGON_RESULT=FAIL seen=$seen restored=$restored shell=$shellReady"
}

try {
    Unregister-ScheduledTask -TaskName 'WinShellRsLogonVerify' -Confirm:$false -ErrorAction SilentlyContinue
    Log 'scheduled_task_removed=true'
} catch {
    Log "scheduled_task_remove_error=$($_.Exception.Message)"
}
try {
    Remove-Item -LiteralPath $secureDir -Recurse -Force -ErrorAction SilentlyContinue
} catch {
    Log "secure_dir_remove_error=$($_.Exception.Message)"
}
Log 'verify_end'