import { afterEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { QueryClientProvider } from '@tanstack/react-query'
import { createQueryClient } from '@/lib/query-client'
import { act, fireEvent, render, screen, waitFor } from '@/test/render'
import { testClient } from '@/features/accounts/test-fixtures'
import { StartupGate } from '@/features/startup/startup-gate'
import { applySessionMetadata, type InstanceSettings } from '@/features/web-auth/auth-api'
import { WebAuthGate } from '@/features/web-auth/web-auth-gate'
import { applyLanguage } from '@/i18n/locale'
import { SettingsDialog } from './settings-dialog'
import { WebServerPane } from './web-server-pane'

const get = '/api/v1/rpc/instance_get_settings'
const update = '/api/v1/rpc/instance_update_settings'
const instanceId = '11223344-5566-4788-9900-aabbccddeeff'
const owner = { email: 'owner@example.test', displayName: 'Owner', totpEnabled: false }
const snapshot: InstanceSettings = {
  access: { publicOrigin: '', additionalOrigins: [], trustedProxies: ['127.0.0.0/8', '::1'] },
  pendingAccess: null,
  oidcCallbackUrl: null, oidc: null, pendingOidc: null,
  revision: 1, updateCheckEnabled: true, version: '1.2.3', externalMasterKey: true, bodyOrigin: '',
  startup: { state: 'ready', revision: 1 }, remoteMcp: { mode: 'disabled' },
  allowPrivateOutbound: false, allowedPrivateHosts: ['imap.example.test'], allowCustomProxies: false,
}

function success(data: unknown) {
  return Response.json({ ok: true, data })
}

function failure(code: string, status: number, field?: string) {
  return Response.json({ ok: false, error: { code, field, message: 'private server detail' } }, { status })
}

function setup() {
  const session = { authenticated: true, owner, instanceId, loginMethod: 'local', bodyOrigin: '', csrfToken: 'current' }
  const settings = { ...snapshot }
  const client = testClient()
  const sent = vi.fn()
  const channels = new Map<string, Channel>()
  class Channel {
    readonly name: string
    onmessage?: (event: MessageEvent) => void
    constructor(name: string) {
      this.name = name
      channels.set(name, this)
    }
    postMessage(data: unknown) { sent(this.name, data) }
    close() { if (channels.get(this.name) === this) channels.delete(this.name) }
  }
  vi.stubGlobal('BroadcastChannel', Channel)
  const fetch = vi.fn<typeof window.fetch>(async (url) => {
    if (url === '/api/v1/auth/session') return success(session)
    if (url === get) return success(settings)
    throw new Error('Unexpected request ' + url)
  })
  vi.stubGlobal('fetch', fetch)
  function receive(name: string, data: unknown) {
    const channel = channels.get(name)
    if (!channel?.onmessage) throw new Error('No listener for ' + name)
    channel.onmessage(new MessageEvent('message', { data }))
  }
  return { session, settings, client, fetch, sent, receive }
}

afterEach(() => {
  window.history.replaceState(null, '', '/')
  applySessionMetadata(null)
  vi.unstubAllGlobals()
  applyLanguage('zh-CN')
})

const provider = {
  issuer: 'https://identity.example.test/realm', clientId: 'mailx-client', providerName: 'OIDC', scopes: 'openid profile email',
}
const identity = { ...provider, subject: 'tenant|OWNER-01', clientSecretSet: true }
const bound = { ...identity, verified: true }
const pending = { ...identity, id: 'test-candidate', remainingMs: 300_000 }
const callback = window.location.origin + '/api/v1/auth/oidc/callback'
const testPass = 'proof-for-test'

function oidcSetup() {
  const fixture = setup()
  fixture.settings.oidcCallbackUrl = callback
  fixture.settings.access = { ...snapshot.access, publicOrigin: window.location.origin }
  return fixture
}

function enter(label: string, value: string) {
  fireEvent.change(screen.getByLabelText(label), { target: { value } })
}

describe('Remote MCP configuration', () => {
  const command = '/api/v1/rpc/instance_update_mcp'
  const saveButton = () => screen.getByRole('button', { name: '保存远程 MCP' })
  const external = { mode: 'external_oidc', introspectionClientId: 'token-checker' } as const

  it('requires a confirmed origin and verified binding, and cancels a mode change without writing', async () => {
    const { settings, fetch, client, receive } = setup()
    render(<WebAuthGate>{() => <StartupGate client={client}><WebServerPane /></StartupGate>}</WebAuthGate>)
    const off = await screen.findByRole('radio', { name: '关闭' })
    off.focus()
    await userEvent.keyboard('{ArrowRight}')
    expect(screen.getByRole('radio', { name: '内置 OAuth' })).toBeChecked()
    expect(screen.getByText(/先在上方填写并确认主站地址/)).toBeVisible()
    expect(saveButton()).toBeDisabled()
    fireEvent.click(screen.getByRole('button', { name: '取消' }))
    expect(screen.getByRole('radio', { name: '关闭' })).toBeChecked()
    settings.access = { ...snapshot.access, publicOrigin: 'http://lan.test' }
    settings.oidc = { ...bound, verified: false }
    settings.revision++
    act(() => receive('mailx-instance-settings-' + instanceId, settings.revision))
    await waitFor(() => expect(screen.queryByText(/先在上方填写并确认主站地址/)).toBeNull())
    fireEvent.click(screen.getByRole('radio', { name: '内置 OAuth' }))
    expect(saveButton()).toBeEnabled()
    fireEvent.click(screen.getByRole('radio', { name: '外部 OIDC' }))
    expect(screen.getByText(/先在上方绑定并验证/)).toBeVisible()
    expect(saveButton()).toBeDisabled()
    expect(screen.queryByRole('switch', { name: '令牌内省' })).toBeNull()
    expect(fetch.mock.calls.map(([url]) => url)).toEqual(['/api/v1/auth/session', get, get])
  })

  it('saves exact DCR hosts, disables DCR with null and advances the revision of an independent draft', async () => {
    const { settings, fetch, sent } = oidcSetup()
    render(<WebAuthGate>{() => <WebServerPane />}</WebAuthGate>)
    fireEvent.click(await screen.findByRole('radio', { name: '内置 OAuth' }))
    fireEvent.click(screen.getByRole('switch', { name: '允许检查新版本' }))
    const dcr = screen.getByRole('switch', { name: '动态客户端注册' })
    fireEvent.click(dcr)
    for (const invalid of ['', '*.example.test', 'host.test:8080', 'https://host.test/path']) {
      enter('允许的回调主机', invalid)
      fireEvent.click(saveButton())
      expect(screen.getByRole('alert')).toHaveTextContent('请至少填写一个精确的回调主机')
    }
    expect(fetch).toHaveBeenCalledTimes(2)
    const builtin = { mode: 'builtin', dcrAllowedHosts: ['app.example.test', '::1'] }
    enter('允许的回调主机', ' app.example.test \n\n::1')
    fetch.mockResolvedValueOnce(success({ ...settings, revision: 2, remoteMcp: builtin }))
    fireEvent.click(saveButton())
    expect(await screen.findByText('更改已生效。')).toBeVisible()
    const [url, init] = fetch.mock.calls[2]
    expect(url).toBe(command)
    expect(init).toMatchObject({ method: 'POST', credentials: 'same-origin', cache: 'no-store', redirect: 'error' })
    expect(new Headers(init?.headers).get('X-CSRF-Token')).toBe('current')
    expect(JSON.parse(String(init?.body))).toEqual({ revision: 1, remoteMcp: builtin })
    expect(screen.getByLabelText('允许的回调主机')).toHaveValue('app.example.test\n::1')
    expect(screen.getByRole('switch', { name: '允许检查新版本' })).not.toBeChecked()
    fireEvent.click(dcr)
    expect(screen.queryByLabelText('允许的回调主机')).toBeNull()
    const manual = { mode: 'builtin', dcrAllowedHosts: null }
    fetch.mockResolvedValueOnce(success({ ...settings, revision: 3, remoteMcp: manual }))
    fireEvent.click(saveButton())
    await screen.findByText('更改已生效。')
    expect(JSON.parse(String(fetch.mock.calls[3][1]?.body))).toEqual({ revision: 2, remoteMcp: manual })
    fireEvent.click(screen.getByRole('radio', { name: '关闭' }))
    expect(screen.getByText(/已有的内置 OAuth 授权失效/)).toBeVisible()
    fetch.mockResolvedValueOnce(success({ ...settings, revision: 4 }))
    fireEvent.click(saveButton())
    await screen.findByText('更改已生效。')
    expect(JSON.parse(String(fetch.mock.calls[4][1]?.body))).toEqual({ revision: 3, remoteMcp: { mode: 'disabled' } })
    expect(sent.mock.calls).toEqual([2, 3, 4].map(revision => ['mailx-instance-settings-' + instanceId, revision]))
    fetch.mockResolvedValueOnce(success({ ...settings, revision: 5, updateCheckEnabled: false }))
    fireEvent.click(screen.getByRole('button', { name: '保存更改' }))
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(6))
    expect(JSON.parse(String(fetch.mock.calls[5][1]?.body))).toEqual({ revision: 4, updateCheckEnabled: false })
  })

  it('uses an independent secret, clears it immediately and blocks silent fallback to the old one on retry', async () => {
    const { settings, fetch, sent } = oidcSetup()
    settings.oidc = bound
    settings.remoteMcp = external
    const cache = createQueryClient()
    render(<QueryClientProvider client={cache}><WebAuthGate>{() => <WebServerPane />}</WebAuthGate></QueryClientProvider>)
    expect(await screen.findByText(/at\+jwt/)).toHaveTextContent(window.location.origin + '/mcp')
    expect(screen.getByText(/at\+jwt/)).toHaveTextContent('mcp:tools')
    expect(screen.getByLabelText('内省客户端 ID')).toHaveAccessibleDescription('请使用与 Web 登录不同的客户端 ID。')
    expect(screen.queryByRole('switch', { name: '动态客户端注册' })).toBeNull()
    const secret = screen.getByLabelText('内省客户端密钥')
    expect(secret).toHaveValue('')
    enter('内省客户端密钥', 'fresh-test-secret')
    let finish!: (response: Response) => void
    fetch.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
    fireEvent.click(saveButton())
    expect(secret).toHaveValue('')
    expect(screen.getByRole('button', { name: '正在保存…' })).toBeDisabled()
    expect(JSON.parse(String(fetch.mock.calls[2][1]?.body))).toEqual({
      revision: 1, remoteMcp: { ...external, introspectionSecret: { action: 'replace', value: 'fresh-test-secret' } },
    })
    expect(cache.getMutationCache().getAll()).toHaveLength(0)
    await act(async () => finish(failure('validation', 400, 'introspectionSecret')))
    expect(screen.getByRole('alert')).toHaveTextContent('请重新输入有效的内省客户端密钥')
    expect(screen.queryByText('private server detail')).toBeNull()
    fireEvent.click(saveButton())
    expect(fetch).toHaveBeenCalledTimes(3)
    enter('内省客户端 ID', provider.clientId)
    fireEvent.click(saveButton())
    expect(screen.getByRole('alert')).toHaveTextContent('须与网页登录的客户端 ID 不同')
    enter('内省客户端 ID', 'new-checker')
    fireEvent.click(saveButton())
    expect(fetch).toHaveBeenCalledTimes(3)
    enter('内省客户端密钥', 'second-test-secret')
    const next = { ...external, introspectionClientId: 'new-checker' }
    fetch.mockResolvedValueOnce(success({ ...settings, revision: 2, remoteMcp: next }))
    fireEvent.click(saveButton())
    await screen.findByText('更改已生效。')
    expect(JSON.parse(String(fetch.mock.calls[3][1]?.body))).toEqual({
      revision: 1, remoteMcp: { ...next, introspectionSecret: { action: 'replace', value: 'second-test-secret' } },
    })
    expect(cache.getMutationCache().getAll()).toHaveLength(0)
    expect(JSON.stringify(cache.getQueriesData({}))).not.toContain('test-secret')
    expect(sent.mock.calls).toEqual([['mailx-instance-settings-' + instanceId, 2]])
  })

  it('keeps credentials only for the stored ID and clears both fields when introspection is off', async () => {
    const { settings, fetch } = oidcSetup()
    settings.oidc = bound
    settings.remoteMcp = external
    render(<WebAuthGate>{() => <WebServerPane />}</WebAuthGate>)
    const toggle = await screen.findByRole('switch', { name: '令牌内省' })
    enter('内省客户端 ID', 'different')
    fireEvent.click(saveButton())
    expect(screen.getByRole('alert')).toHaveTextContent('请重新输入有效的内省客户端密钥')
    enter('内省客户端 ID', external.introspectionClientId)
    fetch.mockResolvedValueOnce(success(settings))
    fireEvent.click(saveButton())
    await screen.findByText('更改已生效。')
    expect(JSON.parse(String(fetch.mock.calls[2][1]?.body))).toEqual({
      revision: 1, remoteMcp: { ...external, introspectionSecret: { action: 'keep' } },
    })
    enter('内省客户端密钥', 'discard-this')
    fireEvent.click(toggle)
    expect(screen.queryByLabelText('内省客户端密钥')).toBeNull()
    const jwt = { mode: 'external_oidc', introspectionClientId: null }
    fetch.mockResolvedValueOnce(success({ ...settings, revision: 2, remoteMcp: jwt }))
    fireEvent.click(saveButton())
    await screen.findByText('更改已生效。')
    expect(JSON.parse(String(fetch.mock.calls[3][1]?.body))).toEqual({
      revision: 1, remoteMcp: { ...jwt, introspectionSecret: { action: 'clear' } },
    })
  })

  it('keeps tool access independent across navigation, refreshed modes and PAT creation and revocation', async () => {
    const { settings, client, receive, fetch, session } = oidcSetup()
    settings.access.publicOrigin = 'https://primary.example.test'
    settings.oidc = bound
    const tokenPath = '/api/v1/auth/mcp-tokens'
    const item = { id: 'new', name: 'Test client', tokenPrefix: 'mx', revokedAt: null }
    const pat = crypto.randomUUID()
    let issued = false
    fetch.mockImplementation(async (url, init) => {
      if (url === '/api/v1/auth/session') return success(session)
      if (url === get) return success(settings)
      if (url === '/api/v1/auth/mcp-oauth/clients') return success({ clients: [], dcrEnabled: false })
      if (url === tokenPath && init?.method === 'POST') {
        issued = true
        return success({ item, token: pat })
      }
      if (url === tokenPath + '/new' && init?.method === 'DELETE') {
        issued = false
        return success({ revoked: true })
      }
      if (url === tokenPath) return success({ tokens: issued ? [item] : [] })
      throw new Error('Unexpected request')
    })
    const target = { section: 'mcp' } as const
    render(<WebAuthGate>{() => <StartupGate client={client}>
      <SettingsDialog client={client} target={target} onClose={vi.fn()} />
    </StartupGate>}</WebAuthGate>)
    await screen.findByRole('dialog')
    fireEvent.click(await screen.findByRole('button', { name: '服务端设置' }))
    expect(await screen.findByRole('radio', { name: '关闭' })).toBeChecked()
    const manage = screen.getByRole('button', { name: '管理远程 MCP' })
    await waitFor(() => expect(manage).toBeEnabled())
    fireEvent.click(manage)
    expect(await screen.findByText(/远程 MCP 已关闭/)).toBeVisible()
    const tools = screen.getByRole('switch', { name: '授权 MCP 工具' })
    fireEvent.click(tools)
    expect(await screen.findByRole('alertdialog')).toHaveTextContent('允许客户端使用 MCP 工具')
    expect(screen.queryByText(/同一系统用户/)).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: '开启' }))
    await waitFor(() => expect(tools).toBeChecked())
    expect(screen.getByRole('status', { name: '状态' })).toHaveTextContent('已关闭')
    expect(screen.queryByRole('button', { name: '签发令牌' })).toBeNull()
    const refresh = (remoteMcp: InstanceSettings['remoteMcp']) => {
      settings.remoteMcp = remoteMcp
      settings.revision++
      act(() => receive('mailx-instance-settings-' + instanceId, settings.revision))
    }
    refresh({ mode: 'builtin', dcrAllowedHosts: null })
    expect(await screen.findByRole('link', { name: '前往主站' })).toHaveAttribute('href', 'https://primary.example.test/')
    expect(screen.queryByRole('button', { name: '签发令牌' })).toBeNull()
    expect(screen.queryByRole('button', { name: '生成客户端凭证' })).toBeNull()
    settings.access.publicOrigin = window.location.origin
    refresh({ mode: 'builtin', dcrAllowedHosts: null })
    expect(await screen.findByText('手动注册')).toBeVisible()
    expect(await screen.findByRole('button', { name: '生成客户端凭证' })).toBeVisible()
    refresh({ mode: 'builtin', dcrAllowedHosts: ['app.example.test'] })
    expect(await screen.findByText('动态注册已开启')).toBeVisible()
    refresh(external)
    expect(await screen.findByText('外部 OIDC')).toBeVisible()
    expect(screen.getByText(window.location.origin + '/mcp')).toBeVisible()
    expect(screen.queryByRole('button', { name: '生成客户端凭证' })).toBeNull()
    expect(tools).toBeChecked()
    fireEvent.click(screen.getByRole('switch', { name: /允许外部 Agent 将邮件移入废纸篓/ }))
    expect(await screen.findByRole('alertdialog')).toHaveTextContent('远程 MCP 客户端')
    fireEvent.click(screen.getByRole('button', { name: '取消' }))
    fireEvent.click(tools)
    await waitFor(() => expect(tools).not.toBeChecked())
    fireEvent.change(screen.getByPlaceholderText(/令牌备注名/), { target: { value: item.name } })
    fireEvent.click(screen.getByRole('button', { name: '签发令牌' }))
    expect(await screen.findByText(pat)).toBeVisible()
    expect(await screen.findByText(item.name)).toBeVisible()
    refresh({ mode: 'disabled' })
    expect(await screen.findByText(/远程 MCP 已关闭/)).toBeVisible()
    expect(screen.queryByRole('button', { name: '签发令牌' })).toBeNull()
    expect(screen.queryByText(pat)).toBeNull()
    fireEvent.click(await screen.findByRole('button', { name: '吊销' }))
    await waitFor(() => expect(screen.queryByText(item.name)).toBeNull())
    expect(issued).toBe(false)
    expect(client.setMcpEnabled.mock.calls).toEqual([[true], [false]])
    expect(client.getMcpClientConfig).not.toHaveBeenCalled()
    expect(fetch.mock.calls.filter(([url]) => url === command)).toHaveLength(0)
  })

  it('isolates unsaved edits across a peer update and a rejected revision until explicit reload', async () => {
    const { settings, client, receive, fetch } = oidcSetup()
    settings.oidc = bound
    render(<WebAuthGate>{() => <StartupGate client={client}><WebServerPane /></StartupGate>}</WebAuthGate>)
    fireEvent.click(await screen.findByRole('radio', { name: '外部 OIDC' }))
    fireEvent.click(screen.getByRole('switch', { name: '令牌内省' }))
    enter('内省客户端 ID', 'pending-client')
    enter('内省客户端密钥', 'discard-this')
    settings.remoteMcp = { mode: 'builtin', dcrAllowedHosts: null }
    settings.revision++
    act(() => receive('mailx-instance-settings-' + instanceId, settings.revision))
    expect(await screen.findByText(/其他页面已更改设置/)).toBeVisible()
    expect(screen.getByLabelText('内省客户端 ID')).toHaveValue('pending-client')
    expect(saveButton()).toBeDisabled()
    fireEvent.click(screen.getByRole('button', { name: '重新加载' }))
    await waitFor(() => expect(screen.getByRole('radio', { name: '内置 OAuth' })).toBeChecked())
    fireEvent.click(screen.getByRole('radio', { name: '外部 OIDC' }))
    fireEvent.click(screen.getByRole('switch', { name: '令牌内省' }))
    expect(screen.getByLabelText('内省客户端密钥')).toHaveValue('')
    fireEvent.click(screen.getByRole('switch', { name: '令牌内省' }))
    fetch.mockResolvedValueOnce(failure('revision_conflict', 409))
    fireEvent.click(saveButton())
    expect(await screen.findByText(/其他页面已更改设置/)).toBeVisible()
    expect(saveButton()).toBeDisabled()
    expect(screen.getByRole('radio', { name: '外部 OIDC' })).toBeChecked()
  })
})

