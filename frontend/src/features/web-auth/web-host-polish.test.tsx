import { afterEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor, within } from '@/test/render'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { FloatingComposer } from '@/features/outbox/floating-composer'
import { MailRail } from '@/features/mail/mail-rail'
import { MailSidebar } from '@/features/mail/mail-sidebar'
import { SettingsDialog } from '@/features/settings/settings-dialog'
import { TooltipProvider } from '@/components/ui/tooltip'
import { i18n } from '@/i18n'
import { applyLanguage } from '@/i18n/locale'
import { DEFAULT_APPEARANCE, applyAppearance, cachedAppearance } from '@/lib/appearance'
import indexHtml from '../../../index.html?raw'
import bootJs from '../../../public/boot.js?raw'
import indexCss from '../../index.css?raw'
import { McpOAuthConsentPage } from './mcp-oauth-consent-page'
import { consumePreauthLanguage, consumePreauthTheme } from './preauth-preferences'
import { WebAuthGate } from './web-auth-gate'
import { WebInstanceSecurityContext, WebUserSessionContext } from './web-instance-security-context'

const instanceSecurity = {
  remoteMcpEnabled: true,
  mcpOAuthMode: 'builtin',
  mcpOAuthDcrEnabled: false,
  mcpOAuthDcrAllowedHosts: [],
  allowPrivateOutbound: false,
  allowedPrivateHosts: [],
  allowCustomProxies: false,
} satisfies import('./auth-api').WebInstanceSecurity

const webUser = {
  id: 'u-1',
  email: 'alice@example.com',
  displayName: 'Alice',
  role: 'admin',
  provider: 'oidc',
  totpEnabled: true,
}

afterEach(() => {
  localStorage.clear()
  sessionStorage.clear()
  document.documentElement.classList.remove('dark')
  document.title = 'MailX'
  applyAppearance(DEFAULT_APPEARANCE)
  applyLanguage('zh-CN')
  vi.restoreAllMocks()
  window.history.replaceState(null, '', '/')
})

describe('first-frame anti-flash boot and CSP invariants', () => {
  it('keeps index.html free of inline scripts/styles and aligns dark canvas with index.css', () => {
    expect(indexHtml).toContain('src="%BASE_URL%boot.js"')
    expect(indexHtml).toContain('name="color-scheme" content="light dark"')
    expect(indexHtml).toContain('content="#161616"')
    expect(indexHtml).not.toMatch(/<style\b/i)
    for (const tag of indexHtml.match(/<script\b[^>]*>[\s\S]*?<\/script>/gi) ?? []) {
      expect(tag).toMatch(/\bsrc=/i)
      expect(tag.replace(/<script\b[^>]*>|<\/script>/gi, '').trim()).toBe('')
    }
    expect(bootJs.length).toBeGreaterThan(100)
    expect(bootJs).not.toContain('mailx.preauth.language')
    expect(bootJs).toContain('data-translucent')
    expect(indexCss).toContain('--sidebar: oklch(0.2 0 0);')
  })
})

