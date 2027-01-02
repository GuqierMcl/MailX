import { afterEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { act, render, screen, waitFor, within } from '@/test/render'
import { withTitleBar } from '@/test/title-bar'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { invokeAppMenuCommand } from '@/features/app-menu/commands'
import { FloatingComposer } from '@/features/outbox/floating-composer'
import { MailRail } from '@/features/mail/mail-rail'
import { MailSidebar } from '@/features/mail/mail-sidebar'
import { Workbench } from '@/features/mail/workbench'
import { PreferencesMenuActions } from '@/features/settings/application-menu-actions'
import { SettingsDialog } from '@/features/settings/settings-dialog'
import { UpdaterProvider } from '@/features/updater/updater-provider'
import { TooltipProvider } from '@/components/ui/tooltip'
import { i18n } from '@/i18n'
import { applyLanguage, cachedLanguage, initializeLanguage } from '@/i18n/locale'
import { DEFAULT_APPEARANCE, applyAppearance, cachedAppearance } from '@/lib/appearance'
import { bootInstanceId, instanceStorageKey, setStorageInstance } from '@/lib/instance-storage'
import { createMockClient } from '@/lib/mock-client'
import indexHtml from '../../../index.html?raw'
import bootJs from '../../../public/boot.js?raw'
import indexCss from '../../index.css?raw'
import { McpOAuthConsentPage } from './mcp-oauth-consent-page'
import { consumePreauthLanguage, consumePreauthTheme } from './preauth-preferences'
import { WebAuthGate } from './web-auth-gate'
import { WebInstanceSecurityContext, WebSessionContext } from './web-instance-security-context'

const instanceId = '11223344-5566-4788-9900-aabbccddeeff'
const owner = {
  email: 'alice@example.com',
  displayName: 'Alice',
  totpEnabled: true,
}

afterEach(() => {
  setStorageInstance(null)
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
  const runBoot = new Function('window', 'document', 'localStorage', 'sessionStorage', bootJs)

  it('uses the same tab hint before and during React startup without selecting other instance data', () => {
    setStorageInstance(instanceId)
    const hint = bootInstanceId()
    expect(hint).toBe(instanceId)
    setStorageInstance(null)
    expect(bootInstanceId()).toBeUndefined()
    sessionStorage.setItem('mailx.boot.instance', instanceId)
    localStorage.setItem('mailx.appearance', JSON.stringify({ theme: 'light' }))
    localStorage.setItem('mailx.language', JSON.stringify({ language: 'zh-CN', effectiveLocale: 'zh-CN' }))
    localStorage.setItem(instanceStorageKey('mailx.appearance', instanceId), JSON.stringify({ theme: 'dark', appIcon: 'light' }))
    localStorage.setItem(instanceStorageKey('mailx.language', instanceId), JSON.stringify({ language: 'en', effectiveLocale: 'en' }))
    runBoot(window, document, localStorage, sessionStorage)
    const check = () => {
      expect(document.documentElement.classList.contains('dark')).toBe(true)
      expect(document.documentElement.dataset.appIcon).toBe('light')
      expect(document.documentElement.lang).toBe('en')
    }
    check()
    applyAppearance(cachedAppearance(bootInstanceId()))
    initializeLanguage(bootInstanceId())
    check()
    expect(instanceStorageKey('mailx.folders')).toBe('mailx.folders')
    expect(cachedAppearance().theme).toBe('light')
    expect(cachedLanguage().effectiveLocale).toBe('zh-CN')
    runBoot({ __TAURI_INTERNALS__: {}, matchMedia: window.matchMedia }, document, localStorage, sessionStorage)
    expect(document.documentElement.classList.contains('dark')).toBe(false)
    expect(document.documentElement.lang).toBe('zh-CN')

    localStorage.setItem('mailx.language', JSON.stringify({ language: 'zh-TW', effectiveLocale: 'zh-TW' }))
    runBoot({ __TAURI_INTERNALS__: {}, matchMedia: window.matchMedia }, document, localStorage, sessionStorage)
    expect(document.documentElement.lang).toBe('zh-TW')

    localStorage.setItem('mailx.language', JSON.stringify({ language: 'ja', effectiveLocale: 'ja' }))
    runBoot({ __TAURI_INTERNALS__: {}, matchMedia: window.matchMedia }, document, localStorage, sessionStorage)
    expect(document.documentElement.lang).toBe('ja')
  })

  it('falls back to general preferences when the instance cache is broken or storage is restricted', () => {
    sessionStorage.setItem('mailx.boot.instance', instanceId)
    localStorage.setItem(instanceStorageKey('mailx.appearance', instanceId), '{')
    localStorage.setItem(instanceStorageKey('mailx.language', instanceId), '{}')
    localStorage.setItem('mailx.appearance', JSON.stringify({ theme: 'dark' }))
    localStorage.setItem('mailx.language', JSON.stringify({ language: 'en', effectiveLocale: 'en' }))
    runBoot(window, document, localStorage, sessionStorage)
    expect(document.documentElement.classList.contains('dark')).toBe(true)
    expect(document.documentElement.lang).toBe('en')
    expect(cachedAppearance(bootInstanceId()).theme).toBe('dark')
    expect(cachedLanguage(bootInstanceId()).effectiveLocale).toBe('en')
    vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => { throw new Error('restricted') })
    expect(bootInstanceId()).toBeUndefined()
    expect(cachedAppearance().theme).toBe('system')
    expect(cachedLanguage().language).toBe('system')
    runBoot(window, document, localStorage, sessionStorage)
  })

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
            oidcEnabled: false,
            setupRequired: false,
            csrfToken: null,
            owner: null, instanceId: null, loginMethod: null,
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
          },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    )

    const client = testClient()
    render(<McpOAuthConsentPage owner={owner} client={client} />)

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

