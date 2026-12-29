; FlowDrive NSIS hooks (Windows).
; WinFsp is a kernel driver: it needs one elevated install. FlowDrive itself
; installs per user, so run the bundled WinFsp MSI only when it is missing
; (one UAC prompt). Users who skip it get a clear message when connecting.
;
; Start with Windows: asked once, at the first install (not on updates or reinstalls).
; A silent install registers it (same default as the question). The app's own setting
; ("Launch at login") turns it off again: the Run value is the one the app itself writes
; (crates/flowdrive-platform/src/windows/mod.rs, RunKey).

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
    ReadRegStr $1 HKCU "${MANUPRODUCTKEY}" "AutostartAsked"
    ${If} $1 == ""
      WriteRegStr HKCU "${MANUPRODUCTKEY}" "AutostartAsked" "1"
      ; Already registered (an earlier version's setting): leave it, do not ask.
      ReadRegStr $1 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "FlowDrive"
      ${If} $1 == ""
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
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "FlowDrive"
    DeleteRegValue HKCU "${MANUPRODUCTKEY}" "AutostartAsked"
  ${EndIf}
!macroend