describe('WebAuthGate and McpOAuthConsentPage polish', () => {
  it('renders MailX branding (not MailX Cloud) and switches language/theme on WebAuthGate', async () => {
    applyLanguage('zh-CN', 'zh-CN')
    const fetchMock = vi.spyOn(globalThis, 'fetch').mockResolvedValueOnce(
      new Response(
        JSON.stringify({
          ok: true,
          data: {
            authenticated: false,
            authMode: 'local',
            oidcEnabled: false,
            localEnabled: true,
            setupRequired: false,
            ...instanceSecurity,
            bodyOrigin: '',
            csrfToken: null,
            user: null,
          },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    )
    expect(fetchMock).toBeDefined()

    render(<WebAuthGate>{() => <div>authed</div>}</WebAuthGate>)

    expect(await screen.findByRole('heading', { name: 'MailX' })).toBeInTheDocument()
    expect(screen.queryByText(/MailX Cloud/i)).not.toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '切换语言' }))
    await userEvent.click(await screen.findByRole('button', { name: 'English' }))
    await waitFor(() => expect(i18n.language).toBe('en'))
    expect(consumePreauthLanguage()).toBe('en')

    await userEvent.click(screen.getByRole('button', { name: /Appearance: Follow system/i }))
    expect(cachedAppearance().theme).toBe('light')
    expect(consumePreauthTheme()).toBe('light')
  })

  it('persists language and theme to server settings on authenticated McpOAuthConsentPage', async () => {
    applyLanguage('zh-CN', 'zh-CN')
    vi.spyOn(globalThis, 'fetch').mockResolvedValueOnce(
      new Response(
        JSON.stringify({
          ok: true,
          data: {
            clientId: 'cli-1',
            clientName: 'Claude Desktop',
            registrationSource: 'manual',
            redirectUri: 'http://127.0.0.1:4321/callback',
            redirectHost: '127.0.0.1',
            scope: 'mcp:mail',
            scopes: ['mcp:mail'],
            state: 'st-1',
            codeChallenge: 'chal',
            codeChallengeMethod: 'S256',
            resource: 'https://mail.example.com/mcp',
            mcpEnabled: true,
            userDisplayName: 'Alice',
            userEmail: 'alice@example.com',
          },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    )

    const client = testClient()
    render(<McpOAuthConsentPage user={webUser} client={client} onLoggedOut={vi.fn()} />)

    expect(await screen.findByText('Claude Desktop')).toBeInTheDocument()
    expect(screen.queryByText(/MailX Cloud/i)).not.toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '切换语言' }))
    await userEvent.click(await screen.findByRole('button', { name: 'English' }))
    await waitFor(() =>
      expect(client.updateSettings).toHaveBeenCalledWith({
        general: expect.objectContaining({ language: 'en' }),
      }),
    )

    await userEvent.click(screen.getByRole('button', { name: /Appearance: Follow system/i }))
    await waitFor(() =>
      expect(client.updateSettings).toHaveBeenCalledWith({
        appearance: expect.objectContaining({ theme: 'light' }),
      }),
    )
  })
})