describe('OIDC binding', () => {
  it('posts local proof and a new secret directly, clears inputs and keeps the authorization URL out of caches', async () => {
    const { session, fetch, sent } = oidcSetup()
    session.owner = { ...owner, totpEnabled: true }
    const assign = vi.fn()
    vi.stubGlobal('location', { ...window.location, assign })
    const cache = createQueryClient()
    render(<QueryClientProvider client={cache}><WebAuthGate>{() => <WebServerPane />}</WebAuthGate></QueryClientProvider>)
    fireEvent.click(await screen.findByRole('button', { name: '绑定身份' }))
    expect(screen.getByText(callback)).toBeVisible()
    expect(screen.getByLabelText('显示名称')).toHaveValue('OIDC')
    expect(screen.getByLabelText('登录范围')).toHaveValue(provider.scopes)
    enter('发行方', provider.issuer)
    enter('Client ID', provider.clientId)
    enter('登录范围', 'profile email')
    enter('Client Secret', 'client-test-secret')
    enter('当前本地密码', '\u0085' + testPass + '\ufeff')
    enter('6 位动态验证码或一次性恢复码', '123456')
    const begin = screen.getByRole('button', { name: '验证并前往登录' })
    fireEvent.click(begin)
    expect(await screen.findByText(/登录范围须包含 openid/)).toBeVisible()
    expect(fetch).toHaveBeenCalledTimes(2)
    enter('登录范围', provider.scopes)
    let finish!: (response: Response) => void
    fetch.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
    fireEvent.click(begin)
    expect(begin).toBeDisabled()
    expect(screen.getByLabelText('当前本地密码')).toHaveValue('')
    expect(screen.getByLabelText('6 位动态验证码或一次性恢复码')).toHaveValue('')
    expect(screen.getByLabelText('Client Secret')).toHaveValue('')
    const [url, init] = fetch.mock.calls[2]
    expect(url).toBe('/api/v1/rpc/instance_begin_oidc')
    expect(new Headers(init?.headers).get('X-CSRF-Token')).toBe('current')
    expect(JSON.parse(String(init?.body))).toEqual({
      revision: 1, config: { ...provider, clientSecret: { action: 'replace', value: 'client-test-secret' } },
      proof: { password: testPass, totpCode: '123456' },
    })
    const authorizationUrl = 'https://identity.example.test/auth?state=opaque'
    await act(async () => finish(success({ authorizationUrl })))
    expect(assign).toHaveBeenCalledExactlyOnceWith(authorizationUrl)
    expect(cache.getMutationCache().getAll()).toHaveLength(0)
    const cached = JSON.stringify(cache.getQueriesData({}))
    expect(cached).not.toContain(testPass)
    expect(cached).not.toMatch(/client-test-secret|123456|state=opaque/)
    expect(sent).not.toHaveBeenCalled()
  })

  it('keeps a stored secret only for the same issuer and client and requires an explicit change otherwise', async () => {
    const { settings, fetch } = oidcSetup()
    settings.oidc = { ...bound, verified: false }
    render(<WebAuthGate>{() => <WebServerPane />}</WebAuthGate>)
    fireEvent.click(await screen.findByRole('button', { name: '重新验证或换绑' }))
    expect(screen.getByText(/主站已更改/)).toBeVisible()
    const begin = screen.getByRole('button', { name: '验证并前往登录' })
    enter('当前本地密码', 'local-test-value')
    fetch.mockResolvedValueOnce(failure('invalid_credentials', 401))
    fireEvent.click(begin)
    expect(await screen.findByText(/请核对当前本地密码/)).toBeVisible()
    expect(JSON.parse(String(fetch.mock.calls.at(-1)?.[1]?.body)).config).toEqual({ ...provider, clientSecret: { action: 'keep' } })
    expect(screen.getByLabelText('当前本地密码')).toHaveValue('')
    enter('Client ID', 'different')
    enter('当前本地密码', 'local-test-value')
    fireEvent.click(begin)
    expect(await screen.findByText(/请检查客户端密钥/)).toBeVisible()
    expect(fetch).toHaveBeenCalledTimes(3)
    fireEvent.click(screen.getByRole('checkbox', { name: /使用公共客户端/ }))
    fetch.mockResolvedValueOnce(failure('oidc_unavailable', 503))
    fireEvent.click(begin)
    expect(await screen.findByText(/暂时无法连接或验证/)).toBeVisible()
    expect(JSON.parse(String(fetch.mock.calls.at(-1)?.[1]?.body)).config.clientSecret).toEqual({ action: 'clear' })
    expect(screen.queryByText('private server detail')).toBeNull()
    expect(screen.getByText(identity.subject)).toBeVisible()
  })

  it('consumes the callback, restores it on reload, and confirms only the server candidate with no second proof', async () => {
    const { client, fetch, settings, sent } = oidcSetup()
    window.history.replaceState(null, '', '/#oidc-binding')
    settings.pendingOidc = pending
    settings.oidc = { ...bound, subject: 'old-subject' }
    const app = <WebAuthGate>{() => <StartupGate client={client}>mail</StartupGate>}</WebAuthGate>
    const screenBeforeReload = render(app)
    expect(await screen.findByText(identity.subject)).toBeVisible()
    expect(screen.getByText('old-subject')).toBeVisible()
    expect(window.location.hash).toBe('')
    expect(JSON.stringify(window.history.state)).not.toContain(identity.subject)
    screenBeforeReload.unmount()
    render(app)
    const confirm = await screen.findByRole('button', { name: '确认绑定' })
    await waitFor(() => expect(confirm).toBeEnabled())
    expect(client.listAccounts).not.toHaveBeenCalled()
    expect(screen.queryByLabelText('当前本地密码')).toBeNull()
    settings.revision++
    settings.oidc = bound
    settings.pendingOidc = null
    fetch.mockResolvedValueOnce(success(settings))
    fireEvent.click(confirm)
    expect(await screen.findByText('已确认绑定。')).toBeVisible()
    const request = fetch.mock.calls.find(([url]) => url === '/api/v1/rpc/instance_confirm_oidc')
    expect(JSON.parse(String(request?.[1]?.body))).toEqual({ revision: 1, id: pending.id })
    expect(screen.queryByText('old-subject')).toBeNull()
    expect(sent).toHaveBeenCalledWith('mailx-instance-settings-' + instanceId, 2)
    expect(window.history.state?.oidcBinding).toBeUndefined()
    fireEvent.click(screen.getByRole('button', { name: '进入工作台' }))
    expect(await screen.findByText('mail')).toBeVisible()
  })

  it('cancels a candidate without changing the active identity or revision and refreshes peers', async () => {
    const { settings, fetch, sent } = oidcSetup()
    settings.oidc = bound
    settings.pendingOidc = { ...pending, subject: 'new-subject' }
    render(<WebAuthGate>{() => <WebServerPane />}</WebAuthGate>)
    const cancel = await screen.findByRole('button', { name: '取消绑定' })
    fetch.mockResolvedValueOnce(success({ ...settings, pendingOidc: null }))
    fireEvent.click(cancel)
    expect(await screen.findByText('已取消本次绑定。')).toBeVisible()
    expect(fetch.mock.calls[2][0]).toBe('/api/v1/rpc/instance_cancel_oidc')
    expect(JSON.parse(String(fetch.mock.calls[2][1]?.body))).toEqual({ revision: 1, id: pending.id })
    expect(screen.queryByText('new-subject')).toBeNull()
    expect(screen.getByText(bound.subject)).toBeVisible()
    expect(sent).toHaveBeenCalledWith('mailx-instance-settings-' + instanceId, 'oidc-cancelled')
  })

  it('drops a peer-cancelled candidate at the same revision while preserving another group edit', async () => {
    const { client, settings, receive } = oidcSetup()
    settings.pendingOidc = pending
    render(<WebAuthGate>{() => <StartupGate client={client}><WebServerPane /></StartupGate>}</WebAuthGate>)
    expect(await screen.findByText(identity.subject)).toBeVisible()
    enter('允许的内网主机', 'mx.lan')
    settings.pendingOidc = null
    act(() => receive('mailx-instance-settings-' + instanceId, 'oidc-cancelled'))
    await waitFor(() => expect(screen.queryByText(identity.subject)).toBeNull())
    expect(screen.getByLabelText('允许的内网主机')).toHaveValue('mx.lan')
    expect(screen.getByRole('button', { name: '保存网络权限' })).toBeEnabled()
  })

  it('ignores a late authorization redirect after a different session replaces the initiating session', async () => {
    const { session, fetch, receive } = oidcSetup()
    const assign = vi.fn()
    vi.stubGlobal('location', { ...window.location, assign })
    render(<WebAuthGate>{() => <WebServerPane />}</WebAuthGate>)
    fireEvent.click(await screen.findByRole('button', { name: '绑定身份' }))
    enter('发行方', provider.issuer)
    enter('Client ID', provider.clientId)
    enter('当前本地密码', '{{PASSWORD_3o89hm88}}')
    let finish!: (result: Response) => void
    fetch.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
    fireEvent.click(screen.getByRole('button', { name: '验证并前往登录' }))
    expect(JSON.parse(String(fetch.mock.calls[2][1]?.body)).config.clientSecret).toEqual({ action: 'clear' })
    session.csrfToken = 'next'
    session.loginMethod = 'oidc'
    act(() => receive('mailx-web-session', 'refresh'))
    expect(await screen.findByText(/请使用本地密码登录后管理绑定/)).toBeVisible()
    await act(async () => finish(success({ authorizationUrl: 'https://identity.example.test/auth?state=late' })))
    expect(assign).not.toHaveBeenCalled()
    expect(screen.queryByLabelText('当前本地密码')).toBeNull()
  })

  it('limits binding to the primary origin but lets local sessions unlink elsewhere with explicit proof', async () => {
    const { settings, fetch } = oidcSetup()
    settings.oidc = bound
    settings.remoteMcp = { mode: 'external_oidc', introspectionClientId: 'introspection' }
    settings.oidcCallbackUrl = 'https://site.example.test/api/v1/auth/oidc/callback'
    render(<WebAuthGate>{() => <WebServerPane />}</WebAuthGate>)
    expect(await screen.findByRole('link', { name: '前往主站' })).toHaveAttribute('href', 'https://site.example.test/')
    expect(screen.queryByRole('button', { name: '重新验证或换绑' })).toBeNull()
    expect(screen.getByText(/解绑身份将关闭外部 OIDC/)).toBeVisible()
    enter('内省客户端密钥', 'discard-this')
    fireEvent.click(screen.getByRole('button', { name: '解除绑定' }))
    expect(fetch).toHaveBeenCalledTimes(2)
    const proof = { password: testPass }
    enter('当前本地密码', proof.password)
    fetch.mockResolvedValueOnce(success({ ...settings, oidc: null, remoteMcp: { mode: 'disabled' }, revision: 2 }))
    fireEvent.click(screen.getByRole('button', { name: '确认解绑' }))
    expect(await screen.findByText('已解除 OIDC 绑定。')).toBeVisible()
    expect(screen.getByRole('radio', { name: '关闭' })).toBeChecked()
    expect(screen.queryByLabelText('内省客户端密钥')).toBeNull()
    expect(fetch.mock.calls[2][0]).toBe('/api/v1/rpc/instance_unbind_oidc')
    expect(JSON.parse(String(fetch.mock.calls[2][1]?.body))).toEqual({ revision: 1, proof })
    expect(screen.queryByText(identity.subject)).toBeNull()
  })

  it('offers no OIDC writes to an OIDC session and explains how to use a valid primary site', async () => {
    const { session, settings, fetch } = oidcSetup()
    session.loginMethod = 'oidc'
    settings.oidc = bound
    settings.oidcCallbackUrl = null
    render(<WebAuthGate>{() => <WebServerPane />}</WebAuthGate>)
    expect(await screen.findByText(/请使用本地密码登录后管理绑定/)).toBeVisible()
    expect(screen.getByText(/确认 HTTPS 主站/)).toBeVisible()
    expect(screen.queryByRole('button', { name: /换绑|解除绑定|绑定身份/ })).toBeNull()
    expect(fetch).toHaveBeenCalledTimes(2)
  })

  it('displays callback failure before startup, closes cleanly and never redirects automatically', async () => {
    const { client, fetch } = oidcSetup()
    client.getStartupStatus.mockResolvedValue({ state: 'failed', canRetry: true, revision: 2,
      error: { code: 'storageUnavailable', field: null, message: 'private server detail' } })
    window.history.replaceState(null, '', '/#oidc-binding-failed')
    render(<WebAuthGate>{() => <StartupGate client={client}>mail</StartupGate>}</WebAuthGate>)
    expect(await screen.findByText(/验证失败或已取消/)).toBeVisible()
    expect(screen.getByRole('button', { name: '绑定身份' })).toBeEnabled()
    expect(window.location.hash).toBe('')
    fireEvent.click(screen.getByRole('button', { name: '返回启动页' }))
    expect(await screen.findByText('邮件服务启动失败')).toBeVisible()
    expect(window.history.state?.oidcBinding).toBeUndefined()
    expect(fetch.mock.calls.every(([url]) => url === get || url === '/api/v1/auth/session')).toBe(true)
  })

  it('refreshes expired identities once and allows a new verification', async () => {
    const { settings, fetch } = oidcSetup()
    settings.pendingOidc = { ...pending, remainingMs: 0 }
    fetch.mockResolvedValueOnce(success({ authenticated: true, owner, instanceId, csrfToken: 'current', loginMethod: 'local' }))
      .mockResolvedValueOnce(success(settings))
    settings.pendingOidc = null
    render(<WebAuthGate>{() => <WebServerPane />}</WebAuthGate>)
    expect(await screen.findByText(/待绑定身份已过期/)).toBeVisible()
    await waitFor(() => expect(screen.getByRole('button', { name: '绑定身份' })).toBeEnabled())
    expect(screen.queryByRole('button', { name: '确认绑定' })).toBeNull()
    expect(fetch).toHaveBeenCalledTimes(3)
  })

  it('recovers from a confirmation conflict by reloading the server truth', async () => {
    const { settings, fetch } = oidcSetup()
    settings.pendingOidc = pending
    render(<WebAuthGate>{() => <WebServerPane />}</WebAuthGate>)
    const confirm = await screen.findByRole('button', { name: '确认绑定' })
    fetch.mockResolvedValueOnce(failure('revision_conflict', 409))
    fireEvent.click(confirm)
    expect(await screen.findByText(/其他页面已更改设置/)).toBeVisible()
    expect(confirm).toBeDisabled()
    settings.pendingOidc = null
    settings.revision++
    fireEvent.click(screen.getByRole('button', { name: '重新加载' }))
    expect(await screen.findByRole('button', { name: '绑定身份' })).toBeEnabled()
    expect(screen.queryByText(identity.subject)).toBeNull()
  })
})

