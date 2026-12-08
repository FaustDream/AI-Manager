@echo off
rem AI Manager launcher (browser edition): start the local backend, then open
rem the UI in your default browser. The minimized console window is the
rem backend's log console -- close it (or Ctrl+C inside) to stop the backend,
rem or use the power button in the page's top bar.
rem
rem Zero packaging: the backend is the cargo debug build. In the repo layout both
rem frontend and backend are rebuilt on every start (incremental), so a git pull
rem cannot leave a stale dist/exe serving older code. Packaged layout uses the
rem sibling exe and the shipped dist and needs no toolchain.
rem
rem ASCII only: cmd.exe reads batch files in the OEM codepage.

setlocal
set "ROOT=%~dp0"
rem Two layouts, one launcher: packaged (zip / installed) keeps the exe next to
rem this script; the repo keeps it under src-tauri\target\debug. Sibling first --
rem a packaged folder has no cargo tree to build from.
set "EXE=%ROOT%ai-manager.exe"
if not exist "%EXE%" set "EXE=%ROOT%src-tauri\target\debug\ai-manager.exe"
set "DIST=%ROOT%dist"
set "URL=http://127.0.0.1:5274/"
set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"

rem --- frontend assets: the backend serves dist/ ---
rem Repo layout: rebuild every start so a git pull can never leave a stale UI.
rem The guard is package.json, not dist/: dist/ survives a pull and was the trap.
rem Packaged layout: dist/ ships with the app; only verify it is present.
if exist "%ROOT%package.json" (
    echo [start] rebuilding frontend to match current sources...
    pushd "%ROOT%"
    call npm run build
    if errorlevel 1 (
        popd
        echo [start] frontend build failed. Run "npm install" then "npm run build" manually.
        pause
        exit /b 1
    )
    popd
)
if not exist "%DIST%\index.html" (
    echo [start] dist\index.html not found and no repo sources to build it.
    echo [start] Keep ai-manager.exe, dist\ and start.cmd in the same folder.
    pause
    exit /b 1
)

rem --- stop any previous backend first: one scheduler owns the data dir ---
taskkill /F /IM "ai-manager.exe" /T >nul 2>&1
verify >nul 2>&1
if not exist "%CARGO%" set "CARGO=cargo"

rem --- backend exe: repo layout rebuilds incrementally; packaged layout uses sibling ---
if exist "%ROOT%src-tauri\Cargo.toml" (
    echo [start] rebuilding backend (debug^) to match current sources...
    pushd "%ROOT%src-tauri"
    "%CARGO%" build --bin ai-manager
    popd
    if errorlevel 1 (
        echo [start] backend build failed. Check the Rust toolchain.
        pause
        exit /b 1
    )
)
if not exist "%EXE%" (
    echo [start] ai-manager.exe not found. Keep ai-manager.exe, dist\ and start.cmd in the same folder.
    pause
    exit /b 1
)

rem --- launch minimized: the console stays as the backend log window ---
echo [start] launching backend (minimized console = log window^)...
start "AI Manager backend" /D "%ROOT%" /MIN "%EXE%"

rem --- wait for the HTTP port, then open the browser ---
set /a TRIES=0
:wait
set /a TRIES+=1
curl -s -o nul "%URL%" >nul 2>&1
if not errorlevel 1 goto open
if %TRIES% GEQ 30 (
    echo [start] backend did not come up within 30s. Check the minimized console window.
    pause
    exit /b 1
)
timeout /t 1 /nobreak >nul
goto wait

:open
echo [start] opening %URL%
start "" "%URL%"
endlocal
exit /b 0
