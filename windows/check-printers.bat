@echo off
rem Check whether this PC is set up for printsrv. Double-click it (no administrator needed).
rem Changes nothing; if something is missing it offers to run setup-printers.bat.
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0check-printers.ps1" %*
echo.
pause
