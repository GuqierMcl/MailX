import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import { toast } from '@/components/ui/toast'
import * as clipboard from '@/lib/clipboard'
import { testClient } from '@/features/accounts/test-fixtures'
import { hasPendingWebPostSetupOnboarding } from '@/features/onboarding/onboarding-storage'
import { StartupGate } from '@/features/startup/startup-gate'
import { applyLanguage } from '@/i18n/locale'
import { bootInstanceId } from '@/lib/instance-storage'
import { createHttpClient } from '@/lib/http-client'
import { applySessionMetadata, fetchTotpStatus, getActiveCsrfToken, type AuthSessionResponse } from './auth-api'
import { McpOAuthConsentPage } from './mcp-oauth-consent-page'
import { WebAccountPane } from './web-account-security'
import { WebAuthGate } from './web-auth-gate'

const instanceId = '11223344-5566-4788-9900-aabbccddeeff'
const owner = { email: 'owner@example.test', displayName: 'Owner', totpEnabled: false }
const signedOut: AuthSessionResponse = {
  authenticated: false, oidcEnabled: false,
  setupRequired: false, csrfToken: null, expiresAt: null,
  owner: null, instanceId: null, loginMethod: null,
}
const session = {
  ...signedOut, authenticated: true, bodyOrigin: '', owner, instanceId, loginMethod: 'local' as const,
  csrfToken: 'before', expiresAt: Math.floor(Date.now() / 1000) + 43200,
}
const enabled = { ...session, owner: { ...owner, totpEnabled: true }, csrfToken: 'after' }
const codes = Array.from({ length: 8 }, (_, index) => 'code-' + index)
const credentials = { email: owner.email, password: 'correct horse battery' }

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
  // Signing out restores the login page's own language preference.
  localStorage.setItem('mailx.language', JSON.stringify({ language: 'zh-CN', effectiveLocale: 'zh-CN' }))
  const channel = { onmessage: null as ((event: MessageEvent) => void) | null, postMessage: vi.fn(), close: vi.fn() }
  vi.stubGlobal('BroadcastChannel', class { constructor() { return channel } })
  const fetch = vi.fn<typeof window.fetch>().mockResolvedValueOnce(success(initial))
  const current = { id: 'a', current: true, browser: 'Safari', os: 'macOS', loginAt: 1000, lastSeenAt: 1001, expiresAt: session.expiresAt, loginMethod: 'local' }
  const other = { ...current, expiresAt: current.expiresAt + 600, id: 'b', current: false, browser: 'Edge', os: 'Windows', loginIp: '203.0.113.25' }
  const listing = vi.fn(async () => success({ serverTime: Math.floor(Date.now() / 1000), sessions: [current, other] }))
  const history = vi.fn(async () => success({ events: [], lastLoginAt: null, failedLastWeek: 0 }))
  vi.stubGlobal('fetch', (url: string, init?: RequestInit) => {
    if (url === '/api/v1/auth/sessions') return listing()
    if (url.startsWith('/api/v1/auth/login-history?')) return history()
    return fetch(url, init)
  })
  function expectPost(path: string, body: object, csrf: string | null = null) {
    const [url, init] = fetch.mock.calls.at(-1)!
    expect(url).toBe('/api/v1/auth/' + path)
    expect(init).toMatchObject({ method: 'POST', credentials: 'same-origin', cache: 'no-store' })
    expect(JSON.parse(String(init?.body))).toEqual(body)
    expect(new Headers(init?.headers).get('X-CSRF-Token')).toBe(csrf)
  }
  function receive(data: string | { rotationId: string; event: string }) {
    channel.onmessage?.(new MessageEvent('message', { data }))
  }
  return { fetch, channel, expectPost, receive, listing, history }
}

function expectRotations(calls: unknown[][], ...events: string[]) {
  expect(calls).toHaveLength(events.length * 2)
  events.forEach((event, index) => {
    const first = calls[index * 2]?.[0] as { rotationId: string }
    expect(first).toEqual({ rotationId: expect.any(String), event: 'rotation-started' })
    expect(calls[index * 2 + 1]).toEqual([{ rotationId: first.rotationId, event }])
  })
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

  it('keeps local sign-in first and usable after an OIDC redirect fails', async () => {
    window.history.replaceState(null, '', '/?auth_error=access_denied')
    const { fetch, expectPost } = mockServer({ ...signedOut, oidcEnabled: true })
    render(<WebAuthGate>{(account) => <span>{account.email}</span>}</WebAuthGate>)

    const oidc = await screen.findByRole('button', { name: /OIDC/ })
    expect(screen.getByRole('alert')).toHaveTextContent('本地密码登录')
    expect(window.location.search).toBe('')
    expect(screen.getByRole('button', { name: '使用本地账号登录' })).toAppearBefore(oidc)
    expect(screen.getByRole('checkbox', { name: /保持登录/ })).not.toBeChecked()
    enter(/邮箱/, owner.email)
    enter(/密码/, '\u0085' + credentials.password + '\ufeff')
    fetch.mockResolvedValueOnce(success({ ...session, oidcEnabled: true }))
    click('使用本地账号登录')
    expect(await screen.findByText(owner.email)).toBeVisible()
    expectPost('local/login', { ...credentials, rememberMe: false })
  })

  it('translates a setup validation error again when the language changes', async () => {
    const { fetch } = mockServer({ ...signedOut, setupRequired: true })
    render(<WebAuthGate>{() => null}</WebAuthGate>)
    await screen.findByPlaceholderText(/邮箱/)
    enter(/邮箱/, owner.email)
    enter(/密码/, credentials.password)
    fetch.mockResolvedValueOnce(failure('validation', 400))
    click(/下一步/)
    expect(await screen.findByRole('alert')).toHaveTextContent('请检查填写的内容')
    act(() => applyLanguage('en', 'en'))
    expect(screen.getByRole('alert')).toHaveTextContent('Check the information you entered')
    expect(screen.getByDisplayValue(owner.email)).toBeVisible()
    expect(fetch).toHaveBeenCalledTimes(2)
  })

  it('uses the single-step setup only after the owner opts out and starts mailbox onboarding', async () => {
    const { fetch, expectPost } = mockServer({ ...signedOut, setupRequired: true })
    render(<WebAuthGate>{(account) => <span>{account.email}</span>}</WebAuthGate>)
    const toggle = await screen.findByRole('checkbox', { name: /开启两步验证/ })
    expect(toggle).toBeChecked()
    fireEvent.click(toggle)
    expect(screen.getByRole('alert')).toHaveTextContent('仅凭密码')
    enter(/邮箱/, owner.email)
    enter(/密码/, '密'.repeat(86))
    click('创建主人账号')
    expect(screen.getByText(/8 至 256/)).toBeVisible()
    expect(fetch).toHaveBeenCalledOnce()
    const eightByte = '密码12'
    enter(/密码/, '\ufeff' + eightByte + '\u0085')
    fetch.mockResolvedValueOnce(success({ session, recoveryCodes: [], recoveryCodesVersion: null }))
    click('创建主人账号')
    expect(await screen.findByText(owner.email)).toBeVisible()
    expectPost('local/setup', { email: owner.email, password: eightByte })
    expect(hasPendingWebPostSetupOnboarding(instanceId)).toBe(true)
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
    enter(/邮箱|Email address/, owner.email)
    enter(/密码|Password/, credentials.password)
    expect(screen.queryByPlaceholderText(/恢复码|recovery code/)).toBeNull()
    fetch.mockResolvedValueOnce(failure('totp_required'))
    click(/使用本地账号登录|Sign in with local account/)
    expect(await screen.findByPlaceholderText(/恢复码|recovery code/)).toBeVisible()
    expectPost('local/login', { ...credentials, rememberMe: true })
    expect(screen.queryByPlaceholderText(/密码|Password/)).toBeNull()
    click(/返回修改|Back/)
    expect(screen.getByDisplayValue(owner.email)).toBeVisible()
    expect(screen.getByRole('checkbox', { name: label })).toBeChecked()
    fetch.mockResolvedValueOnce(failure('totp_required'))
    click(/使用本地账号登录|Sign in with local account/)
    await screen.findByPlaceholderText(/恢复码|recovery code/)
    enter(/恢复码|recovery code/, ' fallback ')
    fetch.mockResolvedValueOnce(success(enabled))
    click(/验证并登录|Verify and sign in/)
    expect(await screen.findByText(owner.email)).toBeVisible()
    expectPost('local/login', { ...credentials, totpCode: 'fallback', rememberMe: true })
    expect(channel.postMessage.mock.calls).toEqual([['refresh']])
  })

  it('supports the 12-hour default, inline errors and password-only sign-in on HTTPS', async () => {
    vi.stubGlobal('location', new URL('https://mail.test/'))
    const { fetch, expectPost } = mockServer({ ...signedOut, oidcProviderName: 'Acme SSO' })
    render(<WebAuthGate>{(account) => <span>{account.email}</span>}</WebAuthGate>)
    const toggle = await screen.findByRole('checkbox')
    expect(screen.queryByRole('button', { name: /Acme SSO|OIDC/ })).not.toBeInTheDocument()
    fireEvent.click(toggle)
    expect(screen.queryByText(/截获/)).toBeNull()
    fireEvent.click(toggle)
    enter(/邮箱/, owner.email)
    enter(/密码/, credentials.password)
    fetch.mockResolvedValueOnce(failure('invalid_credentials'))
    click('使用本地账号登录')
    expect(await screen.findByRole('alert')).toHaveTextContent('请核对邮箱和密码')
    expectPost('local/login', { ...credentials, rememberMe: false })
    fetch.mockResolvedValueOnce(success(session))
    click('使用本地账号登录')
    expect(await screen.findByText(owner.email)).toBeVisible()
  })
})

