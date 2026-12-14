!ifndef MAINBINARYNAME
  !define MAINBINARYNAME "mailx-desktop"
!endif

!macro NSIS_HOOK_POSTINSTALL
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
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; Remove only MailX-owned keys; never delete the shared `Software\Classes\mailto`.
  DeleteRegValue SHCTX "Software\RegisteredApplications" "MailX"
  DeleteRegKey SHCTX "Software\Clients\Mail\MailX"
  DeleteRegKey SHCTX "Software\Classes\MailX.mailto"
!macroend
