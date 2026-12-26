import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import { testClient } from '@/features/accounts/test-fixtures'
import { hasPendingWebPostSetupOnboarding } from '@/features/onboarding/onboarding-storage'
import { StartupGate } from '@/features/startup/startup-gate'
import { applyLanguage } from '@/i18n/locale'
import { createHttpClient } from '@/lib/http-client'
import { applySessionMetadata, fetchTotpStatus, getActiveCsrfToken, type AuthSessionResponse } from './auth-api'
import { McpOAuthConsentPage } from './mcp-oauth-consent-page'
import { WebAccountButton, WebAccountPane } from './web-account-security'
import { WebAuthGate } from './web-auth-gate'

const user = {
  id: 'local-1', email: 'admin@example.test', displayName: 'Admin',
  role: 'admin', provider: 'local', totpEnabled: false,
}
const signedOut: AuthSessionResponse = {
  authenticated: false, authMode: 'local', oidcEnabled: false, localEnabled: true,
  setupRequired: false, bodyOrigin: '', csrfToken: null, user: null, expiresAt: null,
  remoteMcpEnabled: false, mcpOAuthMode: 'disabled', mcpOAuthDcrEnabled: false,
  mcpOAuthDcrAllowedHosts: [], allowPrivateOutbound: false, allowedPrivateHosts: [], allowCustomProxies: false,
}
const session = {
  ...signedOut, authenticated: true, user, csrfToken: 'before', expiresAt: Math.floor(Date.now() / 1000) + 43200,
}
const enabled = { ...session, user: { ...user, totpEnabled: true }, csrfToken: 'after' }
const codes = Array.from({ length: 8 }, (_, index) => 'code-' + index)
const credentials = { email: user.email, password: 'correct horse battery' }

function success(data: unknown) {
  return Response.json({ ok: true, data })
}

function totpStatus(recoveryCodesVersion: string | null) {
  return success({ totpEnabled: true, remainingRecoveryCodes: recoveryCodesVersion === null ? 0 : 8, recoveryCodesVersion })
}

function failure(code: string, status = 401) {
  return Response.json({ ok: false, error: { code, message: 'server error' } }, { status })
}

function mockServer(initial: AuthSessionResponse) {
  const channel = { onmessage: null as ((event: MessageEvent) => void) | null, postMessage: vi.fn(), close: vi.fn() }
  vi.stubGlobal('BroadcastChannel', class { constructor() { return channel } })
  const fetch = vi.fn<typeof window.fetch>().mockResolvedValueOnce(success(initial))
  vi.stubGlobal('fetch', fetch)
  function expectPost(path: string, body: object, csrf: string | null = null) {
    const [url, init] = fetch.mock.calls.at(-1)!
    expect(url).toBe('/api/v1/auth/' + path)
    expect(init).toMatchObject({ method: 'POST', credentials: 'same-origin' })
    expect(JSON.parse(String(init?.body))).toEqual(body)
    expect(new Headers(init?.headers).get('X-CSRF-Token')).toBe(csrf)
  }
  function receive(data: string) {
    channel.onmessage?.(new MessageEvent('message', { data }))
  }
  return { fetch, channel, expectPost, receive }
}

function enter(placeholder: string | RegExp, value: string) {
  fireEvent.change(screen.getByPlaceholderText(placeholder), { target: { value } })
}

function click(name: string | RegExp) {
  fireEvent.click(screen.getByRole('button', { name }))
}

function submitDialog() {
  fireEvent.submit(screen.getByRole('dialog').querySelector('form')!)
}

function deferredResponse() {
  let resolve!: (value: Response) => void
  const promise = new Promise<Response>((complete) => { resolve = complete })
  return { promise, resolve }
}

afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  applySessionMetadata(null)
})