describe('Web sidebar bottom user menu and Settings WebAccountPane', () => {
  it('renders the Web user menu in MailSidebar and MailRail only when WebUserSessionContext is active', async () => {
    const account = exampleAccount()
    const client = testClient([account])
    const onOpenWebAccount = vi.fn()
    const onLoggedOut = vi.fn()
    const commonProps = {
      accounts: [account],
      folders: [],
      syncStates: {},
      mailbox: { kind: 'unified' as const, role: 'inbox' as const },
      onSelect: vi.fn(),
      onOpenAccounts: vi.fn(),
      onOpenSettings: vi.fn(),
      onOpenWebAccount,
      onCompose: vi.fn(),
      draftCount: 0,
      outboxCount: 0,
      onRefresh: vi.fn().mockResolvedValue(undefined),
      client,
    }

    // Desktop (no WebUserSessionContext): no Web user slot rendered.
    const { unmount } = render(
      <TooltipProvider>
        <MailSidebar {...commonProps} loading={false} />
      </TooltipProvider>,
    )
    expect(document.querySelector('[data-slot="web-sidebar-user"]')).toBeNull()
    unmount()

    // Web expanded sidebar: bottom user entry opens menu and jumps to Account & Security.
    const { unmount: unmountWeb } = render(
      <TooltipProvider>
        <WebUserSessionContext.Provider
          value={{ user: webUser, oidcProviderName: 'Authelia', onLoggedOut }}
        >
          <MailSidebar {...commonProps} loading={false} />
        </WebUserSessionContext.Provider>
      </TooltipProvider>,
    )
    const trigger = screen.getByRole('button', { name: '当前 Web 账号：Alice' })
    expect(trigger).toBeInTheDocument()
    await userEvent.click(trigger)
    expect(await screen.findByText('Authelia · 管理员')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('menuitem', { name: '账户与安全' }))
    expect(onOpenWebAccount).toHaveBeenCalledOnce()
    unmountWeb()

    // Web collapsed 48px rail also exposes the user menu trigger.
    render(
      <TooltipProvider>
        <WebUserSessionContext.Provider
          value={{ user: webUser, oidcProviderName: 'Authelia', onLoggedOut }}
        >
          <MailRail {...commonProps} />
        </WebUserSessionContext.Provider>
      </TooltipProvider>,
    )
    expect(screen.getByRole('button', { name: '当前 Web 账号：Alice' })).toBeInTheDocument()
  })

  it('shows Web Account & Security pane inside SettingsDialog only for Web sessions', async () => {
    vi.spyOn(globalThis, 'fetch').mockResolvedValue(
      new Response(
        JSON.stringify({ ok: true, data: { totpEnabled: true, remainingRecoveryCodes: 6 } }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    )

    const client = testClient()
    render(
      <WebInstanceSecurityContext.Provider value={instanceSecurity}>
        <WebUserSessionContext.Provider
          value={{ user: webUser, oidcProviderName: 'Authelia', onLoggedOut: vi.fn() }}
        >
          <SettingsDialog client={client} target={{ section: 'webAccount' }} onClose={vi.fn()} />
        </WebUserSessionContext.Provider>
      </WebInstanceSecurityContext.Provider>,
    )

    const dialog = screen.getByRole('dialog', { name: '设置' })
    expect(within(dialog).getByRole('button', { name: '账户与安全' })).toBeInTheDocument()
    expect(within(dialog).getByText('alice@example.com')).toBeInTheDocument()
    expect(await within(dialog).findByText('剩余可用恢复码：6 个')).toBeInTheDocument()
    expect(within(dialog).getByRole('button', { name: '管理远程 MCP' })).toBeInTheDocument()
  })
})

describe('Floating composer title preservation', () => {
  it('renders floating header controls without mutating document.title', async () => {
    document.title = '(3) MailX'
    const account = exampleAccount()
    const client = testClient([account])
    client.getDraft.mockResolvedValue({
      id: 'draft-floating-title',
      accountId: account.id,
      senderAddress: null,
      kind: 'new',
      sourceEmailId: null,
      to: [],
      cc: [],
      bcc: [],
      subject: 'Floating Subject',
      bodyHtml: '',
      bodyText: '',
      inReplyTo: null,
      references: null,
      createdAt: '2026-12-20T10:00:00Z',
      updatedAt: '2026-12-20T10:00:00Z',
      revision: 1,
      attachments: [],
      origin: 'user',
      templateId: null,
      untouchedFingerprint: null,
    })
    const leave = vi.fn().mockResolvedValue(true)
    const setMinimized = vi.fn()

    render(
      <TooltipProvider>
        <FloatingComposer
          client={client}
          accounts={[account]}
          inline={{
            current: { draftId: 'draft-floating-title', fresh: false, surface: 'floating', key: 1 },
            minimized: false,
            setMinimized,
            busy: false,
            controllerRef: { current: null },
            draftId: () => 'draft-floating-title',
            surface: () => 'floating',
            show: vi.fn(),
            reveal: vi.fn(),
            switchSurface: vi.fn().mockResolvedValue(true),
            leave,
            popOut: vi.fn().mockResolvedValue(true),
            close: vi.fn(),
          }}
        />
      </TooltipProvider>,
    )

    expect(document.querySelector('[data-slot="floating-composer-header"]')).not.toBeNull()
    expect(await screen.findByText('Floating Subject')).toBeInTheDocument()
    expect(document.title).toBe('(3) MailX')

    await userEvent.click(screen.getByRole('button', { name: '最小化' }))
    expect(setMinimized).toHaveBeenCalledWith(true)

    await userEvent.click(screen.getByRole('button', { name: '关闭' }))
    expect(leave).toHaveBeenCalledOnce()
  })
})
