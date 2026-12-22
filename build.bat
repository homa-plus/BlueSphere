@echo off
setlocal

rem Build all BlueSphere command-line tools into one directory.
set "ROOT=%~dp0"
set "OUT=%ROOT%bin"

where go >nul 2>nul
if errorlevel 1 (
    echo [ERROR] Go was not found in PATH.
    exit /b 1
)

if not exist "%OUT%" mkdir "%OUT%"
if errorlevel 1 exit /b 1

echo [1/4] Building buildtool...
pushd "%ROOT%Blue.Buildtool\buildtool"
if errorlevel 1 exit /b 1
go build -trimpath -o "%OUT%\buildtool.exe" -ldflags "-s -w" .
set "ERR=%ERRORLEVEL%"
popd
if not "%ERR%"=="0" goto :failed

echo [2/4] Building inject...
pushd "%ROOT%Blue.Buildtool\tools\inject"
if errorlevel 1 exit /b 1
go build -trimpath -o "%OUT%\inject.exe" -ldflags "-s -w" .
set "ERR=%ERRORLEVEL%"
popd
if not "%ERR%"=="0" goto :failed

echo [3/4] Building packdir...
pushd "%ROOT%Blue.Buildtool\tools\packdir"
if errorlevel 1 exit /b 1
go build -trimpath -o "%OUT%\packdir.exe" -ldflags "-s -w" .
set "ERR=%ERRORLEVEL%"
popd
if not "%ERR%"=="0" goto :failed

echo [4/4] Building packdir...
pushd "%ROOT%Blue.Buildtool\tools\diff_validate"
if errorlevel 1 exit /b 1
go build -trimpath -o "%OUT%\diff_validate.exe" -ldflags "-s -w" .
set "ERR=%ERRORLEVEL%"
popd
if not "%ERR%"=="0" goto :failed

echo.
echo Build completed successfully.
echo Output: %OUT%
dir /b "%OUT%"
exit /b 0

:failed
echo.
echo [ERROR] Build failed. See the Go compiler output above.
exit /b %ERR%
