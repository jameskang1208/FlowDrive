@echo off
rem FlowDrive Windows build check: toolchain, tests, UI, app build.
rem Writes everything to target\winbuild.log (double-click or run from cmd).
setlocal
cd /d "%~dp0.."
if not exist target mkdir target
set LOG=target\winbuild.log
echo === start %date% %time% > %LOG%
if "%LIBCLANG_PATH%"=="" if exist "C:\Program Files\LLVM\bin\libclang.dll" set "LIBCLANG_PATH=C:\Program Files\LLVM\bin"
echo LIBCLANG_PATH=%LIBCLANG_PATH% >> %LOG%
where cargo rustc node pnpm link clang >> %LOG% 2>&1
rustc -V >> %LOG% 2>&1
rustup show active-toolchain >> %LOG% 2>&1
call pnpm -v >> %LOG% 2>&1
if exist "C:\Program Files (x86)\WinFsp\bin\winfsp-x64.dll" (echo WinFsp: installed >> %LOG%) else (echo WinFsp: MISSING >> %LOG%)
for %%S in (%*) do call :step %%S
if "%~1"=="" call :step platform
echo === end %date% %time% >> %LOG%
echo DONE >> %LOG%
exit /b 0

:step
echo. >> %LOG%
echo ===== STEP %1 ===== >> %LOG%
if "%1"=="core" cargo test -p flowdrive-core >> %LOG% 2>&1
if "%1"=="platform" cargo test -p flowdrive-platform >> %LOG% 2>&1
if "%1"=="ui" (call pnpm install >> %LOG% 2>&1 & call pnpm build >> %LOG% 2>&1)
if "%1"=="app" cargo build -p flowdrive >> %LOG% 2>&1
if "%1"=="devbridge" cargo build -p flowdrive-devbridge >> %LOG% 2>&1
if "%1"=="e2e" cargo build -p flowdrive-platform --example mount_e2e_win >> %LOG% 2>&1
rem nsis bundles src-tauri\windows\winfsp.msi (fetch it first: src-tauri\windows\README.md, or use tools\package_windows.ps1)
if "%1"=="nsis" (call pnpm tauri build --bundles nsis --config src-tauri\tauri.nsis.conf.json >> %LOG% 2>&1)
echo ===== STEP %1 exit=%errorlevel% ===== >> %LOG%
exit /b 0
