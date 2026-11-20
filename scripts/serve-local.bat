@echo off
setlocal
call "%~dp0env.bat"
if errorlevel 1 exit /b 1
cd /d "%SITE_ROOT%"

echo.
echo Decay website: http://127.0.0.1:8080
echo Admin:         http://127.0.0.1:9000
echo Press Ctrl+C to stop.
echo.

cargo run -p decay-web -- serve
set "DECAY_EXIT=%ERRORLEVEL%"
echo.
echo Server stopped with exit code %DECAY_EXIT%.
endlocal & exit /b %DECAY_EXIT%
