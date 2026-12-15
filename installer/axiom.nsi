Unicode True

!ifndef VERSION
  !define VERSION "2.0.0"
!endif

!ifndef SRC_DIR
  !define SRC_DIR "stage"
!endif

!include "MUI2.nsh"
!include "LogicLib.nsh"

Name "Axiom Agent"
OutFile "Axiom-Setup-${VERSION}-x86_64.exe"
InstallDir "$LOCALAPPDATA\Programs\Axiom"
InstallDirRegKey HKCU "Software\AxiomAgent" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma

!define MUI_ABORTWARNING
!define MUI_ICON "${SRC_DIR}\axiom.ico"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

!macro StrImpl FUNCNAME LPREFIX
Function ${FUNCNAME}
  Push $R1
  Push $R2
  Push $R3
  Push $R4
  Push $R5
  StrLen $R3 $R1
  StrLen $R4 $R0
  StrCpy $R5 0
  ${LPREFIX}loop:
    StrCmp $R5 $R4 ${LPREFIX}notfound
    StrCpy $R2 $R0 $R3 $R5
    StrCmp $R2 $R1 ${LPREFIX}found
    IntOp $R5 $R5 + 1
    Goto ${LPREFIX}loop
  ${LPREFIX}found:
    StrCpy $R9 1
    IntOp $R5 $R5 + $R3
    StrCpy $R0 $R0 "" $R5
    Goto ${LPREFIX}done
  ${LPREFIX}notfound:
    StrCpy $R9 0
    StrCpy $R0 ""
  ${LPREFIX}done:
  Pop $R5
  Pop $R4
  Pop $R3
  Pop $R2
  Pop $R1
FunctionEnd
!macroend

!insertmacro StrImpl StrStr2 ss2_
!insertmacro StrImpl un.StrStr2 uss2_

Function un.RemoveFromPath
  Push $R2
  Push $R3
  Push $R4
  Push $R5
  StrCpy $R5 $R1
  StrCpy $R4 $R0
  StrCpy $R1 ";$R5"
  Call un.StrStr2
  ${If} $R9 == 1
    StrLen $R2 $R4
    StrLen $R3 $R0
    IntOp $R2 $R2 - $R3
    StrLen $R3 $R1
    IntOp $R2 $R2 - $R3
    StrCpy $R3 $R4 $R2
    StrCpy $R0 "$R3$R0"
    Goto RemoveFromPath_done
  ${EndIf}
  StrCpy $R0 $R4
  StrCpy $R1 "$R5;"
  Call un.StrStr2
  ${If} $R9 == 1
    StrLen $R2 $R4
    StrLen $R3 $R0
    IntOp $R2 $R2 - $R3
    StrLen $R3 $R1
    IntOp $R2 $R2 - $R3
    StrCpy $R3 $R4 $R2
    StrCpy $R0 "$R3$R0"
    Goto RemoveFromPath_done
  ${EndIf}
  ${If} $R4 == $R5
    StrCpy $R0 ""
  ${Else}
    StrCpy $R0 $R4
  ${EndIf}
  RemoveFromPath_done:
  Pop $R5
  Pop $R4
  Pop $R3
  Pop $R2
FunctionEnd

Section "Axiom Agent" SecMain
  SetOutPath "$INSTDIR"

  File "${SRC_DIR}\axiom.exe"

  WriteRegStr HKCU "Software\AxiomAgent" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\AxiomAgent" "Version" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\AxiomAgent" "DisplayName" "Axiom Agent"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\AxiomAgent" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\AxiomAgent" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\AxiomAgent" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\AxiomAgent" "Publisher" "DemonZ Development"

  ReadRegStr $1 HKCU "Environment" "PATH"
  ${If} $1 == ""
    WriteRegExpandStr HKCU "Environment" "PATH" "$INSTDIR"
  ${Else}
    StrCpy $R0 $1
    StrCpy $R1 "$INSTDIR"
    Call StrStr2
    ${If} $R9 == 0
      WriteRegExpandStr HKCU "Environment" "PATH" "$1;$INSTDIR"
    ${EndIf}
  ${EndIf}

  CreateDirectory "$SMPROGRAMS\Axiom Agent"
  CreateShortcut "$SMPROGRAMS\Axiom Agent\Axiom Agent.lnk" "$INSTDIR\axiom.exe"
  CreateShortcut "$DESKTOP\Axiom Agent.lnk" "$INSTDIR\axiom.exe"

  WriteUninstaller "$INSTDIR\uninstall.exe"
SectionEnd

Section "Uninstall"
  Delete "$DESKTOP\Axiom Agent.lnk"
  Delete "$SMPROGRAMS\Axiom Agent\Axiom Agent.lnk"
  RMDir "$SMPROGRAMS\Axiom Agent"

  ReadRegStr $R0 HKCU "Environment" "PATH"
  ${If} $R0 != ""
    StrCpy $R1 "$INSTDIR"
    Call un.RemoveFromPath
    WriteRegExpandStr HKCU "Environment" "PATH" $R0
  ${EndIf}

  Delete "$INSTDIR\axiom.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\AxiomAgent"
  DeleteRegKey HKCU "Software\AxiomAgent"
SectionEnd
