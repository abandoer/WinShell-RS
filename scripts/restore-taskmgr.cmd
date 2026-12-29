@echo off
rem One-click restore: removes the per-user taskmgr.exe App Paths takeover (taskmgr.exe + Ctrl+Shift+Esc) and any legacy WinShell IFEO value.
rem Double-click this file; approve the UAC prompt when asked.
setlocal
set "SCRIPT=%~dp0restore-taskmgr.ps1"
where pwsh >nul 2>nul
if %errorlevel%==0 (
    pwsh -NoProfile -ExecutionPolicy Bypass -File "%SCRIPT%" %*
) else (
    powershell -NoProfile -ExecutionPolicy Bypass -File "%SCRIPT%" %*
)
set "CODE=%errorlevel%"
if not "%CODE%"=="0" (
    echo.
    echo Restore failed with exit code %CODE%.
    pause
)
exit /b %CODE%