@echo off
rem Upload a printer driver installed on this PC to printsrv (for "Add printer" on the dashboard).
rem Double-click it. Needs a print-admin account on printsrv, not Windows administrator.
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0upload-driver.ps1" %*
echo.
pause
