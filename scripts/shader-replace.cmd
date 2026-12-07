@echo off
rem Compiles the replacement shaders (shaders\replace\*.hlsl, its README.md) into the folder the layer
rem reads beside its executable (crates\darner-gpu\src\shader_replace.rs).
rem
rem   scripts\shader-replace.cmd [output folder] [od]
rem
rem Output folder: the argument, else %CARGO_TARGET_DIR%\release\shader-replace, else
rem C:\nowa\target-yayin\release\shader-replace when that build folder exists, else
rem target\release\shader-replace of this checkout. Copy the folder with the executable when the
rem executable is copied elsewhere.
rem
rem Each <16 hex>.<stage>.hlsl is compiled three times, for the view heaps a host can have:
rem   <out>\                            1,000,000 views, no raw twins (NVIDIA)
rem   <out>\views-2097151-raw-2097152\  2 x 2^21 views with raw twins
rem   <out>\views-2097151-raw-0\        2^21 views, DARNER_RAW_VIEWS=0
rem A file's <name>.views and <name>.interface (ray tracing replacements) are copied beside each container.
rem
rem The compiler and its flags are larp's (apps\larp\build.rs): dxc, the one DXC names, else the newest
rem of the Windows Kits, else dxc on the path; -HV 2021 -O3 -Qstrip_reflect, entry main, profiles
rem cs_6_6, ps_6_6, vs_6_6, ms_6_6. Validation stays on: it writes the container's digest, which
rem D3D12 and the layer both ask for.
rem
rem "od": 191ecaed66eea3b1.compute is compiled with -Od instead of -O3. larp does that for NVIDIA
rem RTX 50 cards on drivers 616.00 to 620.99, whose compiler runs out of memory on the -O3 container.
rem RTX 40, 30 and 20 cards take -O3.
setlocal EnableExtensions EnableDelayedExpansion

set "REPO=%~dp0.."
set "SRC=%REPO%\shaders\replace"
set "OUT="
set "OD=0"
:args
if "%~1"=="" goto args_done
if /i "%~1"=="od" (
    set "OD=1"
) else (
    set "OUT=%~1"
)
shift
goto args
:args_done
if not defined OUT if defined CARGO_TARGET_DIR set "OUT=%CARGO_TARGET_DIR%\release\shader-replace"
if not defined OUT if exist "C:\nowa\target-yayin\release\" set "OUT=C:\nowa\target-yayin\release\shader-replace"
if not defined OUT set "OUT=%REPO%\target\release\shader-replace"

set "DXCEXE="
if defined DXC set "DXCEXE=%DXC%"
set "KITS=%ProgramFiles(x86)%\Windows Kits\10\bin"
if not defined DXCEXE for /f "delims=" %%D in ('dir /b /ad /on "!KITS!\10.*" 2^>nul') do if exist "!KITS!\%%D\x64\dxc.exe" set "DXCEXE=!KITS!\%%D\x64\dxc.exe"
if not defined DXCEXE for /f "delims=" %%D in ('where dxc 2^>nul') do if not defined DXCEXE set "DXCEXE=%%D"
if not defined DXCEXE (
    echo No dxc.exe: none in DXC, in the Windows Kits or on the path. Install the Windows SDK or name one in DXC.
    exit /b 2
)
echo dxc: !DXCEXE!
echo from: %SRC%
echo into: %OUT%

set "COUNT=0"
set "FAILED=0"
for %%F in ("%SRC%\*.hlsl") do call :one "%%~fF" "%%~nF"
echo.
echo !COUNT! containers compiled, !FAILED! failed.
if not "!FAILED!"=="0" exit /b 1
exit /b 0

rem One source: %1 its path, %2 its name without .hlsl (<16 hex>.<stage>).
:one
set "PROFILE="
for %%S in ("%~2") do set "STAGE=%%~xS"
if /i "!STAGE!"==".compute" set "PROFILE=cs_6_6"
if /i "!STAGE!"==".pixel" set "PROFILE=ps_6_6"
if /i "!STAGE!"==".vertex" set "PROFILE=vs_6_6"
if /i "!STAGE!"==".mesh" set "PROFILE=ms_6_6"
if not defined PROFILE (
    echo %~nx1: not named ^<16 hex^>.^<compute^|pixel^|vertex^|mesh^>.hlsl
    set /a FAILED+=1
    exit /b 0
)
set "OPT=-O3"
if "!OD!"=="1" if /i "%~2"=="191ecaed66eea3b1.compute" set "OPT=-Od"
call :compile "%~1" "%OUT%" "%~2" 999999u 0u
call :compile "%~1" "%OUT%\views-2097151-raw-2097152" "%~2" 2097151u 2097152u
call :compile "%~1" "%OUT%\views-2097151-raw-0" "%~2" 2097151u 0u
exit /b 0

rem One container: %1 the source, %2 the folder, %3 the name, %4 the null slot, %5 where the raw twins
rem start. Written beside the output and renamed, so the old output stays when the compile fails.
:compile
if not exist "%~2\" mkdir "%~2"
"!DXCEXE!" -nologo -T !PROFILE! -E main -HV 2021 !OPT! -Qstrip_reflect -DJC_NULL_SLOT=%4 -DJC_RAW_VIEWS=%5 "%~1" -Fo "%~2\%~3.dxil.part"
if errorlevel 1 (
    echo FAILED: %~3 for %~2
    del "%~2\%~3.dxil.part" 2>nul
    set /a FAILED+=1
    exit /b 0
)
move /y "%~2\%~3.dxil.part" "%~2\%~3.dxil" >nul
rem The side files of a ray tracing replacement (README "Ray tracing"): the layer reads them beside the
rem container, in the folder it reads.
if exist "%SRC%\%~3.views" copy /y "%SRC%\%~3.views" "%~2\" >nul
if exist "%SRC%\%~3.interface" copy /y "%SRC%\%~3.interface" "%~2\" >nul
echo ok  !OPT!  %~2\%~3.dxil
set /a COUNT+=1
exit /b 0
