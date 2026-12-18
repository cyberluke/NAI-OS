; NAI OS installer hooks: wire the auto-start scheduled task into install.
;
; The logon task (`\NAI OS\NAI OS Service`) is registered by the product's
; own `nai-os-service.exe install` command — never hand-rolled in NSIS, so
; the task XML lives in exactly one place (Rust TaskSchedulerHelper). The
; installer runs elevated (perMachine), which is precisely the context the
; service install needs (machine PATH + task registration).
;
; Referenced from src/tauri.conf.json -> bundle.windows.nsis.installerHooks.

!define NAI_HOOKS_SOURCE_DIR "${__FILEDIR__}"

!macro NAI_STOP_SERVICE SCRIPT
  ExecWait 'powershell.exe -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "${SCRIPT}" -InstallDir "$INSTDIR"' $0
  ${If} $0 <> 0
    DetailPrint "NAI OS Service is still running; installation files were left intact."
    Abort
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  InitPluginsDir
  File /oname=$PLUGINSDIR\nai-stop-service.ps1 "${NAI_HOOKS_SOURCE_DIR}\..\static\installer\stop-service.ps1"
  !insertmacro NAI_STOP_SERVICE "$PLUGINSDIR\nai-stop-service.ps1"
  SetOutPath "$INSTDIR"
  File /a "${NAI_HOOKS_SOURCE_DIR}\..\..\sluhk.dll"
  File /a "${NAI_HOOKS_SOURCE_DIR}\..\..\SHA256SUMS"
  File /a "${NAI_HOOKS_SOURCE_DIR}\..\..\SHA256SUMS.sig"
!macroend

!macro NSIS_HOOK_POSTINSTALL
  DetailPrint "Registering NAI OS Service (auto-start scheduled task)..."
  ExecWait '"$INSTDIR\nai-os-service.exe" install' $0
  ${If} $0 <> 0
    DetailPrint "nai-os-service.exe install failed with exit code $0"
  ${EndIf}
  ${If} $UpdateMode <> 1
    Exec 'powershell.exe -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "$INSTDIR\static\installer\install-auto-apps.ps1"'
  ${EndIf}
  !insertmacro UPDATEFILEASSOC
!macroend

; Runs before the uninstall section deletes the binaries, so the service
; executable is still on disk.
!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro NAI_STOP_SERVICE "$INSTDIR\static\installer\stop-service.ps1"
  DetailPrint "Removing NAI OS Service (auto-start scheduled task)..."
  ExecWait '"$INSTDIR\nai-os-service.exe" uninstall' $0
  ${If} $0 <> 0
    DetailPrint "nai-os-service.exe uninstall failed with exit code $0"
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  Delete "$INSTDIR\sluhk.dll"
  Delete "$INSTDIR\SHA256SUMS"
  Delete "$INSTDIR\SHA256SUMS.sig"
  !insertmacro UPDATEFILEASSOC
!macroend
