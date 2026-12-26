import { useCallback, useEffect, useRef, useState } from 'react'
import { QueryClientProvider, useQueryClient } from '@tanstack/react-query'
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
import { createMockClient, seedPreviewOutbox } from '@/lib/mock-client'
import { createQueryClient } from '@/lib/query-client'
import { resetSettingsCache } from '@/lib/settings-cache'
import { preloadMailBodyEditor } from '@/features/composer/mail-body-editor-loader'
import { SettingsSync } from '@/i18n/settings-sync'
import { createDesktopLifecycleClient, createPreviewLifecycleClient } from '@/features/lifecycle/lifecycle-client'
import { LifecycleProvider } from '@/features/lifecycle/lifecycle-provider'
import { ApplicationMenuActions, PreferencesMenuActions } from '@/features/settings/application-menu-actions'
import { McpOAuthConsentPage } from '@/features/web-auth/mcp-oauth-consent-page'
import { WebAuthGate } from '@/features/web-auth/web-auth-gate'
import { WebNotificationsSync } from '@/features/notifications/web-notifications'
import { AccountIconSourceProvider } from '@/features/accounts/account-avatar'

// A plain browser in development gets synthetic data so the UI can be designed without the desktop host.
// `?composer=<id>` previews a composer window: that tab's own mock has no such draft, so it
// starts one (blank, first account). "Opening" a composer from the main preview opens such a tab.
const localClient = transport === 'mock'
  ? createMockClient({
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
  : transport === 'http' ? null : createDesktopClient()

// Browser preview only: `?seed=outbox` fills the mock with a draft and with sends that end failed,
// unknown and waiting for a retry, so the drafts and outbox views can be looked at.
if (localClient && transport === 'mock' && mockSeed() === 'outbox') {
  void seedPreviewOutbox(localClient)
}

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

/**
 * The event stream can resume after a gap (server restart, proxy drop, lagged
 * broadcast). Anything cached may have been missed, so re-read it all.
 */
function WebResyncInvalidation({ client }: { client: MailxClient }) {
  const queryClient = useQueryClient()
  useEffect(() => client.onResync(() => {
    void queryClient.invalidateQueries()
  }), [client, queryClient])
  return null
}

function createWebSessionClients(generation = 0) {
  const controller = new AbortController()
  return { ...createWindowClients(createHttpClient(controller.signal)), controller, generation }
}

function WebApp() {
  const [clients, setClients] = useState(createWebSessionClients)
  const active = useRef(clients)
  const discardSessionState = useCallback(() => {
    // Revoke the old client before the gate publishes another user's CSRF token.
    // Late callbacks retain their own cache even if they write after clear().
    const { controller, queryClient, generation } = active.current
    controller.abort()
    queryClient.clear()
    resetSettingsCache(queryClient)
    active.current = createWebSessionClients(generation + 1)
    setClients(active.current)
  }, [])

  const { client, queryClient } = clients
  return (
    <>
      <Toaster />
      <WebAuthGate onSessionExpired={discardSessionState}>
        {(user, onLoggedOut) => (
          <QueryClientProvider key={clients.generation} client={queryClient}>
            {window.location.pathname === '/oauth/authorize' ? (
              <>
                <SettingsSync client={client} />
                <AppearanceSync client={client} importLegacy={false} />
                <McpOAuthConsentPage user={user} client={client} onLoggedOut={onLoggedOut} />
              </>
            ) : (
              <>
                <WebResyncInvalidation client={client} />
                <AuthenticatedWorkbench {...clients} />
              </>
            )}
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

  return (
    <AccountIconSourceProvider client={client}>
      <SettingsSync client={client} />
      {/* Outside the startup gate: appearance applies even when the core failed to start. */}
      <AppearanceSync client={client} />
      {transport === 'http' && <WebNotificationsSync client={client} />}
      <LifecycleProvider client={lifecycle}>
        <ApplicationMenuActions client={client} />
        <TitleBarSlotsProvider>
          {/* One provider for the whole window: after the first tooltip, neighbours open without the delay. */}
          <TooltipProvider>
            <div className="app-canvas flex h-svh flex-col overflow-hidden bg-sidebar text-foreground">
              <TitleBar host={windowHost} />
              {/* Encloses the gate too: Settings → About reads the update state. */}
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
                    <StartupGate client={client}>
                      <PreferencesMenuActions />
                      <InstalledUpdateNotice client={client} host={windowHost} />
                    </StartupGate>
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
