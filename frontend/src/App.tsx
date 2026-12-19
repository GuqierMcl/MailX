import { useEffect, useMemo, useState } from 'react'
import { QueryClientProvider, useQueryClient } from '@tanstack/react-query'
import { AppearanceSync } from '@/features/settings/settings-queries'
import { ThemeToggle } from '@/features/settings/theme-toggle'
import { InstalledUpdateNotice } from '@/features/updater/installed-update-notice'
import { UpdaterProvider } from '@/features/updater/updater-provider'
import { useUpdater } from '@/features/updater/updater-context'
import { McpTitleIcon } from '@/features/mcp/mcp-title-icon'
import { UpdateIndicator } from '@/features/updater/update-indicator'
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
import {
  createHttpClient,
  getWebComposerState,
  requestWebComposerClose,
  setWebComposerState,
  subscribeWebComposer,
  type WebComposerModalState,
} from '@/lib/http-client'
import { composerScheduledAt, windowRole } from '@/lib/composer-window'
import { createMockClient, seedPreviewOutbox } from '@/lib/mock-client'
import { createQueryClient } from '@/lib/query-client'
import { resetSettingsCache } from '@/lib/settings-cache'
import { preloadMailBodyEditor } from '@/features/composer/mail-body-editor-loader'
import { SettingsSync } from '@/i18n/settings-sync'
import { createDesktopLifecycleClient, createPreviewLifecycleClient } from '@/features/lifecycle/lifecycle-client'
import { LifecycleProvider } from '@/features/lifecycle/lifecycle-provider'
import { ApplicationMenuActions, PreferencesMenuActions } from '@/features/settings/application-menu-actions'
import type { WebAuthUser, WebBrandingMetadata } from '@/features/web-auth/auth-api'
import { McpOAuthConsentPage } from '@/features/web-auth/mcp-oauth-consent-page'
import { WebAccountButton } from '@/features/web-auth/web-account-security'
import { WebAuthGate } from '@/features/web-auth/web-auth-gate'
import { WebWorkbenchTitleBarBrand } from '@/features/web-auth/web-branding-chrome'

// A plain browser in development gets synthetic data so the UI can be designed without the desktop host.
// `?composer=<id>` previews a composer window: that tab's own mock has no such draft, so it
// starts one (blank, first account). "Opening" a composer from the main preview opens such a tab.
const client: MailxClient = transport === 'mock'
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
  : transport === 'http'
    ? createHttpClient()
    : createDesktopClient()

// Browser preview only: `?seed=outbox` fills the mock with a draft and with sends that end failed,
// unknown and waiting for a retry, so the drafts and outbox views can be looked at.
if (transport === 'mock' && mockSeed() === 'outbox') {
  void seedPreviewOutbox(client)
}

const queryClient = createQueryClient()

const previewPlatform = import.meta.env.DEV ? previewPlatformFromUrl(window.location.search) : null
const role = windowRole()
const previewLifecycle = role.kind === 'main' && previewPlatform && host === 'browser'
  ? createPreviewLifecycleClient(previewPlatform, client, previewPlatform === 'macos' || new URLSearchParams(window.location.search).get('tray') !== 'unavailable')
  : null
if (previewLifecycle && new URLSearchParams(window.location.search).get('close') === '1') void previewLifecycle.requestClose()
const lifecycle = previewLifecycle ?? createDesktopLifecycleClient()
const windowHost = previewPlatform ? createPreviewWindowHost(previewPlatform, () => { void previewLifecycle?.requestClose() }) : createDesktopWindowHost()
// Start the editor in this WebView before rendering/reading the draft. The main
// window still never imports the engine. Composer displays any load failure.
if (role.kind === 'composer') void preloadMailBodyEditor().catch(() => undefined)

/**
 * The event stream can resume after a gap (server restart, proxy drop, lagged
 * broadcast). Anything cached may have been missed, so re-read it all.
 */
function WebResyncInvalidation() {
  const queryClient = useQueryClient()
  useEffect(() => client.onResync(() => {
    void queryClient.invalidateQueries()
  }), [queryClient])
  return null
}

