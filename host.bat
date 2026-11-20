@echo off
setlocal
echo Starting Decay on http://127.0.0.1:8080
start "Decay website" cmd /k ""%~dp0scripts\serve-local.bat""
endlocal
