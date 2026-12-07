@echo off
setlocal
cd /d "%~dp0"
rem Always build first so the launched exe is never a stale build
rem (incremental, fast when nothing changed), then start the fresh build.
rem
rem The "release-fast" profile is the round-3 performance fix: GPUI's
rem debug build shapes text and paints roughly an order of magnitude
rem slower, and the round-2 "very laggy" report was a debug build.
rem release-fast = release optimisation with debug-assertions on,
rem which also sidesteps gpui's build-time fxc.exe shader compile
rem (it panics when fxc.exe is not found; with assertions on, gpui
rem compiles its shaders at runtime instead). The profile is defined
rem in the workspace Cargo.toml. Side effect: a console window
rem accompanies the app, like the debug builds had.
rem (A stock --release build works too if fxc.exe is installed via
rem the Windows SDK or GPUI_FXC_PATH points to it.)
cd apps\osc-gpui
cargo build --profile release-fast
if errorlevel 1 (
    echo.
    echo Build FAILED. See the errors above.
    pause
    exit /b 1
)
start "" "..\..\target\release-fast\osc-gpui.exe"
