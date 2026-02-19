@echo off
setlocal
powershell -ExecutionPolicy Bypass -File "%~dp0scripts\start-supervisor.ps1" -SupervisorPort 3911 -TargetPort 3011
