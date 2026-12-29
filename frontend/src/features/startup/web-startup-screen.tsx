import { useContext, useLayoutEffect, useRef } from 'react'
import { useTranslation } from 'react-i18next'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent } from '@/components/ui/dialog'
import { useExportNavigation } from '@/features/settings/use-export-navigation'
import { WebServerPane } from '@/features/settings/web-server-pane'
import { WebSignOutButton } from '@/features/web-auth/web-account-security'
import { WebAuthControls } from '@/features/web-auth/web-auth-controls'
import { WebBrandMark } from '@/features/web-auth/web-branding-chrome'
import { WebInstanceSecurityContext } from '@/features/web-auth/web-instance-security-context'
import type { MailxClient } from '@/lib/mailx-client'
import type { StartupStatus } from '@/generated/startup'
import { t } from '@/i18n'
import { startupReason } from './web-startup-reason'

function StartupServerSettings({ client, ready, close }: { client: MailxClient; ready: boolean; close: () => void }) {
  const scroll = useRef<HTMLDivElement>(null)
  const navigation = useExportNavigation(scroll)
  const back = navigation.page ? navigation.back : close
  return <main className="app-canvas flex h-svh flex-col bg-(--settings-canvas) text-foreground"
    onKeyDown={event => {
      // Escape inside a portaled picker belongs to that dialog.
      if (event.key === 'Escape' && !event.defaultPrevented && event.currentTarget.contains(event.target as Node)) {
        if (navigation.page) navigation.stepBack()
        else close()
      }
    }}>
    <header className="mx-auto flex w-full max-w-2xl items-center justify-between gap-3 px-6 py-4">
      <h1 className="text-lg font-semibold">{t(navigation.page ? 'settings:exports.title' : 'settings:webServer.title')}</h1>
      <Button autoFocus key={navigation.page ? 'exports' : 'server'} size="sm" variant="outline" onClick={back}>
        {t(navigation.page ? 'settings:exports.backToServer' : ready ? 'settings:webServer.openWorkbench' : 'settings:webServer.back')}
      </Button>
    </header>
    <div ref={scroll} className="mx-auto min-h-0 w-full max-w-2xl flex-1 overflow-y-auto">
      <WebServerPane client={client} exportsNav={navigation} />
    </div>
  </main>
}

export function WebStartupScreen({ client, overlay, showSettings, setShowSettings, status, queryFailed, retrying, onAction }: {
  client: MailxClient
  overlay: boolean
  showSettings: boolean
  setShowSettings: (open: boolean) => void
  status: StartupStatus | null
  queryFailed: boolean
  retrying: boolean
  onAction: () => void
}) {
  useTranslation()
  const branding = useContext(WebInstanceSecurityContext)?.branding
  const failure = status?.state === 'failed' && !queryFailed ? status : null
  const dialog = useRef<HTMLDivElement>(null)

  useLayoutEffect(() => {
    if (!overlay) return
    // Inert covers the workspace, but its menus can be portaled to the body
    // and its shortcuts (including Ctrl+Enter to send) listen on the window.
    const block = (event: Event) => {
      const target = event.target
      // Base UI appends nested dialogs inside this overlay's portal, beside its popup.
      const portal = dialog.current?.closest('[data-slot="dialog-portal"]')
      if (target instanceof Element && (portal?.contains(target) || dialog.current?.contains(target) || target.closest('[data-web-auth-languages]'))) return
      event.preventDefault()
      event.stopImmediatePropagation()
    }
    const events = ['keydown', 'keyup', 'click', 'pointerdown', 'beforeinput', 'paste', 'cut', 'drop', 'submit']
    for (const name of events) window.addEventListener(name, block, true)
    return () => { for (const name of events) window.removeEventListener(name, block, true) }
  }, [overlay])

  const screen = showSettings ? (
    <StartupServerSettings client={client} ready={status?.state === 'ready'} close={() => setShowSettings(false)} />
  ) : (
    <main className="app-canvas flex h-svh flex-col items-center overflow-y-auto bg-sidebar px-5 py-16 text-foreground">
      <WebAuthControls recordPreauth />
      <div className="my-auto flex w-full max-w-sm flex-col items-center gap-5 text-center">
        <WebBrandMark branding={branding} width={56} height={56} className="size-14 rounded-xl" />
        {queryFailed ? (
          <ErrorNotice
            layout="centered"
            message={t('common:startupStatusFailed')}
            detail={t('common:webStartupQueryHint')}
            actionLabel={t('common:queryAgain')}
            onAction={onAction}
          />
        ) : failure ? (
          <>
            <h1 className="text-lg font-semibold tracking-tight">{t('common:webStartupFailed')}</h1>
            <ErrorNotice
              layout="centered"
              message={startupReason(failure)}
              detail={failure.canRetry ? undefined : t('common:webStartupRecheck')}
              actionLabel={failure.canRetry
                ? t(retrying ? 'common:retrying' : 'common:retryInitialization')
                : t('common:queryAgain')}
              actionDisabled={retrying}
              onAction={onAction}
            />
          </>
        ) : (
          <p role="status" className="text-sm text-muted-foreground">{t('common:webStartupLoading')}</p>
        )}
        <div className="flex flex-wrap justify-center gap-2">
          <Button size="sm" variant="outline" onClick={() => setShowSettings(true)}>
            {t('settings:webServer.open')}
          </Button>
          <WebSignOutButton />
        </div>
      </div>
    </main>
  )
  if (!overlay) return screen
  return (
    <Dialog open>
      <DialogContent
        ref={dialog}
        showCloseButton={false}
        aria-modal="true"
        aria-label={t(queryFailed ? 'common:startupStatusFailed' : failure ? 'common:webStartupFailed' : 'common:webStartupLoading')}
        className="m-0 h-svh max-w-none rounded-none p-0 ring-0 sm:max-w-none"
        onKeyDown={(event) => {
          event.stopPropagation()
          if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) event.preventDefault()
        }}
      >
        {screen}
      </DialogContent>
    </Dialog>
  )
}
