@echo off
setlocal
cd /d "%~dp0"
echo Pulling latest changes for this repo...
git pull --ff-only
if errorlevel 1 (
    echo.
    echo Pull FAILED. If you have uncommitted local changes or local commits, tell Koishi in chat.
) else (
    echo.
    echo Pull OK. You are up to date.
)
echo.
pause
