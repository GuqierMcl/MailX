import { afterEach, describe, expect, it, vi } from 'vitest'
import { render, screen } from '@/test/render'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { WebNotificationsSync } from '@/features/notifications/web-notifications'
import { OnboardingStage } from '@/features/onboarding/onboarding-stage'
import { ShellLayout } from '@/features/shell/shell-layout'
import { TitleBar, TitleBarSlotsProvider } from '@/features/window-chrome/title-bar'
import { applyLanguage } from '@/i18n/locale'
import { McpOAuthConsentPage } from './mcp-oauth-consent-page'
import { WebAuthGate } from './web-auth-gate'
import { WebWorkbenchTitleBarBrand } from './web-branding-chrome'
import { WebInstanceSecurityContext } from './web-instance-security-context'

const baseSecurity = {
  remoteMcpEnabled: true,
  mcpOAuthMode: 'builtin' as const,
  mcpOAuthDcrEnabled: false,
  mcpOAuthDcrAllowedHosts: [],
  allowPrivateOutbound: false,
  allowedPrivateHosts: [],
  allowCustomProxies: false,
}
const customBranding = {
  brandName: 'Acme Mail',
  appTitle: 'Acme Mail Workspace',
  iconUrl: '/custom/icon-light.webp?v=11112222',
  iconDarkUrl: '/custom/icon-dark.webp?v=33334444',
  appleTouchIconUrl: '/custom/touch.png?v=55556666',
}

afterEach(() => {
  document.title = 'MailX'
  applyLanguage('zh-CN')
  vi.restoreAllMocks()
})

