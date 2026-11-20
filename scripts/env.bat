@echo off
setlocal

set "SITE_ROOT=%~dp0.."
if not defined RUSTUP_HOME if exist "E:\SystemJunctions\DevTools\rustup" set "RUSTUP_HOME=E:\SystemJunctions\DevTools\rustup"
if not defined CARGO_HOME if exist "E:\SystemJunctions\DevTools\cargo" set "CARGO_HOME=E:\SystemJunctions\DevTools\cargo"

set "DECAY_GNU_BIN=%RUSTUP_HOME%\toolchains\stable-x86_64-pc-windows-gnu\bin"
set "DECAY_MINGW_BIN=C:\Users\kenny\AppData\Local\Microsoft\WinGet\Packages\BrechtSanders.WinLibs.POSIX.UCRT_Microsoft.Winget.Source_8wekyb3d8bbwe\mingw64\bin"

if exist "%DECAY_GNU_BIN%\cargo.exe" set "PATH=%DECAY_GNU_BIN%;%PATH%"
if exist "%DECAY_MINGW_BIN%\gcc.exe" set "PATH=%DECAY_MINGW_BIN%;%PATH%"
if exist "%CARGO_HOME%\bin" set "PATH=%CARGO_HOME%\bin;%PATH%"

endlocal & set "SITE_ROOT=%SITE_ROOT%" & set "RUSTUP_HOME=%RUSTUP_HOME%" & set "CARGO_HOME=%CARGO_HOME%" & set "PATH=%PATH%"