describe('Local sign-in and setup', () => {
  it('waits for the registration state before offering local sign-in after a failed first read', async () => {
    const fetch = vi.fn<typeof window.fetch>()
      .mockRejectedValueOnce(new Error('offline'))
      .mockResolvedValueOnce(success({ ...signedOut, setupRequired: true }))
    vi.stubGlobal('fetch', fetch)
    render(<WebAuthGate>{() => null}</WebAuthGate>)

    expect(await screen.findByRole('alert')).toHaveTextContent('请求失败')
    expect(screen.queryByPlaceholderText(/邮箱/)).not.toBeInTheDocument()
    click('重试')
    expect(await screen.findByRole('checkbox', { name: /开启两步验证/ })).toBeChecked()
    expect(screen.queryByRole('button', { name: '使用本地账号登录' })).not.toBeInTheDocument()
    expect(fetch.mock.calls.map(([url]) => url)).toEqual(['/api/v1/auth/session', '/api/v1/auth/session'])
  })

  it('explains a disabled account on local sign-in and after an OIDC redirect', async () => {
    window.history.replaceState(null, '', '/?auth_error=account_disabled')
    const { fetch } = mockServer({ ...signedOut, authMode: 'both', oidcEnabled: true })
    render(<WebAuthGate>{() => null}</WebAuthGate>)
    expect(await screen.findByRole('alert')).toHaveTextContent('账号已停用')
    expect(window.location.search).toBe('')
    enter(/邮箱/, user.email)
    enter(/密码/, credentials.password)
    fetch.mockResolvedValueOnce(failure('account_disabled', 403))
    click('使用本地账号登录')
    expect(await screen.findByRole('alert')).toHaveTextContent('账号已停用')
    act(() => applyLanguage('en', 'en'))
    expect(screen.getByRole('alert')).toHaveTextContent('account has been disabled')
  })

  it('translates a setup validation error again when the language changes', async () => {
    const { fetch } = mockServer({ ...signedOut, setupRequired: true })
    render(<WebAuthGate>{() => null}</WebAuthGate>)
    await screen.findByPlaceholderText(/邮箱/)
    enter(/邮箱/, user.email)
    enter(/密码/, credentials.password)
    fetch.mockResolvedValueOnce(failure('validation', 400))
    click(/下一步/)
    expect(await screen.findByRole('alert')).toHaveTextContent('请检查填写的内容')
    act(() => applyLanguage('en', 'en'))
    expect(screen.getByRole('alert')).toHaveTextContent('Check the information you entered')
    expect(screen.getByDisplayValue(user.email)).toBeVisible()
    expect(fetch).toHaveBeenCalledTimes(2)
  })

  it('uses the single-step setup only after the administrator opts out and starts mailbox onboarding', async () => {
    const { fetch, expectPost } = mockServer({ ...signedOut, setupRequired: true })
    render(<WebAuthGate>{(account) => <span>{account.email}</span>}</WebAuthGate>)
    const toggle = await screen.findByRole('checkbox', { name: /开启两步验证/ })
    expect(toggle).toBeChecked()
    fireEvent.click(toggle)
    expect(screen.getByRole('alert')).toHaveTextContent('仅凭密码')
    enter(/邮箱/, user.email)
    enter(/密码/, credentials.password)
    fetch.mockResolvedValueOnce(success({ session, totpSecret: null, otpauthUri: null, recoveryCodes: [] }))
    click('创建管理员')
    expect(await screen.findByText(user.email)).toBeVisible()
    expectPost('local/setup', { ...credentials, displayName: '', enableTotp: false })
    expect(hasPendingWebPostSetupOnboarding()).toBe(true)
    expect(getActiveCsrfToken()).toBe(session.csrfToken)
  })

  it.each([
    ['zh-CN', '在此浏览器保持登录 30 天', /可信的私有网络.*截获.*会话到期前访问你的邮箱/],
    ['en', 'Stay signed in on this browser for 30 days', /trusted private network.*intercepts.*mailbox until the session expires/],
  ] as const)('warns on HTTP and preserves the choice through the challenge and back in %s', async (locale, label, warning) => {
    applyLanguage(locale, locale)
    vi.stubGlobal('location', new URL('http://mail.test/'))
    const { fetch, expectPost, channel } = mockServer(signedOut)
    render(<WebAuthGate>{(account) => <span>{account.email}</span>}</WebAuthGate>)
    const toggle = await screen.findByRole('checkbox', { name: label })
    expect(toggle).not.toBeChecked()
    expect(screen.getByText(/12 (小时|hours)/)).toBeVisible()
    expect(screen.queryByText(warning)).toBeNull()
    fireEvent.click(toggle)
    expect(screen.getByText(warning)).toBeVisible()
    enter(/邮箱|Email address/, user.email)
    enter(/密码|Password/, credentials.password)
    expect(screen.queryByPlaceholderText(/恢复码|recovery code/)).toBeNull()
    fetch.mockResolvedValueOnce(failure('totp_required'))
    click(/使用本地账号登录|Sign in with local account/)
    expect(await screen.findByPlaceholderText(/恢复码|recovery code/)).toBeVisible()
    expectPost('local/login', { ...credentials, rememberMe: true })
    expect(screen.queryByPlaceholderText(/密码|Password/)).toBeNull()
    click(/返回修改|Back/)
    expect(screen.getByDisplayValue(user.email)).toBeVisible()
    expect(screen.getByRole('checkbox', { name: label })).toBeChecked()
    fetch.mockResolvedValueOnce(failure('totp_required'))
    click(/使用本地账号登录|Sign in with local account/)
    await screen.findByPlaceholderText(/恢复码|recovery code/)
    enter(/恢复码|recovery code/, ' fallback ')
    fetch.mockResolvedValueOnce(success(enabled))
    click(/验证并登录|Verify and sign in/)
    expect(await screen.findByText(user.email)).toBeVisible()
    expectPost('local/login', { ...credentials, totpCode: 'fallback', rememberMe: true })
    expect(channel.postMessage.mock.calls).toEqual([['refresh']])
  })

  it('supports the 12-hour default, inline errors and password-only sign-in on HTTPS', async () => {
    vi.stubGlobal('location', new URL('https://mail.test/'))
    const { fetch, expectPost } = mockServer(signedOut)
    render(<WebAuthGate>{(account) => <span>{account.email}</span>}</WebAuthGate>)
    const toggle = await screen.findByRole('checkbox')
    fireEvent.click(toggle)
    expect(screen.queryByText(/截获/)).toBeNull()
    fireEvent.click(toggle)
    enter(/邮箱/, user.email)
    enter(/密码/, credentials.password)
    fetch.mockResolvedValueOnce(failure('invalid_credentials'))
    click('使用本地账号登录')
    expect(await screen.findByRole('alert')).toHaveTextContent('请核对邮箱和密码')
    expectPost('local/login', { ...credentials, rememberMe: false })
    fetch.mockResolvedValueOnce(success(session))
    click('使用本地账号登录')
    expect(await screen.findByText(user.email)).toBeVisible()
  })
})

