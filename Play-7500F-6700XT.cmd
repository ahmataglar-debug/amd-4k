@echo off
rem Tuned GTA VI Launcher for Ryzen 5 7500F (6c/12t) + RX 6700 XT (12 GB) + 32 GB RAM
setlocal
set "PS1=%~dp0scripts\play-7500f-6700xt.ps1"
set "PSH=powershell"
where pwsh >nul 2>nul && set "PSH=pwsh"

if not exist "%PS1%" (
  echo Not found: %PS1%
  pause
  exit /b 1
)

set "PICK=%~1"
if not "%PICK%"=="" goto :run

:menu
cls
echo ==========================================================================
echo   GTA VI - VIctory-AMD 12GB Tuned (6-Core Ryzen + 12GB Radeon / RX 6700 XT)
echo   In-game: F8 / Middle Click = Mouse Camera   ^|   F1 = Settings Menu
echo ==========================================================================
echo.
echo   1. DAILY PLAY (RECOMMENDED - 12GB VRAM Safe + THIN=1 Async Recording + Quiet Log)
echo      (Smoothest mode: THIN=1/4t, ENHANCED_BARRIERS=0, PC Mouse/KB, RUST_LOG=warn)
echo.
echo   2. DIAGNOSTIC PLAY: Mode 1 + Detailed FPS / Stutter Telemetry Log
echo      (Run once after updating victory.exe to capture FPS/stutter metrics)
echo.
echo   3. ENHANCED BARRIERS TEST: Mode 2 + ENHANCED_BARRIERS=1
echo      (Tests Enhanced Barriers with legal_state fixes; verbose log)
echo.
echo   4. SYNC RECORDING FALLBACK: Mode 2 + THIN=0 (synchronous list recording)
echo.
echo   Q. Quit
echo.
choice /c 1234Q /n /m "Select option (1-4 or Q): "
if errorlevel 5 goto :end
if errorlevel 4 (set "PICK=4") else if errorlevel 3 (set "PICK=3") else if errorlevel 2 (set "PICK=2") else (set "PICK=1")

:run
echo.
%PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Mode %PICK%
echo.
pause
:end
