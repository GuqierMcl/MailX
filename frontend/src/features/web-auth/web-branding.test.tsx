import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, fireEvent, render, screen } from '@/test/render'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { WebNotificationsSync } from '@/features/notifications/web-notifications'
import { OnboardingStage } from '@/features/onboarding/onboarding-stage'
import { ShellLayout } from '@/features/shell/shell-layout'
import { TitleBar, TitleBarSlotsProvider } from '@/features/window-chrome/title-bar'
import { applyLanguage } from '@/i18n/locale'
import { createMockClient } from '@/lib/mock-client'
import { McpOAuthConsentPage } from './mcp-oauth-consent-page'
import { WebAuthGate } from './web-auth-gate'
import { WebWorkbenchTitleBarBrand } from './web-branding-chrome'
import { WebInstanceSecurityContext } from './web-instance-security-context'

const baseSecurity = { csrfToken: 'current' }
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
  function renderWebOnboarding(initialAct: 'welcome' | 'ai') {
    return render(
      <WebInstanceSecurityContext.Provider value={baseSecurity}>
        <TitleBarSlotsProvider>
          <OnboardingStage
            client={createMockClient({ seed: 'empty' })}
            initialAct={initialAct}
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
  }

  it('describes server storage and encrypted credentials throughout Web onboarding', async () => {
    renderWebOnboarding('welcome')
    expect(await screen.findByText('服务器存储')).toBeVisible()
    expect(screen.getByText(/实例密钥加密保存/)).toBeVisible()
    expect(screen.queryByText(/你的电脑|钥匙串|系统自带密码库|本机模型/)).toBeNull()
    act(() => applyLanguage('en', 'en'))
    expect(screen.getByText('Server storage')).toBeVisible()
    expect(screen.getByText('Encrypted credentials')).toBeVisible()
    expect(screen.queryByText(/this computer|system credential vault/)).toBeNull()
    act(() => applyLanguage('zh-CN', 'zh-CN'))
    fireEvent.click(screen.getByRole('button', { name: '开始使用' }))
    expect(await screen.findByText(/自托管服务器从邮箱同步/)).toBeInTheDocument()
    fireEvent.click(await screen.findByRole('radio', { name: /IMAP\/SMTP/ }))
    fireEvent.click(screen.getByRole('button', { name: '下一步' }))
    expect(await screen.findByText(/服务器会加密保存这些凭据/)).toBeVisible()
  })

  it('explains the server connection when choosing a self-hosted model', async () => {
    renderWebOnboarding('ai')
    const option = await screen.findByRole('option', { name: /Ollama/ })
    expect(screen.getByText(/localhost 指运行 MailX 的服务器或容器/)).toBeVisible()
    expect(screen.getByText('配置远程 MCP')).toBeVisible()
    expect(screen.queryByText(/这台电脑|本机直连|系统密码库/)).toBeNull()
    fireEvent.click(option)
    expect(await screen.findByText(/服务器将连接 localhost/)).toBeVisible()
  })

  it('renders custom brand name and light/dark icons across auth, setup, onboarding, consent, title bar, and unread tab title', async () => {
    const jsonResp = (data: unknown) =>
      new Response(JSON.stringify({ ok: true, data }), { status: 200, headers: { 'Content-Type': 'application/json' } })
    vi.spyOn(globalThis, 'fetch')
      .mockResolvedValueOnce(jsonResp({ authenticated: false, oidcEnabled: false, setupRequired: false, branding: customBranding, csrfToken: null, owner: null, instanceId: null, loginMethod: null }))
      .mockResolvedValueOnce(jsonResp({ authenticated: false, oidcEnabled: false, setupRequired: true, branding: customBranding, csrfToken: null, owner: null, instanceId: null, loginMethod: null }))
      .mockResolvedValueOnce(jsonResp({ clientId: 'c1', clientName: 'Cursor', registrationSource: 'manual', redirectUri: 'http://127.0.0.1:4321/callback', redirectHost: '127.0.0.1', scope: 'mcp:mail', scopes: ['mcp:mail'], state: 's1', codeChallenge: 'ch', codeChallengeMethod: 'S256', resource: 'https://mail.acme.test/mcp', mcpEnabled: true }))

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
    expect(defaultBrand?.querySelector('[data-slot="mailx-wordmark"] svg')).not.toBeNull()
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
            <McpOAuthConsentPage owner={{ email: 'a@acme.test', displayName: 'Alice', totpEnabled: true }} client={client} />
          </ShellLayout>
          <WebNotificationsSync client={client} />
        </TitleBarSlotsProvider>
      </WebInstanceSecurityContext.Provider>,
    )
    expect(await screen.findByText('Cursor')).toBeInTheDocument()
    const customTitleBarBrand = document.querySelector('[data-slot="web-title-bar-brand"]')
    expect(customTitleBarBrand?.textContent).toBe('Acme Mail')
    expect(customTitleBarBrand?.querySelector('[data-slot="mailx-wordmark"]')).toBeNull()
    const customConsentBrand = document.querySelector('[data-slot="mcp-oauth-brand"]')
    expect(customConsentBrand?.textContent).toContain('Acme Mail')
    expect(customConsentBrand?.querySelector('[data-slot="mailx-wordmark"]')).toBeNull()
    await vi.waitFor(() => expect(document.title).toBe('(4) Acme Mail Workspace'))
  })
})
