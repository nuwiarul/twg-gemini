@echo off
setlocal EnableExtensions EnableDelayedExpansion

REM Build & package twg-app for Android Tablet (Release .apk) on Windows.
REM Requires: Rust target (aarch64-linux-android and/or x86_64-linux-android), cargo-ndk,
REM Android SDK + NDK, JDK 17/21, Gradle.
REM
REM Reads local.properties (sdk.dir, ndk.version) and keystore.properties (storeFile, storePassword,
REM keyAlias, keyPassword) from packaging\android\ automatically.
REM
REM Usage:
REM   packaging\android\package-android.bat ^
REM     [--brand polda-bali] [--public-server-url https://twg.domain-anda.com] ^
REM     [--version 0.1.0] [--version-code 1] [--app-id id.twg.app] [--app-title "TWG 3D"] ^
REM     [--abi arm64-v8a|x86_64|universal] [--skip-rust]

set "SCRIPT_DIR=%~dp0"
if "%SCRIPT_DIR:~-1%"=="\" set "SCRIPT_DIR=%SCRIPT_DIR:~0,-1%"
for %%I in ("%SCRIPT_DIR%\..\..") do set "REPO_ROOT=%%~fI"

set "BRAND="
set "PUBLIC_SERVER_URL="
set "VERSION=0.1.0"
set "VERSION_CODE=1"
set "APP_ID=id.twg.app"
set "APP_TITLE="
set "ABIS=arm64-v8a"
set "SKIP_RUST=0"

:parse_args
if "%~1"=="" goto args_done
if /I "%~1"=="--brand" (
    set "BRAND=%~2"
    shift
    shift
    goto parse_args
)
if /I "%~1"=="--public-server-url" (
    set "PUBLIC_SERVER_URL=%~2"
    shift
    shift
    goto parse_args
)
if /I "%~1"=="--server-url" (
    set "PUBLIC_SERVER_URL=%~2"
    shift
    shift
    goto parse_args
)
if /I "%~1"=="--version" (
    set "VERSION=%~2"
    shift
    shift
    goto parse_args
)
if /I "%~1"=="--version-code" (
    set "VERSION_CODE=%~2"
    shift
    shift
    goto parse_args
)
if /I "%~1"=="--app-id" (
    set "APP_ID=%~2"
    shift
    shift
    goto parse_args
)
if /I "%~1"=="--app-title" (
    set "APP_TITLE=%~2"
    shift
    shift
    goto parse_args
)
if /I "%~1"=="--abi" (
    set "ABIS=%~2"
    shift
    shift
    goto parse_args
)
if /I "%~1"=="--abis" (
    set "ABIS=%~2"
    shift
    shift
    goto parse_args
)
if /I "%~1"=="--skip-rust" (
    set "SKIP_RUST=1"
    shift
    goto parse_args
)
echo ERROR: Unknown argument: %~1
exit /b 1

:args_done
pushd "%REPO_ROOT%" >nul

REM ---------------------------------------------------------------------------
REM Load local.properties (sdk.dir, ndk.version, or legacy ndk.dir)
REM ---------------------------------------------------------------------------
set "LOCAL_PROPS=%SCRIPT_DIR%\local.properties"
set "PROP_NDK_VERSION="
if exist "%LOCAL_PROPS%" (
    for /f "usebackq tokens=1,* delims==" %%A in ("%LOCAL_PROPS%") do (
        set "K=%%~A"
        set "V=%%~B"
        if not "!K!"=="" if not "!K:~0,1!"=="#" (
            set "V=!V:\:=:!"
            set "V=!V:\\=\!"
            if /I "!K!"=="sdk.dir" if not defined ANDROID_HOME set "ANDROID_HOME=!V!"
            if /I "!K!"=="ndk.version" set "PROP_NDK_VERSION=!V!"
            if /I "!K!"=="ndk.dir" if not defined ANDROID_NDK_HOME set "ANDROID_NDK_HOME=!V!"
        )
    )
)

REM Fallback auto-detect Android SDK & NDK (prefer ndk.version -> ANDROID_NDK_ROOT -> newest in ANDROID_HOME\ndk)
if not defined ANDROID_HOME (
    if exist "%LOCALAPPDATA%\Android\Sdk" set "ANDROID_HOME=%LOCALAPPDATA%\Android\Sdk"
)
if not defined ANDROID_NDK_HOME (
    if defined PROP_NDK_VERSION if defined ANDROID_HOME if exist "%ANDROID_HOME%\ndk\%PROP_NDK_VERSION%" (
        set "ANDROID_NDK_HOME=%ANDROID_HOME%\ndk\%PROP_NDK_VERSION%"
    ) else if defined ANDROID_NDK_ROOT (
        set "ANDROID_NDK_HOME=%ANDROID_NDK_ROOT%"
    ) else if defined ANDROID_HOME if exist "%ANDROID_HOME%\ndk" (
        for /f "delims=" %%D in ('dir /b /ad /on "%ANDROID_HOME%\ndk" 2^>nul') do (
            set "ANDROID_NDK_HOME=%ANDROID_HOME%\ndk\%%D"
        )
    )
)

if not defined ANDROID_HOME (
    echo ERROR: Android SDK not found. Set sdk.dir in packaging\android\local.properties or ANDROID_HOME.
    popd >nul
    exit /b 1
)
if not defined ANDROID_NDK_HOME (
    echo ERROR: Android NDK not found. Set ndk.dir in packaging\android\local.properties or ANDROID_NDK_HOME.
    popd >nul
    exit /b 1
)

echo ==^> Android SDK: %ANDROID_HOME%
echo ==^> Android NDK: %ANDROID_NDK_HOME%

REM ---------------------------------------------------------------------------
REM Load keystore.properties for release signing (env vars take precedence)
REM ---------------------------------------------------------------------------
set "KEYSTORE_PROPS=%SCRIPT_DIR%\keystore.properties"
if exist "%KEYSTORE_PROPS%" (
    for /f "usebackq tokens=1,* delims==" %%A in ("%KEYSTORE_PROPS%") do (
        set "K=%%~A"
        set "V=%%~B"
        if not "!K!"=="" if not "!K:~0,1!"=="#" (
            set "V=!V:\:=:!"
            set "V=!V:\\=\!"
            if /I "!K!"=="storeFile" if not defined TWG_ANDROID_KEYSTORE_PATH (
                set "KS_RAW=!V:/=\!"
                if "!KS_RAW:~1,1!"==":" (
                    set "TWG_ANDROID_KEYSTORE_PATH=!KS_RAW!"
                ) else (
                    set "TWG_ANDROID_KEYSTORE_PATH=%SCRIPT_DIR%\!KS_RAW!"
                )
            )
            if /I "!K!"=="storePassword" if not defined TWG_ANDROID_KEYSTORE_PASSWORD set "TWG_ANDROID_KEYSTORE_PASSWORD=!V!"
            if /I "!K!"=="keyAlias" if not defined TWG_ANDROID_KEY_ALIAS set "TWG_ANDROID_KEY_ALIAS=!V!"
            if /I "!K!"=="keyPassword" if not defined TWG_ANDROID_KEY_PASSWORD set "TWG_ANDROID_KEY_PASSWORD=!V!"
        )
    )
)

if defined TWG_ANDROID_KEYSTORE_PATH (
    if exist "%TWG_ANDROID_KEYSTORE_PATH%" (
        echo ==^> Release signing keystore loaded: %TWG_ANDROID_KEYSTORE_PATH% ^(alias: %TWG_ANDROID_KEY_ALIAS%^)
    ) else (
        echo WARNING: Keystore file not found at "%TWG_ANDROID_KEYSTORE_PATH%"; APK will use debug signing.
    )
) else (
    echo WARNING: keystore.properties / TWG_ANDROID_KEYSTORE_PATH not set; APK will use debug signing.
)

REM ---------------------------------------------------------------------------
REM Brand & App Metadata
REM ---------------------------------------------------------------------------
if defined BRAND set "TWG_BRAND=%BRAND%"
if defined PUBLIC_SERVER_URL set "TWG_PUBLIC_SERVER_URL=%PUBLIC_SERVER_URL%"
if defined APP_TITLE set "TWG_APP_TITLE=%APP_TITLE%"
set "TWG_APP_VERSION=%VERSION%"

if defined TWG_BRAND (
    set "BRAND_SLUG=%TWG_BRAND%"
) else (
    set "BRAND_SLUG=polda-bali"
)

set "BRAND_ENV=%REPO_ROOT%\packaging\brands\%BRAND_SLUG%\brand.env"
if not defined APP_TITLE if exist "%BRAND_ENV%" (
    for /f "usebackq tokens=1,* delims==" %%A in ("%BRAND_ENV%") do (
        if /I "%%~A"=="APP_TITLE" (
            set "APP_TITLE=%%~B"
            set "APP_TITLE=!APP_TITLE:"=!"
            set "APP_TITLE=!APP_TITLE:'=!"
        )
    )
)
if not defined APP_TITLE set "APP_TITLE=Tactical Wall Game 3D"

set "JNI_DIR=%SCRIPT_DIR%\app\src\main\jniLibs"

REM Normalize --abi value (universal/all -> arm64-v8a,x86_64; allow '+' or ',' separator)
if /I "%ABIS%"=="universal" set "ABIS=arm64-v8a,x86_64"
if /I "%ABIS%"=="all" set "ABIS=arm64-v8a,x86_64"
if /I "%ABIS%"=="arm64" set "ABIS=arm64-v8a"
set "ABIS=%ABIS:+=,%"
set "ABI_SPACES=%ABIS:,= %"

set "ABI_LABEL=%ABIS%"
if /I "%ABIS%"=="arm64-v8a" set "ABI_LABEL=arm64"
if not "%ABIS%"=="%ABIS:,=%" set "ABI_LABEL=universal"

echo ==^> Target ABI^(s^): %ABIS%

for %%A in (%ABI_SPACES%) do (
    if not exist "%JNI_DIR%\%%A" mkdir "%JNI_DIR%\%%A"
)

REM ---------------------------------------------------------------------------
REM 1. Build libtwg_app.so for target Android ABI(s) via cargo-ndk
REM ---------------------------------------------------------------------------
if "%SKIP_RUST%"=="0" (
    where cargo-ndk >nul 2>&1
    if errorlevel 1 (
        echo ERROR: cargo-ndk is not installed. Run:
        echo   rustup target add aarch64-linux-android x86_64-linux-android
        echo   cargo install cargo-ndk
        popd >nul
        exit /b 1
    )
    for %%A in (%ABI_SPACES%) do (
        echo ==^> Building Rust cdylib ^(libtwg_app.so^) for %%A...
        cargo ndk -t %%A --platform 26 -o "%JNI_DIR%" build --release -p twg-app --lib
        if errorlevel 1 (
            echo ERROR: Rust Android build failed for %%A!
            echo Hint: ensure Rust target is installed ^(aarch64-linux-android for arm64-v8a, x86_64-linux-android for x86_64^).
            popd >nul
            exit /b 1
        )
    )
)

REM ---------------------------------------------------------------------------
REM 2. Bundle libc++_shared.so required by Android GameActivity for each ABI
REM ---------------------------------------------------------------------------
for %%A in (%ABI_SPACES%) do (
    set "NDK_TRIPLE="
    if /I "%%A"=="arm64-v8a" set "NDK_TRIPLE=aarch64-linux-android"
    if /I "%%A"=="x86_64" set "NDK_TRIPLE=x86_64-linux-android"
    if /I "%%A"=="armeabi-v7a" set "NDK_TRIPLE=arm-linux-androideabi"
    if /I "%%A"=="x86" set "NDK_TRIPLE=i686-linux-android"
    if defined NDK_TRIPLE (
        set "LIBCXX=%ANDROID_NDK_HOME%\toolchains\llvm\prebuilt\windows-x86_64\sysroot\usr\lib\!NDK_TRIPLE!\libc++_shared.so"
        if not exist "!LIBCXX!" (
            set "LIBCXX_FOUND="
            for /f "delims=" %%F in ('dir /s /b "%ANDROID_NDK_HOME%\toolchains\llvm\prebuilt\libc++_shared.so" 2^>nul ^| findstr /I "!NDK_TRIPLE!"') do (
                if not defined LIBCXX_FOUND (
                    set "LIBCXX=%%F"
                    set "LIBCXX_FOUND=1"
                )
            )
        )
        if exist "!LIBCXX!" (
            echo ==^> Bundling libc++_shared.so for %%A...
            copy /Y "!LIBCXX!" "%JNI_DIR%\%%A\libc++_shared.so" >nul
        ) else (
            echo WARNING: libc++_shared.so not found for %%A ^(!NDK_TRIPLE!^) under "%ANDROID_NDK_HOME%".
        )
    ) else (
        echo WARNING: Unknown ABI "%%A" when resolving libc++_shared.so.
    )
)

REM ---------------------------------------------------------------------------
REM 3. Copy launcher icons into Android mipmap resources
REM ---------------------------------------------------------------------------
set "RES_DIR=%SCRIPT_DIR%\app\src\main\res"
for %%D in (mipmap-mdpi mipmap-hdpi mipmap-xhdpi mipmap-xxhdpi mipmap-xxxhdpi) do (
    if not exist "%RES_DIR%\%%D" mkdir "%RES_DIR%\%%D"
)
copy /Y "%REPO_ROOT%\packaging\icons\twg-app-48.png"  "%RES_DIR%\mipmap-mdpi\ic_launcher.png" >nul
copy /Y "%REPO_ROOT%\packaging\icons\twg-app-64.png"  "%RES_DIR%\mipmap-hdpi\ic_launcher.png" >nul
copy /Y "%REPO_ROOT%\packaging\icons\twg-app-128.png" "%RES_DIR%\mipmap-xhdpi\ic_launcher.png" >nul
copy /Y "%REPO_ROOT%\packaging\icons\twg-app-256.png" "%RES_DIR%\mipmap-xxhdpi\ic_launcher.png" >nul
copy /Y "%REPO_ROOT%\packaging\icons\twg-app-512.png" "%RES_DIR%\mipmap-xxxhdpi\ic_launcher.png" >nul

REM ---------------------------------------------------------------------------
REM 4. Locate Gradle (gradlew.bat -> PATH gradle -> cached Gradle 8.x wrapper)
REM ---------------------------------------------------------------------------
set "GRADLE_CMD="
if exist "%SCRIPT_DIR%\gradlew.bat" (
    set "GRADLE_CMD=%SCRIPT_DIR%\gradlew.bat"
)
if not defined GRADLE_CMD (
    for /f "delims=" %%G in ('where gradle 2^>nul') do (
        if not defined GRADLE_CMD set "GRADLE_CMD=%%G"
    )
)
if not defined GRADLE_CMD if exist "%USERPROFILE%\.gradle\wrapper\dists" (
    for /d %%D in ("%USERPROFILE%\.gradle\wrapper\dists\gradle-8*") do (
        for /f "delims=" %%G in ('dir /s /b "%%D\gradle.bat" 2^>nul') do (
            set "GRADLE_CMD=%%G"
        )
    )
)
if not defined GRADLE_CMD (
    echo ERROR: Gradle not found ^(no gradlew.bat, no gradle in PATH, no cached Gradle 8.x^).
    echo Install Gradle 8.x or run 'gradle wrapper' inside packaging\android\.
    popd >nul
    exit /b 1
)

REM Ensure JAVA_HOME JDK bin takes precedence on PATH when configured (avoids JDK 25 incompatibility with Gradle 8.x)
if defined JAVA_HOME if exist "%JAVA_HOME%\bin\java.exe" (
    set "PATH=%JAVA_HOME%\bin;%PATH%"
)

echo ==^> Building Android Release APK via Gradle ^(%GRADLE_CMD%^)...
pushd "%SCRIPT_DIR%" >nul
call "%GRADLE_CMD%" assembleRelease ^
    -PtwgVersion="%VERSION%" ^
    -PtwgVersionCode="%VERSION_CODE%" ^
    -PtwgAppTitle="%APP_TITLE%" ^
    -PtwgApplicationId="%APP_ID%" ^
    -PtwgAbis="%ABIS%"
set "GRADLE_RC=%ERRORLEVEL%"
popd >nul
if not "%GRADLE_RC%"=="0" (
    echo ERROR: Gradle assembleRelease failed with exit code %GRADLE_RC%!
    popd >nul
    exit /b %GRADLE_RC%
)

REM ---------------------------------------------------------------------------
REM 5. Copy release APK to dist\
REM ---------------------------------------------------------------------------
set "APK_SRC="
for /f "delims=" %%A in ('dir /b /s "%SCRIPT_DIR%\app\build\outputs\apk\release\*.apk" 2^>nul') do (
    if not defined APK_SRC set "APK_SRC=%%A"
)
if not defined APK_SRC (
    echo ERROR: Release APK not found after Gradle build!
    popd >nul
    exit /b 1
)

if not exist "%REPO_ROOT%\dist" mkdir "%REPO_ROOT%\dist"
set "OUT_APK=%REPO_ROOT%\dist\TWG-3D-%BRAND_SLUG%-android-tablet-%ABI_LABEL%-v%VERSION%.apk"
copy /Y "%APK_SRC%" "%OUT_APK%" >nul

echo.
echo ==^> Android Tablet Release APK ready: %OUT_APK%
popd >nul
exit /b 0