describe('Server settings', () => {
  it('saves one group at a time, retains other edits and cancels the candidate from the original origin', async () => {
    const { fetch, settings, sent } = setup()
    render(<WebAuthGate>{() => <WebServerPane />}</WebAuthGate>)
    const primary = await screen.findByLabelText('主站地址')
    const access = {
      publicOrigin: 'https://mail.example.test:8443', additionalOrigins: ['http://192.168.1.9:8080'],
      trustedProxies: ['127.0.0.1', 'fd00::/64'],
    }
    fireEvent.change(primary, { target: { value: access.publicOrigin } })
    fireEvent.change(screen.getByLabelText('额外允许的来源'), { target: { value: access.additionalOrigins[0] } })
    fireEvent.change(screen.getByLabelText('可信反向代理'), { target: { value: '127.0.0.1\nfd00::/64\n' } })
    expect(screen.getByText(/重新授权/)).toBeVisible()
    fireEvent.change(screen.getByLabelText('允许的内网主机'), { target: { value: ' 10.0.0.2 \n\nmx.lan\n' } })
    fireEvent.click(screen.getByRole('switch', { name: '自定义出站代理' }))
    fireEvent.click(screen.getByRole('switch', { name: '允许检查新版本' }))
    let finish!: (result: Response) => void
    fetch.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
    fireEvent.click(screen.getByRole('button', { name: '保存网络权限' }))
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(3))
    const network = { allowPrivateOutbound: false, allowedPrivateHosts: ['10.0.0.2', 'mx.lan'], allowCustomProxies: true }
    expect(fetch.mock.calls[2][0]).toBe('/api/v1/rpc/instance_update_network')
    expect(JSON.parse(String(fetch.mock.calls[2][1]?.body))).toEqual({ revision: 1, ...network })
    const begin = screen.getByRole('button', { name: '验证访问设置' })
    expect(begin).toBeDisabled()
    expect(screen.getByRole('button', { name: '保存更改' })).toBeDisabled()
    Object.assign(settings, network, { revision: 2 })
    await act(async () => finish(success(settings)))
    await waitFor(() => expect(begin).toBeEnabled())
    expect(primary).toHaveValue(access.publicOrigin)
    settings.revision = 3
    settings.pendingAccess = {
      id: 'candidate', access, confirmationOrigin: access.publicOrigin, canConfirm: false,
      expiresAt: Math.floor(Date.now() / 1000) - 300, remainingMs: 300_000,
    }
    fetch.mockResolvedValueOnce(success(settings))
    fireEvent.click(begin)
    const link = await screen.findByRole('link', { name: '在新标签页重新登录' })
    await waitFor(() => expect(link).toHaveFocus())
    expect(link).toHaveAttribute('href', access.publicOrigin + '/#confirm-access')
    expect(link).toHaveAttribute('rel', 'noopener noreferrer')
    expect(link).toHaveAttribute('target', '_blank')
    expect(screen.getByRole('timer')).toHaveTextContent(/剩余 [45]:\d\d/)
    expect(screen.getByText('自动同源')).toBeVisible()
    expect(screen.queryByRole('button', { name: '确认使用新设置' })).toBeNull()
    expect(fetch.mock.calls[3][0]).toBe('/api/v1/rpc/instance_begin_access')
    expect(JSON.parse(String(fetch.mock.calls[3][1]?.body))).toEqual({ revision: 2, access })
    settings.revision = 4
    settings.pendingAccess = null
    fetch.mockResolvedValueOnce(success(settings))
    fireEvent.click(screen.getByRole('button', { name: '取消更改' }))
    expect(await screen.findByText(/已取消更改/)).toBeVisible()
    expect(fetch.mock.calls[4][0]).toBe('/api/v1/rpc/instance_cancel_access')
    expect(JSON.parse(String(fetch.mock.calls[4][1]?.body))).toEqual({ revision: 3, id: 'candidate' })
    expect(screen.getByLabelText('主站地址')).toHaveValue('')
    expect(screen.getByRole('switch', { name: '允许检查新版本' })).not.toBeChecked()
    fetch.mockResolvedValueOnce(success({ ...settings, revision: 5, updateCheckEnabled: false }))
    fireEvent.click(screen.getByRole('button', { name: '保存更改' }))
    expect(await screen.findByText('更改已生效。')).toBeVisible()
    expect(JSON.parse(String(fetch.mock.calls[5][1]?.body))).toEqual({ revision: 4, updateCheckEnabled: false })
    expect(sent.mock.calls.map(([, revision]) => revision)).toEqual([2, 3, 4, 5])
  })

  it('keeps field errors local and preserves unsaved access and network values after a conflict', async () => {
    const { fetch, settings } = setup()
    settings.bodyOrigin = 'https://body.example.test'
    render(<WebAuthGate>{() => <WebServerPane />}</WebAuthGate>)
    const primary = await screen.findByLabelText('主站地址')
    const begin = screen.getByRole('button', { name: '验证访问设置' })
    for (const value of [
      settings.bodyOrigin, 'https://owner@mx.test', 'https://mx.test/path', 'https://mx.test?q=1',
      'https://mx.test#x', 'https://mx.test:0', 'http://[::1]:000/',
    ]) {
      fireEvent.change(primary, { target: { value } })
      fireEvent.click(begin)
      expect(primary).toHaveAttribute('aria-invalid', 'true')
    }
    fireEvent.change(primary, { target: { value: '' } })
    fireEvent.change(screen.getByLabelText('额外允许的来源'), { target: { value: 'https://alias.test' } })
    fireEvent.click(begin)
    expect(screen.getByRole('alert')).toHaveTextContent('请先指定主站')
    expect(fetch).toHaveBeenCalledTimes(2)
    fireEvent.change(primary, { target: { value: 'http://192.168.0.1:8080' } })
    fetch.mockResolvedValueOnce(failure('validation', 400, 'trustedProxies'))
    fireEvent.click(begin)
    expect(await screen.findByText(/请逐行填写可信代理/)).toBeVisible()
    const hosts = screen.getByLabelText('允许的内网主机')
    fireEvent.change(hosts, { target: { value: '*.lan' } })
    const saveNetwork = screen.getByRole('button', { name: '保存网络权限' })
    fetch.mockResolvedValueOnce(failure('validation', 400, 'allowedPrivateHosts'))
    fireEvent.click(saveNetwork)
    expect(await screen.findByText(/去掉端口、网段和通配符/)).toBeVisible()
    expect(hosts).toHaveValue('*.lan')
    fireEvent.change(hosts, { target: { value: 'nas.lan' } })
    fetch.mockResolvedValueOnce(failure('revision_conflict', 409))
    fireEvent.click(saveNetwork)
    expect(await screen.findByText(/其他页面已更改设置/)).toBeVisible()
    expect(primary).toHaveValue('http://192.168.0.1:8080')
    expect(hosts).toHaveValue('nas.lan')
    expect(begin).toBeDisabled()
    settings.revision = 2
    fireEvent.click(screen.getByRole('button', { name: '重新加载' }))
    await waitFor(() => expect(hosts).toHaveValue('imap.example.test'))
    expect(primary).toHaveValue('')
  })

  it('requires a fresh local login and TOTP even with a valid session and opens confirmation before the mailbox', async () => {
    window.history.replaceState(null, '', '/#confirm-access')
    const { session, fetch, settings, sent, client } = setup()
    const discard = vi.fn()
    const access = { ...snapshot.access, publicOrigin: window.location.origin }
    settings.pendingAccess = {
      id: 'pending', access, confirmationOrigin: window.location.origin, canConfirm: true,
      expiresAt: Math.floor(Date.now() / 1000) - 300, remainingMs: 300_000,
    }
    fetch.mockResolvedValueOnce(success({ ...session, loginMethod: 'oidc', oidcEnabled: true }))
    render(<WebAuthGate onSessionExpired={discard}>{() => <StartupGate client={client}>mail</StartupGate>}</WebAuthGate>)
    const email = await screen.findByLabelText('邮箱地址')
    expect(screen.queryByText(/OIDC/)).toBeNull()
    expect(fetch).toHaveBeenCalledOnce()
    fireEvent.change(email, { target: { value: owner.email } })
    fireEvent.change(screen.getByLabelText('密码'), { target: { value: 'local-login-test' } })
    fetch.mockResolvedValueOnce(failure('totp_required', 401))
    fireEvent.click(screen.getByRole('button', { name: '使用本地账号登录' }))
    fireEvent.change(await screen.findByLabelText(/动态验证码或一次性恢复码/), { target: { value: '123456' } })
    session.csrfToken = 'verified'
    fetch.mockResolvedValueOnce(success(session))
    fireEvent.click(screen.getByRole('button', { name: '验证并登录' }))
    const confirm = await screen.findByRole('button', { name: '确认使用新设置' })
    await waitFor(() => expect(confirm).toBeEnabled())
    expect(client.listAccounts).not.toHaveBeenCalled()
    expect(discard).not.toHaveBeenCalled()
    const messages = sent.mock.calls.filter(([channel]) => channel === 'mailx-web-session').map(([, data]) => data)
    expect(messages.map(m => m.event)).toEqual(['rotation-started', 'refresh', 'rotation-started', 'refresh'])
    expect(messages[0].rotationId).toBe(messages[1].rotationId)
    expect(messages[2].rotationId).toBe(messages[3].rotationId)
    expect(screen.queryByRole('button', { name: '进入工作台' })).toBeNull()
    expect(screen.queryByLabelText('允许的内网主机')).toBeNull()
    expect(fetch.mock.calls.slice(0, 4).map(([url]) => url)).toEqual([
      '/api/v1/auth/session', '/api/v1/auth/local/login', '/api/v1/auth/local/login', get,
    ])
    expect(window.location.hash).toBe('#confirm-access')
    expect(window.location.search).toBe('')
    fetch.mockResolvedValueOnce(success({ ...settings, revision: 2, access, pendingAccess: null }))
    fireEvent.click(confirm)
    expect(await screen.findByText('新的访问设置已生效。')).toBeVisible()
    const [url, init] = fetch.mock.calls.at(-1)!
    expect(url).toBe('/api/v1/rpc/instance_confirm_access')
    expect(JSON.parse(String(init?.body))).toEqual({ revision: 1, id: 'pending' })
    expect(new Headers(init?.headers).get('X-CSRF-Token')).toBe('verified')
    expect(screen.queryByLabelText('主站地址')).toBeNull()
    expect(window.location.hash).toBe('')
    fireEvent.click(screen.getByRole('button', { name: '进入工作台' }))
    expect(await screen.findByText('mail')).toBeVisible()
    expect(window.location.hash).toBe('')
    expect(discard).not.toHaveBeenCalled()
  })

  it.each(['connection', 'body'])('recovers workspace access after losing the confirmation %s', async (lost) => {
    const { settings, fetch } = setup()
    const onEnter = vi.fn()
    const access = { ...settings.access, publicOrigin: window.location.origin }
    settings.pendingAccess = {
      id: 'active', access, confirmationOrigin: access.publicOrigin, canConfirm: true,
      expiresAt: 0, remainingMs: 200_000,
    }
    render(<WebAuthGate>{() => <WebServerPane onEnter={onEnter} />}</WebAuthGate>)
    const confirm = await screen.findByRole('button', { name: '确认使用新设置' })
    expect(screen.queryByRole('button', { name: '进入工作台' })).toBeNull()
    Object.assign(settings, { revision: 3, access, pendingAccess: null })
    if (lost === 'body') fetch.mockResolvedValueOnce(new Response('{"ok":true,"data":'))
    else fetch.mockRejectedValueOnce(new TypeError('connection lost'))
    fireEvent.click(confirm)
    fireEvent.click(await screen.findByRole('button', { name: '进入工作台' }))
    expect(onEnter).toHaveBeenCalledOnce()
  })

  it('can back out of reauthentication without logging out or telling other tabs to clear their sessions', async () => {
    window.history.replaceState(null, '', '/#confirm-access')
    const { fetch, sent } = setup()
    const discard = vi.fn()
    render(<WebAuthGate onSessionExpired={discard}>{() => 'existing session'}</WebAuthGate>)
    fireEvent.click(await screen.findByRole('button', { name: '返回' }))
    expect(await screen.findByText('existing session')).toBeVisible()
    expect(window.location.hash).toBe('')
    expect(fetch).toHaveBeenCalledOnce()
    expect(discard).not.toHaveBeenCalled()
    expect(sent).not.toHaveBeenCalled()
  })

  it('offers fresh sign-in after a missing confirmation proof and reloads once at expiry', async () => {
    const { fetch, settings } = setup()
    settings.pendingAccess = {
      id: 'pending', access: snapshot.access, confirmationOrigin: window.location.origin, canConfirm: true,
      expiresAt: Math.floor(Date.now() / 1000) - 300, remainingMs: 300_000,
    }
    render(<WebAuthGate>{() => <WebServerPane />}</WebAuthGate>)
    const confirm = await screen.findByRole('button', { name: '确认使用新设置' })
    fetch.mockResolvedValueOnce(failure('validation', 400, 'confirmationOrigin'))
    fireEvent.click(confirm)
    expect(await screen.findByText(/请从确认地址/)).toBeVisible()
    expect(screen.queryByRole('button', { name: '确认使用新设置' })).toBeNull()
    expect(screen.getByRole('link')).toHaveAttribute('href', window.location.origin + '/#confirm-access')
    const hosts = screen.getByLabelText('允许的内网主机')
    fireEvent.change(hosts, { target: { value: 'mx.lan' } })
    settings.pendingAccess = null
    settings.revision++
    const clock = vi.spyOn(performance, 'now').mockReturnValue(performance.now() + 301_000)
    try {
      await waitFor(() => expect(screen.queryByRole('timer')).toBeNull(), { timeout: 2500 })
      expect(screen.getByText(/确认时间已到/)).toBeVisible()
      expect(hosts).toHaveValue('mx.lan')
      expect(screen.getByText(/其他页面已更改设置/)).toBeVisible()
      expect(fetch.mock.calls.map(([url]) => url)).toEqual(['/api/v1/auth/session', get, '/api/v1/rpc/instance_confirm_access', get])
    } finally {
      clock.mockRestore()
    }
  })

  it('reads only after authentication and uses a protected, independent RPC for each operation', async () => {
    const { client, fetch, sent, settings } = oidcSetup()
    settings.remoteMcp = { mode: 'builtin', dcrAllowedHosts: ['client.example.test'] }
    render(<WebAuthGate>{() => <SettingsDialog client={client} target={{ section: 'server' }} onClose={vi.fn()} />}</WebAuthGate>)
    expect(await screen.findByLabelText('允许的回调主机')).toHaveValue('client.example.test')
    expect(screen.getByRole('textbox', { name: '允许的内网主机' })).toHaveValue('imap.example.test')
    expect(screen.getByText('同端口沙箱')).toBeVisible()
    expect(screen.getByText('外部提供')).toBeVisible()
    expect(screen.getByRole('button', { name: '服务端' })).toBeVisible()
    const toggle = screen.getByRole('switch', { name: '允许检查新版本' })
    fireEvent.click(toggle)
    expect(fetch).toHaveBeenCalledTimes(2)
    fetch.mockResolvedValueOnce(success({ ...settings, revision: 2, updateCheckEnabled: false }))
    fireEvent.click(screen.getByRole('button', { name: '保存更改' }))
    expect(await screen.findByText('更改已生效。')).toBeVisible()
    expect(toggle).not.toBeChecked()
    expect(fetch.mock.calls.map(([url]) => url)).toEqual(['/api/v1/auth/session', get, update])
    for (const [, init] of fetch.mock.calls.slice(1)) {
      expect(init).toMatchObject({ method: 'POST', credentials: 'same-origin', cache: 'no-store' })
      expect(new Headers(init?.headers).get('X-CSRF-Token')).toBe('current')
    }
    expect(fetch.mock.calls[1][1]?.body).toBe('{}')
    expect(JSON.parse(String(fetch.mock.calls[2][1]?.body))).toEqual({ revision: 1, updateCheckEnabled: false })
    expect(sent.mock.calls).toEqual([['mailx-instance-settings-' + instanceId, 2]])
    expect(client.getSettings).not.toHaveBeenCalled()
  })

  it('keeps failed edits and only replaces a conflict on a successful explicit reload', async () => {
    const { fetch, settings, sent } = setup()
    render(<WebAuthGate>{() => <WebServerPane />}</WebAuthGate>)
    const toggle = await screen.findByRole('switch', { name: '允许检查新版本' })
    fireEvent.click(toggle)
    for (const [code, status, message] of [
      ['validation', 400, '请检查填写的内容'], ['internal', 500, '保存失败'], ['revision_conflict', 409, '其他页面已更改设置'],
    ] as const) {
      fetch.mockResolvedValueOnce(failure(code, status))
      fireEvent.click(screen.getByRole('button', { name: '保存更改' }))
      await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent(message))
      expect(toggle).not.toBeChecked()
    }
    expect(screen.getByRole('button', { name: '保存更改' })).toBeDisabled()
    expect(screen.queryByText('private server detail')).toBeNull()
    expect(sent).not.toHaveBeenCalled()
    fetch.mockResolvedValueOnce(failure('internal', 500))
    fireEvent.click(screen.getByRole('button', { name: '重新加载' }))
    expect(await screen.findByText('无法读取服务端设置。')).toBeVisible()
    expect(toggle).not.toBeChecked()
    settings.revision = 3
    fireEvent.click(screen.getByRole('button', { name: '重新加载' }))
    await waitFor(() => expect(toggle).toBeChecked())
    expect(screen.queryByRole('alert')).toBeNull()
  })

  it('refreshes only the management snapshot and preserves a dirty edit on a peer revision', async () => {
    const { client, fetch, settings, receive } = setup()
    render(<WebAuthGate>{() => <StartupGate client={client}><WebServerPane /></StartupGate>}</WebAuthGate>)
    const toggle = await screen.findByRole('switch', { name: '允许检查新版本' })
    const channel = 'mailx-instance-settings-' + instanceId
    settings.revision++
    settings.updateCheckEnabled = false
    act(() => receive(channel, 2))
    await waitFor(() => expect(toggle).not.toBeChecked())
    fireEvent.click(toggle)
    settings.revision++
    act(() => receive(channel, 3))
    expect(await screen.findByText(/其他页面已更改设置/)).toBeVisible()
    expect(toggle).toBeChecked()
    act(() => receive(channel, 2))
    expect(fetch.mock.calls.map(([url]) => url)).toEqual(['/api/v1/auth/session', get, get, get])
    expect(client.getStartupStatus).toHaveBeenCalledOnce()
    expect(client.listAccounts).toHaveBeenCalledOnce()
  })

  it('finishes the peer refresh when an older save response arrives during the read', async () => {
    const { client, settings, fetch, receive } = setup()
    render(<WebAuthGate>{() => <StartupGate client={client}><WebServerPane /></StartupGate>}</WebAuthGate>)
    const toggle = await screen.findByRole('switch', { name: '允许检查新版本' })
    let finishSave!: (response: Response) => void
    let finishRead!: (response: Response) => void
    fetch.mockReturnValueOnce(new Promise(resolve => { finishSave = resolve }))
      .mockReturnValueOnce(new Promise(resolve => { finishRead = resolve }))
    fireEvent.click(toggle)
    fireEvent.click(screen.getByRole('button', { name: '保存更改' }))
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(3))
    settings.revision = 3
    settings.bodyOrigin = 'https://new-body.example.test'
    act(() => receive('mailx-instance-settings-' + instanceId, 3))
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(4))
    await act(async () => finishSave(success({ ...snapshot, revision: 2, updateCheckEnabled: false })))
    await act(async () => finishRead(success(settings)))
    expect(await screen.findByText(settings.bodyOrigin)).toBeVisible()
    await waitFor(() => expect(toggle).toBeChecked())
    expect(screen.queryByText('更改已生效。')).toBeNull()
  })

  it('keeps a late read from a previous session out of a rotated session on the same instance', async () => {
    const { session, settings, fetch, receive } = setup()
    let finish!: (response: Response) => void
    fetch.mockResolvedValueOnce(success(session)).mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
    render(<WebAuthGate>{() => <WebServerPane />}</WebAuthGate>)
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(2))
    session.csrfToken = 'rotated'
    settings.updateCheckEnabled = false
    settings.bodyOrigin = 'https://body.example.test'
    act(() => receive('mailx-web-session', 'refresh'))
    expect(await screen.findByText(settings.bodyOrigin)).toBeVisible()
    expect(new Headers(fetch.mock.calls.at(-1)?.[1]?.headers).get('X-CSRF-Token')).toBe('rotated')
    await act(async () => finish(success({ ...snapshot, revision: 10 })))
    expect(screen.getByRole('switch', { name: '允许检查新版本' })).not.toBeChecked()
    expect(screen.getByText(settings.bodyOrigin)).toBeVisible()
  })

  it('opens the same settings before mail startup, with localized diagnostics and no mailbox requests', async () => {
    const { client, settings, fetch } = setup()
    settings.startup = {
      state: 'failed', canRetry: true, revision: 2,
      error: { code: 'storageUnavailable', field: null, message: 'private server detail' },
    }
    client.getStartupStatus.mockResolvedValue(settings.startup)
    render(<WebAuthGate>{() => <StartupGate client={client}>mail</StartupGate>}</WebAuthGate>)
    await screen.findByText('邮件服务启动失败')
    expect(fetch).toHaveBeenCalledOnce()
    fireEvent.click(screen.getByRole('button', { name: '服务端设置' }))
    expect(await screen.findByText('邮件服务启动失败')).toBeVisible()
    expect(screen.queryByText('private server detail')).toBeNull()
    act(() => applyLanguage('en', 'en'))
    fireEvent.click(screen.getByRole('switch', { name: 'Allow update checks' }))
    fetch.mockResolvedValueOnce(success({ ...settings, revision: 2, updateCheckEnabled: false }))
    fireEvent.click(screen.getByRole('button', { name: 'Save changes' }))
    expect(await screen.findByText('Changes applied.')).toBeVisible()
    fireEvent.click(screen.getByRole('button', { name: 'Back to startup' }))
    expect(screen.queryByRole('switch', { name: '允许检查新版本' })).toBeNull()
    expect(client.listAccounts).not.toHaveBeenCalled()
    expect(client.getSettings).not.toHaveBeenCalled()
  })

  it('preserves the draft when another tab recovers mail while settings are open', async () => {
    const { client, settings } = setup()
    settings.startup = {
      state: 'failed', canRetry: true, revision: 2,
      error: { code: 'storageUnavailable', field: null, message: 'test' },
    }
    client.getStartupStatus.mockResolvedValueOnce(settings.startup).mockResolvedValue({ state: 'ready', revision: 3 })
    render(<WebAuthGate>{() => <StartupGate client={client}>mail</StartupGate>}</WebAuthGate>)
    fireEvent.click(await screen.findByRole('button', { name: '服务端设置' }))
    fireEvent.click(await screen.findByRole('switch', { name: '允许检查新版本' }))
    expect(screen.getByText('邮件服务启动失败')).toBeVisible()
    settings.startup = { state: 'ready', revision: 3 }
    await act(async () => { window.dispatchEvent(new Event('focus')) })
    await waitFor(() => expect(client.getStartupStatus).toHaveBeenCalledTimes(2))
    expect(await screen.findByText('运行正常')).toBeVisible()
    expect(screen.getByRole('switch', { name: '允许检查新版本' })).not.toBeChecked()
    expect(screen.getByRole('button', { name: '保存更改' })).toBeEnabled()
    expect(client.listAccounts).not.toHaveBeenCalled()
    fireEvent.click(screen.getByRole('button', { name: '进入工作台' }))
    expect(await screen.findByText('mail')).toBeVisible()
  })

  it('displays the latest settings when startup recovered before opening the pane', async () => {
    const { client } = setup()
    client.getStartupStatus.mockResolvedValue({
      state: 'failed', canRetry: true, revision: 8,
      error: { code: 'storageUnavailable', field: null, message: 'test' },
    })
    render(<WebAuthGate>{() => <StartupGate client={client}>mail</StartupGate>}</WebAuthGate>)
    await screen.findByText('邮件服务启动失败')
    fireEvent.click(screen.getByRole('button', { name: '服务端设置' }))
    expect(await screen.findByText('运行正常')).toBeVisible()
  })

  it('restarts an unfinished first read when the mail core becomes ready', async () => {
    const { client, fetch } = setup()
    const failure = {
      state: 'failed', canRetry: true, revision: 2,
      error: { code: 'storageUnavailable', field: null, message: 'test' },
    } as const
    client.getStartupStatus.mockResolvedValueOnce(failure).mockResolvedValue({ state: 'ready', revision: 3 })
    render(<WebAuthGate>{() => <StartupGate client={client}>mail</StartupGate>}</WebAuthGate>)
    await screen.findByText('邮件服务启动失败')
    let finish!: (response: Response) => void
    fetch.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
    fireEvent.click(screen.getByRole('button', { name: '服务端设置' }))
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(2))
    await act(async () => { window.dispatchEvent(new Event('focus')) })
    expect(await screen.findByText('运行正常')).toBeVisible()
    await act(async () => finish(success({ ...snapshot, startup: failure })))
    expect(screen.queryByText('邮件服务启动失败')).toBeNull()
  })
})
