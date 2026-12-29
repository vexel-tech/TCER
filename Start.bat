@echo off
setlocal EnableExtensions
chcp 65001 >nul
cd /d "%~dp0"
title TCER Desktop

if exist "%USERPROFILE%\.cargo\bin\cargo.exe" set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"

where cargo >nul 2>&1
if errorlevel 1 goto :no_cargo

set "PNPM_CMD="
where pnpm >nul 2>&1
if not errorlevel 1 set "PNPM_CMD=pnpm"
if defined PNPM_CMD goto :build_web

where corepack >nul 2>&1
if not errorlevel 1 set "PNPM_CMD=corepack pnpm"

:build_web
if not defined PNPM_CMD goto :skip_web
if exist "%~dp0node_modules" goto :run_web_build
echo [TCER] Installing frontend dependencies...
call %PNPM_CMD% install --frozen-lockfile
if errorlevel 1 goto :fail

:run_web_build
echo [TCER] Building desktop frontend...
call %PNPM_CMD% --filter @tcer/desktop build
if errorlevel 1 goto :fail
goto :launch_app

:skip_web
echo [TCER] Warning: pnpm/corepack not found, skipping frontend rebuild.

:launch_app
echo [TCER] Building TCER desktop...
cargo build -p tcer-desktop
if errorlevel 1 goto :fail

echo [TCER] Launching TCER...
start "" "%~dp0target\debug\tcer.exe"
goto :done

:no_cargo
echo.
echo [TCER] Rust/Cargo not found at %USERPROFILE%\.cargo\bin\cargo.exe
echo [TCER] Install via: winget install Rustlang.Rustup  or  https://rustup.rs/
echo.
pause
exit /b 1

:fail
echo.
echo [TCER] Build or launch failed. See errors above.
pause
exit /b 1

:done
endlocal
exit /b 0
