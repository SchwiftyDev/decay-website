@echo off
setlocal
call "%~dp0scripts\env.bat"
cd /d "%SITE_ROOT%"
cargo test -p decay-web -- templates:: 2>&1
endlocal