function App() {
  if (transport === 'http') {
    // Everything cached in this tab belongs to one session. Clearing it on both
    // explicit logout and an expired session keeps a later login from seeing the
    // previous user's mail, settings, or an open composer draft.
    const discardSessionState = () => {
      queryClient.clear()
      resetSettingsCache(queryClient)
      setWebComposerState(null)
    }
    return (
      <QueryClientProvider client={queryClient}>
        <Toaster />
        <WebAuthGate onSessionExpired={discardSessionState}>
          {(user, onLoggedOut, session) =>
            window.location.pathname === '/oauth/authorize' ? (
              <McpOAuthConsentPage
                user={user}
                branding={session.branding}
                onLoggedOut={() => {
                  discardSessionState()
                  onLoggedOut()
                }}
              />
            ) : (
              <>
                <WebResyncInvalidation />
                <AuthenticatedWorkbench
                  key={user.id}
                  webUser={user}
                  webBranding={session.branding}
                  oidcProviderName={session.oidcProviderName}
                  onWebLoggedOut={() => {
                    discardSessionState()
                    onLoggedOut()
                  }}
                />
              </>
            )
          }
        </WebAuthGate>
      </QueryClientProvider>
    )
  }

  if (role.kind === 'composer') {
    return (
      <QueryClientProvider client={queryClient}>
        <SettingsSync client={client} />
        <AppearanceSync client={client} importLegacy={false} />
        <Toaster />
        <TitleBarSlotsProvider>
          <TooltipProvider>
            <ComposerApp client={client} draftId={role.draftId} fresh={role.fresh} initialScheduledAt={composerScheduledAt()} host={windowHost} />
          </TooltipProvider>
        </TitleBarSlotsProvider>
      </QueryClientProvider>
    )
  }

  return (
    <QueryClientProvider client={queryClient}>
      <Toaster />
      <AuthenticatedWorkbench />
    </QueryClientProvider>
  )
}

function AuthenticatedWorkbench({
  webUser,
  webBranding,
  oidcProviderName,
  onWebLoggedOut,
}: {
  webUser?: WebAuthUser
  webBranding?: WebBrandingMetadata | null
  oidcProviderName?: string | null
  onWebLoggedOut?: () => void
}) {
  return (
    <>
      <SettingsSync client={client} />
      {/* Outside the startup gate: appearance applies even when the core failed to start. */}
      <AppearanceSync client={client} />
      <LifecycleProvider client={lifecycle}>
        <ApplicationMenuActions client={client} />
        <TitleBarSlotsProvider>
          {/* One provider for the whole window: after the first tooltip, neighbours open without the delay. */}
          <TooltipProvider>
            <div className="app-canvas flex h-svh flex-col overflow-hidden bg-sidebar text-foreground">
              <TitleBar host={windowHost} />
              {transport === 'http' && <WebWorkbenchTitleBarBrand branding={webBranding} />}
              {/* Encloses the gate too: Settings → About reads the update state. */}
              <UpdaterProvider client={client}>
                <UpdaterTitleBar
                  client={client}
                  webUser={webUser}
                  oidcProviderName={oidcProviderName}
                  onWebLoggedOut={onWebLoggedOut}
                />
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
            {transport === 'http' && <WebComposerModalOverlay />}
          </TooltipProvider>
        </TitleBarSlotsProvider>
      </LifecycleProvider>
    </>
  )
}

function WebComposerModalOverlay() {
  const [modalState, setModalState] = useState<WebComposerModalState>(() => getWebComposerState())
  const modalHost = useMemo(
    () => createPreviewWindowHost('windows', () => requestWebComposerClose()),
    [],
  )

  useEffect(() => subscribeWebComposer((next) => {
    if (next) {
      void preloadMailBodyEditor().catch(() => undefined)
    }
    setModalState(next)
  }), [])

  useEffect(() => {
    if (!modalState) return
    const onBeforeUnload = (ev: BeforeUnloadEvent) => {
      ev.preventDefault()
      ev.returnValue = ''
    }
    window.addEventListener('beforeunload', onBeforeUnload)
    return () => window.removeEventListener('beforeunload', onBeforeUnload)
  }, [modalState])

  if (!modalState) return null

  return (
    <div
      role="dialog"
      aria-modal="true"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-[1px]"
    >
      <div className="flex h-[min(86vh,760px)] w-[min(94vw,880px)] overflow-hidden rounded-xl border border-border shadow-2xl">
        <TitleBarSlotsProvider>
          <div className="flex min-h-0 flex-1 flex-col [&_.h-svh]:h-full">
            <ComposerApp
              key={modalState.draftId}
              client={client}
              draftId={modalState.draftId}
              fresh={modalState.fresh}
              initialScheduledAt={modalState.scheduledAt ?? null}
              host={modalHost}
            />
          </div>
        </TitleBarSlotsProvider>
      </div>
    </div>
  )
}

/** The MCP status icon, the update button and the theme toggle share the trailing slot, in that order. */
function UpdaterTitleBar({
  client,
  webUser,
  oidcProviderName,
  onWebLoggedOut,
}: {
  client: MailxClient
  webUser?: WebAuthUser
  oidcProviderName?: string | null
  onWebLoggedOut?: () => void
}) {
  const { snapshot, openDialog } = useUpdater()
  return (
    <>
      <McpTitleIcon client={client} />
      {transport !== 'http' && <UpdateIndicator snapshot={snapshot} onOpen={openDialog} />}
      <ThemeToggle client={client} />
      {webUser && onWebLoggedOut && (
        <WebAccountButton
          user={webUser}
          oidcProviderName={oidcProviderName}
          onLoggedOut={onWebLoggedOut}
        />
      )}
    </>
  )
}

export default App