describe('Web sidebar bottom account menu and Settings WebAccountPane', () => {
  it('renders the Web account menu in MailSidebar and MailRail only when WebSessionContext is active', async () => {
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

    // Desktop (no WebSessionContext): no Web account slot rendered.
    const { unmount } = render(
      <TooltipProvider>
        <MailSidebar {...commonProps} loading={false} />
      </TooltipProvider>,
    )
    expect(document.querySelector('[data-slot="web-sidebar-account"]')).toBeNull()
    unmount()

    // Web expanded sidebar: bottom account entry opens menu and jumps to Account & Security.
    const { unmount: unmountWeb } = render(
      <TooltipProvider>
        <WebSessionContext.Provider
          value={{ owner, instanceId, sessionGeneration: 1, updateSession: vi.fn(), notifyOtherTabs: vi.fn(), loginMethod: 'oidc', oidcProviderName: 'Authelia', onLoggedOut }}
        >
          <MailSidebar {...commonProps} loading={false} />
        </WebSessionContext.Provider>
      </TooltipProvider>,
    )
    const trigger = screen.getByRole('button', { name: '当前 Web 账号：Alice' })
    expect(trigger).toBeInTheDocument()
    await userEvent.click(trigger)
    expect(await screen.findByText('Authelia')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('menuitem', { name: '账户与安全' }))
    expect(onOpenWebAccount).toHaveBeenCalledOnce()
    unmountWeb()

    // Web collapsed 48px rail also exposes the account menu trigger.
    render(
      <TooltipProvider>
        <WebSessionContext.Provider
          value={{ owner, instanceId, sessionGeneration: 1, updateSession: vi.fn(), notifyOtherTabs: vi.fn(), loginMethod: 'oidc', oidcProviderName: 'Authelia', onLoggedOut }}
        >
          <MailRail {...commonProps} />
        </WebSessionContext.Provider>
      </TooltipProvider>,
    )
    expect(screen.getByRole('button', { name: '当前 Web 账号：Alice' })).toBeInTheDocument()
  })

  function mockSecurityRequests() {
    return vi.spyOn(globalThis, 'fetch').mockImplementation(async url => {
      const path = String(url).split('?')[0]
      if (path === '/api/v1/auth/sessions') return Response.json({ ok: true, data: { serverTime: 1000, sessions: [] } })
      if (path === '/api/v1/auth/login-history') {
        return Response.json({ ok: true, data: { events: [], failedLastWeek: 0, lastLoginAt: null } })
      }
      return Response.json({ ok: true, data: { totpEnabled: true, remainingRecoveryCodes: 6 } })
    })
  }

  function renderWebWorkbench(client = createMockClient()) {
    mockSecurityRequests()
    render(
      <WebSessionContext.Provider
        value={{ owner, instanceId, sessionGeneration: 1, updateSession: vi.fn(), notifyOtherTabs: vi.fn(), loginMethod: 'local', onLoggedOut: vi.fn() }}
      >
        <UpdaterProvider client={client}>
          {withTitleBar(<Workbench client={client} />)}
          <PreferencesMenuActions />
        </UpdaterProvider>
      </WebSessionContext.Provider>,
    )
  }

  async function expectSettingsPage(name: string) {
    const dialog = await screen.findByRole('dialog', { name: '设置' })
    expect(within(dialog).getByRole('heading', { name })).toBeInTheDocument()
    expect(within(dialog).getByRole('button', { name })).toHaveAttribute('data-active')
  }

  async function closeSettings() {
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '设置' })).not.toBeInTheDocument())
  }

  it('opens Account & Security from the welcome gear and keeps the explicit General shortcut', async () => {
    renderWebWorkbench(createMockClient({ seed: 'empty' }))
    await screen.findByRole('button', { name: '开始使用' })
    await userEvent.click(screen.getByRole('button', { name: '设置' }))
    await expectSettingsPage('账户与安全')
    await closeSettings()
    await userEvent.click(screen.getByRole('button', { name: '需要先配置代理或外观？打开设置' }))
    await expectSettingsPage('通用')
  })

  it('resets Web settings to Account & Security from the sidebar, palette and menus', async () => {
    renderWebWorkbench()
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(screen.getByRole('button', { name: '设置' }))
    await expectSettingsPage('账户与安全')
    await userEvent.click(screen.getByRole('button', { name: '通用' }))
    await expectSettingsPage('通用')
    await closeSettings()

    await userEvent.click(screen.getByRole('button', { name: '搜索邮件' }))
    await userEvent.click(await screen.findByRole('option', { name: '打开设置' }))
    await expectSettingsPage('账户与安全')
    await closeSettings()

    await userEvent.click(screen.getByRole('button', { name: '当前 Web 账号：Alice' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '设置' }))
    await expectSettingsPage('账户与安全')
    await closeSettings()

    act(() => { invokeAppMenuCommand('settings') })
    await expectSettingsPage('账户与安全')
  })

  it('shows Web Account & Security pane inside SettingsDialog only for Web sessions', async () => {
    const fetch = mockSecurityRequests()
    const client = testClient()
    render(
      <WebInstanceSecurityContext.Provider value={{ csrfToken: 'current' }}>
        <WebSessionContext.Provider
          value={{ owner, instanceId, sessionGeneration: 1, updateSession: vi.fn(), notifyOtherTabs: vi.fn(), loginMethod: 'local', onLoggedOut: vi.fn() }}
        >
          <SettingsDialog client={client} target={{ section: 'webAccount' }} onClose={vi.fn()} />
        </WebSessionContext.Provider>
      </WebInstanceSecurityContext.Provider>,
    )

    const dialog = screen.getByRole('dialog', { name: '设置' })
    expect(within(dialog).getByRole('button', { name: '账户与安全' })).toBeInTheDocument()
    expect(within(dialog).getByText('alice@example.com')).toBeInTheDocument()
    expect(await within(dialog).findByText('剩余可用恢复码：6 个')).toBeInTheDocument()
    expect(within(dialog).getByRole('button', { name: '服务端设置' })).toBeInTheDocument()
    expect(within(dialog).queryByText('自定义出站代理')).toBeNull()
    expect(fetch.mock.calls.map(([url]) => String(url).split('?')[0]).sort()).toEqual([
      '/api/v1/auth/login-history', '/api/v1/auth/sessions', '/api/v1/auth/totp/status',
    ])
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
