@echo off
rem Remove an old or broken printsrv setup on this PC and set it up fresh.
rem Right-click > Run as administrator. Same as: setup-printers.bat -Reset
net session >/dev/null 2>&1
if errorlevel 1 (
  echo.
  echo Please right-click reset-printers.bat and choose "Run as administrator".
  echo.
  pause
  exit /b 1
)
call "%~dp0setup-printers.bat" -Reset %*
