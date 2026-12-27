@echo off
rem One-click restore entry for win-shell-rs shell integration.
rem Default is a read-only plan; pass -Apply for real restore (requests UAC),
rem or -DrillRoot <id> for the isolated drill restore.
setlocal
set "SCRIPT=%~dp0restore-shell.ps1"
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