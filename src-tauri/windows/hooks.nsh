!macro NSIS_HOOK_PREINSTALL
  ; 1. Stop prelogin service if running and terminate ALL running kuku-remote-app.exe instances
  ;    (both C:\Program Files\KuKu Remote and legacy <=0.1.8.0012 %LOCALAPPDATA%\KuKu Remote)
  nsExec::ExecToLog 'sc stop KuKuRemotePrelogin'
  nsExec::ExecToLog 'sc stop KuKuRemoteService'
  SetShellVarContext current
  Delete "$APPDATA\KuKuRemote\crash_guard\active_*.json"
  SetShellVarContext all
  nsExec::ExecToLog 'taskkill /F /IM kuku-remote-app.exe /T'
  Sleep 400

  ; 2. Purge legacy <=0.1.8.0012 currentUser installation & stale per-user shortcuts
  SetShellVarContext current
  RMDir /r "$LOCALAPPDATA\KuKu Remote"
  RMDir /r "$LOCALAPPDATA\Programs\KuKu Remote"
  Delete "$DESKTOP\KuKu Remote.lnk"
  Delete "$SMPROGRAMS\KuKu Remote.lnk"
  RMDir /r "$SMPROGRAMS\KuKu Remote"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\KuKu Remote"
  SetShellVarContext all
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; Rewrite any legacy HKCU Run entry to point to the new perMachine $INSTDIR binary
  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "KuKuRemote"
  ${If} $0 != ""
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "KuKuRemote" '"$INSTDIR\kuku-remote-app.exe" --autostart'
  ${EndIf}
  ; Register & start KuKuRemoteService (LocalSystem) so UAC Secure Desktop (WinSta0\Winlogon)
  ; capture and click/keyboard control work immediately after install with zero extra prompts.
  nsExec::ExecToLog '"$INSTDIR\kuku-remote-app.exe" --ensure-windows-service'
  ; Auto-relaunch in the active desktop user's non-elevated session after silent `/S` upgrades so
  ; the user never has to manually click the icon or bypass UAC prompts to get back into KuKu Remote.
  IfSilent 0 kuku_skip_silent_relaunch
    Exec '"$WINDIR\explorer.exe" "$INSTDIR\kuku-remote-app.exe"'
  kuku_skip_silent_relaunch:
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::ExecToLog 'sc stop KuKuRemoteService'
  nsExec::ExecToLog 'sc delete KuKuRemoteService'
  nsExec::ExecToLog 'taskkill /F /IM kuku-remote-app.exe /T'
  Sleep 300
!macroend
