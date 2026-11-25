@echo off
setlocal
call "%~dp0scripts\env.bat"
if errorlevel 1 exit /b 1
cd /d "%SITE_ROOT%"

cargo fmt --all -- --check
if errorlevel 1 goto fail

python scripts/audit_css.py
if errorlevel 1 goto fail

cargo check --workspace --all-targets
if errorlevel 1 goto fail

cargo clippy --workspace --all-targets -- -D warnings
if errorlevel 1 goto fail

echo.
echo All checks passed.
endlocal & exit /b 0

:fail
echo.
echo Check failed with exit code %ERRORLEVEL%.
set "DECAY_EXIT=%ERRORLEVEL%"
endlocal & exit /b %DECAY_EXIT%