describe('Account security', () => {
  it('hides local security actions for a surviving local session in OIDC-only mode', async () => {
    const { fetch } = mockServer({ ...enabled, localEnabled: false, oidcEnabled: true, authMode: 'oidc' })
    render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
    expect(await screen.findByRole('button', { name: '退出登录' })).toBeVisible()
    expect(screen.queryByRole('button', { name: /关闭两步验证|重新生成恢复码|退出其他会话/ })).toBeNull()
    expect(fetch).toHaveBeenCalledOnce()
  })

  it('discards the enrollment secret when another tab enables TOTP', async () => {
    const { fetch, receive } = mockServer(session)
    render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
    await screen.findByText(user.email)
    click('开启两步验证')
    enter('当前密码', credentials.password)
    fetch.mockResolvedValueOnce(success({ prepareToken: 'pending', totpSecret: 'manual', otpauthUri: 'otpauth://totp/test' }))
    submitDialog()
    expect(await screen.findByText('manual')).toBeVisible()
    fetch.mockResolvedValueOnce(success(enabled)).mockResolvedValueOnce(totpStatus('new'))
    await act(async () => receive('recovery-codes-changed'))
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(screen.queryByText('manual')).toBeNull()
    expect(screen.getByRole('button', { name: '关闭两步验证' })).toBeVisible()
  })

  async function startEnrollment() {
    const server = mockServer({ ...signedOut, setupRequired: true })
    const { fetch } = server
    render(<WebAuthGate>{(account) => <span>{account.email}</span>}</WebAuthGate>)
    await screen.findByPlaceholderText(/邮箱/)
    enter(/邮箱/, user.email)
    enter(/密码/, credentials.password)
    fetch.mockResolvedValueOnce(success({ prepareToken: 'pending', totpSecret: 'manual', otpauthUri: 'otpauth://totp/test' }))
    click(/下一步/)
    await screen.findByTestId('totp-qr-code')
    server.expectPost('local/setup/prepare', { ...credentials, displayName: '' })
    enter(/123456/, '654321')
    return server
  }

  it('returns to registration when the QR code expires', async () => {
    const { fetch } = await startEnrollment()
    fetch.mockResolvedValueOnce(failure('invalid_prepare_token', 403))
    click('验证并创建管理员')
    expect(await screen.findByRole('alert')).toHaveTextContent('验证已过期')
    expect(screen.queryByTestId('totp-qr-code')).not.toBeInTheDocument()
    expect(screen.getByDisplayValue(user.email)).toBeVisible()
  })

  it('returns to sign-in if another browser completed registration', async () => {
    const { fetch } = await startEnrollment()
    fetch.mockResolvedValueOnce(failure('setup_unavailable', 409))
    fetch.mockResolvedValueOnce(success(signedOut))
    click('验证并创建管理员')
    expect(await screen.findByRole('button', { name: '使用本地账号登录' })).toBeVisible()
    expect(screen.queryByTestId('totp-qr-code')).not.toBeInTheDocument()
  })

  it('discards a closed registration and retries only the failed session read', async () => {
    const { fetch } = await startEnrollment()
    fetch.mockResolvedValueOnce(failure('setup_unavailable', 409))
    fetch.mockRejectedValueOnce(new Error('offline'))
    click('验证并创建管理员')
    expect(await screen.findByRole('alert')).toHaveTextContent('本地注册已关闭')
    expect(screen.queryByTestId('totp-qr-code')).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '验证并创建管理员' })).not.toBeInTheDocument()
    fetch.mockResolvedValueOnce(success(signedOut))
    click('重试')
    expect(await screen.findByRole('button', { name: '使用本地账号登录' })).toBeVisible()
    expect(fetch.mock.calls.at(-1)?.[0]).toBe('/api/v1/auth/session')
    act(() => applyLanguage('en', 'en'))
    expect(screen.getByRole('alert')).toHaveTextContent('Local registration is closed')
  })

  async function showSetupCodes() {
    const server = await startEnrollment()
    server.fetch.mockResolvedValueOnce(success({ session: enabled, recoveryCodes: codes }))
    click('验证并创建管理员')
    expect(await screen.findByText(codes[7])).toBeVisible()
    return server
  }

  it('retranslates enrollment errors while keeping the same QR code', async () => {
    const { fetch } = await startEnrollment()
    const qr = screen.getByTestId('totp-qr-code')
    fetch.mockResolvedValueOnce(failure('invalid_totp'))
    click('验证并创建管理员')
    expect(await screen.findByRole('alert')).toHaveTextContent('请核对手机时间')
    act(() => applyLanguage('en', 'en'))
    expect(screen.getByRole('alert')).toHaveTextContent('Check your device clock')
    expect(screen.getByTestId('totp-qr-code')).toBe(qr)
  })

  it('clears setup codes as soon as another tab replaces them, even before the session responds', async () => {
    const { fetch, receive } = await showSetupCodes()
    const read = deferredResponse()
    fetch.mockReturnValueOnce(read.promise)
    act(() => receive('recovery-codes-changed'))
    expect(screen.queryByText(codes[7])).toBeNull()
    await act(async () => read.resolve(success(enabled)))
    expect(screen.getByText(user.email)).toBeVisible()
    expect(screen.queryByText(codes[7])).toBeNull()
  })

  it('keeps the one-time setup codes on focus and enters onboarding with the refreshed session', async () => {
    const { fetch } = await showSetupCodes()
    fetch.mockResolvedValueOnce(success({ ...enabled, csrfToken: 'fresh' }))
    fireEvent.focus(window)
    await waitFor(() => expect(getActiveCsrfToken()).toBe('fresh'))
    expect(hasPendingWebPostSetupOnboarding()).toBe(false)
    fireEvent.click(screen.getByRole('checkbox'))
    click(/连接我的邮箱/)
    expect(screen.getByText(user.email)).toBeVisible()
    expect(hasPendingWebPostSetupOnboarding()).toBe(true)
    expect(getActiveCsrfToken()).toBe('fresh')
  })

  it('verifies setup codes before display and on visibility, keeping them across delayed notifications', async () => {
    const { fetch, receive } = await startEnrollment()
    const verification = deferredResponse()
    fetch.mockResolvedValueOnce(success({ session: enabled, recoveryCodes: codes, recoveryCodesVersion: 'setup' }))
    fetch.mockReturnValueOnce(verification.promise)
    click('验证并创建管理员')
    await waitFor(() => expect(fetch.mock.calls.at(-1)?.[0]).toBe('/api/v1/auth/totp/status'))
    expect(screen.queryByText(codes[0])).toBeNull()
    expect(screen.queryByRole('button', { name: '复制全部恢复码' })).toBeNull()
    await act(async () => verification.resolve(totpStatus('setup')))
    fireEvent.click(screen.getByRole('checkbox'))
    const recheck = deferredResponse()
    fetch.mockResolvedValueOnce(success(enabled)).mockReturnValueOnce(recheck.promise)
    await act(async () => receive('recovery-codes-changed'))
    expect(screen.queryByText(codes[0])).toBeNull()
    expect(screen.queryByRole('button', { name: '复制全部恢复码' })).toBeNull()
    expect(screen.queryByRole('button', { name: /下载恢复码/ })).toBeNull()
    expect(screen.queryByRole('button', { name: /连接我的邮箱/ })).toBeNull()
    await act(async () => recheck.resolve(totpStatus('setup')))
    expect(screen.getByText(codes[0])).toBeVisible()
    expect(screen.getByRole('checkbox')).toBeChecked()
    fetch.mockResolvedValueOnce(success(enabled)).mockResolvedValueOnce(totpStatus(null))
    fireEvent(document, new Event('visibilitychange'))
    expect(await screen.findByText(user.email)).toBeVisible()
    expect(screen.queryByText(codes[0])).toBeNull()
    expect(hasPendingWebPostSetupOnboarding()).toBe(false)
  })

  it('checks the version from TOTP enablement with the rotated session before exposing the codes', async () => {
    const { fetch } = mockServer(session)
    render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
    fireEvent.click(await screen.findByRole('button', { name: '开启两步验证' }))
    enter('当前密码', credentials.password)
    fetch.mockResolvedValueOnce(success({ prepareToken: 'pending', totpSecret: 'manual', otpauthUri: 'otpauth://totp/test' }))
    submitDialog()
    await screen.findByTestId('totp-qr-code')
    enter(/123456/, '654321')
    fetch.mockResolvedValueOnce(success({ session: enabled, recoveryCodes: codes, recoveryCodesVersion: 'enabled' }))
    const check = deferredResponse()
    fetch.mockReturnValueOnce(check.promise)
    submitDialog()
    await waitFor(() => expect(fetch.mock.calls.at(-1)?.[0]).toBe('/api/v1/auth/totp/status'))
    expect(getActiveCsrfToken()).toBe(enabled.csrfToken)
    expect(screen.queryByText(codes[0])).toBeNull()
    await act(async () => check.resolve(totpStatus('enabled')))
    expect(screen.getByText(codes[0])).toBeVisible()
  })

  it('rotates CSRF, protects new codes from stale session reads and 401s, then verifies disable', async () => {
    const { fetch, expectPost, channel, receive } = mockServer(session)
    const discard = vi.fn()
    render(<WebAuthGate onSessionExpired={discard}>{() => <WebAccountPane />}</WebAuthGate>)
    await screen.findByText(user.email)
    const deadline = new Date(session.expiresAt * 1000)
    expect(screen.getByText(deadline.toLocaleString('zh-CN'))).toHaveAttribute('datetime', deadline.toISOString())
    const old = deferredResponse()
    fetch.mockImplementation(() => old.promise.then((response) => response.clone()))
    const client = createHttpClient()
    const pending = Promise.allSettled([client.listAccounts(), client.exportLocalMessage('id'), fetchTotpStatus()])
    fireEvent.focus(window)
    click('开启两步验证')
    enter('当前密码', credentials.password)
    fetch.mockResolvedValueOnce(success({ prepareToken: 'pending', totpSecret: 'manual', otpauthUri: 'otpauth://totp/test' }))
    submitDialog()
    expect(await screen.findByText('manual')).toBeVisible()
    expectPost('totp/enable/prepare', { password: credentials.password }, 'before')
    expect(screen.getByTestId('totp-qr-code')).toBeVisible()
    enter(/123456/, '654321')
    const early = deferredResponse()
    const rotation = deferredResponse()
    fetch.mockReturnValueOnce(early.promise)
    const earlyRequest = client.listAccounts()
    fetch.mockReturnValueOnce(rotation.promise)
    submitDialog()
    await act(async () => {
      early.resolve(failure('unauthenticated'))
      await expect(earlyRequest).rejects.toThrow()
    })
    expect(discard).not.toHaveBeenCalled()
    expect(screen.getByTestId('totp-qr-code')).toBeVisible()
    rotation.resolve(success({ session: enabled, recoveryCodes: codes }))
    expect(await screen.findByText(codes[7])).toBeVisible()
    expectPost('totp/enable/complete', { prepareToken: 'pending', totpCode: '654321' }, 'before')
    expect(channel.postMessage.mock.calls).toEqual([['recovery-codes-changed']])
    expect(getActiveCsrfToken()).toBe('after')
    await act(async () => {
      old.resolve(failure('unauthenticated'))
      expect((await pending).map((result) => result.status)).toEqual(['rejected', 'rejected', 'rejected'])
    })
    fetch.mockResolvedValueOnce(success(enabled))
    await act(async () => receive('refresh'))
    expect(discard).not.toHaveBeenCalled()
    expect(getActiveCsrfToken()).toBe('after')
    for (const code of codes) expect(screen.getByText(code)).toBeVisible()
    expect(screen.getByRole('button', { name: '关闭' })).toBeDisabled()
    fireEvent.keyDown(screen.getByRole('dialog'), { key: 'Escape' })
    expect(screen.getByText(codes[0])).toBeVisible()
    fireEvent.click(screen.getByRole('checkbox'))
    fetch.mockResolvedValueOnce(success({ totpEnabled: true, remainingRecoveryCodes: 8 }))
    click('关闭')
    expect(await screen.findByText(/剩余可用恢复码：8/)).toBeVisible()
    click('关闭两步验证')
    enter('当前密码', credentials.password)
    enter(/恢复码/, 'code-1')
    fetch.mockResolvedValueOnce(failure('invalid_totp'))
    submitDialog()
    expect(await screen.findByRole('alert')).toHaveTextContent('最新的动态验证码')
    expect(screen.getByPlaceholderText(/恢复码/)).toHaveValue('')
    expect(discard).not.toHaveBeenCalled()
    enter(/恢复码/, 'code-2')
    fetch.mockResolvedValueOnce(success({ session: { ...session, csrfToken: 'disabled' } }))
    submitDialog()
    expect(await screen.findByRole('button', { name: '开启两步验证' })).toBeVisible()
    expectPost('totp/disable', { password: credentials.password, totpCode: 'code-2' }, 'after')
    expect(screen.getByText(deadline.toLocaleString('zh-CN'))).toBeVisible()
    expect(getActiveCsrfToken()).toBe('disabled')
    expect(channel.postMessage.mock.calls).toEqual([['recovery-codes-changed'], ['recovery-codes-changed']])
    click('退出其他会话')
    expect(screen.queryByPlaceholderText(/恢复码/)).toBeNull()
    enter('当前密码', credentials.password)
    fetch.mockResolvedValueOnce(success({ revokedCount: 3 }))
    submitDialog()
    expect(await screen.findByText('已退出 3 个其他会话。')).toBeVisible()
    expectPost('sessions/revoke-others', { password: credentials.password }, 'disabled')
  })

  async function startRegeneration() {
    const server = mockServer(enabled)
    server.fetch.mockResolvedValueOnce(success({ totpEnabled: true, remainingRecoveryCodes: 3 }))
    render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
    await screen.findByText('剩余可用恢复码：3 个')
    click('重新生成恢复码')
    enter('当前密码', credentials.password)
    enter(/恢复码/, '654321')
    return server
  }

  async function showRegeneratedCodes() {
    const server = await startRegeneration()
    server.fetch.mockResolvedValueOnce(success({ recoveryCodes: codes }))
    submitDialog()
    expect(await screen.findByText(codes[0])).toBeVisible()
    expect(server.channel.postMessage.mock.calls).toEqual([['recovery-codes-changed']])
    return server
  }

  it('closes a pending regeneration form when another tab disables TOTP', async () => {
    const { fetch, receive } = await startRegeneration()
    fetch.mockResolvedValueOnce(success(session))
    await act(async () => receive('recovery-codes-changed'))
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(screen.getByRole('button', { name: '开启两步验证' })).toBeVisible()
  })

  it('discards a late regeneration response already superseded by another tab', async () => {
    const { fetch, receive } = await startRegeneration()
    const write = deferredResponse()
    const verification = deferredResponse()
    fetch.mockReturnValueOnce(write.promise)
    submitDialog()
    fetch.mockResolvedValueOnce(success(enabled))
    await act(async () => receive('recovery-codes-changed'))
    fetch.mockReturnValueOnce(verification.promise).mockResolvedValueOnce(totpStatus('current'))
    await act(async () => write.resolve(success({ recoveryCodes: codes, recoveryCodesVersion: 'obsolete' })))
    expect(fetch.mock.calls.at(-1)?.[0]).toBe('/api/v1/auth/totp/status')
    expect(screen.queryByText(codes[0])).toBeNull()
    await act(async () => verification.resolve(totpStatus('current')))
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(screen.queryByText(codes[0])).toBeNull()
  })

  it('uses the latest status check across focus and delayed broadcasts, even when CSRF stays the same', async () => {
    const { fetch, receive } = await startRegeneration()
    const write = deferredResponse()
    fetch.mockReturnValueOnce(write.promise)
    submitDialog()
    fetch.mockResolvedValueOnce(success(enabled))
    await act(async () => receive('recovery-codes-changed'))
    fetch.mockResolvedValueOnce(totpStatus('current'))
    await act(async () => write.resolve(success({ recoveryCodes: codes, recoveryCodesVersion: 'current' })))
    expect(screen.getByText(codes[0])).toBeVisible()
    const earlier = deferredResponse()
    fetch.mockResolvedValueOnce(success(enabled)).mockReturnValueOnce(earlier.promise)
    fireEvent.focus(window)
    expect(screen.queryByText(codes[0])).toBeNull()
    expect(screen.queryByRole('button', { name: /下载恢复码/ })).toBeNull()
    fetch.mockResolvedValueOnce(success(enabled)).mockResolvedValueOnce(totpStatus('current'))
    await act(async () => receive('recovery-codes-changed'))
    await act(async () => earlier.resolve(totpStatus('old')))
    expect(screen.getByText(codes[0])).toBeVisible()
    const calls = fetch.mock.calls.length
    fetch.mockResolvedValueOnce(success({ ...enabled, csrfToken: 'fresh' }))
    await act(async () => receive('refresh'))
    expect(fetch).toHaveBeenCalledTimes(calls + 1)
    expect(screen.getByText(codes[0])).toBeVisible()
    fetch.mockImplementation(async (url) => url === '/api/v1/auth/session'
      ? success({ ...enabled, csrfToken: 'fresh' }) : totpStatus('replacement'))
    await act(async () => receive('recovery-codes-changed'))
    expect(screen.queryByText(codes[0])).toBeNull()
    expect(screen.queryByRole('dialog')).toBeNull()
  })

  it('retries failed verification and detects regeneration on focus after a missed broadcast', async () => {
    const { fetch } = await startRegeneration()
    fetch.mockResolvedValueOnce(success({ recoveryCodes: codes, recoveryCodesVersion: 'original' }))
    fetch.mockRejectedValueOnce(new Error('offline'))
    submitDialog()
    expect(await screen.findByRole('alert')).toHaveTextContent('请求失败')
    expect(screen.queryByText(codes[0])).toBeNull()
    fetch.mockResolvedValueOnce(totpStatus('original'))
    click('重试')
    expect(await screen.findByText(codes[0])).toBeVisible()
    fetch.mockImplementation(async (url) => url === '/api/v1/auth/session' ? success(enabled) : totpStatus('replacement'))
    fireEvent.focus(window)
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    expect(screen.queryByText(codes[0])).toBeNull()
  })

  it('closes the code dialog when a focus check discovers two-factor authentication was disabled', async () => {
    const { fetch } = await showRegeneratedCodes()
    fetch.mockResolvedValueOnce(success(session))
    fireEvent.focus(window)
    expect(await screen.findByRole('button', { name: '开启两步验证' })).toBeVisible()
    expect(screen.queryByText(codes[0])).toBeNull()
  })

  it('preserves dialog codes on focus and closes the dialog when another tab replaces the codes', async () => {
    const { fetch, receive, channel } = await showRegeneratedCodes()
    fetch.mockResolvedValueOnce(success({ ...enabled, csrfToken: 'fresh' }))
    fireEvent.focus(window)
    await waitFor(() => expect(getActiveCsrfToken()).toBe('fresh'))
    expect(screen.getByText(codes[0])).toBeVisible()
    const read = deferredResponse()
    fetch.mockReturnValueOnce(read.promise)
    fetch.mockImplementation(async (url) => {
      expect(url).toBe('/api/v1/auth/totp/status')
      return success({ totpEnabled: true, remainingRecoveryCodes: 8 })
    })
    act(() => receive('recovery-codes-changed'))
    expect(screen.queryByText(codes[0])).toBeNull()
    expect(screen.queryByRole('dialog')).toBeNull()
    await act(async () => read.resolve(success(enabled)))
    expect(screen.getByText('剩余可用恢复码：8 个')).toBeVisible()
    expect(channel.postMessage).toHaveBeenCalledOnce()
  })

  it('uses fresh proof to regenerate and revoke in the legacy dialog, and expires only on unauthenticated', async () => {
    const { fetch, expectPost } = mockServer(enabled)
    const discard = vi.fn()
    render(
      <WebAuthGate onSessionExpired={discard}>
        {(account, onLoggedOut) => <WebAccountButton user={account} onLoggedOut={onLoggedOut} />}
      </WebAuthGate>,
    )
    fetch.mockResolvedValueOnce(success({ totpEnabled: true, remainingRecoveryCodes: 3 }))
    fireEvent.click(await screen.findByRole('button', { name: /Admin/ }))
    await screen.findByText('剩余可用恢复码：3 个')
    click('重新生成恢复码')
    enter('当前密码', credentials.password)
    enter(/恢复码/, '654321')
    fetch.mockResolvedValueOnce(success({ recoveryCodes: codes }))
    fireEvent.submit(screen.getByPlaceholderText(/恢复码/).closest('form')!)
    const dialog = await screen.findByRole('dialog', { name: '保存恢复码' })
    expectPost('totp/recovery-codes/regenerate', { password: credentials.password, totpCode: '654321' }, 'after')
    const writeText = vi.fn().mockResolvedValue(undefined)
    vi.stubGlobal('navigator', { clipboard: { writeText } })
    click('复制全部恢复码')
    expect(await screen.findByText('已复制')).toBeVisible()
    expect(writeText).toHaveBeenCalledWith(codes.join('\n'))
    const download = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => undefined)
    const create = vi.fn(() => 'blob:test')
    vi.stubGlobal('URL', class extends URL { static createObjectURL = create; static revokeObjectURL = vi.fn() })
    click(/下载恢复码/)
    expect(create).toHaveBeenCalledOnce()
    expect(download).toHaveBeenCalledOnce()
    expect(within(dialog).getByRole('button', { name: '关闭' })).toBeDisabled()
    fireEvent.click(within(dialog).getByRole('checkbox'))
    fetch.mockResolvedValueOnce(success({ totpEnabled: true, remainingRecoveryCodes: 8 }))
    fireEvent.click(within(dialog).getByRole('button', { name: '关闭' }))
    await screen.findByText('剩余可用恢复码：8 个')
    click('退出其他会话')
    enter('当前密码', credentials.password)
    enter(/恢复码/, 'code-0')
    fetch.mockResolvedValueOnce(failure('rate_limited', 429))
    fireEvent.submit(screen.getByPlaceholderText(/恢复码/).closest('form')!)
    expect(await screen.findByRole('alert')).toHaveTextContent('尝试次数过多')
    expectPost('sessions/revoke-others', { password: credentials.password, totpCode: 'code-0' }, 'after')
    expect(discard).not.toHaveBeenCalled()
    enter(/恢复码/, 'code-1')
    fetch.mockResolvedValueOnce(failure('unauthenticated'))
    fetch.mockResolvedValueOnce(success(signedOut))
    fireEvent.submit(screen.getByPlaceholderText(/恢复码/).closest('form')!)
    expect(await screen.findByRole('button', { name: '使用本地账号登录' })).toBeVisible()
    expect(discard).toHaveBeenCalledOnce()
    expect(getActiveCsrfToken()).toBeNull()
  })
})

