@echo off
cd /d "%~dp0"
if not exist "target\release\ym-rs.exe" (
    call build.bat
    if errorlevel 1 exit /b 1
)
start "" "%~dp0target\release\ym-rs.exe"
