import { useCallback, useEffect, useRef, useState } from 'react'
import { QueryClientProvider } from '@tanstack/react-query'
import { AppearanceSync } from '@/features/settings/settings-queries'
import { InstalledUpdateNotice } from '@/features/updater/installed-update-notice'
import { UpdaterProvider } from '@/features/updater/updater-provider'
import { UpdaterTitleBar } from '@/features/updater/updater-title-bar'
import { Toaster } from '@/components/ui/toast'
import { TooltipProvider } from '@/components/ui/tooltip'
import { t } from '@/i18n'
import { ErrorNotice } from '@/components/error-notice'
import { FailureBoundary } from '@/components/failure-boundary'
import { reportFailureTo } from '@/lib/report-failure'
import { StartupGate } from '@/features/startup/startup-gate'
import { Workbench } from '@/features/mail/workbench'
import { resetGaveUp } from '@/features/mail/preview-gave-up'
import { ComposerApp } from '@/features/composer/composer-app'
import { TitleBar, TitleBarSlotsProvider } from '@/features/window-chrome/title-bar'
import {
  createDesktopWindowHost,
  createPreviewWindowHost,
  previewPlatformFromUrl,
} from '@/features/window-chrome/window-host'
import { host, mockSeed, transport } from '@/lib/host'
import { createDesktopClient, type MailxClient } from '@/lib/mailx-client'
import { createHttpClient } from '@/lib/http-client'
import { composerScheduledAt, windowRole } from '@/lib/composer-window'
import { createQueryClient } from '@/lib/query-client'
import { resetSettingsCache } from '@/lib/settings-cache'
import { preloadMailBodyEditor } from '@/features/composer/mail-body-editor-loader'
import { SettingsSync } from '@/i18n/settings-sync'
import { createDesktopLifecycleClient, createPreviewLifecycleClient } from '@/features/lifecycle/lifecycle-client'
import { LifecycleProvider } from '@/features/lifecycle/lifecycle-provider'
import { ApplicationMenuActions, PreferencesMenuActions } from '@/features/settings/application-menu-actions'
import { WebLoginAlerts } from '@/features/web-auth/login-alerts'
import { McpOAuthConsentPage } from '@/features/web-auth/mcp-oauth-consent-page'
import { WebAuthGate } from '@/features/web-auth/web-auth-gate'
import { ExportHost } from '@/features/attachment-export/actions'
import { WebNotificationsSync } from '@/features/notifications/web-notifications'
import { AccountIconSourceProvider } from '@/features/accounts/account-avatar'

// A plain browser in development gets synthetic data so the UI can be designed without the desktop host.
// `?composer=<id>` previews a composer window: that tab's own mock has no such draft, so it
// starts one (blank, first account). "Opening" a composer from the main preview opens such a tab.
const localClient = import.meta.env.DEV && transport === 'mock'
  ? await import('@/lib/mock-client').then(({ createMockClient, seedPreviewOutbox }) => {
    const client = createMockClient({
      seed: mockSeed(),
      resolveDraft: () => null,
      onOpenComposer: (draft, fresh, scheduledAt) => {
        const params = new URLSearchParams(window.location.search)
        params.set('composer', draft.id)
        if (fresh) params.set('fresh', '1')
        else params.delete('fresh')
        if (scheduledAt) params.set('scheduledAt', scheduledAt)
        else params.delete('scheduledAt')
        window.open(`${window.location.pathname}?${params}`, `composer-${draft.id}`, 'popup,width=760,height=680')
      },
    })
    // Browser preview only: `?seed=outbox` fills the mock with a draft and with sends that end failed,
    // unknown and waiting for a retry, so the drafts and outbox views can be looked at.
    if (mockSeed() === 'outbox') {
      void seedPreviewOutbox(client)
    }
    return client
  })
  : transport === 'http' ? null : createDesktopClient()

const previewPlatform = import.meta.env.DEV ? previewPlatformFromUrl(window.location.search) : null
const role = windowRole()

function createWindowClients(client: MailxClient) {
  const previewLifecycle = role.kind === 'main' && previewPlatform && host === 'browser'
    ? createPreviewLifecycleClient(previewPlatform, client, previewPlatform === 'macos' || new URLSearchParams(window.location.search).get('tray') !== 'unavailable')
    : null
  const lifecycle = previewLifecycle ?? createDesktopLifecycleClient()
  const windowHost = previewPlatform ? createPreviewWindowHost(previewPlatform, () => { void previewLifecycle?.requestClose() }) : createDesktopWindowHost()
  return { client, queryClient: createQueryClient(), lifecycle, windowHost, previewLifecycle }
}

const localWindow = localClient && createWindowClients(localClient)

// Start the editor in this WebView before rendering/reading the draft. The main
// window still never imports the engine. Composer displays any load failure.
if (role.kind === 'composer') void preloadMailBodyEditor().catch(() => undefined)

