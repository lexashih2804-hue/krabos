@echo off
title KrabFlash Rust Launcher
net session >nul 2>&1
if %errorLevel% neq 0 (
    powershell -NoProfile -Command "Start-Process -FilePath '%~f0' -Verb RunAs"
    exit /b
)
start "" "%~dp0target\release\krabflash-pro-v2.exe"
