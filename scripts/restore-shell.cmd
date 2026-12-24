@echo off
rem One-click restore entry for win-shell-rs shell integration.
rem Default is a read-only plan; pass -Apply for real restore (requests UAC),
rem or -DrillRoot <id> for the isolated drill restore.
pwsh -NoProfile -ExecutionPolicy Bypass -File "%~dp0restore-shell.ps1" %*
if errorlevel 1 pause