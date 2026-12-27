; The regular build integrates only with the current Windows account.
!define PROGRAM_DIR "$LOCALAPPDATA\Programs\Core Launcher"
!define FORMER_DIR "$LOCALAPPDATA\Programs\Minecraft Core Rust"
!define UPDATE_DIR "$APPDATA\Minecraft Core Rust\updates"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\MinecraftCoreRust"

!macro SetupUnavailable
    MessageBox MB_OK|MB_ICONSTOP "Core Launcher couldn't open setup. Run a fresh copy of the installer to repair it. Your data and games were kept."
!macroend

!macro RestartUnavailable
    MessageBox MB_OK|MB_ICONEXCLAMATION "Core Launcher was installed. Open it from the Start menu to continue."
!macroend

; This only selects the screen. The staged native process independently
; verifies the registration, release files and new install before cleanup.
!macro DetectOriginal
    ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ade4bf3b-9814-5be8-858f-034b41fd69d2" "DisplayName"
    StrCmp $0 "Minecraft Core" 0 +2
    StrCpy $mode "replace"
!macroend

!macro RegisterApp
    ; Set the native notification identity. Fall back to a normal shortcut.
    ClearErrors
    ExecWait '"$INSTDIR\minecraft-core.exe" --register-shortcut' $0
    IfErrors basic
    StrCmp $0 0 registered
    basic:
    ClearErrors
    CreateShortcut "$SMPROGRAMS\Core Launcher.lnk" "$INSTDIR\minecraft-core.exe"
    registered:
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "Core Launcher"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Core Launcher"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\minecraft-core.exe"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
!macroend

!macro RemoveShortcuts
    ReadRegStr $0 HKCU "${UNINSTALL_KEY}" "InstallLocation"
    StrCmp $0 "$INSTDIR" 0 shortcuts_done
    IfFileExists "$INSTDIR\minecraft-core.exe" 0 shortcuts_done
    ExecWait '"$INSTDIR\minecraft-core.exe" --unregister-shortcuts' $0
    IfErrors failed
    StrCmp $0 0 shortcuts_done failed
    shortcuts_done:
    ClearErrors
!macroend

!macro UnregisterApp
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Minecraft Core Rust"
    DeleteRegKey HKCU "${UNINSTALL_KEY}"
    ReadRegStr $4 HKCU "${UNINSTALL_KEY}" "InstallLocation"
    StrCmp $4 "" +2
    Goto failed
!macroend
