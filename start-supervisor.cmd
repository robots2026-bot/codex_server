@echo off
setlocal
if "%~1"=="" (
  powershell -ExecutionPolicy Bypass -File "%~dp0scripts\start-supervisor.ps1" -Background -KillExisting
) else (
  powershell -ExecutionPolicy Bypass -File "%~dp0scripts\start-supervisor.ps1" %*
)
