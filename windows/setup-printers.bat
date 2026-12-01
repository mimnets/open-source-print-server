@echo off
rem Connect this PC to the printsrv printers. Right-click > Run as administrator.
rem Options are passed to setup-printers.ps1, e.g.:  setup-printers.bat -User jdoe -Pass "secret"
net session >nul 2>&1
if errorlevel 1 (
  echo.
  echo Please right-click setup-printers.bat and choose "Run as administrator".
  echo.
  pause
  exit /b 1
)
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0setup-printers.ps1" %*
set RC=%ERRORLEVEL%
echo.
pause
exit /b %RC%
