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
echo   In-game: F8 / Middle Click = Mouse Camera   ^|   F1 = Settings Menu (FG Toggle)
echo ==========================================================================
echo.
echo   1. DAILY PLAY + AMD FSR 3.1.6 FRAME GEN (2x SMOOTH - RECOMMENDED)
echo      (Native FSR 3.1.6 Frame Gen ON + HUD-less UI + THIN=1/4t + Quiet Log)
echo.
echo   2. DAILY PLAY - PURE NATIVE (FRAME GEN OFF - LOWEST LATENCY)
echo      (12GB VRAM Safe + THIN=1/4t + Quiet Log, Frame Gen OFF)
echo.
echo   3. DIAGNOSTIC + FRAME GEN (Mode 1 + Detailed FPS/Stutter Telemetry Log)
echo.
echo   4. DIAGNOSTIC - PURE NATIVE (Mode 2 + Detailed FPS/Stutter Telemetry Log)
echo.
echo   5. SYNC RECORDING FALLBACK (THIN=0, Frame Gen OFF, Verbose Log)
echo.
echo   Q. Quit
echo.
choice /c 12345Q /n /m "Select option (1-5 or Q): "
if errorlevel 6 goto :end
if errorlevel 5 (set "PICK=5") else if errorlevel 4 (set "PICK=4") else if errorlevel 3 (set "PICK=3") else if errorlevel 2 (set "PICK=2") else (set "PICK=1")

:run
echo.
%PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Mode %PICK%
echo.
pause
:end
