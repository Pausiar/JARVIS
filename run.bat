@echo off
title J.A.R.V.I.S.
cd /d "%~dp0"

if exist "target\release\jarvis.exe" (
    start "" "target\release\jarvis.exe"
    exit /b 0
)
if exist "target\debug\jarvis.exe" (
    start "" "target\debug\jarvis.exe"
    exit /b 0
)

echo Compilando J.A.R.V.I.S. por primera vez (esto puede tardar unos minutos)...
cargo build --release
if errorlevel 1 (
    echo.
    echo La compilacion ha fallado. Revisa que Rust este instalado: https://rustup.rs
    pause
    exit /b 1
)
start "" "target\release\jarvis.exe"