describe('Declarative Web instance branding', () => {
  it('renders custom brand name and light/dark icons across auth, setup, onboarding, consent, title bar, and unread tab title', async () => {
    const jsonResp = (data: unknown) =>
      new Response(JSON.stringify({ ok: true, data }), { status: 200, headers: { 'Content-Type': 'application/json' } })
    vi.spyOn(globalThis, 'fetch')
      .mockResolvedValueOnce(jsonResp({ authenticated: false, authMode: 'local', oidcEnabled: false, localEnabled: true, setupRequired: false, ...baseSecurity, branding: customBranding, bodyOrigin: '', csrfToken: null, user: null }))
      .mockResolvedValueOnce(jsonResp({ authenticated: false, authMode: 'local', oidcEnabled: false, localEnabled: true, setupRequired: true, ...baseSecurity, branding: customBranding, bodyOrigin: '', csrfToken: null, user: null }))
      .mockResolvedValueOnce(jsonResp({ clientId: 'c1', clientName: 'Cursor', registrationSource: 'manual', redirectUri: 'http://127.0.0.1:4321/callback', redirectHost: '127.0.0.1', scope: 'mcp:mail', scopes: ['mcp:mail'], state: 's1', codeChallenge: 'ch', codeChallengeMethod: 'S256', resource: 'https://mail.acme.test/mcp', mcpEnabled: true, userDisplayName: 'Alice', userEmail: 'a@acme.test' }))

    const first = render(<WebAuthGate>{() => <div>ok</div>}</WebAuthGate>)
    expect(await screen.findByRole('heading', { name: 'Acme Mail' })).toBeInTheDocument()
    expect(document.querySelector('img[data-brand-icon="light"]')).toHaveAttribute('src', customBranding.iconUrl)
    expect(document.querySelector('img[data-brand-icon="dark"]')).toHaveAttribute('src', customBranding.iconDarkUrl)
    first.unmount()

    const second = render(<WebAuthGate>{() => <div>ok</div>}</WebAuthGate>)
    expect(await screen.findByText('Acme Mail')).toBeInTheDocument()
    second.unmount()

    const account = exampleAccount()
    const client = testClient([account])
    client.listFolders.mockResolvedValue([{ id: 'f1', accountId: account.id, parentId: null, name: 'INBOX', role: 'inbox', origin: 'remote', selectable: true, countsKnown: true, unreadCount: 4, totalCount: 10, archivedCount: 0, archivedUnreadCount: 0 }])

    // Desktop (no WebInstanceSecurityContext): never mounts the Web title-bar brand.
    const desktopView = render(
      <TitleBarSlotsProvider>
        <TitleBar host={null} />
        <WebWorkbenchTitleBarBrand />
      </TitleBarSlotsProvider>,
    )
    expect(document.querySelector('[data-slot="web-title-bar-brand"]')).toBeNull()
    desktopView.unmount()

    // Default zero-config Web: shows MailX icon + label when expanded, icon-only when folded.
    const defaultWebExpanded = render(
      <WebInstanceSecurityContext.Provider value={baseSecurity}>
        <TitleBarSlotsProvider>
          <TitleBar host={null} />
          <ShellLayout
            navLabel="导航"
            nav={<p>菜单</p>}
            rail={<p>图标</p>}
            navWidth={220}
            navCollapsed={false}
            leadingBrand={({ folded }) => <WebWorkbenchTitleBarBrand folded={folded} />}
            onNavChange={vi.fn()}
          >
            <div>mail</div>
          </ShellLayout>
        </TitleBarSlotsProvider>
      </WebInstanceSecurityContext.Provider>,
    )
    const defaultBrand = document.querySelector('[data-slot="web-title-bar-brand"]')
    expect(defaultBrand).not.toBeNull()
    expect(defaultBrand?.textContent).toBe('MailX')
    expect(defaultBrand?.querySelector('img[data-brand-icon="default"]')).not.toBeNull()
    defaultWebExpanded.unmount()

    const defaultWebFolded = render(
      <WebInstanceSecurityContext.Provider value={baseSecurity}>
        <TitleBarSlotsProvider>
          <TitleBar host={null} />
          <ShellLayout
            navLabel="导航"
            nav={<p>菜单</p>}
            rail={<p>图标</p>}
            navWidth={220}
            navCollapsed
            leadingBrand={({ folded }) => <WebWorkbenchTitleBarBrand folded={folded} />}
            onNavChange={vi.fn()}
          >
            <div>mail</div>
          </ShellLayout>
        </TitleBarSlotsProvider>
      </WebInstanceSecurityContext.Provider>,
    )
    const foldedBrand = document.querySelector('[data-slot="web-title-bar-brand"]')
    expect(foldedBrand).toHaveAttribute('data-folded', 'true')
    expect(foldedBrand?.textContent).toBe('')
    expect(foldedBrand?.querySelector('img[data-brand-icon="default"]')).not.toBeNull()
    defaultWebFolded.unmount()

    // OnboardingStage reflects custom branding in its own island header without outer title-bar duplication.
    const onboardingView = render(
      <WebInstanceSecurityContext.Provider value={{ ...baseSecurity, branding: customBranding }}>
        <TitleBarSlotsProvider>
          <TitleBar host={null} />
          <OnboardingStage
            client={client}
            initialAct="account"
            mode="firstRun"
            accounts={[]}
            syncStates={{}}
            onAccountCreated={vi.fn()}
            onOpenSettings={vi.fn()}
            onComplete={vi.fn()}
          />
        </TitleBarSlotsProvider>
      </WebInstanceSecurityContext.Provider>,
    )
    expect(document.querySelector('[data-slot="web-title-bar-brand"]')).toBeNull()
    expect(await screen.findByText('Acme Mail')).toBeInTheDocument()
    onboardingView.unmount()

    render(
      <WebInstanceSecurityContext.Provider value={{ ...baseSecurity, branding: customBranding }}>
        <TitleBarSlotsProvider>
          <TitleBar host={null} />
          <ShellLayout
            navLabel="导航"
            nav={<p>菜单</p>}
            rail={<p>图标</p>}
            navWidth={220}
            navCollapsed={false}
            leadingBrand={({ folded }) => <WebWorkbenchTitleBarBrand folded={folded} />}
            onNavChange={vi.fn()}
          >
            <McpOAuthConsentPage user={{ id: 'u1', email: 'a@acme.test', displayName: 'Alice', role: 'admin', provider: 'local', totpEnabled: true }} client={client} onLoggedOut={vi.fn()} />
          </ShellLayout>
          <WebNotificationsSync client={client} />
        </TitleBarSlotsProvider>
      </WebInstanceSecurityContext.Provider>,
    )
    expect(await screen.findByText('Cursor')).toBeInTheDocument()
    expect(document.querySelector('[data-slot="web-title-bar-brand"]')?.textContent).toBe('Acme Mail')
    expect(document.querySelector('[data-slot="mcp-oauth-brand"]')?.textContent).toContain('Acme Mail')
    await vi.waitFor(() => expect(document.title).toBe('(4) Acme Mail Workspace'))
  })
})
