@echo off
REM The browser drill: starts its own development origin against the fixture database, seeds what
REM the signed-in lanes need, runs keyboard, axe, perf, visual and layout over both page sets, then
REM stops the origin and cleans the fixture. It needs a built `target\debug\decay-web.exe` and the
REM fixture PostgreSQL listening on 127.0.0.1:55434; it says so plainly when either is missing.
REM
REM   browser.bat             verify
REM   browser.bat --record    re-record the visual baselines
REM   browser.bat --keep-origin
setlocal
cd /d "%~dp0"
python scripts\browser_drill.py %*
exit /b %ERRORLEVEL%
