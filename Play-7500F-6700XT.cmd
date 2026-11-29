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
echo   GTA VI - VIctory-AMD Tuned (Ryzen 5 7500F + RX 6700 XT 12GB + 32GB RAM)
echo   In-game: F8 / Middle Click = Mouse Camera   ^|   F1 = Settings Menu
echo ==========================================================================
echo.
echo   1. GUNLUK OYUN (ONERILEN - Ayna Fix + 512MB Shadow Pool + PC Kontroller + Sessiz Log)
echo      (En akici mod: ENHANCED=0, 12GB VRAM headroom, RUST_LOG=warn)
echo.
echo   2. LOGLU TEST: Mod 1 + Detayli FPS / Stutter Telemetrisi
echo      (Yeni GitHub EXE'yi indirince takilma/FPS olcumu icin bunu 1 kez calistir)
echo.
echo   3. ENHANCED BARRIERS TEST: Mod 2 + ENHANCED_BARRIERS=1
echo      (Yeni EXE'deki legal_state yamasinin Enhanced Barriers ile test edilmesi)
echo.
echo   4. CPU TEST: Mod 2 + THIN=1 (4 thread arka plan list cevirisi)
echo.
echo   Q. Cikis
echo.
choice /c 1234Q /n /m "Secim (1-4 veya Q): "
if errorlevel 5 goto :end
if errorlevel 4 (set "PICK=4") else if errorlevel 3 (set "PICK=3") else if errorlevel 2 (set "PICK=2") else (set "PICK=1")

:run
echo.
%PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Mode %PICK%
echo.
pause
:end
