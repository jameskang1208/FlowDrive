; FlowDrive NSIS hooks (Windows).
; WinFsp is a kernel driver: it needs one elevated install. FlowDrive itself
; installs per user, so run the bundled WinFsp MSI only when it is missing
; (one UAC prompt). Users who skip it get a clear message when connecting.

!macro NSIS_HOOK_POSTINSTALL
  ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\WinFsp" "InstallDir"
  StrCmp $0 "" winfsp_check_file 0
  IfFileExists "$0bin\winfsp-x64.dll" winfsp_ok winfsp_check_file
  winfsp_check_file:
  IfFileExists "$PROGRAMFILES32\WinFsp\bin\winfsp-x64.dll" winfsp_ok 0
    DetailPrint "Installing WinFsp (drive letter support)..."
    ExecShellWait "runas" "msiexec.exe" '/i "$INSTDIR\winfsp.msi" /qb INSTALLLEVEL=1000'
  winfsp_ok:
!macroend