describe('Account security', () => {
  it('checks UTF-8 byte limits and confirmation before rotating a local session', async () => {
    const { fetch, expectPost, channel } = mockServer(session)
    const discard = vi.fn()
    render(<WebAuthGate onSessionExpired={discard}>{() => <WebAccountPane />}</WebAuthGate>)
    fireEvent.click(await screen.findByRole('button', { name: '修改本地密码' }))
    expect(screen.queryByPlaceholderText(/恢复码/)).toBeNull()
    enter('当前本地密码', '\u0085' + credentials.password + '\ufeff')
    for (const value of ['密码1', '密'.repeat(85) + 'ab']) {
      enter('新密码', value)
      enter('确认新密码', value)
      submitDialog()
      expect(screen.getByRole('alert')).toHaveTextContent('8 至 256')
    }
    const newPassword = '密'.repeat(85) + 'a'
    enter('新密码', '\ufeff' + newPassword + ' \u0085')
    submitDialog()
    expect(screen.getByRole('alert')).toHaveTextContent('两次输入的新密码不一致')
    expect(fetch).toHaveBeenCalledOnce()
    enter('确认新密码', newPassword)
    fetch.mockResolvedValueOnce(failure('invalid_credentials'))
    submitDialog()
    expect(await screen.findByRole('alert')).toHaveTextContent('请核对当前本地密码')
    expect(getActiveCsrfToken()).toBe('before')
    expectRotations(channel.postMessage.mock.calls, 'refresh')
    channel.postMessage.mockClear()
    fetch.mockResolvedValueOnce(success({ session: { ...session, csrfToken: 'rotated' } }))
    submitDialog()
    expect(await screen.findByText('本地密码已更新，其他会话已退出。')).toBeVisible()
    expectPost('local/password', { password: credentials.password, newPassword }, 'before')
    expectRotations(channel.postMessage.mock.calls, 'refresh')
    expect(getActiveCsrfToken()).toBe('rotated')
    expect(discard).not.toHaveBeenCalled()
    click('修改本地密码')
    for (const label of ['当前本地密码', '新密码', '确认新密码']) {
      expect(screen.getByPlaceholderText(label)).toHaveValue('')
    }
  })

  it('rechecks the local password and a fresh second factor without changing OIDC or its deadline', async () => {
    applyLanguage('en', 'en')
    const oidc = { ...enabled, loginMethod: 'oidc' as const, oidcEnabled: true }
    const { fetch, expectPost, channel } = mockServer(oidc)
    fetch.mockResolvedValueOnce(totpStatus('batch'))
    render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
    fireEvent.click(await screen.findByRole('button', { name: 'Change local password' }))
    const newPassword = '密码12'
    enter('Current local password', credentials.password)
    enter('New password', newPassword)
    enter('Confirm new password', newPassword)
    expect(screen.getByPlaceholderText(/recovery code/)).toBeRequired()
    enter(/recovery code/, '123456')
    fetch.mockResolvedValueOnce(failure('invalid_totp'))
    submitDialog()
    expect(await screen.findByRole('alert')).toHaveTextContent('unused recovery code')
    expect(screen.getByPlaceholderText(/recovery code/)).toHaveValue('')
    expectPost('local/password', { password: credentials.password, newPassword, totpCode: '123456' }, 'after')
    enter(/recovery code/, ' code-2 ')
    fetch.mockResolvedValueOnce(success({ session: { ...oidc, csrfToken: 'rotated' } }))
      .mockResolvedValueOnce(success({ totpEnabled: true, remainingRecoveryCodes: 7, recoveryCodesVersion: 'batch' }))
    submitDialog()
    expectPost('local/password', { password: credentials.password, newPassword, totpCode: 'code-2' }, 'after')
    expect(await screen.findByText(/Local password updated/)).toBeVisible()
    expect(screen.getByText('OIDC')).toBeVisible()
    const current = await screen.findByRole('group', { name: 'Safari · macOS' })
    expect(within(current).getByText(/Expires at/).querySelector('time')).toHaveAttribute('datetime', new Date(oidc.expiresAt * 1000).toISOString())
    expect(getActiveCsrfToken()).toBe('rotated')
    expectRotations(channel.postMessage.mock.calls, 'refresh', 'refresh')
  })

  it('discards an open password form when a different tab rotates the same instance session', async () => {
    const { fetch, receive } = mockServer(session)
    const discard = vi.fn()
    render(<WebAuthGate onSessionExpired={discard}>{() => <WebAccountPane />}</WebAuthGate>)
    fireEvent.click(await screen.findByRole('button', { name: '修改本地密码' }))
    enter('当前本地密码', credentials.password)
    enter('新密码', 'pending change')
    fetch.mockResolvedValueOnce(success(session))
    await act(async () => receive('refresh'))
    expect(screen.getByPlaceholderText('新密码')).toHaveValue('pending change')
    fetch.mockResolvedValueOnce(success({ ...session, csrfToken: 'other-tab' }))
    await act(async () => receive('refresh'))
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(screen.getByRole('alert')).toHaveTextContent('登录状态已变化')
    expect(discard).not.toHaveBeenCalled()
    expect(getActiveCsrfToken()).toBe('other-tab')
    click('修改本地密码')
    expect(screen.getByPlaceholderText('当前本地密码')).toHaveValue('')
    expect(screen.getByPlaceholderText('新密码')).toHaveValue('')
    expect(fetch.mock.calls.every(([url]) => url === '/api/v1/auth/session')).toBe(true)
  })

  it('requires local credentials and a second factor for security actions in an OIDC session', async () => {
    const { fetch, expectPost } = mockServer({ ...enabled, loginMethod: 'oidc', oidcEnabled: true })
    fetch.mockResolvedValueOnce(totpStatus('current'))
    render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
    expect(await screen.findByRole('button', { name: '关闭两步验证' })).toBeVisible()
    expect(screen.getByRole('button', { name: '重新生成恢复码' })).toBeVisible()
    fireEvent.click(await screen.findByRole('button', { name: '退出其他会话' }))
    expect(screen.getByPlaceholderText('当前本地密码')).toBeRequired()
    expect(screen.getByPlaceholderText(/恢复码/)).toBeRequired()
    enter('当前本地密码', credentials.password)
    enter(/恢复码/, '123456')
    fetch.mockResolvedValueOnce(failure('invalid_credentials'))
    submitDialog()
    expect(await screen.findByRole('alert')).toHaveTextContent('请核对当前本地密码')
    expectPost('sessions/revoke-others', { password: credentials.password, totpCode: '123456' }, 'after')
  })

  it('discards the enrollment secret when another tab enables TOTP', async () => {
    const { fetch, receive } = mockServer(session)
    render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
    await screen.findByText(owner.email)
    click('开启两步验证')
    enter('当前本地密码', credentials.password)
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
    enter(/邮箱/, owner.email)
    enter(/密码/, credentials.password)
    fetch.mockResolvedValueOnce(success({ prepareToken: 'pending', totpSecret: 'manual', otpauthUri: 'otpauth://totp/test' }))
    click(/下一步/)
    await screen.findByTestId('totp-qr-code')
    server.expectPost('local/setup/prepare', credentials)
    enter(/123456/, '654321')
    return server
  }

  it('returns to registration when the QR code expires', async () => {
    const { fetch } = await startEnrollment()
    fetch.mockResolvedValueOnce(failure('invalid_prepare_token', 403))
    click('验证并创建主人账号')
    expect(await screen.findByRole('alert')).toHaveTextContent('验证已过期')
    expect(screen.queryByTestId('totp-qr-code')).not.toBeInTheDocument()
    expect(screen.getByPlaceholderText('密码')).toHaveValue('')
    expect(screen.getByDisplayValue(owner.email)).toBeVisible()
  })

  it('returns to sign-in if another browser completed registration', async () => {
    const { fetch } = await startEnrollment()
    fetch.mockResolvedValueOnce(failure('setup_unavailable', 409))
    fetch.mockResolvedValueOnce(success(signedOut))
    click('验证并创建主人账号')
    expect(await screen.findByRole('button', { name: '使用本地账号登录' })).toBeVisible()
    expect(screen.queryByTestId('totp-qr-code')).not.toBeInTheDocument()
  })

  it('discards a closed registration and retries only the failed session read', async () => {
    const { fetch } = await startEnrollment()
    fetch.mockResolvedValueOnce(failure('setup_unavailable', 409))
    fetch.mockRejectedValueOnce(new Error('offline'))
    click('验证并创建主人账号')
    expect(await screen.findByRole('alert')).toHaveTextContent('本地注册已关闭')
    expect(screen.queryByTestId('totp-qr-code')).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '验证并创建主人账号' })).not.toBeInTheDocument()
    fetch.mockResolvedValueOnce(success(signedOut))
    click('重试')
    expect(await screen.findByRole('button', { name: '使用本地账号登录' })).toBeVisible()
    expect(fetch.mock.calls.at(-1)?.[0]).toBe('/api/v1/auth/session')
    act(() => applyLanguage('en', 'en'))
    expect(screen.getByRole('alert')).toHaveTextContent('Local registration is closed')
  })

  async function showSetupCodes() {
    const server = await startEnrollment()
    server.fetch.mockResolvedValueOnce(success({ session: enabled, recoveryCodes: codes, recoveryCodesVersion: 'setup' }))
      .mockResolvedValueOnce(totpStatus('setup'))
    click('验证并创建主人账号')
    expect(await screen.findByText(codes[7])).toBeVisible()
    return server
  }

  it('retranslates enrollment errors while keeping the same QR code', async () => {
    const { fetch } = await startEnrollment()
    const qr = screen.getByTestId('totp-qr-code')
    fetch.mockResolvedValueOnce(failure('invalid_totp'))
    click('验证并创建主人账号')
    expect(await screen.findByRole('alert')).toHaveTextContent('请核对手机时间')
    act(() => applyLanguage('en', 'en'))
    expect(screen.getByRole('alert')).toHaveTextContent('Check your device clock')
    expect(screen.getByTestId('totp-qr-code')).toBe(qr)
  })

  it('hides setup codes while confirming a replacement before the session responds', async () => {
    const { fetch, receive } = await showSetupCodes()
    const read = deferredResponse()
    fetch.mockReturnValueOnce(read.promise).mockResolvedValueOnce(totpStatus('replacement'))
    act(() => receive('recovery-codes-changed'))
    expect(screen.queryByText(codes[7])).toBeNull()
    await act(async () => read.resolve(success(enabled)))
    expect(screen.getByText(owner.email)).toBeVisible()
    expect(screen.queryByText(codes[7])).toBeNull()
  })

  it('keeps the one-time setup codes on focus and enters onboarding with the refreshed session', async () => {
    const { fetch } = await showSetupCodes()
    fetch.mockResolvedValueOnce(success({ ...enabled, csrfToken: 'fresh' }))
      .mockResolvedValueOnce(totpStatus('setup'))
    fireEvent.focus(window)
    await waitFor(() => expect(getActiveCsrfToken()).toBe('fresh'))
    expect(hasPendingWebPostSetupOnboarding(instanceId)).toBe(false)
    fireEvent.click(screen.getByRole('checkbox'))
    click(/连接我的邮箱/)
    expect(screen.getByText(owner.email)).toBeVisible()
    expect(hasPendingWebPostSetupOnboarding(instanceId)).toBe(true)
    expect(getActiveCsrfToken()).toBe('fresh')
  })

  it('verifies setup codes before display and on visibility, keeping them across delayed notifications', async () => {
    const { fetch, receive } = await startEnrollment()
    const verification = deferredResponse()
    fetch.mockResolvedValueOnce(success({ session: enabled, recoveryCodes: codes, recoveryCodesVersion: 'setup' }))
    fetch.mockReturnValueOnce(verification.promise)
    click('验证并创建主人账号')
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
    expect(await screen.findByText(owner.email)).toBeVisible()
    expect(screen.queryByText(codes[0])).toBeNull()
    expect(hasPendingWebPostSetupOnboarding(instanceId)).toBe(false)
  })

  it('keeps new codes when OIDC rotates to local and clears them when the instance changes', async () => {
    const discard = vi.fn()
    const { fetch, receive } = mockServer({ ...session, loginMethod: 'oidc', oidcEnabled: true })
    render(<WebAuthGate onSessionExpired={discard}>{() => <WebAccountPane />}</WebAuthGate>)
    fireEvent.click(await screen.findByRole('button', { name: '开启两步验证' }))
    enter('当前本地密码', credentials.password)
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
    expect(discard).not.toHaveBeenCalled()
    fetch.mockResolvedValueOnce(success({ ...enabled, instanceId: '22334455-6677-4899-aabb-ccddeeff0011', csrfToken: 'rebuilt' }))
      .mockResolvedValueOnce(totpStatus('replacement'))
    await act(async () => receive('refresh'))
    expect(discard).toHaveBeenCalledOnce()
    expect(screen.queryByText(codes[0])).toBeNull()
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(screen.getByText(owner.email)).toBeVisible()
  })

  it('rotates CSRF, protects new codes from stale session reads and 401s, then verifies disable', async () => {
    const { fetch, expectPost, channel, receive } = mockServer(session)
    const discard = vi.fn()
    render(<WebAuthGate onSessionExpired={discard}>{() => <WebAccountPane />}</WebAuthGate>)
    await screen.findByText(owner.email)
    const deadline = new Date(session.expiresAt * 1000)
    expect(screen.getByText(deadline.toLocaleString('zh-CN'))).toHaveAttribute('datetime', deadline.toISOString())
    const old = deferredResponse()
    fetch.mockImplementation(() => old.promise.then((response) => response.clone()))
    const client = createHttpClient()
    const pending = Promise.allSettled([client.listAccounts(), client.exportLocalMessage('id'), fetchTotpStatus()])
    fireEvent.focus(window)
    click('开启两步验证')
    enter('当前本地密码', credentials.password)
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
    expectRotations(channel.postMessage.mock.calls, 'recovery-codes-changed')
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
    enter('当前本地密码', credentials.password)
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
    expectRotations(channel.postMessage.mock.calls, 'recovery-codes-changed', 'refresh', 'recovery-codes-changed')
    fireEvent.click(await screen.findByRole('button', { name: '退出其他会话' }))
    expect(screen.queryByPlaceholderText(/恢复码/)).toBeNull()
    enter('当前本地密码', credentials.password)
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
    enter('当前本地密码', credentials.password)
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

  it('requires fresh proof for code regeneration and session revocation in account settings', async () => {
    const { fetch, expectPost } = mockServer(enabled)
    const discard = vi.fn()
    fetch.mockResolvedValueOnce(success({ totpEnabled: true, remainingRecoveryCodes: 3 }))
    render(<WebAuthGate onSessionExpired={discard}>{() => <WebAccountPane />}</WebAuthGate>)
    await screen.findByText('剩余可用恢复码：3 个')
    click('重新生成恢复码')
    enter('当前本地密码', credentials.password)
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
    fireEvent.click(await screen.findByRole('button', { name: '退出其他会话' }))
    enter('当前本地密码', credentials.password)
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
    mcpEnabled: true,
  }

  function renderConsent() {
    const assign = vi.fn()
    vi.stubGlobal('location', { ...window.location, pathname: '/oauth/authorize', search: '?client_id=client', assign })
    const view = render(
      <WebAuthGate>
        {(account) => <McpOAuthConsentPage owner={account} />}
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
    expect(screen.getByText('Owner (owner@example.test)')).toBeVisible()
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
  it('restores login preferences when a reload discovers an expired instance', async () => {
    mockServer(signedOut)
    sessionStorage.setItem('mailx.boot.instance', instanceId)
    applyLanguage('en')
    document.documentElement.classList.add('dark')
    localStorage.setItem('mailx.appearance', JSON.stringify({ theme: 'light' }))
    render(<WebAuthGate>{() => null}</WebAuthGate>)
    expect(await screen.findByRole('button', { name: '使用本地账号登录' })).toBeVisible()
    expect(bootInstanceId()).toBeUndefined()
    expect(document.documentElement.lang).toBe('zh-CN')
    expect(document.documentElement.classList.contains('dark')).toBe(false)
  })

  it.each([
    { state: 'initializing', revision: 1 },
    { state: 'failed', revision: 2, canRetry: true, error: { code: 'internal', message: '', field: null } },
  ] as const)('can sign out while the mail service is $state', async (status) => {
    const { fetch } = mockServer(session)
    const client = testClient([], status)
    render(<WebAuthGate>{() => <StartupGate client={client}>ready</StartupGate>}</WebAuthGate>)
    await waitFor(() => expect(client.getStartupStatus).toHaveBeenCalledOnce())
    if (status.state === 'failed') expect(await screen.findByRole('alert')).toHaveTextContent('内部错误')
    fetch.mockResolvedValueOnce(success({ loggedOut: true })).mockResolvedValueOnce(success(signedOut))
    click('退出登录')
    expect(await screen.findByRole('button', { name: '使用本地账号登录' })).toBeVisible()
    expect(client.listAccounts).not.toHaveBeenCalled()
    expect(client.getStorageLocation).not.toHaveBeenCalled()
    expect(getActiveCsrfToken()).toBeNull()
  })

  it('allows sign-out when the status request fails and keeps the session until logout succeeds', async () => {
    const { fetch, expectPost } = mockServer(session)
    const client = testClient()
    client.getStartupStatus.mockRejectedValue(new Error('offline'))
    render(<WebAuthGate>{() => <StartupGate client={client}>ready</StartupGate>}</WebAuthGate>)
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
    await screen.findByText(owner.email)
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
    await screen.findByText(owner.email)
    const old = deferredResponse()
    const read = deferredResponse()
    fetch.mockReturnValueOnce(old.promise).mockReturnValueOnce(read.promise)
    const request = createHttpClient().listAccounts()
    act(() => receive('recovery-codes-changed'))
    await act(async () => {
      old.resolve(failure('unauthenticated'))
      await expect(request).rejects.toThrow()
    })
    expect(screen.getByText(owner.email)).toBeVisible()
    expect(discard).not.toHaveBeenCalled()
    await act(async () => read.resolve(success(enabled)))
    expect(getActiveCsrfToken()).toBe('after')
    expect(discard).not.toHaveBeenCalled()
    expect(channel.postMessage).not.toHaveBeenCalled()
    expect(fetch).toHaveBeenCalledTimes(3)
  })

  it('keeps the workspace while another tab loses a concurrent rotation and the winning cookie is pending', async () => {
    const { fetch, receive } = mockServer(session)
    const discard = vi.fn()
    render(<WebAuthGate onSessionExpired={discard}>{(account) => <span>{account.email}</span>}</WebAuthGate>)
    await screen.findByText(owner.email)
    const stale = deferredResponse()
    fetch.mockReturnValueOnce(stale.promise)
    fireEvent.focus(window)
    act(() => {
      receive({ rotationId: 'winner', event: 'rotation-started' })
      receive({ rotationId: 'other', event: 'rotation-started' })
    })
    fetch.mockResolvedValueOnce(failure('unauthenticated'))
    await act(async () => {
      await expect(fetchTotpStatus()).rejects.toThrow()
      fireEvent.focus(window)
      stale.resolve(success(signedOut))
      receive({ rotationId: 'other', event: 'refresh' })
      receive('refresh')
    })
    expect(fetch).toHaveBeenCalledTimes(3)
    expect(discard).not.toHaveBeenCalled()
    fetch.mockResolvedValueOnce(success(enabled))
    await act(async () => receive({ rotationId: 'winner', event: 'refresh' }))
    expect(getActiveCsrfToken()).toBe('after')
    expect(discard).not.toHaveBeenCalled()
  })

  it('confirms revocation when a peer closes before announcing its rotation result', async () => {
    vi.useFakeTimers()
    const { fetch, receive } = mockServer(session)
    const discard = vi.fn()
    await act(async () => {
      render(<WebAuthGate onSessionExpired={discard}>{(account) => <span>{account.email}</span>}</WebAuthGate>)
    })
    act(() => receive({ rotationId: 'closed', event: 'rotation-started' }))
    fetch.mockResolvedValueOnce(failure('unauthenticated')).mockResolvedValueOnce(success(signedOut))
    await act(async () => { await expect(fetchTotpStatus()).rejects.toThrow() })
    expect(discard).not.toHaveBeenCalled()
    await act(async () => vi.advanceTimersByTimeAsync(5_000))
    expect(discard).toHaveBeenCalledOnce()
    expect(getActiveCsrfToken()).toBeNull()
  })

  it('aborts a stalled password change and rechecks the cookie after a concurrent revocation', async () => {
    const { fetch } = mockServer(session)
    const discard = vi.fn()
    render(<WebAuthGate onSessionExpired={discard}>{() => <WebAccountPane />}</WebAuthGate>)
    fireEvent.click(await screen.findByRole('button', { name: '修改本地密码' }))
    enter('当前本地密码', credentials.password)
    enter('新密码', 'replacement')
    enter('确认新密码', 'replacement')
    vi.useFakeTimers()
    fetch.mockImplementationOnce((_url, options) => new Promise((_resolve, reject) => {
      options?.signal?.addEventListener('abort', () => reject(new Error('aborted')))
    }))
    submitDialog()
    fetch.mockResolvedValueOnce(failure('unauthenticated')).mockResolvedValueOnce(success(signedOut))
    await act(async () => { await expect(fetchTotpStatus()).rejects.toThrow() })
    expect(discard).not.toHaveBeenCalled()
    await act(async () => vi.advanceTimersByTimeAsync(5_000))
    expect(fetch.mock.calls[1][1]?.signal?.aborted).toBe(true)
    expect(getActiveCsrfToken()).toBeNull()
    expect(discard).toHaveBeenCalledOnce()
    expect(screen.queryByRole('dialog')).toBeNull()
  })

  it('rechecks a 401 against the current cookie even when a tab missed the rotation message', async () => {
    const { fetch } = mockServer(session)
    const discard = vi.fn()
    render(<WebAuthGate onSessionExpired={discard}>{(account) => <span>{account.email}</span>}</WebAuthGate>)
    await screen.findByText(owner.email)
    fetch.mockResolvedValueOnce(failure('unauthenticated')).mockResolvedValueOnce(success(enabled))
    await act(async () => { await expect(fetchTotpStatus()).rejects.toThrow() })
    expect(getActiveCsrfToken()).toBe('after')
    expect(discard).not.toHaveBeenCalled()
    expect(fetch.mock.calls.map(([url]) => url)).toEqual([
      '/api/v1/auth/session', '/api/v1/auth/totp/status', '/api/v1/auth/session',
    ])
  })

  it('uses current sign-in options when the bound identity is revoked in another browser', async () => {
    const { fetch, channel } = mockServer({ ...session, oidcEnabled: true, oidcProviderName: 'Example', loginMethod: 'oidc' })
    const discard = vi.fn()
    render(<WebAuthGate onSessionExpired={discard}>{(account) => <span>{account.email}</span>}</WebAuthGate>)
    await screen.findByText(owner.email)
    fetch.mockResolvedValueOnce(failure('unauthenticated')).mockResolvedValueOnce(success(signedOut))
    await act(async () => { await expect(fetchTotpStatus()).rejects.toThrow() })
    expect(screen.getByRole('button', { name: '使用本地账号登录' })).toBeVisible()
    expect(screen.queryByRole('button', { name: /Example/ })).toBeNull()
    expect(discard).toHaveBeenCalledOnce()
    expect(channel.postMessage.mock.calls).toEqual([['refresh']])
  })

  it('confirms expiry once when concurrent 401s overlap a stale focus read', async () => {
    const { fetch, channel } = mockServer(session)
    const discard = vi.fn()
    render(<WebAuthGate onSessionExpired={discard}>{(account) => <span>{account.email}</span>}</WebAuthGate>)
    await screen.findByText(owner.email)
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
    enter('当前本地密码', credentials.password)
    enter(/恢复码/, 'code-0')
    fetch.mockResolvedValueOnce(failure('unauthenticated'))
    fetch.mockRejectedValueOnce(new Error('offline'))
    submitDialog()
    expect(await screen.findByRole('button', { name: '使用本地账号登录' })).toBeVisible()
    expect(discard).toHaveBeenCalledOnce()
    expect(getActiveCsrfToken()).toBeNull()
  })

  it('checks the cookie after a successful logout loses its response body', async () => {
    const { fetch } = mockServer(session)
    const discard = vi.fn()
    render(<WebAuthGate onSessionExpired={discard}>{() => <WebAccountPane />}</WebAuthGate>)
    await screen.findByText(owner.email)
    fetch.mockResolvedValueOnce(new Response('{')).mockResolvedValueOnce(success(signedOut))
    click('退出登录')
    expect(await screen.findByRole('button', { name: '使用本地账号登录' })).toBeVisible()
    expect(discard).toHaveBeenCalledOnce()
    expect(getActiveCsrfToken()).toBeNull()
  })

  it('broadcasts logout and clears the current session even if its follow-up read fails', async () => {
    const { fetch, channel } = mockServer(session)
    const discard = vi.fn()
    render(<WebAuthGate onSessionExpired={discard}>{() => <WebAccountPane />}</WebAuthGate>)
    await screen.findByText(owner.email)
    fetch.mockResolvedValueOnce(success({ loggedOut: true }))
    fetch.mockRejectedValueOnce(new Error('offline'))
    click('退出登录')
    expect(await screen.findByRole('button', { name: '使用本地账号登录' })).toBeVisible()
    expect(discard).toHaveBeenCalledOnce()
    expect(channel.postMessage.mock.calls).toEqual([['refresh']])
    expect(getActiveCsrfToken()).toBeNull()
  })

  it('preserves this instance across login method changes and clears cached data on logout', async () => {
    const bound = { ...session, oidcEnabled: true }
    const { fetch, channel, receive } = mockServer(bound)
    const discard = vi.fn()
    const { unmount } = render(<WebAuthGate onSessionExpired={discard}>{() => <WebAccountPane />}</WebAuthGate>)
    await screen.findByText(owner.email)
    expect(screen.getByRole('button', { name: '开启两步验证' })).toBeVisible()
    fetch.mockResolvedValueOnce(success({ ...bound, csrfToken: 'rotated' }))
    await act(async () => receive('refresh'))
    expect(getActiveCsrfToken()).toBe('rotated')
    expect(bootInstanceId()).toBe(instanceId)
    expect(discard).not.toHaveBeenCalled()
    fetch.mockResolvedValueOnce(success({
      ...bound, loginMethod: 'oidc',
      csrfToken: 'sso', expiresAt: null,
    }))
    fireEvent.focus(window)
    expect(await screen.findByText('OIDC')).toBeVisible()
    expect(screen.getByText(owner.email)).toBeVisible()
    expect(screen.getByText('本地账号安全')).toBeVisible()
    const current = await screen.findByRole('group', { name: 'Safari · macOS' })
    expect(within(current).queryByText(/到期时间/)).toBeNull()
    expect(discard).not.toHaveBeenCalled()
    fetch.mockResolvedValueOnce(success({ ...signedOut, oidcEnabled: true }))
    fireEvent(document, new Event('visibilitychange'))
    expect(await screen.findByRole('button', { name: '使用本地账号登录' })).toBeVisible()
    expect(screen.getByRole('button', { name: /OIDC/ })).toBeVisible()
    expect(discard).toHaveBeenCalledOnce()
    expect(getActiveCsrfToken()).toBeNull()
    expect(bootInstanceId()).toBeUndefined()
    unmount()
    expect(channel.close).toHaveBeenCalledOnce()
  })

  it('clears the workbench when a session read rejects the former origin', async () => {
    const { fetch } = mockServer(session)
    const discard = vi.fn()
    render(<WebAuthGate onSessionExpired={discard}>{(account) => <span>{account.email}</span>}</WebAuthGate>)
    await screen.findByText(owner.email)
    fetch.mockResolvedValueOnce(failure('csrf_invalid', 403))
    fireEvent.focus(window)
    expect(await screen.findByText('此地址已无法访问工作台，请使用当前允许的地址打开 MailX。')).toBeVisible()
    expect(screen.queryByText(owner.email)).toBeNull()
    expect(getActiveCsrfToken()).toBeNull()
    expect(discard).toHaveBeenCalledOnce()
    fetch.mockResolvedValueOnce(success(session))
    click('重试')
    expect(await screen.findByText(owner.email)).toBeVisible()
  })

  it('retains the session on a CSRF mismatch, fetches fresh metadata and never retries the write', async () => {
    const { fetch } = mockServer(session)
    const discard = vi.fn()
    render(<WebAuthGate onSessionExpired={discard}>{() => <WebAccountPane />}</WebAuthGate>)
    await screen.findByText(owner.email)
    fireEvent.click(await screen.findByRole('button', { name: '退出其他会话' }))
    enter('当前本地密码', credentials.password)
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

  it('recovers a rotated cookie when the successful response body is interrupted', async () => {
    const { fetch } = mockServer(session)
    render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
    fireEvent.click(await screen.findByRole('button', { name: '修改本地密码' }))
    enter('当前本地密码', credentials.password)
    enter('新密码', 'replacement')
    enter('确认新密码', 'replacement')
    fetch.mockResolvedValueOnce(new Response('{"ok":true,')).mockResolvedValueOnce(success({ ...session, csrfToken: 'rotated' }))
    submitDialog()
    await waitFor(() => expect(getActiveCsrfToken()).toBe('rotated'))
    expect(fetch.mock.calls.at(-1)?.[0]).toBe('/api/v1/auth/session')
  })

  it('locks the workbench when the session reaches its deadline offline', async () => {
    vi.useFakeTimers()
    const now = Math.floor(Date.now() / 1000)
    vi.setSystemTime(now * 1000)
    const { fetch } = mockServer({ ...session, expiresAt: now + 60 })
    const discard = vi.fn()
    await act(async () => {
      render(<WebAuthGate onSessionExpired={discard}>{(account) => <span>{account.email}</span>}</WebAuthGate>)
    })
    fetch.mockRejectedValueOnce(new Error('offline'))
    await act(async () => vi.advanceTimersByTimeAsync(60_000))
    expect(discard).toHaveBeenCalledOnce()
    expect(getActiveCsrfToken()).toBeNull()
    expect(screen.queryByText(owner.email)).toBeNull()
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
    expect(screen.getByText(owner.email)).toBeVisible()
    expect(fetch).toHaveBeenCalledOnce()
    await act(async () => vi.advanceTimersByTimeAsync(1))
    expect(discard).toHaveBeenCalledOnce()
    expect(screen.getByRole('button', { name: '使用本地账号登录' })).toBeVisible()
  })
})

it('keeps both list actions above the sessions and locates the current row separately in settings search', async () => {
  await applyLanguage('zh-CN')
  mockServer(session)
  render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
  const sessions = within(await screen.findByRole('region', { name: '活跃会话' }))
  const current = await sessions.findByRole('group', { name: 'Safari · macOS' })
  const heading = sessions.getByRole('heading', { name: '活跃会话' })
  const header = heading.closest('header')!
  expect(header).toHaveAttribute('data-settings-anchor', 'webAccount.otherSessions')
  expect(current.closest('[data-settings-anchor]')).toHaveAttribute('data-settings-anchor', 'webAccount.currentSession')
  expect(within(header).getByText('2')).toBeVisible()
  expect(within(header).getByRole('button', { name: '刷新列表' })).toAppearBefore(current)
  expect(within(header).getByRole('button', { name: '退出其他会话' })).toAppearBefore(current)
  expect(sessions.queryByText('其他会话')).toBeNull()
})

it('retains the current-session search highlight through a slow list read and after a retry', async () => {
  const { listing } = mockServer(session)
  const first = deferredResponse()
  listing.mockReturnValueOnce(first.promise)
  render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
  const region = await screen.findByRole('region', { name: '活跃会话' })
  const anchor = region.querySelector('[data-settings-anchor="webAccount.currentSession"]')!
  expect(anchor).toHaveTextContent('到期时间')
  anchor.classList.add('settings-anchor-flash')
  await act(async () => first.resolve(failure('transport', 503)))
  expect(anchor).toBeInTheDocument()
  click('刷新列表')
  const row = await screen.findByRole('group', { name: 'Safari · macOS' })
  expect(anchor).toContainElement(row)
  expect(anchor).toHaveClass('settings-anchor-flash')
  expect(region.querySelectorAll('[data-settings-anchor="webAccount.currentSession"]')).toHaveLength(1)
})

it('keeps the header usable on a failed read and hides bulk sign-out after retrying with only this session', async () => {
  await applyLanguage('zh-CN')
  const { listing } = mockServer(session)
  const now = Math.floor(Date.now() / 1000)
  const current = { id: 'a', current: true, browser: 'Safari', os: 'macOS', loginAt: now, lastSeenAt: now, expiresAt: session.expiresAt }
  listing.mockRejectedValueOnce(new Error('offline')).mockResolvedValueOnce(success({ sessions: [current], serverTime: now }))
  render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
  const sessions = within(await screen.findByRole('region', { name: '活跃会话' }))
  expect(await sessions.findByRole('alert')).toHaveTextContent('暂时无法读取会话')
  expect(sessions.getByRole('button', { name: '退出其他会话' })).toBeVisible()
  click('刷新列表')
  expect(await sessions.findByText('Safari · macOS')).toBeVisible()
  expect(sessions.queryByRole('alert')).toBeNull()
  expect(sessions.queryByRole('button', { name: '退出其他会话' })).toBeNull()
  expect(sessions.getByRole('button', { name: '刷新列表' })).toBeVisible()
})

function sessionPage(count: number) {
  const now = Math.floor(Date.now() / 1000)
  const sessions = Array.from({ length: count }, (_, i) => ({
    id: String(i), current: i === 0, label: '设备 ' + (i + 1), browser: 'Safari', os: 'macOS',
    loginAt: now - 600, lastSeenAt: now - i, expiresAt: session.expiresAt, loginMethod: 'local',
  }))
  return success({ serverTime: now, sessions })
}

it('shows the first five sessions but counts every other session in the bulk confirmation', async () => {
  const { listing } = mockServer(session)
  listing.mockImplementation(async () => sessionPage(10))
  render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
  const region = within(await screen.findByRole('region', { name: '活跃会话' }))
  const more = await region.findByRole('button', { name: '查看其余 5 个会话' })
  expect(more).toHaveAttribute('aria-expanded', 'false')
  expect(region.getByText('10')).toBeVisible()
  expect(region.getAllByRole('group').map(row => row.getAttribute('aria-label'))).toEqual(['设备 1', '设备 2', '设备 3', '设备 4', '设备 5'])
  expect(region.getByRole('group', { name: '设备 1' })).toHaveTextContent('当前会话')
  click('退出其他会话')
  expect(screen.getByRole('dialog')).toHaveTextContent('当前有 9 个其他会话。')
  expect(screen.getByRole('dialog')).toHaveTextContent('包括刚刚登录的设备')
})

it('reveals all remaining sessions, keeps them on refresh and returns focus when collapsed', async () => {
  const { listing } = mockServer(session)
  listing.mockImplementation(async () => sessionPage(8))
  render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
  const region = within(await screen.findByRole('region', { name: '活跃会话' }))
  const toggle = await region.findByRole('button', { name: '查看其余 3 个会话' })
  fireEvent.click(toggle)
  expect(toggle).toHaveAttribute('aria-expanded', 'true')
  const firstExtra = region.getByRole('group', { name: '设备 6' })
  expect(document.getElementById(toggle.getAttribute('aria-controls')!)).toContainElement(firstExtra)
  expect(firstExtra).toHaveFocus()
  expect(region.getAllByRole('group')).toHaveLength(8)
  listing.mockResolvedValueOnce(sessionPage(9))
  click('刷新列表')
  expect(await region.findByText('设备 9')).toBeVisible()
  act(() => { window.dispatchEvent(new Event('mailx:web-sessions-changed')) })
  await waitFor(() => expect(region.queryByText('设备 9')).toBeNull())
  expect(region.getByText('设备 8')).toBeVisible()
  click('收起列表')
  expect(toggle).toHaveFocus()
  expect(toggle).toHaveAccessibleName('查看其余 3 个会话')
  expect(region.getAllByRole('group')).toHaveLength(5)
  expect(listing).toHaveBeenCalledTimes(3)
})

it('removes the toggle at five sessions and starts collapsed when another session arrives', async () => {
  const { listing } = mockServer(session)
  listing.mockImplementation(async () => sessionPage(6))
  render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
  const more = await screen.findByRole('button', { name: '查看其余 1 个会话' })
  fireEvent.click(more)
  expect(screen.getByText('设备 6')).toBeVisible()
  listing.mockResolvedValueOnce(sessionPage(5))
  click('刷新列表')
  await waitFor(() => expect(more).not.toBeInTheDocument())
  expect(screen.getByText('设备 5')).toBeVisible()
  expect(screen.queryByText('设备 6')).toBeNull()
  click('刷新列表')
  expect(await screen.findByRole('button', { name: '查看其余 1 个会话' })).toHaveAttribute('aria-expanded', 'false')
  expect(screen.queryByText('设备 6')).toBeNull()
})

it('expands only the selected session and preserves its details across a list refresh', async () => {
  await applyLanguage('zh-CN')
  const { listing } = mockServer(session)
  render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
  const other = within(await screen.findByRole('group', { name: 'Edge · Windows' }))
  const current = within(screen.getByRole('group', { name: 'Safari · macOS' }))
  const toggle = other.getByRole('button', { name: '详情' })
  const details = document.getElementById(toggle.getAttribute('aria-controls')!)!
  expect(toggle).toHaveAttribute('aria-expanded', 'false')
  expect(details).toHaveTextContent('登录时间')
  expect(details).toHaveTextContent('到期时间')
  fireEvent.click(toggle)
  expect(toggle).toHaveAttribute('aria-expanded', 'true')
  expect(current.getByRole('button', { name: '详情' })).toHaveAttribute('aria-expanded', 'false')
  expect(current.queryByRole('button', { name: '退出此会话' })).toBeNull()
  click('刷新列表')
  await waitFor(() => expect(listing).toHaveBeenCalledTimes(2))
  fireEvent.click(other.getByRole('button', { name: '收起' }))
  expect(toggle).toHaveAttribute('aria-expanded', 'false')
  expect(other.getByText(/203.0.113.25/)).toBeVisible()
})

it('copies the selected sign-in IP and reports IP-specific success and failure', async () => {
  await applyLanguage('zh-CN')
  const copy = vi.spyOn(clipboard, 'writeClipboardText').mockResolvedValueOnce(true).mockResolvedValueOnce(false)
  const copied = vi.spyOn(toast, 'success').mockReturnValue('copied')
  const failed = vi.spyOn(toast, 'error').mockReturnValue('failed')
  mockServer(session)
  render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
  const copyButton = await screen.findByRole('button', { name: '复制登录 IP' })
  fireEvent.click(copyButton)
  expect(copy).toHaveBeenCalledWith('203.0.113.25')
  await waitFor(() => expect(copied).toHaveBeenCalledWith('已复制登录 IP'))
  fireEvent.click(copyButton)
  await waitFor(() => expect(failed).toHaveBeenCalledWith('无法复制登录 IP，请手动复制。'))
})

it('edits a selected browser and sends local proof only to the target session', async () => {
  const { fetch, expectPost } = mockServer(session)
  render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
  expect(await screen.findByText('Edge · Windows')).toBeVisible()
  expect(screen.getAllByRole('button', { name: '退出此会话' })).toHaveLength(1)
  fireEvent.click(screen.getAllByRole('button', { name: '编辑备注' })[1]!)
  fireEvent.change(screen.getByLabelText('会话备注'), { target: { value: ' office ' } })
  fetch.mockResolvedValueOnce(success({ saved: true }))
  submitDialog()
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  expect(fetch.mock.calls.at(-1)).toMatchObject(['/api/v1/auth/sessions/b', { method: 'PATCH', body: JSON.stringify({ label: 'office' }) }])
  click('退出此会话')
  expect(screen.getByRole('dialog')).toHaveTextContent('203.0.113.25')
  enter('当前本地密码', credentials.password)
  fetch.mockResolvedValueOnce(success({ revokedCount: 1 }))
  submitDialog()
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  expectPost('sessions/b/revoke', { password: credentials.password }, 'before')
})

it('refreshes activity while visible and removes expired sessions even before the next refresh', async () => {
  vi.useFakeTimers()
  const now = Math.floor(Date.now() / 1000)
  // Simulate a client clock five minutes ahead of the authenticated server.
  vi.setSystemTime((now + 300) * 1000)
  const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(false)
  const { listing } = mockServer(session)
  const rows = [
    { id: 'a', current: true, expiresAt: now + 3600, lastSeenAt: now, loginAt: now },
    { id: 'b', current: false, expiresAt: now + 75, lastSeenAt: now, loginAt: now, browser: 'Edge' },
  ]
  listing.mockImplementation(async () => success({ sessions: rows, serverTime: Math.floor(Date.now() / 1000) - 300 }))
  await act(async () => { render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>) })
  expect(screen.getByRole('button', { name: '退出此会话' })).toBeVisible()
  await act(async () => vi.advanceTimersByTimeAsync(60_000))
  expect(listing).toHaveBeenCalledTimes(2)
  await act(async () => vi.advanceTimersByTimeAsync(15_000))
  expect(screen.queryByText(/Edge/)).toBeNull()
  expect(screen.queryByRole('button', { name: '退出其他会话' })).toBeNull()
  hidden.mockReturnValue(true)
  await act(async () => vi.advanceTimersByTimeAsync(60_000))
  expect(listing).toHaveBeenCalledTimes(2)
})

async function sessionsChanged() {
  await act(async () => { window.dispatchEvent(new Event('mailx:web-sessions-changed')) })
}

it('refreshes the session list and the summary together on demand and when reconnecting', async () => {
  const { listing, history } = mockServer(session)
  render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
  await screen.findByText('暂无登录记录')
  history.mockResolvedValueOnce(success({ events: [], lastLoginAt: null, failedLastWeek: 2 }))
  click('刷新列表')
  expect(await screen.findByText('近 7 天登录失败 2 次')).toBeVisible()
  expect(listing).toHaveBeenCalledTimes(2)
  await act(async () => { window.dispatchEvent(new Event('online')) })
  expect(screen.getByText('暂无登录记录')).toBeVisible()
  expect(listing).toHaveBeenCalledTimes(3)
  expect(history).toHaveBeenCalledTimes(3)
})

it('keeps proof while other sessions change and signs out the full list at confirmation', async () => {
  const { fetch, listing, expectPost } = mockServer(session)
  listing.mockImplementation(async () => sessionPage(7))
  render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
  fireEvent.click(await screen.findByRole('button', { name: '退出其他会话' }))
  const dialog = screen.getByRole('dialog')
  enter('当前本地密码', credentials.password)
  listing.mockResolvedValueOnce(sessionPage(8))
  await sessionsChanged()
  expect(dialog).toHaveTextContent('当前有 7 个其他会话。')
  listing.mockRejectedValueOnce(new Error('offline'))
  await sessionsChanged()
  expect(dialog).not.toHaveTextContent('当前有')
  expect(within(dialog).getByRole('button', { name: '退出其他会话' })).toBeEnabled()
  listing.mockResolvedValueOnce(sessionPage(1))
  await sessionsChanged()
  expect(dialog).toHaveTextContent('当前没有其他会话')
  expect(within(dialog).getByRole('button', { name: '退出其他会话' })).toBeDisabled()
  submitDialog()
  expect(fetch).toHaveBeenCalledOnce()
  await sessionsChanged()
  expect(dialog).toHaveTextContent('当前有 6 个其他会话。')
  expect(screen.getByPlaceholderText('当前本地密码')).toHaveValue(credentials.password)
  fetch.mockResolvedValueOnce(success({ revokedCount: 7 }))
  submitDialog()
  expect(await screen.findByText('已退出 7 个其他会话。')).toBeVisible()
  expectPost('sessions/revoke-others', { password: credentials.password }, 'before')
})

it('allows bulk sign-out without a count if the first list read failed', async () => {
  const { fetch, listing, expectPost } = mockServer(session)
  listing.mockRejectedValueOnce(new Error('offline'))
  render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
  fireEvent.click(await screen.findByRole('button', { name: '退出其他会话' }))
  const dialog = screen.getByRole('dialog')
  expect(dialog).not.toHaveTextContent('当前有')
  expect(dialog).toHaveTextContent('所有其他会话')
  enter('当前本地密码', credentials.password)
  fetch.mockResolvedValueOnce(success({ revokedCount: 2 }))
  submitDialog()
  expect(await screen.findByText('已退出 2 个其他会话。')).toBeVisible()
  expectPost('sessions/revoke-others', { password: credentials.password }, 'before')
})

it.each(['event', 'conflict'])('preserves a selectable rename draft when a session ends via %s', async reason => {
  const { fetch, listing } = mockServer(session)
  render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
  const row = await screen.findByRole('group', { name: 'Edge · Windows' })
  fireEvent.click(within(row).getByRole('button', { name: '编辑备注' }))
  const draft = screen.getByLabelText('会话备注')
  fireEvent.change(draft, { target: { value: '我的笔记本' } })
  listing.mockRejectedValueOnce(new Error('offline'))
  await sessionsChanged()
  expect(draft).not.toHaveAttribute('readonly')
  if (reason === 'event') {
    listing.mockResolvedValueOnce(sessionPage(1))
    await sessionsChanged()
  } else {
    fetch.mockResolvedValueOnce(failure('session_unavailable', 409))
    submitDialog()
  }
  const dialog = within(screen.getByRole('dialog'))
  expect(await dialog.findByText(/该会话已结束/)).toBeVisible()
  expect(draft).toHaveValue('我的笔记本')
  expect(draft).toHaveAttribute('readonly')
  expect(draft).toBeEnabled()
  expect(dialog.getByRole('button', { name: '保存' })).toBeDisabled()
  const before = fetch.mock.calls.length
  submitDialog()
  expect(fetch).toHaveBeenCalledTimes(before)
  fireEvent.click(dialog.getByRole('button', { name: '关闭' }))
  expect(screen.queryByRole('dialog')).toBeNull()
})

it.each(['event', 'conflict'])('never turns an ended target into a bulk sign-out after %s', async reason => {
  const { fetch, listing } = mockServer(session)
  render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
  fireEvent.click(await screen.findByRole('button', { name: '退出此会话' }))
  enter('当前本地密码', credentials.password)
  if (reason === 'event') {
    listing.mockResolvedValueOnce(sessionPage(3))
    await sessionsChanged()
  } else {
    fetch.mockResolvedValueOnce(failure('session_unavailable', 409))
    submitDialog()
  }
  const dialog = within(screen.getByRole('dialog'))
  expect(await dialog.findByText(/该会话已结束，无需再次退出/)).toBeVisible()
  expect(dialog.queryByPlaceholderText('当前本地密码')).toBeNull()
  expect(dialog.queryByRole('button', { name: '退出其他会话' })).toBeNull()
  expect(fetch.mock.calls.map(([url]) => url)).toEqual(reason === 'event' ? ['/api/v1/auth/session']
    : ['/api/v1/auth/session', '/api/v1/auth/sessions/b/revoke'])
})

it('waits for sign-out confirmation when the list changes before the response', async () => {
  const { fetch, listing } = mockServer(session)
  const write = deferredResponse()
  render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
  fireEvent.click(await screen.findByRole('button', { name: '退出此会话' }))
  enter('当前本地密码', credentials.password)
  fetch.mockReturnValueOnce(write.promise)
  submitDialog()
  listing.mockResolvedValueOnce(sessionPage(1))
  await sessionsChanged()
  expect(screen.getByRole('dialog')).not.toHaveTextContent('无需再次退出')
  await act(async () => write.resolve(success({ revokedCount: 1 })))
  expect(screen.queryByRole('dialog')).toBeNull()
  expect(screen.getByText('已退出 1 个其他会话。')).toBeVisible()
})

it.each(['rename', 'single', 'all'])('bounds a pending %s write, refreshes once and ignores its late result', async action => {
  vi.useFakeTimers()
  const { fetch, listing, channel } = mockServer(session)
  const write = deferredResponse()
  await act(async () => { render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>) })
  if (action === 'rename') {
    fireEvent.click(screen.getAllByRole('button', { name: '编辑备注' })[1]!)
    fireEvent.change(screen.getByLabelText('会话备注'), { target: { value: '备注草稿' } })
  } else {
    click(action === 'single' ? '退出此会话' : '退出其他会话')
    enter('当前本地密码', credentials.password)
  }
  fetch.mockReturnValueOnce(write.promise)
  submitDialog()
  await act(async () => vi.advanceTimersByTimeAsync(9999))
  expect(listing).toHaveBeenCalledOnce()
  await act(async () => vi.advanceTimersByTimeAsync(1))
  expect(fetch.mock.calls.at(-1)![1]?.signal?.aborted).toBe(true)
  expect(screen.getByRole('alert')).toHaveTextContent('暂时无法确认操作结果')
  if (action === 'rename') expect(screen.getByLabelText('会话备注')).toHaveValue('备注草稿')
  else expect(screen.getByPlaceholderText('当前本地密码')).toHaveValue('')
  expect(listing).toHaveBeenCalledTimes(2)
  await act(async () => write.resolve(success({ saved: true, revokedCount: 1 })))
  expect(screen.queryByText(/已退出 1 个/)).toBeNull()
  expect(channel.postMessage).not.toHaveBeenCalled()
  expect(fetch).toHaveBeenCalledTimes(2)
  fireEvent.keyDown(screen.getByRole('dialog'), { key: 'Escape' })
  expect(screen.queryByRole('dialog')).toBeNull()
})

it('clears both proof fields after losing the response without replaying the write', async () => {
  const { fetch, listing } = mockServer(enabled)
  fetch.mockResolvedValueOnce(totpStatus('current'))
  render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
  fireEvent.click(await screen.findByRole('button', { name: '退出其他会话' }))
  enter('当前本地密码', credentials.password)
  enter(/恢复码/, '123456')
  fetch.mockResolvedValueOnce(new Response('{'))
  submitDialog()
  expect(await screen.findByRole('alert')).toHaveTextContent('暂时无法确认操作结果')
  expect(screen.getByPlaceholderText('当前本地密码')).toHaveValue('')
  expect(screen.getByPlaceholderText(/恢复码/)).toHaveValue('')
  expect(listing).toHaveBeenCalledTimes(2)
  expect(fetch.mock.calls.filter(([url]) => String(url).endsWith('/revoke-others'))).toHaveLength(1)
})

it('aborts a pending sign-out on session rotation and leaves the next form alone', async () => {
  const { fetch, receive, channel } = mockServer(session)
  const write = deferredResponse()
  render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
  fireEvent.click(await screen.findByRole('button', { name: '退出此会话' }))
  enter('当前本地密码', credentials.password)
  fetch.mockReturnValueOnce(write.promise).mockResolvedValueOnce(success({ ...session, csrfToken: 'rotated' }))
  submitDialog()
  const signal = fetch.mock.calls.at(-1)![1]?.signal
  await act(async () => receive('refresh'))
  expect(signal?.aborted).toBe(true)
  expect(screen.queryByRole('dialog')).toBeNull()
  click('修改本地密码')
  await act(async () => write.resolve(success({ revokedCount: 1 })))
  expect(screen.getByRole('dialog')).toHaveTextContent('修改本地密码')
  expect(screen.queryByText(/已退出 1 个/)).toBeNull()
  expect(channel.postMessage).not.toHaveBeenCalled()
})

it.each([
  ['rename', 'gateway timeout', new Response('Gateway timeout', { status: 504 })],
  ['single', 'gateway timeout', new Response('Gateway timeout', { status: 504 })],
  ['all', 'bad gateway', new Response('Bad gateway', { status: 502 })],
  ['rename', 'no confirmation', success({})],
  ['rename', 'invalid envelope', Response.json({ data: { saved: true } })],
  ['single', 'missing count', success({})],
  ['all', 'invalid count', success({ revokedCount: -1 })],
] as const)('treats an unconfirmed %s response (%s) as unknown and checks the latest state', async (action, _, response) => {
  const { fetch, listing, history, channel } = mockServer(session)
  render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
  const target = await screen.findByRole('group', { name: 'Edge · Windows' })
  if (action === 'rename') {
    fireEvent.click(within(target).getByRole('button', { name: '编辑备注' }))
    fireEvent.change(screen.getByLabelText('会话备注'), { target: { value: '草稿' } })
  } else {
    click(action === 'single' ? '退出此会话' : '退出其他会话')
    enter('当前本地密码', credentials.password)
  }
  fetch.mockResolvedValueOnce(response)
  submitDialog()
  expect(await screen.findByRole('alert')).toHaveTextContent('暂时无法确认操作结果')
  if (action === 'rename') expect(screen.getByLabelText('会话备注')).toHaveValue('草稿')
  else expect(screen.getByPlaceholderText('当前本地密码')).toHaveValue('')
  await waitFor(() => {
    expect(listing).toHaveBeenCalledTimes(2)
    expect(history).toHaveBeenCalledTimes(2)
    expect(fetch).toHaveBeenCalledTimes(2)
  })
  expect(channel.postMessage).not.toHaveBeenCalled()
})

it.each(['single', 'all'] as const)('trims outer password whitespace before sending %s session revocation', async action => {
  const { fetch } = mockServer(session)
  render(<WebAuthGate>{() => <WebAccountPane />}</WebAuthGate>)
  await screen.findByRole('group', { name: 'Edge · Windows' })
  click(action === 'single' ? '退出此会话' : '退出其他会话')
  enter('当前本地密码', ` \ufeff${credentials.password}\u0085 `)
  fetch.mockResolvedValueOnce(success({ revokedCount: 1 }))
  submitDialog()
  await screen.findByText('已退出 1 个其他会话。')
  const revocationCall = fetch.mock.calls.find(([url]) => String(url).includes('/sessions/'))
  expect(revocationCall).toBeDefined()
  expect(JSON.parse(String(revocationCall![1]?.body))).toEqual({ password: credentials.password })
})
