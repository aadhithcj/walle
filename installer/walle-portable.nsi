Unicode True

!include "FileFunc.nsh"

Name "WALLE"
OutFile "..\dist\WALLE-Portable.exe"
Icon "..\assets\walle.ico"
InstallDir "$LOCALAPPDATA\WALLE\portable"
RequestExecutionLevel user
SilentInstall silent
SetCompressor /SOLID lzma

Section "Portable"
    SetOutPath "$INSTDIR"
    SetOverwrite try
    File "..\target\release\walle.exe"
    File "..\target\release\WebView2Loader.dll"

    ${GetParameters} $0
    Exec '"$INSTDIR\walle.exe" $0'
SectionEnd
