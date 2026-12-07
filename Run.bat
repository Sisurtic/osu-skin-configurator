@echo off
setlocal
cd /d "%~dp0"
rem Always build first so the launched exe is never a stale build
rem (incremental, fast when nothing changed), then start the fresh debug build.
cd src-tauri
cargo build
if errorlevel 1 (
    echo.
    echo Build FAILED. See the errors above.
    pause
    exit /b 1
)
start "" "target\debug\osu-skin-configurator.exe"
