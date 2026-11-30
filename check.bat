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

REM R-DEGRADE's drill. The Worker's own tests build their own map, so they prove the branch and not the artifact: this
REM renders the capture `scripts\publish_site.py` uploads and asks for the six paths with the origin stopped. It needs
REM Node because the Worker is JavaScript - a missing Node is a printed SKIP, never a pass.
set "NODE_MISSING="
where node >nul 2>&1
if errorlevel 1 set "NODE_MISSING=1"
if defined NODE_MISSING (
    echo SKIP worker drill: node is not on PATH, so the edge tests did not run
) else (
    cargo run -q -p decay-web -- render --market empty --out "%SITE_ROOT%\tmp\degrade-capture"
    if errorlevel 1 goto fail
    set "DECAY_CAPTURE=%SITE_ROOT%\tmp\degrade-capture"
    pushd "%SITE_ROOT%\deploy\cloudflare\worker"
    node --test test\index.test.js
    if errorlevel 1 goto fail
    node --test test\degrade.drill.test.js
    if errorlevel 1 goto fail
    popd
    REM The monitor's five verdicts: up, a 502 from the tunnel, a thrown fetch, a stale dump and no dump. It is the
    REM only thing that can notice the origin is gone, so its arithmetic is checked here rather than found later.
    pushd "%SITE_ROOT%\deploy\cloudflare\watch"
    node --test test\index.test.js
    if errorlevel 1 goto fail
    REM And the status half: the three-failures/two-successes fold, readiness, `/run`, and the page the object renders.
    node --test test\status.test.js
    if errorlevel 1 goto fail
    popd
)

echo.
echo All checks passed.
endlocal & exit /b 0

:fail
echo.
echo Check failed with exit code %ERRORLEVEL%.
set "DECAY_EXIT=%ERRORLEVEL%"
endlocal & exit /b %DECAY_EXIT%
