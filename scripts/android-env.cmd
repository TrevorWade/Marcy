@echo off
set "ANDROID_HOME=%LOCALAPPDATA%\Android\Sdk"
set "ANDROID_SDK_ROOT=%ANDROID_HOME%"
set "JAVA_HOME=C:\Program Files\Android\Android Studio\jbr"
for /f "delims=" %%D in ('dir /b /ad /o-n "%ANDROID_HOME%\ndk" 2^>nul') do (
    set "NDK_HOME=%ANDROID_HOME%\ndk\%%D"
    set "ANDROID_NDK_HOME=%ANDROID_HOME%\ndk\%%D"
    goto :ndk_done
)
:ndk_done
set "PATH=%JAVA_HOME%\bin;%ANDROID_HOME%\platform-tools;%USERPROFILE%\AppData\AndroidCLI;%PATH%"
