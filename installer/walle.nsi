Unicode True

!include "MUI2.nsh"

!define APP_NAME "WALLE"
!define APP_VERSION "0.3.0"
!define APP_PUBLISHER "WALLE"
!define APP_EXE "walle.exe"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\WALLE"

Name "${APP_NAME} ${APP_VERSION}"
OutFile "..\dist\WALLE-Setup.exe"
InstallDir "$LOCALAPPDATA\Programs\WALLE"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
RequestExecutionLevel user

!define MUI_ICON "..\assets\walle.ico"
!define MUI_UNICON "..\assets\walle.ico"
!define MUI_ABORTWARNING

!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Launch WALLE"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Section "Install"
    SetOutPath "$INSTDIR"

    ; Stop running instance before replacing binary
    nsExec::ExecToStack 'taskkill /F /IM ${APP_EXE}'
    Pop $0
    Pop $1

    File "..\target\release\walle.exe"
    File "..\target\release\WebView2Loader.dll"
    File "..\assets\walle.ico"

    WriteUninstaller "$INSTDIR\Uninstall.exe"

    ; Start Menu & Desktop shortcuts (enables Windows Search, Start Menu, and taskbar app launchers)
    CreateDirectory "$SMPROGRAMS\WALLE"
    CreateShortcut "$SMPROGRAMS\WALLE\WALLE.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\walle.ico" 0
    CreateShortcut "$SMPROGRAMS\WALLE\Uninstall WALLE.lnk" "$INSTDIR\Uninstall.exe" "" "$INSTDIR\walle.ico" 0
    CreateShortcut "$SMPROGRAMS\WALLE.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\walle.ico" 0
    CreateShortcut "$DESKTOP\WALLE.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\walle.ico" 0

    ; App Paths registration (makes "walle" resolve in Run, Search, and launchers)
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\App Paths\walle.exe" "" "$INSTDIR\${APP_EXE}"
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\App Paths\walle.exe" "Path" "$INSTDIR"

    ; Windows Installed Apps / Programs and Features registration (per-user HKCU)
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${APP_VERSION}"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "${APP_PUBLISHER}"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\walle.ico"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
    WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" 2800

    ; Notify Windows Shell & launchers of new shortcuts/app
    System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd

Section "Uninstall"
    nsExec::ExecToStack 'taskkill /F /IM ${APP_EXE}'
    Pop $0
    Pop $1

    Delete "$INSTDIR\${APP_EXE}"
    Delete "$INSTDIR\WebView2Loader.dll"
    Delete "$INSTDIR\walle.ico"
    Delete "$INSTDIR\Uninstall.exe"
    RMDir "$INSTDIR"

    Delete "$DESKTOP\WALLE.lnk"
    Delete "$SMPROGRAMS\WALLE.lnk"
    Delete "$SMPROGRAMS\WALLE\WALLE.lnk"
    Delete "$SMPROGRAMS\WALLE\Uninstall WALLE.lnk"
    RMDir "$SMPROGRAMS\WALLE"

    DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\App Paths\walle.exe"
    DeleteRegKey HKCU "${UNINSTALL_KEY}"
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "WalleLiveWallpaper"
    System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd
