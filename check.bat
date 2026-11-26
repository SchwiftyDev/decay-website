@echo off
setlocal
call "%~dp0scripts\env.bat"
if errorlevel 1 exit /b 1
cd /d "%SITE_ROOT%"

cargo fmt --all -- --check
if errorlevel 1 goto fail

python scripts/audit_css.py
if errorlevel 1 goto fail

REM Row L7's local half: the CI workflow must be pinned and must run this file. A workflow nobody
REM checks drifts from the gate in one commit and fails on the runner instead of here.
python scripts/ci_contract.py
if errorlevel 1 goto fail

cargo check --workspace --all-targets
if errorlevel 1 goto fail

cargo clippy --workspace --all-targets -- -D warnings
if errorlevel 1 goto fail

REM The suite was green (318 tests, 0 failed, 60 s) long before this line existed; a gate that never ran it
REM could not notice the day it stopped being green. Tests come after clippy so a style failure fails fast.
cargo test --workspace
if errorlevel 1 goto fail

echo.
echo All checks passed.
endlocal & exit /b 0

:fail
echo.
echo Check failed with exit code %ERRORLEVEL%.
set "DECAY_EXIT=%ERRORLEVEL%"
endlocal & exit /b %DECAY_EXIT%
