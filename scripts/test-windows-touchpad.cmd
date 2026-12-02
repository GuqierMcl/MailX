@echo off
setlocal
set "arch=%~1"
if not defined arch set "arch=%PROCESSOR_ARCHITECTURE%"
if /i "%arch%"=="AMD64" set "arch=x64"
if /i "%arch%"=="X64" set "arch=x64"
if /i "%arch%"=="ARM64" set "arch=arm64"
set "vsdir="
for /f "usebackq delims=" %%i in (`"%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -property installationPath`) do set "vsdir=%%i"
if not defined vsdir exit /b 1
call "%vsdir%\Common7\Tools\VsDevCmd.bat" -arch=%arch%
if errorlevel 1 exit /b 1
set "out=%TEMP%\MailX-contact-test-%RANDOM%"
cl /nologo /std:c11 "%~dp0..\desktop\src\trackpad\contacts_test.c" /Fo"%out%.obj" /Fe"%out%.exe" /link hid.lib comctl32.lib user32.lib
if errorlevel 1 exit /b 1
"%out%.exe"
set "result=%errorlevel%"
del /q "%out%.obj" "%out%.exe"
exit /b %result%