describe('MCP consent across session refreshes', () => {
  const context = {
    clientId: 'client', clientName: 'Original client', registrationSource: 'manual',
    redirectUri: 'https://app.test/callback', redirectHost: 'app.test',
    scope: 'mailx:mcp', scopes: ['mailx:mcp'], state: 'request',
    codeChallenge: null, codeChallengeMethod: null, resource: null,
    mcpEnabled: true, userEmail: user.email, userDisplayName: user.displayName,
  }

  function renderConsent() {
    const assign = vi.fn()
    vi.stubGlobal('location', { ...window.location, pathname: '/oauth/authorize', search: '?client_id=client', assign })
    const view = render(
      <WebAuthGate>
        {(account, onLoggedOut) => <McpOAuthConsentPage user={account} onLoggedOut={onLoggedOut} />}
      </WebAuthGate>,
    )
    return { assign, unmount: view.unmount }
  }

  it('allows a context retry and a fresh decision after 401s when the session is still active', async () => {
    const { fetch } = mockServer(session)
    fetch.mockResolvedValueOnce(failure('unauthenticated')).mockResolvedValueOnce(success(session))
    const { assign } = renderConsent()
    expect(await screen.findByRole('alert')).toHaveTextContent('登录状态已变化')
    fetch.mockResolvedValueOnce(success(context))
    click('重试')
    await screen.findByText(context.clientName)
    fetch.mockResolvedValueOnce(failure('unauthenticated')).mockResolvedValueOnce(success(session))
    click('允许授权')
    expect(await screen.findByRole('alert')).toHaveTextContent('登录状态已变化')
    expect(screen.getByRole('button', { name: '允许授权' })).toBeEnabled()
    expect(screen.getByRole('button', { name: '切换账号' })).toBeEnabled()
    expect(assign).not.toHaveBeenCalled()
    fetch.mockResolvedValueOnce(success({ redirectTo: context.redirectUri }))
    click('拒绝')
    await waitFor(() => expect(assign).toHaveBeenCalledWith(context.redirectUri))
    const decisions = fetch.mock.calls.filter(([url]) => url === '/api/v1/mcp/oauth/authorize-decision')
    expect(decisions.map(([, init]) => JSON.parse(String(init?.body)).approve)).toEqual([true, false])
  })

  it('reloads the authorization request on CSRF rotation and ignores stale responses and redirects', async () => {
    const { fetch, receive } = mockServer(session)
    const oldContext = deferredResponse()
    fetch.mockReturnValueOnce(oldContext.promise)
    const { assign, unmount } = renderConsent()
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(2))
    fetch.mockResolvedValueOnce(success(enabled)).mockResolvedValueOnce(success({ ...context, clientName: 'New client' }))
    await act(async () => receive('refresh'))
    await act(async () => oldContext.resolve(failure('unauthenticated')))
    expect(screen.getByText('New client')).toBeVisible()
    expect(screen.queryByRole('alert')).toBeNull()
    const oldDecision = deferredResponse()
    fetch.mockReturnValueOnce(oldDecision.promise)
    click('允许授权')
    const current = deferredResponse()
    fetch.mockResolvedValueOnce(success({ ...enabled, csrfToken: 'newest' })).mockReturnValueOnce(current.promise)
    await act(async () => receive('refresh'))
    expect(screen.queryByRole('button', { name: '拒绝' })).toBeNull()
    expect(screen.queryByText('New client')).toBeNull()
    await act(async () => current.resolve(success({ ...context, clientName: 'Current client', state: 'new' })))
    await act(async () => oldDecision.resolve(success({ redirectTo: context.redirectUri })))
    expect(assign).not.toHaveBeenCalled()
    expect(screen.getByText('Current client')).toBeVisible()
    const decision = deferredResponse()
    fetch.mockReturnValueOnce(decision.promise)
    click('拒绝')
    const [, init] = fetch.mock.calls.at(-1)!
    expect(new Headers(init?.headers).get('X-CSRF-Token')).toBe('newest')
    expect(JSON.parse(String(init?.body))).toMatchObject({ approve: false, state: 'new' })
    unmount()
    await act(async () => decision.resolve(success({ redirectTo: context.redirectUri })))
    expect(assign).not.toHaveBeenCalled()
  })
})

