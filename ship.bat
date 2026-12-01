@echo off
REM ---------------------------------------------------------------------------
REM Ship the Decay website.
REM
REM   ship.bat           build the origin, restart it, publish the static tree
REM   ship.bat origin    build and restart the origin only
REM   ship.bat static    rebuild and publish the static tree only
REM   ship.bat status    report what is live, change nothing
REM
REM The origin is the Windows service `decayorigin`, registered against
REM target\release\decay-origin.exe, which the running process holds open;
REM Windows refuses to remove it, so the build fails with "failed to remove
REM file ... Access is denied" unless the service is stopped first. The previous
REM binary is copied to tmp\ship first: if the build fails, it is put back and
REM the service is started again, so a broken commit never leaves the dynamic
REM pages down. `target\debug\decay-web.exe` is a different program (the console
REM binary) and is never what answers 127.0.0.1:8080 in production.
REM
REM The static tree is published through scripts\deploy_pages.sh, which runs the
REM zero-spend gate and the page contract before uploading. Both halves are
REM verified by scripts\ship_status.py, which compares live bytes, not status
REM codes: a stale Pages deployment still answers 200.
REM
REM tmp\ship\result.txt says "running" until the batch finishes, then "ok" or
REM "failed". Wait on that file when the caller is not a console: the origin
REM inherits the caller's standard handles and outlives this batch, so waiting
REM on the batch's output can block until the origin stops, not until it ships.
REM
REM The restart is verified by **which image owns the port**, not by `/healthz` answering: a server started by
REM hand from another target directory still holds 127.0.0.1:8080 and still answers 200, so a build that never
REM bound would be reported as shipped while the old code served every request. So the port decides - whatever
REM its image is called, it is stopped first, and after the start the listening pid's own path must be this
REM binary or the ship fails.
REM
REM Exit codes: 0 shipped and verified, 1 a step failed, 2 bad usage.
REM ---------------------------------------------------------------------------
setlocal EnableExtensions EnableDelayedExpansion
call "%~dp0scripts\env.bat"
if errorlevel 1 exit /b 1
cd /d "%SITE_ROOT%"

set "SHIP=%SITE_ROOT%\tmp\ship"
if not exist "%SHIP%" mkdir "%SHIP%"
set "EXE=%SITE_ROOT%\target\release\decay-origin.exe"
REM Resolved, because the port check compares this string with the path the SCM recorded: `scripts\..\target` and
REM `target` are the same file and not the same text, and a check that fails on spelling teaches nothing.
for %%e in ("%EXE%") do set "EXE=%%~fe"
set "PREVIOUS=%SHIP%\previous.exe"
set "DATA_BAT=%SITE_ROOT%\..\data\data.bat"
REM Not named `ORIGIN_EXE`: `data.bat` reads a variable of that name to choose the binary its migrate step runs, and
REM a child batch inherits this environment. Sharing the name pointed its `migrate` at the service host, which has no
REM subcommand and refuses with a usage line.
set "WHAT=%~1"
if not defined WHAT set "WHAT=all"
>"%SHIP%\result.txt" echo running

if /I "%WHAT%"=="all"    goto :all
if /I "%WHAT%"=="origin" goto :origin
if /I "%WHAT%"=="static" goto :static
if /I "%WHAT%"=="status" goto :status
echo   usage: ship.bat [all^|origin^|static^|status]
>"%SHIP%\result.txt" echo failed
exit /b 2

:all
call :ship_origin
if errorlevel 1 goto :failed
call :ship_static
if errorlevel 1 goto :failed
goto :report

:origin
call :ship_origin
if errorlevel 1 goto :failed
goto :report

:static
call :ship_static
if errorlevel 1 goto :failed
goto :report

:status
echo.
python scripts\ship_status.py all
set "CODE=%ERRORLEVEL%"
if "%CODE%"=="0" goto :status_ok
>"%SHIP%\result.txt" echo failed
exit /b %CODE%
:status_ok
>"%SHIP%\result.txt" echo ok
exit /b 0

:report
echo.
python scripts\ship_status.py %WHAT%
if errorlevel 1 goto :report_failed
>"%SHIP%\result.txt" echo ok
echo.
echo   shipped.
exit /b 0

:report_failed
>"%SHIP%\result.txt" echo failed
echo.
echo   shipped, but the live check did not pass - see the lines above.
exit /b 1

:failed
>"%SHIP%\result.txt" echo failed
echo.
echo   ship failed; the origin was left as it was.
exit /b 1

REM ---------------------------------------------------------------------------
REM Origin
REM ---------------------------------------------------------------------------
:ship_origin
echo.
echo   [origin] building
if exist "%PREVIOUS%" del /q "%PREVIOUS%" >nul 2>&1
if exist "%EXE%" copy /y "%EXE%" "%PREVIOUS%" >nul
if not exist "%EXE%" (
  echo   [origin] no binary yet, building from scratch
  set "PREVIOUS="
)
call :stop_origin
if errorlevel 1 exit /b 1

