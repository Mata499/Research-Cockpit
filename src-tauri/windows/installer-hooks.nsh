!macro NSIS_HOOK_PREUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    IfFileExists "$INSTDIR\uninstall\remove-user-data.ps1" 0 cleanup_script_missing
      DetailPrint "Removing the configured external data root..."
      nsExec::ExecToLog '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$INSTDIR\uninstall\remove-user-data.ps1" -BundleId "${BUNDLEID}"'
      Pop $0
      ${If} $0 <> 0
        DetailPrint "The external data root could not be removed. Exit code: $0"
        MessageBox MB_ICONEXCLAMATION|MB_OK "The application was uninstalled, but its external data folder could not be deleted. Please remove it manually after checking the uninstall log."
      ${EndIf}
      Goto cleanup_script_done
    cleanup_script_missing:
      DetailPrint "External data cleanup helper was not found."
    cleanup_script_done:
  ${EndIf}
!macroend
