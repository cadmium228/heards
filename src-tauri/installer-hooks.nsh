; An explicit icon path avoids Explorer's cached icon for an older heards.exe.
!macro RefreshHeardsIcon shortcut
  ${If} ${FileExists} "${shortcut}"
    !insertmacro IsShortcutTarget "${shortcut}" "$INSTDIR\${MAINBINARYNAME}.exe"
    Pop $3
    ${If} $3 = 1
      !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IShellLink} r0 ""
      ${If} $0 P<> 0
        ${IUnknown::QueryInterface} $0 '("${IID_IPersistFile}",.r1)'
        ${If} $1 P<> 0
          ${IPersistFile::Load} $1 '("${shortcut}", ${STGM_READWRITE}).r2'
          ${If} $2 = 0
            ${IShellLink::SetIconLocation} $0 '(w "$INSTDIR\icons\icon.ico", 0).r2'
            ${If} $2 = 0
              ${IPersistFile::Save} $1 '("${shortcut}",1)'
              System::Call 'shell32::SHChangeNotify(i 0x2000, i 0x5, w "${shortcut}", p 0)'
            ${EndIf}
          ${EndIf}
          ${IUnknown::Release} $1 ""
        ${EndIf}
        ${IUnknown::Release} $0 ""
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend

Var HeardsInstalled
!macro NSIS_HOOK_POSTINSTALL
  StrCpy $HeardsInstalled 1
  !insertmacro RefreshHeardsIcon "$SMPROGRAMS\${PRODUCTNAME}.lnk"
  ${If} ${Silent}
    !insertmacro RefreshHeardsIcon "$DESKTOP\${PRODUCTNAME}.lnk"
  ${EndIf}
!macroend

; The interactive installer creates the desktop shortcut on the finish page.
!macro NSIS_HOOK_PREFINISHPAGE
  Function .onGUIEnd
    ${If} $HeardsInstalled = 1
      !insertmacro RefreshHeardsIcon "$DESKTOP\${PRODUCTNAME}.lnk"
    ${EndIf}
  FunctionEnd
!macroend
