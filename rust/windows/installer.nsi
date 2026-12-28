; NSIS handles the per-user program and shell registration. The visible
; wizard is the launcher's Rust UI, staged in this process's private temp dir.
Unicode true
RequestExecutionLevel user
!include "FileFunc.nsh"
!include "integration.nsh"

Name "Core Launcher"
OutFile "${OUTPUT}"
InstallDir "${PROGRAM_DIR}"
Icon "..\..\build-resources\icon.ico"
UninstallIcon "..\..\build-resources\icon.ico"
SetCompressor /SOLID lzma
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "Core Launcher"
VIAddVersionKey "FileDescription" "Core Launcher native installer"
VIAddVersionKey "CompanyName" "Core Launcher"
VIAddVersionKey "LegalCopyright" "Core Launcher contributors"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
Page instfiles
UninstPage instfiles

Var interactive
Var handle
Var windowHandle
Var mode
Var launcherUpdate

!macro StartWizard
    IfSilent +2
    StrCpy $interactive 1
    SetSilent silent
    SetShellVarContext current
!macroend

Function .onInit
    !insertmacro StartWizard
    ; Keep a previous native installation in place, unless /D= was given.
    StrCmp $INSTDIR "${PROGRAM_DIR}" 0 selected
    IfFileExists "$INSTDIR\Uninstall.exe" selected
    IfFileExists "${FORMER_DIR}\Uninstall.exe" 0 selected
    IfFileExists "${FORMER_DIR}\minecraft-core.exe" 0 selected
    StrCpy $INSTDIR "${FORMER_DIR}"
    selected:
    ${GetParameters} $0
    ClearErrors
    ${GetOptions} "$0" "/WAITPID=" $1
    IfErrors done
    IntOp $1 $1 + 0
    IntCmp $1 0 done done
    ; Native launchers already send this single argument after consent and
    ; verification. The process may have exited before setup reaches .onInit.
    StrCmp $0 "/WAITPID=$1" 0 wait_previous
    StrCmp $EXEDIR "${UPDATE_DIR}" 0 wait_previous
    StrCmp $EXEFILE "Core-Launcher-Setup-${VERSION}.exe" 0 wait_previous
    StrCpy $launcherUpdate 1
    wait_previous:
    System::Call 'kernel32::OpenProcess(i 0x100000, i 0, i r1) p .r2'
    StrCmp $2 0 done
    System::Call 'kernel32::WaitForSingleObject(p r2, i 90000) i .r3'
    System::Call 'kernel32::CloseHandle(p r2)'
    StrCmp $3 0 done
    StrCmp $interactive 1 0 +2
    MessageBox MB_OK "Close Core Launcher before installing the update."
    SetErrorLevel 2
    Quit
    done:
FunctionEnd

Function un.onInit
    !insertmacro StartWizard
FunctionEnd

; StdUtils in the pinned Unicode NSIS bundle returns hProc:<hex>. Keep that
; token for WaitForProcEx. Poll its process handle so closing or crashing the
; wizard before Apply never installs or removes anything.
!macro AwaitDecision
    StrCmp $interactive 1 0 approved
    ClearErrors
    FileOpen $0 "$PLUGINSDIR\setup" w
    IfErrors no_window
    FileClose $0
    Push "$PLUGINSDIR\CoreSetup.exe"
    Push "open"
    Push '--setup-window $mode "$INSTDIR"'
    StdUtils::ExecShellWaitEx /NOUNLOAD
    Pop $0
    Pop $handle
    StrCmp $0 "ok" 0 no_window
    StrCpy $1 $handle 6
    StrCmp $1 "hProc:" 0 no_window
    StrCpy $1 $handle "" 6
    StrCpy $windowHandle "0x$1"
    wait:
    System::Call 'kernel32::WaitForSingleObject(p $windowHandle, i 50) i .r0'
    StrCmp $0 258 running
    StrCmp $0 0 0 no_window
    Push $handle
    StdUtils::WaitForProcEx /NOUNLOAD
    Pop $0
    StrCmp $0 1 cancelled
    StrCmp $0 2 cancelled
    Goto no_window
    running:
    IfFileExists "$PLUGINSDIR\apply" approved wait
    cancelled:
    SetErrorLevel 1
    Quit
    no_window:
    StrCmp $mode "replace-silent" no_prompt
    !insertmacro SetupUnavailable
    no_prompt:
    SetErrorLevel 3
    Quit
    approved:
    ClearErrors
!macroend

; Only acknowledge success once Windows has finished. A failed operation or
; a silent uninstall can never grant permission to erase user data.
!macro FinishWizard status
    StrCpy $9 0
    StrCmp $interactive 1 0 finished_${status}
    FileOpen $0 "$PLUGINSDIR\${status}" w
    FileClose $0
    Push $handle
    StdUtils::WaitForProcEx /NOUNLOAD
    Pop $9
    finished_${status}:
!macroend

; Check the whole program before touching the first file. Request DELETE
; access without deleting anything. Never overwrite links or directories.
!macro CheckFile name label
    IfFileExists "$INSTDIR\${name}" 0 checked_${label}
    System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\${name}") i .r3'
    IntOp $3 $3 & 0x411
    StrCmp $3 0 0 failed
    System::Call 'kernel32::CreateFileW(w "$INSTDIR\${name}", i 0x10000, i 7, p 0, i 3, i 0x200000, p 0) p .r3'
    IntCmp $3 -1 failed
    System::Call 'kernel32::CloseHandle(p r3)'
    checked_${label}:
