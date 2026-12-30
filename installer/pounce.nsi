; Installer of Pounce. Build it with scripts/build-installer.ps1, which passes VERSION and BIN.

Unicode true
!include MUI2.nsh
!include LogicLib.nsh
!include x64.nsh
!include Sections.nsh

!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Pounce"
!define RUN "Software\Microsoft\Windows\CurrentVersion\Run"

Name "Pounce"
OutFile "..\dist\Pounce-Setup.exe"
InstallDir "$PROGRAMFILES64\Pounce" ; fixed: the index service runs as the system and must lie where only administrators write
RequestExecutionLevel admin
SetCompressor /SOLID lzma
ManifestDPIAware true
BrandingText "Pounce ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey ProductName "Pounce"
VIAddVersionKey FileDescription "Pounce Setup"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey ProductVersion "${VERSION}"
VIAddVersionKey LegalCopyright "Copyright (c) 2026 KyawIT, MIT License"

!define MUI_ICON "..\assets\icon.ico"
!define MUI_UNICON "..\assets\icon.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION Open
!define MUI_FINISHPAGE_TEXT "$(FINISH)"

!insertmacro MUI_PAGE_LICENSE "..\LICENSE"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_COMPONENTS
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "German"

LangString FINISH ${LANG_ENGLISH} "Press Ctrl twice, or Alt+Space, to open Pounce at any time."
LangString FINISH ${LANG_GERMAN} "Mit zweimal Strg oder Alt+Leertaste öffnen Sie Pounce jederzeit."
LangString AUTOSTART ${LANG_ENGLISH} "Start with Windows"
LangString AUTOSTART ${LANG_GERMAN} "Mit Windows starten"
LangString DATA ${LANG_ENGLISH} "Delete my settings, clipboard history and search index"
LangString DATA ${LANG_GERMAN} "Meine Einstellungen, den Zwischenablageverlauf und den Suchindex löschen"
LangString NO64 ${LANG_ENGLISH} "Pounce needs a 64-bit PC with Windows 11."
LangString NO64 ${LANG_GERMAN} "Pounce braucht einen 64-Bit-PC mit Windows 11."
LangString RUNS ${LANG_ENGLISH} "Pounce is still running. Quit it from its icon in the taskbar, then try again."
LangString RUNS ${LANG_GERMAN} "Pounce läuft noch. Beenden Sie es über sein Symbol in der Taskleiste und versuchen Sie es erneut."
LangString NOSERVICE ${LANG_ENGLISH} "The index service could not be installed."
LangString NOSERVICE ${LANG_GERMAN} "Der Indexdienst konnte nicht installiert werden."

; Asks a running Pounce to end for good (CLOSE_FOR_GOOD in app/src/main.rs) and waits for it and its indexer.
!macro Quit
  FindWindow $0 "PounceSearch"
  ${If} $0 P<> 0
    System::Call 'user32::PostMessageW(p $0, i 0x10, p 1, p 0)'
    StrCpy $1 0
    ${Do}
      Sleep 250
      IntOp $1 $1 + 1
      FindWindow $0 "PounceSearch"
    ${LoopUntil} $0 P= 0
    ${OrIf} $1 > 40
    ${If} $0 P<> 0
      MessageBox MB_ICONSTOP "$(RUNS)" /SD IDOK
      SetErrorLevel 3
      Abort "$(RUNS)"
    ${EndIf}
    Sleep 2500
  ${EndIf}
!macroend

Function Open
  ; through Explorer, so that Pounce does not get the installer's administrator rights
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\pounce.exe"'
FunctionEnd

Section "Pounce"
  SectionIn RO
  !insertmacro Quit

  ; the service program copies itself, since it knows how to stop an older one
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File "${BIN}\pounce-service.exe"
  nsExec::ExecToLog '"$PLUGINSDIR\pounce-service.exe" install'
  Pop $0
  ${If} $0 != 0
    MessageBox MB_ICONSTOP "$(NOSERVICE)" /SD IDOK
    SetErrorLevel 4
    Abort "$(NOSERVICE)"
  ${EndIf}

  SetOutPath "$INSTDIR"
  File "${BIN}\pounce.exe"
  File "${BIN}\pounce-content.exe"
  File "${BIN}\pounce-plugin.exe"
  File /oname=LICENSE.txt "..\LICENSE"
  File "..\THIRD-PARTY-NOTICES.md"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  SetShellVarContext all
  CreateShortcut "$SMPROGRAMS\Pounce.lnk" "$INSTDIR\pounce.exe"
  SetShellVarContext current

  WriteRegStr HKLM "${KEY}" DisplayName "Pounce"
  WriteRegStr HKLM "${KEY}" DisplayVersion "${VERSION}"
  WriteRegStr HKLM "${KEY}" Publisher "KyawIT"
  WriteRegStr HKLM "${KEY}" DisplayIcon "$INSTDIR\pounce.exe"
  WriteRegStr HKLM "${KEY}" URLInfoAbout "https://github.com/KyawIT/pounce"
  WriteRegStr HKLM "${KEY}" UninstallString '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKLM "${KEY}" QuietUninstallString '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKLM "${KEY}" NoModify 1
  WriteRegDWORD HKLM "${KEY}" NoRepair 1
  SectionGetSize 0 $0
  WriteRegDWORD HKLM "${KEY}" EstimatedSize $0
SectionEnd

; The same value as "Start with Windows" in the tray menu.
Section "$(AUTOSTART)" Autostart
  WriteRegStr HKCU "${RUN}" "Pounce" '"$INSTDIR\pounce.exe"'
SectionEnd

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "$(NO64)" /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}
  SetRegView 64
  ; an update keeps what the user chose
  ReadRegStr $0 HKLM "${KEY}" DisplayVersion
  ReadRegStr $1 HKCU "${RUN}" "Pounce"
  ${If} $0 != ""
  ${AndIf} $1 == ""
    !insertmacro UnselectSection ${Autostart}
  ${EndIf}
FunctionEnd

Section "un.Pounce"
  SectionIn RO
  !insertmacro Quit
  InitPluginsDir
  CopyFiles /SILENT "$INSTDIR\pounce-service.exe" "$PLUGINSDIR"
  nsExec::ExecToLog '"$PLUGINSDIR\pounce-service.exe" uninstall'
  Pop $0
  Delete "$INSTDIR\pounce.exe"
  Delete "$INSTDIR\pounce-content.exe"
  Delete "$INSTDIR\pounce-plugin.exe"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\THIRD-PARTY-NOTICES.md"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  SetShellVarContext all
  Delete "$SMPROGRAMS\Pounce.lnk"
  SetShellVarContext current
  DeleteRegValue HKCU "${RUN}" "Pounce"
  DeleteRegKey HKLM "${KEY}"
SectionEnd

Section /o "un.$(DATA)"
  RMDir /r "$APPDATA\Pounce"
  RMDir /r "$LOCALAPPDATA\Pounce"
SectionEnd

Function un.onInit
  SetRegView 64
FunctionEnd