function createWebSessionClients(generation = 0) {
  const controller = new AbortController()
  return { ...createWindowClients(createHttpClient(controller.signal)), controller, generation }
}

function WebApp() {
  const [clients, setClients] = useState(createWebSessionClients)
  const active = useRef(clients)
  const discardSessionState = useCallback(() => {
    // Revoke the old client before the gate publishes a new instance's CSRF token.
    // Late callbacks retain their own cache even if they write after clear().
    const { controller, queryClient, generation } = active.current
    controller.abort()
    queryClient.clear()
    resetSettingsCache(queryClient)
    resetGaveUp()
    active.current = createWebSessionClients(generation + 1)
    setClients(active.current)
  }, [])

  const { client, queryClient } = clients
  const authorizing = window.location.pathname === '/oauth/authorize'
  return (
    <>
      <Toaster />
      <WebAuthGate onSessionExpired={discardSessionState}>
        {(owner) => (
          <QueryClientProvider key={clients.generation} client={queryClient}>
            <StartupGate client={client} preloadMail={!authorizing}>
              {authorizing ? (
                <>
                  <SettingsSync client={client} />
                  <AppearanceSync client={client} importLegacy={false} />
                  <McpOAuthConsentPage owner={owner} client={client} />
                </>
              ) : <AuthenticatedWorkbench {...clients} />}
            </StartupGate>
          </QueryClientProvider>
        )}
      </WebAuthGate>
    </>
  )
}

function App() {
  if (!localWindow) return <WebApp />
  const { client, queryClient, windowHost } = localWindow

  if (role.kind === 'composer') {
    return (
      <QueryClientProvider client={queryClient}>
        <AccountIconSourceProvider client={client}>
          <SettingsSync client={client} />
          <AppearanceSync client={client} importLegacy={false} />
          <Toaster />
          <TitleBarSlotsProvider>
            <TooltipProvider>
              <ComposerApp client={client} draftId={role.draftId} fresh={role.fresh} initialScheduledAt={composerScheduledAt()} host={windowHost} />
            </TooltipProvider>
          </TitleBarSlotsProvider>
        </AccountIconSourceProvider>
      </QueryClientProvider>
    )
  }

  return (
    <QueryClientProvider client={queryClient}>
      <Toaster />
      <AuthenticatedWorkbench {...localWindow} />
    </QueryClientProvider>
  )
}

function AuthenticatedWorkbench({ client, lifecycle, windowHost, previewLifecycle }: ReturnType<typeof createWindowClients>) {
  const previewCloseRequested = useRef(false)
  useEffect(() => {
    if (!previewLifecycle || previewCloseRequested.current || new URLSearchParams(window.location.search).get('close') !== '1') return
    previewCloseRequested.current = true
    void previewLifecycle.requestClose()
  }, [previewLifecycle])

  const workbench = (
    <>
      <Workbench client={client} />
      <PreferencesMenuActions />
      <InstalledUpdateNotice client={client} host={windowHost} />
    </>
  )

  return (
    <AccountIconSourceProvider client={client}>
      <SettingsSync client={client} />
      {/* Desktop appearance and window controls stay available during local startup. */}
      <AppearanceSync client={client} />
      {transport === 'http' && <>
        <WebNotificationsSync client={client} />
        <WebLoginAlerts client={client} />
      </>}
      <LifecycleProvider client={lifecycle}>
        <ApplicationMenuActions client={client} />
        <TitleBarSlotsProvider>
          {/* One provider for the whole window: after the first tooltip, neighbours open without the delay. */}
          <TooltipProvider>
            <div className="app-canvas flex h-svh flex-col overflow-hidden bg-sidebar text-foreground">
              <TitleBar host={windowHost} />
              {/* Settings → About reads the update state. */}
              <UpdaterProvider client={client}>
                <UpdaterTitleBar client={client} />
                {/* The island's shadow extends upward onto the title-bar canvas. */}
                <div className="relative min-h-0 flex-1">
                  {/* Last resort: the title bar stays usable and the window can reload. */}
                  <FailureBoundary area="app" onFailure={reportFailureTo(client)} fallback={() => (
                    <div className="absolute inset-0 flex flex-col">
                      <ErrorNotice layout="centered" message={t('common:appFailed')} detail={t('common:appFailedDetail')}
                        actionLabel={t('common:reload')} onAction={() => window.location.reload()} />
                    </div>
                  )}>
                    {transport === 'http' ? <ExportHost client={client}>{workbench}</ExportHost> : <StartupGate client={client}>{workbench}</StartupGate>}
                  </FailureBoundary>
                </div>
              </UpdaterProvider>
            </div>
          </TooltipProvider>
        </TitleBarSlotsProvider>
      </LifecycleProvider>
    </AccountIconSourceProvider>
  )
}

export default App
