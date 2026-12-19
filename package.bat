@echo off
rem Builds the self-contained Windows download: dist\dynamics-lab-<version>-windows-x64.zip
setlocal
cd /d "%~dp0"
if exist "local-env.bat" call "local-env.bat"
if not defined CARGO_HOME set "CARGO_HOME=%USERPROFILE%\.cargo"
rem A separate target folder leaves the everyday build (and a running copy of it) alone.
set "CARGO_TARGET_DIR=%~dp0dist\build"
rem Static C runtime: no Visual C++ redistributable needed. The remaps keep local paths out of the exe.
set "RUSTFLAGS=-C target-feature=+crt-static --remap-path-prefix=%CARGO_HOME%=cargo --remap-path-prefix=%CD%=dynamics-lab"
cargo build --release --locked
if errorlevel 1 exit /b 1
powershell -NoProfile -ExecutionPolicy Bypass -File package.ps1
exit /b %errorlevel%
