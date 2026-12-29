; FlowDrive NSIS hooks (Windows).
; WinFsp is a kernel driver: it needs one elevated install. FlowDrive itself
; installs per user, so run the bundled WinFsp MSI only when it is missing
; (one UAC prompt). Users who skip it get a clear message when connecting.
;
; Start with Windows:
;   - First install: asked once (a silent install registers it, same default as the question).
;   - Update or reinstall: the previous setting is kept. The installer's default "uninstall
;     before installing" runs the old uninstaller, which deletes the Run value, so the value
;     and the "asked" marker are read when the installer window opens (before that uninstall)
;     and written back after the files are installed.
;   - A real uninstall followed by a fresh install asks again.
; The Run value is the one the app's own "Launch at login" setting reads and writes.

Var FlowAutostartPrev   ; Run value before any uninstall ("" = not registered)
Var FlowAutostartAsked  ; "1" if an earlier install already asked

!define MUI_CUSTOMFUNCTION_GUIINIT FlowCaptureAutostart
Function FlowCaptureAutostart
  ; This file is included before the template defines PRODUCTNAME and MANUPRODUCTKEY, and a
  ; function body is compiled where it stands, so the names are written out here.
  ; (The macros below are expanded later and can use the defines.)
  ReadRegStr $FlowAutostartPrev HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "FlowDrive"
  ReadRegStr $FlowAutostartAsked HKCU "Software\FlowDrive\FlowDrive" "AutostartAsked"
FunctionEnd

!macro NSIS_HOOK_POSTINSTALL
  ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\WinFsp" "InstallDir"
  StrCmp $0 "" winfsp_check_file 0
  IfFileExists "$0bin\winfsp-x64.dll" winfsp_ok winfsp_check_file
  winfsp_check_file:
  IfFileExists "$PROGRAMFILES32\WinFsp\bin\winfsp-x64.dll" winfsp_ok 0
    DetailPrint "Installing WinFsp (drive letter support)..."
    ExecShellWait "runas" "msiexec.exe" '/i "$INSTDIR\winfsp.msi" /qb INSTALLLEVEL=1000'
  winfsp_ok:

  ${If} $UpdateMode <> 1
    ; Silent installs open no window: read the current values here instead.
    ${If} $FlowAutostartPrev == ""
      ReadRegStr $FlowAutostartPrev HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "FlowDrive"
    ${EndIf}
    ${If} $FlowAutostartAsked == ""
      ReadRegStr $FlowAutostartAsked HKCU "${MANUPRODUCTKEY}" "AutostartAsked"
    ${EndIf}
    WriteRegStr HKCU "${MANUPRODUCTKEY}" "AutostartAsked" "1"
    ${If} $FlowAutostartPrev != ""
      ; Was on: put back exactly what was there.
      WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "FlowDrive" "$FlowAutostartPrev"
    ${ElseIf} $FlowAutostartAsked == ""
      ${If} $LANGUAGE == 1042
        StrCpy $2 "Windows 를 시작할 때 ${PRODUCTNAME} 을(를) 자동으로 실행할까요?$\r$\n$\r$\n나중에 ${PRODUCTNAME} 설정에서 바꿀 수 있습니다."
      ${Else}
        StrCpy $2 "Start ${PRODUCTNAME} automatically when Windows starts?$\r$\n$\r$\nYou can change this later in ${PRODUCTNAME} settings."
      ${EndIf}
      MessageBox MB_YESNO|MB_ICONQUESTION "$2" /SD IDYES IDNO flowdrive_autostart_no
        WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "FlowDrive" '"$INSTDIR\${MAINBINARYNAME}.exe" --autostart'
      flowdrive_autostart_no:
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "FlowDrive"
    DeleteRegValue HKCU "${MANUPRODUCTKEY}" "AutostartAsked"
  ${EndIf}
!macroend