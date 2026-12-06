!ifndef VERSION
  !define VERSION "0.0.0"
!endif

Name "miclip"
OutFile "miclip_${VERSION}_x64-setup.exe"
InstallDir "$LOCALAPPDATA\miclip"
RequestExecutionLevel user
Page directory
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Section "Install"
  ; close a running miclip so the exe can be replaced
  DetailPrint "Closing miclip if it is running..."
  nsExec::Exec 'taskkill /IM miclip.exe /F'
  Pop $0
  Sleep 500

  SetOutPath $INSTDIR
  File /r staging\*.*
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateDirectory "$SMPROGRAMS\miclip"
  CreateShortcut "$SMPROGRAMS\miclip\miclip.lnk" "$INSTDIR\miclip.exe"
  CreateShortcut "$DESKTOP\miclip.lnk" "$INSTDIR\miclip.exe"

  WriteRegStr HKCU "Software\miclip" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\miclip" "DisplayName" "miclip"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\miclip" "UninstallString" "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\miclip" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\miclip" "DisplayIcon" "$INSTDIR\miclip.exe"
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\miclip" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\miclip" "NoRepair" 1
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\uninstall.exe"
  RMDir /r "$INSTDIR"
  Delete "$DESKTOP\miclip.lnk"
  Delete "$SMPROGRAMS\miclip\miclip.lnk"
  RMDir "$SMPROGRAMS\miclip"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\miclip"
  DeleteRegKey HKCU "Software\miclip"
SectionEnd
