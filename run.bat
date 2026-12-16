@echo off
setlocal
cd /d "%~dp0"
if exist "local-env.bat" call "local-env.bat"
cargo run --release --locked -- %*
exit /b %errorlevel%
