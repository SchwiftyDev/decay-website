@echo off
setlocal
call "%~dp0scripts\env.bat"
if errorlevel 1 exit /b 1
cd /d "%SITE_ROOT%"

cargo build --workspace
set "DECAY_EXIT=%ERRORLEVEL%"
endlocal & exit /b %DECAY_EXIT%
