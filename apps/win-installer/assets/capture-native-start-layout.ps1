param(
    [Parameter(Mandatory = $true)][string]$OutputPath,
    [int]$WaitMs = 1200
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class NativeStartLayoutProbe {
    public delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr lp);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr hwnd, StringBuilder sb, int max);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowW(string cls, string title);
    [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr hwnd, uint cmd);
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }

    public static IntPtr ShellTrayWindow() { return FindWindowW("Shell_TrayWnd", null); }
    public static uint WindowPid(IntPtr hwnd) { uint pid; GetWindowThreadProcessId(hwnd, out pid); return pid; }
    public static IntPtr FindVisibleWindowForPid(int pid) {
        IntPtr best = IntPtr.Zero; long bestArea = 0;
        EnumWindows((h, lp) => {
            if (!IsWindowVisible(h)) return true;
            uint wp; GetWindowThreadProcessId(h, out wp);
            if ((int)wp != pid) return true;
            RECT r; if (!GetWindowRect(h, out r)) return true;
            long area = (long)(r.Right - r.Left) * (r.Bottom - r.Top);
            if (area > bestArea) { bestArea = area; best = h; }
            return true;
        }, IntPtr.Zero);
        return best;
    }
}
'@

# Never overwrite an existing successful snapshot on skip/failure; report the
# reason on stdout so the installer can log it without clobbering user layout.
function Report([string]$line) {
    Write-Output $line
}

try {
    $tray = [NativeStartLayoutProbe]::ShellTrayWindow()
    if ($tray -eq [IntPtr]::Zero) { Report 'SKIP=no_shell_tray'; exit 0 }
    $trayPid = [NativeStartLayoutProbe]::WindowPid($tray)
    $trayProc = Get-Process -Id $trayPid -ErrorAction SilentlyContinue
    if (-not $trayProc -or $trayProc.ProcessName -ne 'explorer') {
        Report ("SKIP=shell_tray_owner_is_" + $(if ($trayProc) { $trayProc.ProcessName } else { 'unknown' }))
        exit 0
    }
    $desktopSession = $trayProc.SessionId
    $startProc = Get-Process -Name StartMenuExperienceHost -ErrorAction SilentlyContinue | Where-Object { $_.SessionId -eq $desktopSession } | Select-Object -First 1
    if (-not $startProc) {
        Report 'SKIP=no_start_menu_host_process'
        exit 0
    }
    $hwnd = [NativeStartLayoutProbe]::FindVisibleWindowForPid($startProc.Id)
    if ($hwnd -eq [IntPtr]::Zero) {
        # Never synthesize Win/Esc here: the installer must not pop open the
        # native Start menu or steal keyboard focus while upgrading. Capture
        # only when the user already has the native Start menu open; otherwise
        # let win-start fall back to its native default pinned layout.
        Report 'SKIP=start_not_open'
        exit 0
    }
    $win = [System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
    if (-not $win) { Report 'ERROR=uia_from_handle_failed'; exit 2 }
    $buttons = $null
    for ($attempt = 0; $attempt -lt 12; $attempt++) {
        $buttons = $win.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
        $pinnedTop = $null; $recommendedTop = $null; $candidateCount = 0
        foreach ($el in $buttons) {
            try {
                $name = [string]$el.Current.Name
                $ct = [string]$el.Current.ControlType.ProgrammaticName
                $rect = $el.Current.BoundingRectangle
                if ($rect.IsEmpty) { continue }
                if ($ct -eq 'ControlType.Text' -and ($name -in @([string][char]0x5DF2 + [char]0x56FA + [char]0x5B9A, 'Pinned'))) {
                    if ($null -eq $pinnedTop -or $rect.Top -lt $pinnedTop) { $pinnedTop = $rect.Top }
                }
                if ($ct -eq 'ControlType.Text' -and ($name -in @([string][char]0x63A8 + [char]0x8350 + [char]0x7684 + [char]0x9879 + [char]0x76EE, 'Recommended'))) {
                    if ($null -eq $recommendedTop -or $rect.Top -lt $recommendedTop) { $recommendedTop = $rect.Top }
                }
                if ($ct -eq 'ControlType.Button') { $candidateCount++ }
            } catch {}
        }
        if ($null -ne $pinnedTop -and $candidateCount -gt 0) { break }
        Start-Sleep -Milliseconds 150
    }
    if ($null -eq $pinnedTop) { Report 'ERROR=pinned_header_not_found'; exit 2 }
    $items = New-Object System.Collections.Generic.List[object]
    foreach ($el in $buttons) {
        try {
            if ($el.Current.ControlType.ProgrammaticName -ne 'ControlType.Button') { continue }
            $rect = $el.Current.BoundingRectangle
            if ($rect.IsEmpty -or $rect.Top -lt ($pinnedTop - 2)) { continue }
            if ($null -ne $recommendedTop -and $rect.Top -ge ($recommendedTop - 2)) { continue }
            if ($el.Current.IsOffscreen) { continue }
            $name = ([string]$el.Current.Name).Trim()
            if (-not $name) { continue }
            $items.Add([pscustomobject]@{ Left = [double]$rect.Left; Top = [double]$rect.Top; W = [double]$rect.Width; H = [double]$rect.Height; Name = $name })
        } catch {}
    }
    if ($items.Count -eq 0) { Report 'ERROR=no_pinned_buttons'; exit 2 }
    $sortedTop = $items | Sort-Object Top, Left
    $rows = New-Object System.Collections.Generic.List[object]
    $current = New-Object System.Collections.Generic.List[object]
    $rowTop = $null
    foreach ($it in $sortedTop) {
        if ($null -eq $rowTop -or ($it.Top - $rowTop) -le 20.0) {
            if ($null -eq $rowTop) { $rowTop = $it.Top }
            $current.Add($it)
        } else {
            $rows.Add(($current | Sort-Object Left))
            $current = New-Object System.Collections.Generic.List[object]
            $current.Add($it); $rowTop = $it.Top
        }
    }
    if ($current.Count -gt 0) { $rows.Add(($current | Sort-Object Left)) }
    $sb = New-Object System.Text.StringBuilder
    [void]$sb.AppendLine('# win-shell native start layout snapshot v1')
    foreach ($row in $rows) {
        foreach ($it in $row) {
            $clean = ($it.Name -replace "[`r`n|]", ' ')
            [void]$sb.AppendLine(("rect|{0}|{1}|{2}|{3}|{4}" -f [int]$it.Left, [int]$it.Top, [int]$it.W, [int]$it.H, $clean))
        }
    }
    $dir = Split-Path -Parent $OutputPath
    if ($dir -and -not (Test-Path -LiteralPath $dir)) { New-Item -ItemType Directory -Force -Path $dir | Out-Null }
    $tempPath = $OutputPath + '.tmp'
    [System.IO.File]::WriteAllText($tempPath, $sb.ToString(), (New-Object System.Text.UTF8Encoding($false)))
    Move-Item -LiteralPath $tempPath -Destination $OutputPath -Force
    Report 'CAPTURED=ok'
    exit 0
} catch {
    Report ("ERROR=" + ($_.Exception.Message -replace "[`r`n]+", ' '))
    exit 2
}