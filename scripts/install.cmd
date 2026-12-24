@echo off
setlocal EnableExtensions DisableDelayedExpansion
rem Run from Explorer or any working directory. No administrator rights needed.
set "auto="
set "register="
set "settings="
set "runtime="
set "viewer="
set "root=%LOCALAPPDATA%\FlickBuild"
set "installed=%LOCALAPPDATA%\Programs\Flick\bin"
set "msys=%root%\msys64"
for %%I in ("%~dp0..") do set "repo=%%~fI"
set "release=%repo%\target\release"
set "helper=%release%\flick-install.exe"

:options
if "%~1"=="" goto prepare
if /i "%~1"=="/?" goto help
if /i "%~1"=="-Help" goto help
if /i "%~1"=="-Yes" (
    set "auto=1"
) else if /i "%~1"=="-RegisterOnly" (
    set "register=1"
) else if /i "%~1"=="-OpenSettings" (
    set "settings=1"
) else if /i "%~1"=="-Runtime" (
    if "%~2"=="" goto usage_error
    set "runtime=%~f2"
    shift /1
) else if /i "%~1"=="-Build" (
    if "%~2"=="" goto usage_error
    set "viewer=%~f2"
    shift /1
) else (
    goto usage_error
)
shift /1
goto options

:prepare
if not defined LOCALAPPDATA (
    echo Windows did not provide a local application folder for this account.
    goto fail
)
if defined register if not exist "%installed%\flick.exe" (
    echo Install Flick before registering it.
    goto fail
)
if defined register if exist "%installed%\flick-install.exe" (
    set "helper=%installed%\flick-install.exe"
    goto install
)
if defined viewer if not exist "%viewer%" (
    echo Cannot find the specified build "%viewer%". Omit -Build to build Flick.
    goto fail
)
if defined runtime if not exist "%runtime%\bin\libgtk-4-1.dll" (
    echo Cannot find GTK in "%runtime%". Omit -Runtime for automatic setup.
    goto fail
)
if defined viewer if defined runtime if exist "%helper%" goto install

set "tools=%msys%\ucrt64"
if defined runtime if exist "%runtime%\bin\cargo.exe" set "tools=%runtime%"
if not defined runtime if not exist "%tools%\bin\cargo.exe" if exist "C:\msys64\ucrt64\bin\cargo.exe" set "tools=C:\msys64\ucrt64"
call :check_tools
if errorlevel 1 (
    call :setup
    if errorlevel 1 goto fail
)
if not defined runtime set "runtime=%tools%"
rem Keep the tools and their DLLs local to the build, never the installed app.
setlocal
set "PATH=%tools%\bin;%PATH%"
set "PKG_CONFIG=%tools%\bin\pkg-config.exe"
set "PKG_CONFIG_PATH=%tools%\lib\pkgconfig;%tools%\share\pkgconfig"
set "CARGO_TARGET_DIR=%repo%\target"
set "bins=--bins"
if defined viewer set "bins=--bin flick-install"
if defined register set "bins=--bin flick-install"
echo Building Flick. The first build may take several minutes...
"%tools%\bin\cargo.exe" build --release --locked %bins% --manifest-path "%repo%\Cargo.toml"
if not "%errorlevel%"=="0" (
    echo Build failed. Check the Cargo error above and run install.cmd again.
    goto fail
)
endlocal
if not defined viewer set "viewer=%release%\flick.exe"

:install
if defined register (
    "%helper%" -RegisterOnly
) else (
    "%helper%" "%viewer%" "%runtime%"
)
if not "%errorlevel%"=="0" goto fail
if defined settings start "" "ms-settings:defaultapps?registeredAppUser=Flick"
exit /b 0

:check_tools
for %%F in (cargo.exe rustc.exe gcc.exe windres.exe pkg-config.exe libgtk-4-1.dll jpegtran.exe gdk-pixbuf-query-loaders.exe) do if not exist "%tools%\bin\%%F" exit /b 1
if not exist "%tools%\lib\gdk-pixbuf-2.0\2.10.0\loaders\libpixbufloader-webp.dll" exit /b 1
if not exist "%tools%\lib\gstreamer-1.0\libgstlibav.dll" exit /b 1
exit /b 0

:setup
set "tools=%msys%\ucrt64"
echo Flick needs MSYS2, Rust, GTK and media libraries. Allow several GB of disk space.
echo These tools will be kept in "%root%" for future builds.
if not defined auto (
    choice /m "Download and set up these tools now"
    if errorlevel 2 exit /b 1
    if not errorlevel 1 exit /b 1
)
if not exist "%root%" mkdir "%root%" || exit /b 1
if not exist "%msys%\usr\bin\bash.exe" (
    call :extract
    if errorlevel 1 exit /b 1
)
set "MSYSTEM=UCRT64"
set "bash=%msys%\usr\bin\bash.exe"
echo Preparing MSYS2...
"%bash%" -lc "true" || exit /b 1
rem A core upgrade can require a fresh MSYS2 process for the remaining updates.
"%bash%" -lc "exec pacman -Syu --noconfirm" || exit /b 1
"%bash%" -lc "exec pacman -Syu --noconfirm" || exit /b 1
echo Installing build tools and media libraries...
"%bash%" -lc "pacman -S --needed --noconfirm mingw-w64-ucrt-x86_64-{rust,gcc,binutils,pkgconf,gtk4,adwaita-icon-theme,libjpeg-turbo,webp-pixbuf-loader,gtk4-media-gstreamer,gst-plugins-good,gst-libav}" || exit /b 1
call :check_tools
if errorlevel 1 (
    echo MSYS2 setup is incomplete. Check the package errors above.
    exit /b 1
)
exit /b 0

:extract
rem SHA-256 from https://github.com/msys2/msys2-installer/releases/tag/2026-12-16
set "archive=msys2-base-x86_64-20261216.sfx.exe"
set "sha256=a05733f07e50a41649316ed7d850f50ecaf1750b2a1bfba3fd31f9d9dfe41024"
echo Downloading MSYS2...
"%SystemRoot%\System32\curl.exe" -fSL --retry 3 --proto "=https" -o "%root%\%archive%" "https://repo.msys2.org/distrib/x86_64/%archive%" || exit /b 1
"%SystemRoot%\System32\certutil.exe" -hashfile "%root%\%archive%" SHA256 | "%SystemRoot%\System32\findstr.exe" /ix "%sha256%" >nul
if errorlevel 1 (
    echo Cannot verify the MSYS2 download. Nothing was extracted.
    exit /b 1
)
"%root%\%archive%" -y "-o%root%" || exit /b 1
exit /b 0

:fail
echo Flick setup did not finish. Resolve the error above and run install.cmd again.
if not defined auto pause
exit /b 1

:usage_error
call :help
exit /b 2

:help
echo Usage: install.cmd [-Runtime directory] [-Build path\to\flick.exe] [-OpenSettings] [-Yes]
echo        install.cmd -RegisterOnly [-OpenSettings] [-Yes]
echo -Yes accepts tool downloads and skips the pause on failure.
echo -Build uses an existing viewer with flick-updater.exe beside it.
echo -Runtime selects a UCRT64 directory containing the GTK runtime.
echo -RegisterOnly adds the installed viewer to Open with without reinstalling.
echo -OpenSettings opens Windows Default apps after setup.
exit /b 0
