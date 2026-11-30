@echo off
setlocal

set "SITE_ROOT=%~dp0.."
REM Toolchains live under E:\DevTools\toolchains on this machine. The old
REM E:\SystemJunctions\DevTools tree no longer exists, so the fallbacks name the
REM real locations instead of a junction that is gone.
if not defined RUSTUP_HOME set "RUSTUP_HOME=E:\DevTools\toolchains\rustup"
if not defined CARGO_HOME set "CARGO_HOME=E:\DevTools\toolchains\cargo"

set "DECAY_GNU_BIN=%RUSTUP_HOME%\toolchains\stable-x86_64-pc-windows-gnu\bin"
set "DECAY_MINGW_BIN=E:\DevTools\toolchains\mingw64\bin"

if exist "%DECAY_GNU_BIN%\cargo.exe" set "PATH=%DECAY_GNU_BIN%;%PATH%"
if exist "%DECAY_MINGW_BIN%\gcc.exe" set "PATH=%DECAY_MINGW_BIN%;%PATH%"
if exist "%CARGO_HOME%\bin" set "PATH=%CARGO_HOME%\bin;%PATH%"

endlocal & set "SITE_ROOT=%SITE_ROOT%" & set "RUSTUP_HOME=%RUSTUP_HOME%" & set "CARGO_HOME=%CARGO_HOME%" & set "PATH=%PATH%"