describe('Session rechecks', () => {
  it('allows sign-out when the tenant cannot start and keeps the session until logout succeeds', async () => {
    const { fetch, expectPost } = mockServer(session)
    const client = testClient()
    client.getStartupStatus.mockRejectedValue(new Error('tenant unavailable'))
    render(<WebAuthGate>{() => <StartupGate client={client} />}</WebAuthGate>)
    expect(await screen.findByRole('button', { name: '重新查询' })).toBeVisible()
    fetch.mockRejectedValueOnce(new Error('offline'))
    click('退出登录')
    await waitFor(() => expect(screen.getByRole('button', { name: '退出登录' })).toBeEnabled())
    expectPost('logout', {}, session.csrfToken)
    fetch.mockResolvedValueOnce(success({ loggedOut: true })).mockResolvedValueOnce(success(signedOut))
    click('退出登录')
    expect(await screen.findByRole('button', { name: '使用本地账号登录' })).toBeVisible()
    expect(getActiveCsrfToken()).toBeNull()
  })

  it('checks the fresh cookie when a read started before a 401 reports signed out', async () => {
    const { fetch, channel } = mockServer(session)
    const discard = vi.fn()
    render(<WebAuthGate onSessionExpired={discard}>{(account) => <span>{account.email}</span>}</WebAuthGate>)
    await screen.findByText(user.email)
    const stale = deferredResponse()
    fetch.mockReturnValueOnce(stale.promise)
    fireEvent.focus(window)
    fetch.mockResolvedValueOnce(failure('unauthenticated')).mockResolvedValueOnce(success(enabled))
    await act(async () => {
      await expect(fetchTotpStatus()).rejects.toThrow()
      stale.resolve(success(signedOut))
    })
    expect(getActiveCsrfToken()).toBe('after')
    expect(discard).not.toHaveBeenCalled()
    expect(channel.postMessage).not.toHaveBeenCalled()
    expect(fetch).toHaveBeenCalledTimes(4)
  })

  it('keeps a cross-tab rotation in flight when a request using the old cookie returns 401', async () => {
    const { fetch, receive, channel } = mockServer(session)
    const discard = vi.fn()
    render(<WebAuthGate onSessionExpired={discard}>{(account) => <span>{account.email}</span>}</WebAuthGate>)
    await screen.findByText(user.email)
    const old = deferredResponse()
    const read = deferredResponse()
    fetch.mockReturnValueOnce(old.promise).mockReturnValueOnce(read.promise)
    const request = createHttpClient().listAccounts()
    act(() => receive('recovery-codes-changed'))
    await act(async () => {
      old.resolve(failure('unauthenticated'))
      await expect(request).rejects.toThrow()
    })
    expect(screen.getByText(user.email)).toBeVisible()
    expect(discard).not.toHaveBeenCalled()
    await act(async () => read.resolve(success(enabled)))
    expect(getActiveCsrfToken()).toBe('after')
    expect(discard).not.toHaveBeenCalled()
    expect(channel.postMessage).not.toHaveBeenCalled()
    expect(fetch).toHaveBeenCalledTimes(3)
  })

  it('rechecks a 401 against the current cookie even when a tab missed the rotation message', async () => {
    const { fetch } = mockServer(session)
    const discard = vi.fn()
    render(<WebAuthGate onSessionExpired={discard}>{(account) => <span>{account.email}</span>}</WebAuthGate>)
    await screen.findByText(user.email)
    fetch.mockResolvedValueOnce(failure('unauthenticated')).mockResolvedValueOnce(success(enabled))
    await act(async () => { await expect(fetchTotpStatus()).rejects.toThrow() })
    expect(getActiveCsrfToken()).toBe('after')
    expect(discard).not.toHaveBeenCalled()
    expect(fetch.mock.calls.map(([url]) => url)).toEqual([
      '/api/v1/auth/session', '/api/v1/auth/totp/status', '/api/v1/auth/session',
    ])
  })

  it('confirms expiry once when concurrent 401s overlap a stale focus read', async () => {
    const { fetch, channel } = mockServer(session)
    const discard = vi.fn()
    render(<WebAuthGate onSessionExpired={discard}>{(account) => <span>{account.email}</span>}</WebAuthGate>)
    await screen.findByText(user.email)
    const stale = deferredResponse()
    fetch.mockReturnValueOnce(stale.promise)
    fireEvent.focus(window)
    fetch.mockResolvedValueOnce(failure('unauthenticated'))
    fetch.mockResolvedValueOnce(failure('unauthenticated'))
    fetch.mockResolvedValueOnce(success(signedOut))
    await act(async () => {
      await Promise.allSettled([fetchTotpStatus(), fetchTotpStatus()])
      stale.resolve(success(session))
    })
    expect(screen.getByRole('button', { name: '使用本地账号登录' })).toBeVisible()
    expect(getActiveCsrfToken()).toBeNull()
    expect(discard).toHaveBeenCalledOnce()
    expect(channel.postMessage.mock.calls).toEqual([['refresh']])
    expect(fetch).toHaveBeenCalledTimes(5)
  })

  it('expires after a stalled 401 recheck and ignores its late response', async () => {
    vi.useFakeTimers()
    const { fetch } = mockServer(session)
    const discard = vi.fn()
    await act(async () => {
      render(<WebAuthGate onSessionExpired={discard}>{(account) => <span>{account.email}</span>}</WebAuthGate>)
    })
    const read = deferredResponse()
    fetch.mockResolvedValueOnce(failure('unauthenticated')).mockReturnValueOnce(read.promise)
    await act(async () => { await expect(fetchTotpStatus()).rejects.toThrow() })
    expect(discard).not.toHaveBeenCalled()
    await act(async () => vi.advanceTimersByTimeAsync(5_000))
    expect(discard).toHaveBeenCalledOnce()
    await act(async () => read.resolve(success(session)))
    expect(getActiveCsrfToken()).toBeNull()
    expect(screen.getByRole('button', { name: '使用本地账号登录' })).toBeVisible()
  })

  it('expires when the rotation request returns unauthenticated and the recheck fails', async () => {
    const { fetch } = mockServer(enabled)
    const discard = vi.fn()
    fetch.mockResolvedValueOnce(success({ totpEnabled: true, remainingRecoveryCodes: 8 }))
    render(<WebAuthGate onSessionExpired={discard}>{() => <WebAccountPane />}</WebAuthGate>)
    await screen.findByText('剩余可用恢复码：8 个')
    click('关闭两步验证')
    enter('当前密码', credentials.password)
    enter(/恢复码/, 'code-0')
    fetch.mockResolvedValueOnce(failure('unauthenticated'))
    fetch.mockRejectedValueOnce(new Error('offline'))
    submitDialog()
    expect(await screen.findByRole('button', { name: '使用本地账号登录' })).toBeVisible()
    expect(discard).toHaveBeenCalledOnce()
    expect(getActiveCsrfToken()).toBeNull()
  })

  it('broadcasts logout and clears the current session even if its follow-up read fails', async () => {
    const { fetch, channel } = mockServer(session)
    const discard = vi.fn()
    render(<WebAuthGate onSessionExpired={discard}>{() => <WebAccountPane />}</WebAuthGate>)
    await screen.findByText(user.email)
    fetch.mockResolvedValueOnce(success({ loggedOut: true }))
    fetch.mockRejectedValueOnce(new Error('offline'))
    click('退出登录')
    expect(await screen.findByRole('button', { name: '使用本地账号登录' })).toBeVisible()
    expect(discard).toHaveBeenCalledOnce()
    expect(channel.postMessage.mock.calls).toEqual([['refresh']])
    expect(getActiveCsrfToken()).toBeNull()
  })

  it('keeps the OIDC-only page free of local sign-in and remember-me controls', async () => {
    mockServer({ ...signedOut, localEnabled: false, oidcEnabled: true, authMode: 'oidc' })
    render(<WebAuthGate>{(account) => <span>{account.email}</span>}</WebAuthGate>)
    expect(await screen.findByRole('button', { name: /OIDC/ })).toBeVisible()
    expect(screen.queryByRole('checkbox')).toBeNull()
    expect(screen.queryByPlaceholderText(/密码/)).toBeNull()
  })

  it('accepts server state on channel, focus, visibility, and clears cached identity data on change or loss', async () => {
    const { fetch, channel, receive } = mockServer(session)
    const discard = vi.fn()
    const { unmount } = render(<WebAuthGate onSessionExpired={discard}>{() => <WebAccountPane />}</WebAuthGate>)
    await screen.findByText(user.email)
    expect(screen.getByRole('button', { name: '开启两步验证' })).toBeVisible()
    fetch.mockResolvedValueOnce(success({ ...session, csrfToken: 'rotated' }))
    await act(async () => receive('refresh'))
    expect(getActiveCsrfToken()).toBe('rotated')
    expect(discard).not.toHaveBeenCalled()
    fetch.mockResolvedValueOnce(success({
      ...session, user: { ...user, id: 'oidc-user', email: 'sso@example.test', provider: 'oidc', totpEnabled: true },
      csrfToken: 'sso', expiresAt: null,
    }))
    fireEvent.focus(window)
    expect(await screen.findByText('sso@example.test')).toBeVisible()
    expect(screen.queryByText('本地账号安全')).toBeNull()
    expect(screen.queryByText('登录到期时间（本地时间）')).toBeNull()
    expect(discard).toHaveBeenCalledOnce()
    fetch.mockResolvedValueOnce(success(signedOut))
    fireEvent(document, new Event('visibilitychange'))
    expect(await screen.findByRole('button', { name: '使用本地账号登录' })).toBeVisible()
    expect(discard).toHaveBeenCalledTimes(2)
    expect(getActiveCsrfToken()).toBeNull()
    unmount()
    expect(channel.close).toHaveBeenCalledOnce()
  })

  it('retains the session on a CSRF mismatch, fetches fresh metadata and never retries the write', async () => {
    const { fetch } = mockServer(session)
    const discard = vi.fn()
    render(<WebAuthGate onSessionExpired={discard}>{() => <WebAccountPane />}</WebAuthGate>)
    await screen.findByText(user.email)
    click('退出其他会话')
    enter('当前密码', credentials.password)
    fetch.mockResolvedValueOnce(failure('csrf_invalid', 403))
    fetch.mockResolvedValueOnce(success({ ...session, csrfToken: 'renewed' }))
    submitDialog()
    expect(await screen.findByRole('alert')).toHaveTextContent('登录状态已变化')
    expect(getActiveCsrfToken()).toBe('renewed')
    expect(discard).not.toHaveBeenCalled()
    expect(fetch.mock.calls.map(([url]) => url)).toEqual([
      '/api/v1/auth/session', '/api/v1/auth/sessions/revoke-others', '/api/v1/auth/session',
    ])
  })

  it('rechecks the fixed 30-day deadline beyond the maximum timer delay', async () => {
    vi.useFakeTimers()
    const duration = 30 * 86400
    const now = Math.floor(Date.now() / 1000)
    vi.setSystemTime(now * 1000)
    const { fetch } = mockServer({ ...session, expiresAt: now + duration })
    const discard = vi.fn()
    await act(async () => {
      render(<WebAuthGate onSessionExpired={discard}>{(account) => <span>{account.email}</span>}</WebAuthGate>)
    })
    fetch.mockResolvedValueOnce(success(signedOut))
    await act(async () => vi.advanceTimersByTimeAsync(duration * 1000 - 1))
    expect(screen.getByText(user.email)).toBeVisible()
    expect(fetch).toHaveBeenCalledOnce()
    await act(async () => vi.advanceTimersByTimeAsync(1))
    expect(discard).toHaveBeenCalledOnce()
    expect(screen.getByRole('button', { name: '使用本地账号登录' })).toBeVisible()
  })
})
