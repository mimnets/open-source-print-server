@echo off
rem Save the printsrv login for THIS Windows user, so printing never asks for a password.
rem For people who log in with a Microsoft account, Entra ID / PIN, or no Windows password.
rem Run it as the person (double-click). Do NOT use "Run as administrator".
setlocal
set SERVER=printsrv
set SERVER_IP=
rem Server name/IP from site.ini (in the ZIP downloaded from the dashboard)
if exist "%~dp0site.ini" (
  for /f "usebackq tokens=1,* delims== " %%a in ("%~dp0site.ini") do (
    if /i "%%a"=="server" set "SERVER=%%b"
    if /i "%%a"=="ip" set "SERVER_IP=%%b"
  )
)
echo.
echo Save your print login for %SERVER%
echo.
set /p PUSER=Your print username (e.g. jdoe):
if "%PUSER%"=="" (echo No username given. & pause & exit /b 1)
echo.
echo Now type your print password (it is not shown while typing).
cmdkey /add:%SERVER% /user:%SERVER%\%PUSER% /pass
if errorlevel 1 (echo FAILED to save the login. & pause & exit /b 1)
echo.
if not "%SERVER_IP%"=="" (
  echo Type the same password again for the IP address %SERVER_IP%:
  cmdkey /add:%SERVER_IP% /user:%SERVER%\%PUSER% /pass
)
echo.
rem Drop any old connection so Windows uses the saved login right away
net use \\%SERVER%\IPC$ /delete /y >nul 2>&1
net use \\%SERVER%\IPC$ /persistent:no <nul >nul 2>&1
if errorlevel 1 (
  echo WARNING: could not log in to %SERVER% - check the username/password and try again.
) else (
  echo SUCCESS - login saved. Printing to %SERVER% will not ask for a password.
  call :scandrive
)
echo.
pause
exit /b 0

:scandrive
rem Scan folder as drive S: (left alone if S: is used for something else)
net use S: 2>nul | find /i "\scan" >nul && (echo Scan folder: drive S: is ready. & exit /b 0)
if exist S:\ (echo Drive S: is used for something else - open \\%SERVER%\scan instead. & exit /b 0)
net use S: /delete /y >nul 2>&1
net use S: \\%SERVER%\scan /persistent:yes >nul 2>&1 && echo Scan folder: drive S: = \\%SERVER%\scan
exit /b 0