REM Both binaries, because migrations are applied by `decay-web.exe migrate` (that is what `data.bat start` runs) while the
REM service runs `decay-origin.exe`. Building only the service left the migrator a migration behind, and a deploy whose
REM schema is older than its code fails at the first query that needs the new column.
cargo build -p decay-origin-service -p decay-web --release > "%SHIP%\build.log" 2>&1
if errorlevel 1 (
  echo   [origin] build failed:
  type "%SHIP%\build.log"
  if defined PREVIOUS if exist "%PREVIOUS%" (
    echo   [origin] putting the previous binary back
    copy /y "%PREVIOUS%" "%EXE%" >nul
    call :start_origin
    call :wait_origin
  )
  exit /b 1
)

call :start_origin
if errorlevel 1 exit /b 1
call :wait_origin
if errorlevel 1 exit /b 1
if exist "%PREVIOUS%" del /q "%PREVIOUS%" >nul 2>&1
echo   [origin] running the new binary
exit /b 0

:stop_origin
call :listening_pid
if not defined PORT_PID (
  echo   [origin] not running
  exit /b 0
)
echo   [origin] stopping the service (pid !PORT_PID!)
sc stop decayorigin >nul 2>&1
call :pause 2
call :listening_pid
if defined PORT_PID (
  echo   [origin] pid !PORT_PID! is not the service; stopping it directly
  taskkill /PID !PORT_PID! /F >nul 2>&1
)
set "TRIES=0"
:stop_origin_wait
call :listening_pid
if not defined PORT_PID (
  echo   [origin] stopped
  exit /b 0
)
set /a TRIES+=1
if !TRIES! GEQ 15 (
  echo   [origin] pid !PORT_PID! still holds 127.0.0.1:8080 after 15s, not building over it
  exit /b 1
)
call :pause 1
goto :stop_origin_wait

REM The pid listening on the origin port, whatever its image is called.
:listening_pid
set "PORT_PID="
for /f "tokens=5" %%p in ('netstat -ano ^| findstr /C:"127.0.0.1:8080" ^| findstr /C:"LISTENING"') do if not defined PORT_PID set "PORT_PID=%%p"
exit /b 0

REM That pid's image, as a full path, so "the port answers" can be told apart from "this binary answers".
:port_owner
set "PORT_OWNER="
if not defined PORT_PID exit /b 0
for /f "delims=" %%o in ('powershell -NoProfile -Command "try { (Get-Process -Id %PORT_PID% -ErrorAction Stop).Path } catch { '' }" 2^>nul') do set "PORT_OWNER=%%o"
exit /b 0

:start_origin
sc query decayorigin >nul 2>&1
if errorlevel 1 (
  echo   [origin] the service decayorigin is not registered, so there is nothing to start
  exit /b 1
)
sc start decayorigin >nul 2>&1
call "%DATA_BAT%" start
if errorlevel 1 (
  echo   [origin] data.bat start failed
  exit /b 1
)
exit /b 0

:wait_origin
set "TRIES=0"
set "CODE="
:wait_origin_wait
REM `/healthz`, not `/home`: the home page is dynamic now, so the origin refuses an unsigned request to it by design
REM and would report a healthy process as a failed one during its own readiness probe.
for /f %%c in ('curl -s -o nul --max-time 4 -H "Host: d8.ie" -w "%%{http_code}" http://127.0.0.1:8080/healthz') do set "CODE=%%c"
if "!CODE!"=="200" (
  call :listening_pid
  call :port_owner
  if /I "!PORT_OWNER!"=="%EXE%" (
    echo   [origin] answering on 127.0.0.1:8080 as !PORT_PID!
    exit /b 0
  )
  echo   [origin] 127.0.0.1:8080 is answered by "!PORT_OWNER!", not %EXE%
  echo   [origin] that is another build of the origin; stop it and ship again
  exit /b 1
)
set /a TRIES+=1
if !TRIES! GEQ 30 (
  echo   [origin] no answer after 30s - see ..\data\logs\origin.log
  exit /b 1
)
call :pause 1
goto :wait_origin_wait

REM ---------------------------------------------------------------------------
REM Static tree
REM ---------------------------------------------------------------------------
:ship_static
echo.
echo   [static] the edge tree is checked in; no generator runs here
echo   [static] publishing through the zero-spend gate
set "BASH="
for %%b in (bash.exe) do if not defined BASH set "BASH=%%~$PATH:b"
if not defined BASH if exist "%ProgramFiles%\Git\bin\bash.exe" set "BASH=%ProgramFiles%\Git\bin\bash.exe"
if not defined BASH if exist "%LOCALAPPDATA%\Programs\Git\bin\bash.exe" set "BASH=%LOCALAPPDATA%\Programs\Git\bin\bash.exe"
if not defined BASH (
  echo   [static] bash not found; scripts\deploy_pages.sh is the publishing path
  exit /b 1
)
"%BASH%" scripts/deploy_pages.sh > "%SHIP%\deploy.log" 2>&1
if errorlevel 1 (
  echo   [static] publish failed:
  type "%SHIP%\deploy.log"
  exit /b 1
)
type "%SHIP%\deploy.log"
echo   [static] published
exit /b 0

:pause
"%SystemRoot%\System32\timeout.exe" /t %~1 /nobreak >nul 2>&1
exit /b 0