!macroend

!macro CheckProgramFiles
    !insertmacro CheckFile "minecraft-core.exe" program
    !insertmacro CheckFile "Third-party notices.txt" notices
    !insertmacro CheckFile "Uninstall.exe" uninstaller
    ClearErrors
!macroend

; A reader can briefly lock a file after preflight, especially when the
; shortcut helper has just run from the installed executable. Only retry
; access or sharing failures. Never defer deletion to a reboot or delete
; a second time after Windows has accepted the first request.
!macro RemoveInstalledFile name label
    StrCpy $5 40
    StrCpy $6 0
    check_${label}:
    System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\${name}") i .r3 ?e'
    Pop $4
    StrCmp $3 -1 0 present_${label}
    StrCmp $4 2 removed_${label}
    StrCmp $4 3 removed_${label} error_${label}
    present_${label}:
    IntOp $3 $3 & 0x411
    StrCmp $3 0 0 failed
    StrCmp $6 1 wait_${label}
    System::Call 'kernel32::DeleteFileW(w "$INSTDIR\${name}") i .r3 ?e'
    Pop $4
    StrCmp $3 0 error_${label}
    StrCpy $6 1
    Goto check_${label}
    error_${label}:
    StrCmp $4 5 wait_${label}
    StrCmp $4 32 wait_${label}
    StrCmp $4 33 0 failed
    wait_${label}:
    StrCmp $5 0 failed
    IntOp $5 $5 - 1
    Sleep 100
    Goto check_${label}
    removed_${label}:
    ClearErrors
!macroend

Section "Core Launcher"
    InitPluginsDir
    SetOutPath "$PLUGINSDIR"
    File /oname=CoreSetup.exe "${INPUT}\minecraft-core.exe"
    StrCpy $mode "install"
    IfFileExists "$INSTDIR\minecraft-core.exe" 0 +2
    StrCpy $mode "update"
    !insertmacro DetectOriginal
    ; Both kinds of replacement must hold the original files until the
    ; new installation is registered. A /S replacement uses no window.
    StrCmp $mode "replace" 0 start
    StrCmp $interactive 1 start
    StrCpy $mode "replace-silent"
    StrCpy $interactive 1
    start:
    ; Only continue a native in-place update. Keep manual installs, silent
    ; deployment and retirement of an Electron installation separate.
    StrCmp $launcherUpdate 1 0 show_window
    StrCmp $interactive 1 0 show_window
    StrCmp $mode "update" 0 show_window
    StrCmp $INSTDIR "${PROGRAM_DIR}" installed
    StrCmp $INSTDIR "${FORMER_DIR}" 0 show_window
    installed:
    IfFileExists "$INSTDIR\Uninstall.exe" 0 show_window
    StrCpy $mode "update-auto"
    show_window:
    !insertmacro AwaitDecision
    SetOutPath "$INSTDIR"
    IfErrors failed
    !insertmacro CheckProgramFiles
    ; Replace a complete executable only after copying on the target volume.
    GetTempFileName $2 "$INSTDIR"
    IfErrors failed
    System::Call 'kernel32::CopyFileW(w "$PLUGINSDIR\CoreSetup.exe", w r2, i 0) i .r3'
    StrCmp $3 0 copy_failed
    System::Call 'kernel32::MoveFileExW(w r2, w "$INSTDIR\minecraft-core.exe", i 9) i .r3'
    StrCmp $3 0 copy_failed
    SetOverwrite on
    File "${INPUT}\Third-party notices.txt"
    WriteUninstaller "$INSTDIR\Uninstall.exe"
    IfErrors failed
    !insertmacro RegisterApp
    IfErrors failed
    !insertmacro FinishWizard done
    StrCmp $9 0 success
    StrCmp $9 42 0 incomplete
    ClearErrors
    Exec '"$INSTDIR\minecraft-core.exe"'
    IfErrors 0 success
    !insertmacro RestartUnavailable
    Goto incomplete
    success:
    SetErrorLevel 0
    Goto exit
    copy_failed:
    Delete "$2"
    failed:
    !insertmacro FinishWizard failed
    incomplete:
    SetErrorLevel 2
    exit:
SectionEnd

Section "Uninstall"
    InitPluginsDir
    SetOutPath "$PLUGINSDIR"
    StrCmp $interactive 1 0 remove
    ; Keep the UI alive while deleting the installed executable.
    System::Call 'kernel32::CopyFileW(w "$INSTDIR\minecraft-core.exe", w "$PLUGINSDIR\CoreSetup.exe", i 1) i .r3'
    StrCmp $3 0 no_window
    StrCpy $mode "remove"
    !insertmacro AwaitDecision
    remove:
    !insertmacro CheckProgramFiles
    !insertmacro RemoveShortcuts
    !insertmacro RemoveInstalledFile "minecraft-core.exe" program
    !insertmacro RemoveInstalledFile "Third-party notices.txt" notices
    !insertmacro UnregisterApp
    !insertmacro RemoveInstalledFile "Uninstall.exe" uninstaller
    RMDir "$INSTDIR"
    !insertmacro FinishWizard done
    StrCmp $9 0 success
    SetErrorLevel 2
    Goto exit
    success:
    SetErrorLevel 0
    Goto exit
    failed:
    !insertmacro FinishWizard failed
    SetErrorLevel 2
    exit:
SectionEnd
