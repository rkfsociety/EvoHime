@echo off
rem Очистка логов и трейсов установленной EvoHime (двойной клик)
where pwsh >nul 2>nul
if errorlevel 1 (
    echo PowerShell 7 не найден. Установи его с https://aka.ms/pwsh
    pause
    exit /b 1
)
pwsh -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\clean-installer-logs.ps1"
pause
