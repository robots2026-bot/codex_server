@echo off
setlocal
powershell -ExecutionPolicy Bypass -File "%~dp0scripts\start.ps1" -Port 3025
