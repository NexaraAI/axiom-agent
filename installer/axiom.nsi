Unicode True

!ifndef VERSION
  !define VERSION "2.0.0"
!endif

!ifndef SRC_DIR
  !define SRC_DIR "stage"
!endif

!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "StrFunc.nsh"
!include "LogicLib.nsh"

${StrFunc}
!insertmacro UsingStrFunc StrStr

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
    ${StrStr} $2 $1 "$INSTDIR"
    ${If} $2 == ""
      WriteRegExpandStr HKCU "Environment" "PATH" "$1;$INSTDIR"
    ${EndIf}
  ${EndIf}

  CreateDirectory "$SMPROGRAMS\Axiom Agent"
  CreateShortcut "$SMPROGRAMS\Axiom Agent\Axiom Agent.lnk" "$INSTDIR\axiom.exe"
  CreateShortcut "$DESKTOP\Axiom Agent.lnk" "$INSTDIR\axiom.exe"

  WriteUninstaller "$INSTDIR\uninstall.exe"
SectionEnd

Function RemoveFromPath
  Push $R1
  Push $R2
  Push $R3
  Push $R4
  ${StrStr} $2 $R0 ";$R1"
  ${If} $2 != ""
    ${StrLen} $3 $R0
    ${StrLen} $4 $2
    IntOp $3 $3 - $4
    StrLen $4 $R1
    IntOp $3 $3 - $4
    IntOp $3 $3 - 1
    StrCpy $4 $R0 $3
    StrCpy $R0 "$4$2"
  ${Else}
    ${StrStr} $2 $R0 "$R1;"
    ${If} $2 != ""
      ${StrLen} $3 $R0
      ${StrLen} $4 $2
      IntOp $3 $3 - $4
      StrLen $4 $R1
      IntOp $3 $3 - $4
      IntOp $3 $3 - 1
      StrCpy $4 $R0 $3
      StrCpy $R0 "$4$2"
    ${ElseIf} $R0 == $R1
      StrCpy $R0 ""
    ${EndIf}
  ${EndIf}
  Pop $R4
  Pop $R3
  Pop $R2
  Pop $R1
FunctionEnd

Section "Uninstall"
  Delete "$DESKTOP\Axiom Agent.lnk"
  Delete "$SMPROGRAMS\Axiom Agent\Axiom Agent.lnk"
  RMDir "$SMPROGRAMS\Axiom Agent"

  ReadRegStr $R0 HKCU "Environment" "PATH"
  ${If} $R0 != ""
    StrCpy $R1 "$INSTDIR"
    Call RemoveFromPath
    WriteRegExpandStr HKCU "Environment" "PATH" $R0
  ${EndIf}

  Delete "$INSTDIR\axiom.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\AxiomAgent"
  DeleteRegKey HKCU "Software\AxiomAgent"
SectionEnd
