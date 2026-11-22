@echo off
setlocal
set "LYNE_BUILD_MODE=%~1"
if defined VCToolsInstallDir goto toolchain_ready
if defined LYNE_VCVARS64 goto explicit_toolchain
set "LYNE_VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
if not exist "%LYNE_VSWHERE%" (
  echo Run from a Visual Studio developer prompt or set LYNE_VCVARS64.
  exit /b 1
)
for /f "usebackq tokens=*" %%i in (`"%LYNE_VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "LYNE_VS=%%i"
if not defined LYNE_VS exit /b 1
call "%LYNE_VS%\VC\Auxiliary\Build\vcvars64.bat" >nul
if not "%errorlevel%"=="0" goto failed
goto toolchain_ready
:explicit_toolchain
call "%LYNE_VCVARS64%" >nul
if not "%errorlevel%"=="0" goto failed
:toolchain_ready
cd /d "%~dp0.."
if not "%errorlevel%"=="0" goto failed
if "%LYNE_BUILD_MODE%"=="check" goto check
if "%LYNE_BUILD_MODE%"=="integration" goto integration
goto build
:check
python scripts\check-locales.py
if not "%errorlevel%"=="0" goto failed
call :cargo fmt -p lyne-desktop-gpui -- --check
if not "%errorlevel%"=="0" goto failed
call :cargo test -p lyne-desktop-gpui --release --locked
if not "%errorlevel%"=="0" goto failed
call :cargo clippy -p lyne-desktop-gpui --release --locked --all-targets -- -D warnings
if not "%errorlevel%"=="0" goto failed
:build
call :cargo build -p lyne-desktop-gpui --release --locked
if not "%errorlevel%"=="0" goto failed
exit /b 0
:integration
call :cargo test -p lyne-desktop-gpui --release --locked integration:: -- --ignored --test-threads=1
if not "%errorlevel%"=="0" goto failed
exit /b 0
:cargo
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0..\..\..\scripts\cargo.ps1" %*
exit /b %errorlevel%
:failed
exit /b 1
