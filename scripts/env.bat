@echo off
setlocal

set "SITE_ROOT=%~dp0.."

REM Toolchains live under E:\DevTools\toolchains on this machine. Another machine - the CI runner, a
REM colleague's checkout - has its own toolchain or none, and pointing RUSTUP_HOME at a path that is not
REM there makes rustup fail before the gate starts: "could not create home directory:
REM 'E:\DevTools\toolchains\rustup': The system cannot find the path specified." That is a property of this
REM machine written into a shared file, so the local tree is used only when it is actually present, and the
REM ambient toolchain otherwise. A caller that already set either variable keeps its own value.
if not defined RUSTUP_HOME if exist "E:\DevTools\toolchains\rustup" set "RUSTUP_HOME=E:\DevTools\toolchains\rustup"
if not defined CARGO_HOME if exist "E:\DevTools\toolchains\cargo" set "CARGO_HOME=E:\DevTools\toolchains\cargo"

set "DECAY_GNU_BIN="
if defined RUSTUP_HOME set "DECAY_GNU_BIN=%RUSTUP_HOME%\toolchains\stable-x86_64-pc-windows-gnu\bin"
set "DECAY_MINGW_BIN="
if exist "E:\DevTools\toolchains\mingw64\bin\gcc.exe" set "DECAY_MINGW_BIN=E:\DevTools\toolchains\mingw64\bin"

if defined DECAY_GNU_BIN if exist "%DECAY_GNU_BIN%\cargo.exe" set "PATH=%DECAY_GNU_BIN%;%PATH%"
if defined DECAY_MINGW_BIN set "PATH=%DECAY_MINGW_BIN%;%PATH%"
if defined CARGO_HOME if exist "%CARGO_HOME%\bin" set "PATH=%CARGO_HOME%\bin;%PATH%"

endlocal & set "SITE_ROOT=%SITE_ROOT%" & set "RUSTUP_HOME=%RUSTUP_HOME%" & set "CARGO_HOME=%CARGO_HOME%" & set "PATH=%PATH%"
