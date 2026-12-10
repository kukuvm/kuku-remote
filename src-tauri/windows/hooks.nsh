!macro NSIS_HOOK_PREINSTALL
  ; 1. Stop prelogin & system services cleanly before terminating any leftover GUI processes so
  ;    killing kuku-remote-app.exe never races SCM stop and triggers crash-recovery auto-restart.
  nsExec::ExecToLog 'sc stop KuKuRemotePrelogin'
  nsExec::ExecToLog 'sc stop KuKuRemoteService'
  StrCpy $1 0
  kuku_wait_svc_stop:
    nsExec::Exec 'cmd /C sc query KuKuRemoteService | findstr /R /C:"RUNNING" /C:"STOP_PENDING" /C:"START_PENDING"'
    Pop $0
    ${If} $0 != 0
      Goto kuku_svc_stopped
    ${EndIf}
    IntOp $1 $1 + 1
    ${If} $1 < 15
      Sleep 200
      Goto kuku_wait_svc_stop
    ${EndIf}
  kuku_svc_stopped:
  SetShellVarContext current
  Delete "$APPDATA\KuKuRemote\crash_guard\active_*.json"
  SetShellVarContext all
  ; Never pass /T so if kuku-remote-app.exe was the direct parent that elevated this installer,
  ; taskkill does not terminate the running NSIS setup process tree itself.
  nsExec::ExecToLog 'taskkill /F /IM kuku-remote-app.exe'
  Sleep 250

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
    Exec '"$WINDIR\explorer.exe" "$INSTDIR\kuku-remote-app.exe" --ota-relaunch --handoff'
  kuku_skip_silent_relaunch:
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::ExecToLog 'sc stop KuKuRemoteService'
  nsExec::ExecToLog 'sc delete KuKuRemoteService'
  nsExec::ExecToLog 'taskkill /F /IM kuku-remote-app.exe'
  Sleep 300
!macroend
