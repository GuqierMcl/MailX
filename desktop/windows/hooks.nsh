!include "LogicLib.nsh"

; Note: Tauri's `installer.nsi` includes this file BEFORE defining PRODUCTNAME,
; MAINBINARYNAME, MANUPRODUCTKEY, STARTMENUFOLDER, etc. Never place top-level
; `!define` directives for Tauri symbols outside `!macro ... !macroend`, or
; `makensis` will abort with "already defined" during `tauri build`.

!macro _MailXRefreshShortcutIfExists ShortcutPath
  ${If} ${FileExists} "${ShortcutPath}"
    CreateShortcut "${ShortcutPath}" "$INSTDIR\${MAINBINARYNAME}.exe"
    !ifmacrodef SetLnkAppUserModelId
      !insertmacro SetLnkAppUserModelId "${ShortcutPath}"
    !endif
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  !define /ifndef PRODUCTNAME "MailX"
  !define /ifndef MANUPRODUCTKEY "Software\MailX\MailX"

  ; Migrate legacy `<= 0.7.0` custom install directories stored under
  ; `Software\mailxapp\MailX` (before `bundle.publisher` was set to `"MailX"`).
  ; Only run in non-interactive update/passive/silent modes so interactive GUI
  ; installs always honor the folder the user just chose on the Directory page.
  ${If} $UpdateMode = 1
  ${OrIf} $PassiveMode = 1
  ${OrIf} ${Silent}
    ReadRegStr $R8 SHCTX "${MANUPRODUCTKEY}" ""
    ${If} $R8 == ""
      ReadRegStr $R9 SHCTX "Software\mailxapp\${PRODUCTNAME}" ""
      ${If} $R9 != ""
      ${AndIf} ${FileExists} "$R9\*.*"
        StrCpy $INSTDIR "$R9"
        SetOutPath "$INSTDIR"
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !define /ifndef MAINBINARYNAME "mailx-desktop"
  !define /ifndef PRODUCTNAME "MailX"

  ; Register MailX as a selectable Default Programs email handler for `mailto:`
  ; under SHCTX (HKCU for currentUser installs) without touching the shared
  ; `Software\Classes\mailto` key.
  WriteRegStr SHCTX "Software\Classes\MailX.mailto" "" "URL:MailTo Protocol"
  WriteRegStr SHCTX "Software\Classes\MailX.mailto" "URL Protocol" ""
  WriteRegStr SHCTX "Software\Classes\MailX.mailto\DefaultIcon" "" '"$INSTDIR\${MAINBINARYNAME}.exe",0'
  WriteRegStr SHCTX "Software\Classes\MailX.mailto\shell\open\command" "" '"$INSTDIR\${MAINBINARYNAME}.exe" "%1"'

  WriteRegStr SHCTX "Software\Clients\Mail\MailX" "" "MailX"
  WriteRegStr SHCTX "Software\Clients\Mail\MailX\Capabilities" "ApplicationName" "MailX"
  WriteRegStr SHCTX "Software\Clients\Mail\MailX\Capabilities" "ApplicationDescription" "The local-first, AI-native email client"
  WriteRegStr SHCTX "Software\Clients\Mail\MailX\Capabilities\URLAssociations" "mailto" "MailX.mailto"

  WriteRegStr SHCTX "Software\RegisteredApplications" "MailX" "Software\Clients\Mail\MailX\Capabilities"

  ; Clean up the obsolete pre-0.7.1 publisher install-location key so future
  ; updates read only `${MANUPRODUCTKEY}`.
  DeleteRegKey SHCTX "Software\mailxapp\${PRODUCTNAME}"
  DeleteRegKey /ifempty SHCTX "Software\mailxapp"

  ; Refresh existing shortcuts so users whose install directory changed (for
  ; example across 0.7.0 -> 0.7.1+) do not keep launching an older binary.
  ; Guarded by `${FileExists}` so deleted shortcuts are never recreated.
  SetOutPath "$INSTDIR"
  !insertmacro _MailXRefreshShortcutIfExists "$SMPROGRAMS\${PRODUCTNAME}.lnk"
  !ifdef STARTMENUFOLDER
    !if "${STARTMENUFOLDER}" != ""
      !insertmacro _MailXRefreshShortcutIfExists "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk"
    !endif
  !endif
  !insertmacro _MailXRefreshShortcutIfExists "$DESKTOP\${PRODUCTNAME}.lnk"

  ; Refresh existing login autostart entry (owned by `desktop/src/autostart/windows.rs`
  ; under HKCU) without touching `StartupApproved\Run`.
  ReadRegStr $R8 HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "com.mailxapp.desktop.autostart"
  ${If} $R8 != ""
    WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "com.mailxapp.desktop.autostart" '"$INSTDIR\${MAINBINARYNAME}.exe" --mailx-autostart'
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  !define /ifndef PRODUCTNAME "MailX"

  ; Remove only MailX-owned keys; never delete the shared `Software\Classes\mailto`.
  DeleteRegValue SHCTX "Software\RegisteredApplications" "MailX"
  DeleteRegKey SHCTX "Software\Clients\Mail\MailX"
  DeleteRegKey SHCTX "Software\Classes\MailX.mailto"
  DeleteRegKey SHCTX "Software\mailxapp\${PRODUCTNAME}"
  DeleteRegKey /ifempty SHCTX "Software\mailxapp"
!macroend
