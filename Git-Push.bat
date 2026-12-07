@echo off
setlocal
cd /d "%~dp0"
echo Checking repository status...
git status -sb
echo.

set "HAS_CHANGES="
for /f "delims=" %%i in ('git status --porcelain') do set "HAS_CHANGES=1"
if not defined HAS_CHANGES goto do_push

echo Uncommitted changes detected:
git status -s
echo.
set "COMMIT_MSG="
set /p "COMMIT_MSG=Enter commit message (leave empty to skip commit and only push): "
if not defined COMMIT_MSG (
    echo Skipped commit. Pushing existing commits only...
    echo.
    goto do_push
)

git add -A
if errorlevel 1 (
    echo.
    echo Stage FAILED.
    echo.
    pause
    exit /b 1
)
git commit -m "%COMMIT_MSG%"
if errorlevel 1 (
    echo.
    echo Commit FAILED.
    echo.
    pause
    exit /b 1
)
echo.

:do_push
echo Pushing commits to remote...
git push
if errorlevel 1 (
    echo.
    echo Push FAILED. Try running Git-Pull.bat first if remote has newer commits, or check network/auth.
) else (
    echo.
    echo Push OK. Remote is up to date.
)
echo.
pause
