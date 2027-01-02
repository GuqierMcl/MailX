import { afterEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { QueryClientProvider } from '@tanstack/react-query'
import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { preparePushWorker, startBrowserPush } from '@/features/notifications/browser-push'
import { setActiveCsrfToken } from '@/features/web-auth/auth-api'
import type { PushSource, PushStatus } from '@/features/web-auth/web-push-api'
import { WebInstanceSecurityContext, WebSessionContext } from '@/features/web-auth/web-instance-security-context'
import { applyLanguage } from '@/i18n/locale'
import { createQueryClient } from '@/lib/query-client'
import { acceptSettingsSnapshot, beginSettingsEdit, finishSettingsEdit, settingsSession } from '@/lib/settings-cache'
import { useWatchWebPush } from '@/features/notifications/web-push-status'
import { WebPushSettings } from './web-push-settings'

const account = exampleAccount()
const mailbox = { accountId: account.id, mailboxSourceId: account.mailboxSourceId }
const source: PushSource = { ...mailbox, verificationHint: true, verificationMode: 'hint', verificationGrant: 'hint' }
const off: PushSource = { ...mailbox, verificationHint: false, verificationMode: 'off', verificationGrant: 'off' }
const expiresAt = Date.now() + 900_000
const identity = { publicKey: 'BAAQ', keyVersion: 'key-1' }
const binding = { id: 'this-tab', origin: location.origin, revision: 2, sources: [source], expiresAt, endpointHash: 'a'.repeat(64) }
const session = {
  instanceId: 'example', sessionGeneration: 1, owner: { email: 'user@example.test', displayName: 'User', totpEnabled: true },
  loginMethod: 'oidc' as const, updateSession: vi.fn(), notifyOtherTabs: vi.fn(), onLoggedOut: vi.fn(),
  expiresAt: Math.floor(Date.now() / 1000) + 1800,
}
const success = (data: unknown) => Response.json({ ok: true, data })
const click = (name: string) => fireEvent.click(screen.getByRole('button', { name }))
function modeButton(name: string, scope = 'All mailboxes (1)') {
  return within(screen.getByRole('radiogroup', { name: scope })).getByRole('radio', { name })
}
async function chooseMenu(trigger: string, name: string, role = 'menuitem') {
  await userEvent.click(await screen.findByRole('button', { name: trigger }))
  await userEvent.click(await screen.findByRole(role, { name }))
}
function prove() {
  fireEvent.change(screen.getByLabelText('Current local password'), { target: { value: '  synthetic-proof  ' } })
  fireEvent.change(screen.getByLabelText('6-digit TOTP code or recovery code'), { target: { value: '123456' } })
}

function permissionPrompt() {
  let allow!: (permission: string) => void
  const response = new Promise<string>(resolve => { allow = resolve })
  return { response, allow: () => allow('granted') }
}

function PushWatcher() {
  useWatchWebPush()
  return null
}

async function setup(permission: NotificationPermission = 'default', current = false, preview = true, watch = false, accounts = [account]) {
  applyLanguage('en')
  setActiveCsrfToken('session')
  const client = testClient(accounts)
  const settings = await client.getSettings()
  settings.settings.notifications = { ...settings.settings.notifications, showPreview: preview }
  client.getSettings.mockResolvedValue(settings)
  const cache = createQueryClient()
  const status: PushStatus = { identity, current: current ? binding : null, others: [], available: true }
  const register = vi.fn(() => {
    status.current = binding
    return success(binding)
  })
  const revoke = vi.fn(() => {
    status.current = null
    return success({})
  })
  const test = vi.fn(() => success({ result: 'accepted' }))
  const change = vi.fn(() => success(status.current))
  const reduce = vi.fn(() => success(status.others[0]))
  const fetch = vi.fn<typeof window.fetch>(async (url) => {
    switch (String(url).split('/').at(-1)) {
      case 'instance_get_web_push': return success(status)
      case 'instance_prepare_web_push': return success(identity)
      case 'instance_register_web_push': return register()
      case 'instance_test_web_push': return test()
      case 'instance_set_web_push_verification_mode': return change()
      case 'instance_reduce_web_push_verification_mode': return reduce()
      case 'instance_revoke_web_push': return revoke()
      default: throw new Error('Unexpected request')
    }
  })
  vi.stubGlobal('fetch', fetch)
  vi.stubGlobal('isSecureContext', true)
  vi.stubGlobal('PushManager', class {})
  vi.stubGlobal('crypto', { subtle: { digest: async () => new Uint8Array(32).fill(170).buffer } })
  const notification = { permission, requestPermission: vi.fn(async () => { notification.permission = 'granted'; return 'granted' }) }
  vi.stubGlobal('Notification', notification)
  let subscribed = current
  const subscription = {
    endpoint: 'https://push.example.test/private-endpoint', options: {}, expirationTime: expiresAt,
    toJSON: () => ({ keys: { auth: 'private-auth', p256dh: 'private-key' } }),
    unsubscribe: vi.fn(async () => { subscribed = false; return true }),
  }
  const subscribe = vi.fn(async () => { subscribed = true; return subscription })
  const worker = {
    scope: location.origin + '/', active: {
      scriptURL: location.origin + '/mailx-push.js',
      postMessage: vi.fn((_message: unknown, [port]: MessagePort[]) => port.postMessage({ version: 2 })),
    },
    pushManager: { getSubscription: async () => subscribed ? subscription : null, subscribe },
  }
  const serviceWorker = { register: vi.fn(async () => worker), ready: Promise.resolve(worker), getRegistration: async () => worker }
  vi.stubGlobal('navigator', { userAgent: 'test', serviceWorker })
  const { unmount } = render(<QueryClientProvider client={cache}>
    <WebSessionContext.Provider value={session}>
      <WebInstanceSecurityContext.Provider value={{ csrfToken: 'session' }}>
        {watch && <PushWatcher />}
        <WebPushSettings client={client} syncPermission={vi.fn()} />
      </WebInstanceSecurityContext.Provider>
    </WebSessionContext.Provider>
  </QueryClientProvider>)
  const settled = async (name: string) => waitFor(() => expect(screen.getByRole('button', { name })).toBeEnabled())
  await screen.findByText(current ? 'Registered' : 'Not registered')
  const requests = (verb: string) => fetch.mock.calls.filter(([url]) => url === '/api/v1/rpc/instance_' + verb + '_web_push' +
    (verb === 'set' || verb === 'reduce' ? '_verification_mode' : ''))
    .map(([, options]) => {
      expect(new Headers(options?.headers).get('x-csrf-token')).toBe('session')
      return JSON.parse(String(options?.body))
    })
  async function configure() {
    if (status.current) await chooseMenu('Manage', 'Manage mailboxes')
    else click('Set up push')
    const mailbox = await screen.findByRole('checkbox', { name: /work@example.com/ })
    await settled('Cancel')
    if (!status.current) fireEvent.click(mailbox)
    await settled(permission === 'granted' ? 'Continue registration' : 'Allow and continue')
  }
  return { cache, settings, notification, serviceWorker, subscribe, subscription, register, revoke, test, change, reduce, status, requests, settled, configure, unmount }
}

afterEach(() => {
  setActiveCsrfToken(null)
  vi.unstubAllGlobals()
  applyLanguage('zh-CN')
})

describe('Web Push settings', () => {
  it('refreshes the binding after committed preview changes and revokes the current revision on the first try', async () => {
    const postMessage = vi.fn()
    vi.stubGlobal('BroadcastChannel', class { postMessage = postMessage; close() {} })
    const { cache, settings, requests, status, settled } = await setup('granted', true, true, true)
    await screen.findByRole('group', { name: 'All mailboxes (1)' })
    expect(modeButton('Alert only')).toHaveAttribute('aria-checked', 'true')
    await waitFor(() => expect(cache.isFetching()).toBe(0))
    const reads = requests('get').length
    const edit = await act(async () => beginSettingsEdit(cache, 'notifications', { showPreview: false }))
    expect(requests('get')).toHaveLength(reads)
    expect(postMessage).not.toHaveBeenCalled()
    status.current = { ...binding, revision: 3, sources: [off] }
    const hidden = { ...settings, revision: settings.revision + 1, settings: { ...settings.settings,
      notifications: { ...settings.settings.notifications, showPreview: false } } }
    await act(async () => finishSettingsEdit(cache, edit, hidden))
    await waitFor(() => expect(requests('get').length).toBeGreaterThan(reads))
    await settled('Manage')
    expect(modeButton('Show code')).toHaveAttribute('aria-disabled', 'true')
    expect(modeButton('Off')).toHaveAttribute('aria-checked', 'true')
    expect(postMessage).toHaveBeenCalledWith('refresh')
    act(() => { acceptSettingsSnapshot(cache, { ...settings, revision: hidden.revision + 1 }, settingsSession(cache)) })
    await settled('Manage')
    expect(modeButton('Alert only')).toHaveAttribute('aria-checked', 'false')
    expect(screen.queryByText('Revoke permission')).toBeNull()
    await chooseMenu('Manage', 'Disable push')
    await settled('Set up push')
    expect(requests('revoke')).toEqual([{ id: binding.id, revision: 3 }])
  })

  it('can continue after site settings grant permission while the browser prompt is pending', async () => {
    const { notification, configure, settled, subscribe, requests, cache } = await setup()
    const prompt = permissionPrompt()
    notification.requestPermission.mockReturnValueOnce(prompt.response)
    await configure()
    click('Allow and continue')
    expect(screen.getByRole('button', { name: 'Allow and continue' })).toBeDisabled()
    expect(screen.getByText(/check site permissions in your browser/)).toHaveTextContent(/system notification settings/)
    expect(screen.getByRole('button', { name: 'Refresh' })).toBeEnabled()
    notification.permission = 'granted'
    await act(async () => { await cache.invalidateQueries({ queryKey: ['web-push'] }) })
    await settled('Continue registration')
    click('Continue registration')
    await settled('Confirm registration')
    await act(async () => { prompt.allow() })
    expect(subscribe).toHaveBeenCalledOnce()
    expect(notification.requestPermission).toHaveBeenCalledOnce()
    expect(requests('register')).toHaveLength(0)
  })

  it.each(['Cancel', 'Refresh'])('ignores a late grant after %s during the browser prompt', async action => {
    const { notification, configure, settled, subscribe } = await setup()
    const prompt = permissionPrompt()
    notification.requestPermission.mockReturnValueOnce(prompt.response)
    await configure()
    click('Allow and continue')
    await settled(action)
    click(action)
    await settled(action === 'Cancel' ? 'Set up push' : 'Allow and continue')
    notification.permission = 'granted'
    await act(async () => { prompt.allow() })
    expect(subscribe).not.toHaveBeenCalled()
    expect(screen.queryByLabelText('Current local password')).toBeNull()
  })

  it('ignores the permission answer after the user leaves settings', async () => {
    const { notification, configure, subscribe, unmount } = await setup()
    const prompt = permissionPrompt()
    notification.requestPermission.mockReturnValueOnce(prompt.response)
    await configure()
    click('Allow and continue')
    unmount()
    notification.permission = 'granted'
    await act(async () => { prompt.allow() })
    expect(subscribe).not.toHaveBeenCalled()
  })

  it('guides mailbox selection and resumes after the user restores site permissions', async () => {
    const { notification, settled, requests } = await setup()
    notification.requestPermission.mockImplementationOnce(async () => { notification.permission = 'denied'; return 'denied' })
    click('Set up push')
    const mailbox = await screen.findByRole('checkbox', { name: /work@example.com/ })
    await settled('Cancel')
    expect(screen.getByText('Mailboxes')).toHaveAttribute('aria-current', 'step')
    expect(screen.getByRole('button', { name: 'Allow and continue' })).toBeDisabled()
    fireEvent.click(mailbox)
    expect(screen.getByText('Permission')).toHaveAttribute('aria-current', 'step')
    click('Allow and continue')
    expect(await screen.findByText(/Open site settings/)).toHaveTextContent(/Home Screen.*system notification settings.*reopen/)
    await settled('Refresh')
    notification.permission = 'granted'
    click('Refresh')
    await settled('Continue registration')
    expect(mailbox).toBeChecked()
    expect(screen.getByText(/already allows notifications/)).toBeVisible()
    click('Continue registration')
    await settled('Confirm registration')
    expect(screen.getByText('Identity')).toHaveAttribute('aria-current', 'step')
    expect(notification.requestPermission).toHaveBeenCalledOnce()
    expect(requests('register')).toHaveLength(0)
  })

  it.each([
    ['payload', /rejected the notification payload/],
    ['pushIdentity', /rejected the server’s signature/],
    ['proxyPassword', /default proxy has no saved password/],
    ['rateLimited', /Rate limited/],
  ] as const)('allows a new test after the sample interval for %s', async (result, message) => {
    const { requests, settled, test } = await setup('granted', true)
    test.mockImplementationOnce(() => success({ result }))
    click('Test push')
    prove()
    vi.useFakeTimers()
    try {
      click('Send test push')
      await act(async () => { await vi.advanceTimersByTimeAsync(0) })
      expect(screen.getByText(message)).toBeVisible()
      expect(screen.queryByText('I saw the test notification')).toBeNull()
      await act(async () => { await vi.advanceTimersByTimeAsync(4999) })
      expect(screen.getByRole('button', { name: 'Test push' })).toBeDisabled()
      await act(async () => { await vi.advanceTimersByTimeAsync(1) })
    } finally {
      vi.useRealTimers()
    }
    await settled('Test push')
    click('Test push')
    expect(screen.getByLabelText('Current local password')).toHaveValue('')
    expect(requests('test')).toHaveLength(1)
  })

  it('keeps registration guidance out of the normal view and exposes help and management on demand', async () => {
    await setup('granted', true)
    expect(screen.queryByText('Disable push')).toBeNull()
    expect(screen.queryByText(/Register again after/)).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: 'Learn more' }))
    expect(await screen.findByText(/Register again after/)).toBeVisible()
    expect(screen.getByText(/learns the workspace’s main HTTPS address/)).toBeVisible()
    await userEvent.keyboard('{Escape}')
    await userEvent.click(screen.getByRole('button', { name: 'Manage' }))
    expect(await screen.findByRole('menuitem', { name: 'Manage mailboxes' })).toBeVisible()
    expect(screen.getByRole('menuitem', { name: 'Disable push' })).toBeVisible()
    expect(screen.getByRole('menuitem', { name: 'Refresh' })).toBeVisible()
  })

  it('offers a device check for accepted tests and keeps a retry separate from receipt confirmation', async () => {
    const { requests, settled } = await setup('granted', true)
    expect(screen.queryByRole('list', { name: 'Background push setup progress' })).toBeNull()
    click('Test push')
    expect(screen.getByText(/fresh two-step code/)).toBeVisible()
    prove()
    click('Send test push')
    await screen.findByText(/Accepted by the push service/)
    await settled('Manage')
    expect(screen.getByRole('button', { name: 'Test push' })).toBeDisabled()
    expect(screen.getByText('Wait 5 seconds between tests.')).toBeVisible()
    click('I didn’t see it')
    expect(screen.getByText(/Do Not Disturb/)).toBeVisible()
    expect(screen.queryByText(/You confirmed/)).toBeNull()
    click('I saw the test notification')
    expect(screen.getByText(/You confirmed/)).toBeVisible()
    expect(requests('test')).toHaveLength(1)
    await chooseMenu('Manage', 'Refresh')
    expect(screen.queryByText(/You confirmed/)).toBeNull()
    await settled('Manage')
    expect(screen.getByRole('button', { name: 'Test push' })).toBeDisabled()
  })

  it('releases an expired endpoint before the next registration', async () => {
    const { test, status, subscription, subscribe, configure, settled } = await setup('granted', true)
    test.mockImplementationOnce(() => {
      status.current = null
      return success({ result: 'expired' })
    })
    click('Test push')
    prove()
    click('Send test push')
    await settled('Set up push')
    expect(screen.getByText(/Subscription expired/)).toBeVisible()
    expect(subscription.unsubscribe).toHaveBeenCalledOnce()
    expect(screen.queryByText('Remove local subscription')).toBeNull()
    expect(screen.queryByText('I saw the test notification')).toBeNull()
    await configure()
    click('Continue registration')
    await settled('Confirm registration')
    expect(subscribe).toHaveBeenCalledOnce()
  })

  it('keeps a renewed binding when the old test reports expiry', async () => {
    const { test, status, subscription, settled } = await setup('granted', true)
    test.mockImplementationOnce(() => {
      status.current = { ...binding, revision: binding.revision + 1 }
      return success({ result: 'expired' })
    })
    click('Test push')
    prove()
    click('Send test push')
    await settled('Test push')
    expect(subscription.unsubscribe).not.toHaveBeenCalled()
    expect(screen.queryByText(/Subscription expired/)).toBeNull()
    expect(screen.queryByRole('list', { name: 'Background push setup progress' })).toBeNull()
  })

  it('keeps mailbox choices after rejected proof and releases only the new unbound subscription', async () => {
    const { register, requests, settled, subscription, configure, notification } = await setup()
    register.mockImplementationOnce(() => Response.json({ ok: false, error: { code: 'invalid_credentials' } }, { status: 401 }))
    await configure()
    click('Allow and continue')
    await settled('Confirm registration')
    prove()
    click('Confirm registration')
    await screen.findByText(/Check your current local password/)
    await settled('Continue registration')
    expect(screen.getByRole('checkbox', { name: /work@example.com/ })).toBeChecked()
    expect(subscription.unsubscribe).toHaveBeenCalledOnce()
    click('Continue registration')
    await settled('Confirm registration')
    expect(screen.getByLabelText('Current local password')).toHaveValue('')
    expect(screen.getByLabelText('6-digit TOTP code or recovery code')).toHaveValue('')
    expect(notification.requestPermission).toHaveBeenCalledOnce()
    expect(requests('register')).toHaveLength(1)
    prove()
    click('Confirm registration')
    await settled('Test push')
    expect(requests('register')).toHaveLength(2)
  })

  it('keeps an existing binding during proof retry and reveals feedback only after interaction', async () => {
    const scroll = vi.spyOn(Element.prototype, 'scrollIntoView')
    scroll.mockClear()
    const { register, requests, settled, subscription, configure } = await setup('granted', true)
    expect(scroll).not.toHaveBeenCalled()
    register.mockImplementationOnce(() => Response.json({ ok: false, error: { code: 'invalid_totp' } }, { status: 401 }))
    await configure()
    click('Continue registration')
    await settled('Confirm registration')
    prove()
    click('Confirm registration')
    const error = await screen.findByText(/Enter a fresh authenticator code/)
    await settled('Confirm registration')
    expect(scroll.mock.contexts.at(-1)).toContainElement(error)
    expect(screen.getByLabelText('Current local password')).toHaveValue('')
    expect(screen.getByLabelText('6-digit TOTP code or recovery code')).toHaveValue('')
    click('Cancel')
    await settled('Test push')
    expect(subscription.unsubscribe).not.toHaveBeenCalled()
    expect(requests('register')).toHaveLength(1)
  })

  it('lets setup recover when the browser never answers a subscription lookup', async () => {
    const { serviceWorker, settled, subscribe, revoke, requests } = await setup()
    const worker = await serviceWorker.ready
    vi.spyOn(worker.pushManager, 'getSubscription').mockReturnValueOnce(new Promise(() => {}))
    vi.useFakeTimers()
    try {
      click('Set up push')
      await act(async () => { await vi.advanceTimersByTimeAsync(15_100) })
    } finally {
      vi.useRealTimers()
    }
    await settled('Cancel')
    expect(screen.getByText(/Could not check this browser/)).toBeVisible()
    expect(subscribe).not.toHaveBeenCalled()
    expect(revoke).not.toHaveBeenCalled()
    expect(requests('register')).toHaveLength(0)
    click('Cancel')
    await settled('Set up push')
    expect(screen.queryByText(/Could not check this browser/)).toBeNull()
  })

  it('allows retry after a stalled subscribe and ignores the late result', async () => {
    const { configure, settled, subscribe, subscription, requests } = await setup('granted')
    await configure()
    let finish!: () => void
    subscribe.mockImplementationOnce(() => new Promise(resolve => { finish = () => resolve(subscription) }))
    vi.useFakeTimers()
    try {
      click('Continue registration')
      await act(async () => { await vi.advanceTimersByTimeAsync(15_100) })
    } finally {
      vi.useRealTimers()
    }
    await settled('Continue registration')
    expect(screen.getByText(/Subscription failed/)).toBeVisible()
    click('Continue registration')
    await screen.findByLabelText('Current local password')
    await act(async () => { finish() })
    expect(subscribe).toHaveBeenCalledTimes(2)
    expect(requests('register')).toHaveLength(0)
    expect(subscription.unsubscribe).not.toHaveBeenCalled()
  })

  it('keeps server revocation effective when local unsubscribe never returns', async () => {
    const { settled, subscription, requests, status } = await setup('granted', true)
    subscription.unsubscribe.mockReturnValueOnce(new Promise(() => {}))
    await userEvent.click(screen.getByRole('button', { name: 'Manage' }))
    const disable = await screen.findByRole('menuitem', { name: 'Disable push' })
    vi.useFakeTimers()
    try {
      fireEvent.click(disable)
      await act(async () => { await vi.advanceTimersByTimeAsync(15_100) })
    } finally {
      vi.useRealTimers()
    }
    await settled('Remove local subscription')
    expect(screen.getByText(/Browser unsubscribe failed/)).toBeVisible()
    expect(status.current).toBeNull()
    click('Remove local subscription')
    await waitFor(() => expect(subscription.unsubscribe).toHaveBeenCalledTimes(2))
    expect(requests('revoke')).toHaveLength(1)
  })

  it('keeps registration and permission untouched when the worker fails to load', async () => {
    const { serviceWorker, notification, subscribe, requests } = await setup()
    serviceWorker.register.mockRejectedValueOnce(new Error('missing script'))
    click('Set up push')
    await screen.findByText(/The push worker failed to load/)
    expect(notification.requestPermission).not.toHaveBeenCalled()
    expect(subscribe).not.toHaveBeenCalled()
    expect(requests('register')).toHaveLength(0)
  })

  it('does not subscribe or collect a proof after the user denies permission', async () => {
    const { notification, configure, subscribe, requests } = await setup()
    notification.requestPermission.mockImplementationOnce(async () => { notification.permission = 'denied'; return 'denied' })
    await configure()
    click('Allow and continue')
    await screen.findByText(/Allow browser notifications to register/)
    expect(screen.queryByLabelText('Current local password')).toBeNull()
    expect(subscribe).not.toHaveBeenCalled()
    expect(requests('register')).toHaveLength(0)
  })

  it('removes an unconfirmed local subscription when the user leaves setup', async () => {
    const { configure, settled, unmount, subscription, requests } = await setup()
    await configure()
    click('Allow and continue')
    await settled('Confirm registration')
    unmount()
    await waitFor(() => expect(subscription.unsubscribe).toHaveBeenCalledOnce())
    expect(requests('register')).toHaveLength(0)
  })

  it('requests permission only after preparation and uses separate proofs for registration and testing', async () => {
    const { cache, notification, serviceWorker, subscribe, subscription, requests, settled, configure } = await setup()
    expect(screen.getByText('This session expires on ' + new Date(session.expiresAt * 1000).toLocaleString('en'))).toBeVisible()
    expect(screen.queryByText(/^Valid until/)).toBeNull()
    expect(serviceWorker.register).not.toHaveBeenCalled()
    await configure()
    expect(serviceWorker.register).toHaveBeenCalledExactlyOnceWith('/mailx-push.js', { scope: '/', updateViaCache: 'none' })
    expect(requests('prepare')).toEqual([{}])
    expect(notification.requestPermission).not.toHaveBeenCalled()
    expect(screen.getByText(/New mailboxes start with recognition off/)).toBeVisible()
    click('Allow and continue')
    await settled('Confirm registration')
    expect(notification.requestPermission).toHaveBeenCalledOnce()
    expect(subscribe).toHaveBeenCalledExactlyOnceWith({ userVisibleOnly: true, applicationServerKey: new Uint8Array([4, 0, 16]) })
    expect(requests('register')).toEqual([])
    prove()
    click('Confirm registration')
    await settled('Test push')
    const proof = { password: 'synthetic-proof', totpCode: '123456' }
    expect(requests('register')).toEqual([{
      proof, sources: [mailbox], keyVersion: identity.keyVersion, expirationTime: expiresAt,
      subscription: { endpoint: subscription.endpoint, ...subscription.toJSON().keys },
    }])
    expect(screen.getByText('Delivery')).toHaveAttribute('aria-current', 'step')
    expect(screen.getByText('Valid until ' + new Date(expiresAt).toLocaleString('en'))).toBeVisible()
    expect(screen.queryByText(/^This session expires/)).toBeNull()
    expect(requests('test')).toEqual([])
    click('Test push')
    prove()
    click('Send test push')
    await screen.findByText(/Accepted by the push service/)
    await settled('Manage')
    expect(requests('test')).toEqual([{ proof, id: binding.id, revision: binding.revision }])
    expect(JSON.stringify(cache.getQueryData(['web-push', 'example', 1]))).not.toMatch(/private-|synthetic-proof/)
    expect(cache.getMutationCache().getAll()).toHaveLength(0)
    await chooseMenu('Manage', 'Disable push')
    await settled('Set up push')
    expect(requests('revoke')).toEqual([{ id: binding.id, revision: binding.revision }])
    expect(subscription.unsubscribe).toHaveBeenCalledOnce()
  })

  it('does not inherit verification permission when previews are off and cancels only the new local subscription', async () => {
    const { configure, requests, subscription, settled } = await setup('granted', false, false)
    await configure()
    expect(screen.getByText(/Turning off “Show notification contents” revokes permission/)).toBeVisible()
    click('Continue registration')
    await settled('Confirm registration')
    click('Cancel')
    await settled('Set up push')
    expect(subscription.unsubscribe).toHaveBeenCalledOnce()
    expect(requests('register')).toHaveLength(0)
  })

  it('reads back a lost reply and preserves a binding already registered in this browser', async () => {
    const { configure, requests, subscription, register, status, settled } = await setup()
    register.mockImplementationOnce(() => { status.current = binding; throw new Error('lost reply') })
    await configure()
    click('Allow and continue')
    await settled('Confirm registration')
    prove()
    click('Confirm registration')
    await settled('Test push')
    expect(screen.getByText(/Confirmation was lost/)).toBeVisible()
    expect(requests('register')).toHaveLength(1)
    expect(subscription.unsubscribe).not.toHaveBeenCalled()
  })

  it.each([false, true])('preserves a stalled registration and releases the lock to another tab (unmounted: %s)', async leave => {
    const { configure, requests, subscription, register, status, settled, unmount } = await setup('granted')
    const response = success(binding)
    vi.spyOn(response, 'json').mockReturnValue(new Promise(() => {}))
    register.mockReturnValueOnce(response)
    await configure()
    click('Continue registration')
    await settled('Confirm registration')
    prove()
    let queue: Promise<unknown> = Promise.resolve()
    const request = vi.fn((_name: string, _options: LockOptions, work: () => Promise<unknown>) => {
      queue = queue.then(work, work)
      return queue
    })
    vi.stubGlobal('navigator', { ...navigator, locks: { request } })
    const worker = await preparePushWorker()
    vi.useFakeTimers()
    try {
      click('Confirm registration')
      await act(async () => { await vi.advanceTimersByTimeAsync(100) })
      expect(requests('register')).toHaveLength(1)
      if (leave) unmount()
      const otherTab = startBrowserPush(worker, identity)
      await act(async () => { await vi.advanceTimersByTimeAsync(14_950) })
      await expect(otherTab).resolves.toMatchObject({ created: false, hash: binding.endpointHash })
      expect(request).toHaveBeenCalledTimes(2)
    } finally {
      vi.useRealTimers()
    }
    if (!leave) {
      expect(screen.getByText(/Confirmation was lost/)).toBeVisible()
      expect(screen.getByRole('button', { name: 'Refresh' })).toBeEnabled()
      expect(screen.queryByLabelText('Current local password')).toBeNull()
      status.current = binding
      click('Refresh')
      await settled('Test push')
    }
    expect(requests('register')).toHaveLength(1)
    expect(subscription.unsubscribe).not.toHaveBeenCalled()
  })

  it('can retry after a different tab holds the lock and ignores the late grant', async () => {
    const { configure, subscribe, settled, requests } = await setup('granted')
    await configure()
    const request = vi.fn(async (_name: string, _options: LockOptions, work: () => Promise<unknown>) => work())
    request.mockReturnValueOnce(new Promise(() => {}))
    vi.stubGlobal('navigator', { ...navigator, locks: { request } })
    vi.useFakeTimers()
    try {
      click('Continue registration')
      await act(async () => { await vi.advanceTimersByTimeAsync(15_100) })
    } finally {
      vi.useRealTimers()
    }
    const [, options, lateGrant] = request.mock.calls[0]
    expect(options.signal?.aborted).toBe(true)
    expect(screen.getByRole('button', { name: 'Continue registration' })).toBeEnabled()
    await expect(lateGrant()).rejects.toMatchObject({ reason: 'subscribeFailed' })
    expect(subscribe).not.toHaveBeenCalled()
    click('Continue registration')
    await settled('Confirm registration')
    expect(subscribe).toHaveBeenCalledOnce()
    expect(requests('register')).toHaveLength(0)
  })

  it('keeps browser and server failures distinct and retries a failed local unsubscribe', async () => {
    const { settled, subscription, revoke, requests } = await setup('granted', true)
    revoke.mockImplementationOnce(() => Response.json({ ok: false, error: { code: 'revision_conflict' } }))
    await chooseMenu('Manage', 'Disable push')
    await screen.findByText(/Subscription or permission changed/)
    expect(subscription.unsubscribe).not.toHaveBeenCalled()
    subscription.unsubscribe.mockResolvedValueOnce(false)
    await settled('Manage')
    await chooseMenu('Manage', 'Disable push')
    await screen.findByText(/Browser unsubscribe failed/)
    await settled('Remove local subscription')
    click('Remove local subscription')
    await waitFor(() => expect(subscription.unsubscribe).toHaveBeenCalledTimes(2))
    expect(requests('revoke')).toHaveLength(2)
  })

  it('allows remote revocation while notifications are blocked, without touching the local subscription', async () => {
    const { settled, status, subscribe, subscription, notification, requests } = await setup('denied')
    status.others = [{ ...binding, id: 'another-session' }]
    expect(screen.queryByText('Set up push')).toBeNull()
    click('Refresh')
    await settled('Refresh')
    click(`${binding.origin} 1 mailbox Alert only`)
    await chooseMenu(`More options for ${binding.origin}`, 'Revoke subscription')
    await waitFor(() => expect(requests('revoke')).toEqual([{ id: 'another-session', revision: binding.revision }]))
    expect(subscription.unsubscribe).not.toHaveBeenCalled()
    expect(subscribe).not.toHaveBeenCalled()
    expect(notification.requestPermission).not.toHaveBeenCalled()
  })
})

describe('Verification code visibility', () => {
  const work = { ...account, providerId: 'gmail' }
  const second = { ...work, id: 'b', mailboxSourceId: 'source-b', emailAddress: 'team@example.test' }
  const unknown = { ...work, id: 'c', mailboxSourceId: 'source-c', providerId: 'future', emailAddress: 'other@gmail.com' }
  const other = { accountId: second.id, mailboxSourceId: second.mailboxSourceId }
  const third = { accountId: unknown.id, mailboxSourceId: unknown.mailboxSourceId }
  const local = { id: binding.id, revision: binding.revision, endpointHash: binding.endpointHash }
  const proof = { password: 'synthetic-proof', totpCode: '123456' }
  const code: PushSource = { ...source, verificationGrant: 'code', verificationMode: 'code' }

  it('requests one proof for a whole provider, opens individual controls and excludes unknown providers', async () => {
    const { status, requests, change, cache, settled, serviceWorker } = await setup('granted', true, true, false, [work, second, unknown])
    status.current = { ...binding, sources: [source, { ...off, ...other }, { ...off, ...third }] }
    await chooseMenu('Manage', 'Refresh')
    await settled('Manage')
    expect(screen.getByRole('button', { name: 'Other mailboxes (1)' })).toBeVisible()
    const all = screen.getByRole('group', { name: 'All mailboxes (3)' })
    expect(within(all).getByText('Mixed')).toBeVisible()
    expect(within(all).queryByRole('radio', { checked: true })).toBeNull()
    change.mockImplementationOnce(() => {
      status.current = { ...binding, revision: 3, sources: [code, { ...code, ...other }, { ...off, ...third }] }
      return success(status.current)
    })
    await chooseMenu('Gmail (2), Mixed', 'Show code', 'menuitemradio')
    expect(screen.getByLabelText('Current local password')).toHaveFocus()
    expect(screen.getByText(/The code itself may appear/)).toBeVisible()
    expect(requests('set')).toHaveLength(0)
    prove()
    click('Confirm permission')
    await settled('Manage')
    expect((await serviceWorker.ready).active.postMessage).toHaveBeenCalledExactlyOnceWith(
      { type: 'mailx-push-capabilities' }, [expect.anything()],
    )
    expect(requests('set')).toEqual([{ ...local, mode: 'code', sources: [mailbox, other], proof, workerVersion: 2 }])
    await waitFor(() => expect(screen.getByRole('button', { name: 'Gmail (2), Show code' })).toHaveFocus())
    expect(screen.getByRole('button', { name: 'Other mailboxes (1), Off' })).toBeVisible()
    click('Gmail (2)')
    await chooseMenu(`${second.emailAddress}, Show code`, 'Alert only', 'menuitemradio')
    await settled('Manage')
    expect(requests('set')[1]).toEqual({ ...local, revision: 3, mode: 'hint', sources: [other] })
    expect(JSON.stringify(cache.getQueryData(['web-push', 'example', 1]))).not.toContain('synthetic-proof')
    expect(cache.getMutationCache().getAll()).toHaveLength(0)
  })

  it('returns to the selected segment on cancel and allows only reductions when preview is off', async () => {
    const { requests, settled, unmount } = await setup('granted', true)
    await screen.findByRole('radiogroup', { name: 'All mailboxes (1)' })
    await userEvent.click(modeButton('Show code'))
    click('Cancel')
    await settled('Manage')
    await waitFor(() => expect(modeButton('Show code')).toHaveFocus())
    expect(requests('set')).toHaveLength(0)
    unmount()
    const next = await setup('granted', true, false, false, [work])
    await userEvent.click(await screen.findByRole('button', { name: 'Gmail (1), Alert only' }))
    expect(await screen.findByRole('menuitemradio', { name: 'Show code' })).toHaveAttribute('aria-disabled', 'true')
    expect(screen.getByRole('menuitemradio', { name: 'Alert only' })).toHaveAttribute('aria-checked', 'true')
    await userEvent.click(screen.getByRole('menuitem', { name: 'Revoke permission' }))
    await next.settled('Manage')
    expect(next.requests('set')).toEqual([{ ...local, mode: 'off', revoke: true, sources: [mailbox] }])
  })

  it('switches off, restores within the grant and revokes separately without replaying a proof', async () => {
    const { change, requests, status, settled } = await setup('granted', true)
    await screen.findByRole('group', { name: 'All mailboxes (1)' })
    fireEvent.click(modeButton('Alert only'))
    expect(requests('set')).toHaveLength(0)
    const steps: [string, PushSource][] = [
      ['Off', { ...off, verificationGrant: 'hint' }], ['Alert only', source], ['Revoke permission', off],
    ]
    for (const [button, next] of steps) {
      change.mockImplementationOnce(() => {
        status.current = { ...binding, revision: status.current!.revision + 1, sources: [next] }
        return success(status.current)
      })
      if (button === 'Revoke permission') await chooseMenu('More options for All mailboxes (1)', button)
      else fireEvent.click(modeButton(button))
      await settled('Manage')
      expect(screen.queryByLabelText('Current local password')).toBeNull()
    }
    expect(requests('set')).toEqual([
      { ...local, mode: 'off', sources: [mailbox] },
      { ...local, revision: 3, mode: 'hint', sources: [mailbox] },
      { ...local, revision: 4, mode: 'off', revoke: true, sources: [mailbox] },
    ])
    fireEvent.click(modeButton('Alert only'))
    expect(screen.getByLabelText('Current local password')).toHaveValue('')
    expect(screen.queryByText(/The code itself may appear/)).toBeNull()
    click('Cancel')
    await settled('Manage')
    expect(requests('set')).toHaveLength(3)
  })

  it('distinguishes identical devices, preserves one expansion across reorders and allows removal when unavailable', async () => {
    const { status, settled, requests } = await setup('denied')
    expect(screen.queryByText(/Other devices/)).toBeNull()
    status.others = ['aaaaaaaa1', 'bbbbbbbb2'].map(id => ({ ...binding, id, deviceLabel: 'Phone' }))
    click('Refresh')
    await settled('Refresh')
    expect(screen.getByText('Other devices (2)')).toBeVisible()
    click('Phone · aaaaaaaa 1 mailbox Alert only')
    expect(await screen.findByRole('group', { name: 'Phone · aaaaaaaa' })).toBeVisible()
    click('Phone · bbbbbbbb 1 mailbox Alert only')
    expect(screen.queryByRole('group', { name: 'Phone · aaaaaaaa' })).toBeNull()
    status.others.reverse()
    status.available = false
    click('Refresh')
    await settled('Refresh')
    expect(screen.getByRole('button', { name: /Phone · bbbbbbbb 1/ })).toHaveAttribute('aria-expanded', 'true')
    expect(await screen.findByRole('button', { name: 'All mailboxes (1), Alert only' })).toBeDisabled()
    await chooseMenu('More options for Phone · bbbbbbbb', 'Revoke subscription')
    await settled('Refresh')
    expect(requests('revoke')).toEqual([{ id: 'bbbbbbbb2', revision: binding.revision }])
    expect(requests('reduce')).toHaveLength(0)
  })

  it('limits another device to reductions, regardless of local push permission', async () => {
    const { status, requests, settled, reduce } = await setup('denied', false, true, false, [work, second])
    const remote = { id: 'remote', revision: 5, deviceLabel: 'Tablet', origin: binding.origin, expiresAt }
    status.others = [{ ...remote, sources: [
      { ...mailbox, verificationHint: true, verificationMode: 'code' },
      { ...other, verificationHint: false, verificationMode: 'off' },
    ] }]
    click('Refresh')
    await settled('Refresh')
    expect(screen.queryByText('All mailboxes (2)')).toBeNull()
    click('Tablet 2 mailboxes Mixed')
    await screen.findByRole('group', { name: 'Tablet' })
    expect(screen.queryByRole('button', { name: 'Show code' })).toBeNull()
    reduce.mockImplementationOnce(() => {
      status.others[0] = { ...status.others[0], revision: 6, sources: [
        { ...mailbox, verificationHint: true, verificationMode: 'hint' },
        { ...other, verificationHint: false, verificationMode: 'off' },
      ] }
      return success(status.others[0])
    })
    await userEvent.click(await screen.findByRole('button', { name: 'All mailboxes (2), Mixed' }))
    expect(screen.queryByRole('menuitemradio')).toBeNull()
    await userEvent.click(await screen.findByRole('menuitem', { name: 'Revoke code display' }))
    await settled('More options for Tablet')
    // The other browser may have hidden codes locally while retaining consent.
    await chooseMenu('Gmail (2), Mixed', 'Revoke code display')
    await settled('More options for Tablet')
    click('Gmail (2)')
    await chooseMenu(`${second.emailAddress}, Off`, 'Revoke code display')
    await settled('More options for Tablet')
    await chooseMenu(`${work.emailAddress}, Alert only`, 'Turn off and revoke')
    await settled('More options for Tablet')
    expect(requests('reduce')).toEqual([
      { id: 'remote', revision: 5, mode: 'hint', sources: [mailbox, other] },
      { id: 'remote', revision: 6, mode: 'hint', sources: [mailbox, other] },
      { id: 'remote', revision: 6, mode: 'hint', sources: [other] },
      { id: 'remote', revision: 6, mode: 'off', sources: [mailbox] },
    ])
    expect(requests('set')).toHaveLength(0)
    expect(screen.queryByLabelText('Current local password')).toBeNull()
  })

  it('does not send a retained grant or active mode when reviewing registered mailboxes', async () => {
    const { requests, configure, settled } = await setup('granted', true)
    await configure()
    click('Continue registration')
    await settled('Confirm registration')
    prove()
    click('Confirm registration')
    await settled('Manage')
    expect(requests('register')[0].sources).toEqual([mailbox])
  })

  it('retains the selected scope only after rejected proof and reads the new revision after a conflict', async () => {
    const { change, status, requests, settled } = await setup('granted', true)
    await screen.findByRole('group', { name: 'All mailboxes (1)' })
    change.mockImplementationOnce(() => Response.json({ ok: false, error: { code: 'invalid_totp' } }, { status: 401 }))
    fireEvent.click(modeButton('Show code'))
    expect(screen.getByLabelText('Current local password')).toHaveFocus()
    prove()
    click('Confirm permission')
    await screen.findByText(/Enter a fresh authenticator code/)
    await settled('Confirm permission')
    expect(screen.getByLabelText('Current local password')).toHaveValue('')
    expect(screen.getByLabelText('6-digit TOTP code or recovery code')).toHaveValue('')
    change.mockImplementationOnce(() => {
      status.current = { ...binding, revision: 3, sources: [off] }
      return Response.json({ ok: false, error: { code: 'revision_conflict' } }, { status: 409 })
    })
    prove()
    click('Confirm permission')
    await settled('Manage')
    expect(screen.getByText(/Subscription or permission changed/)).toBeVisible()
    expect(screen.queryByLabelText('Current local password')).toBeNull()
    expect(modeButton('Off')).toHaveAttribute('aria-checked', 'true')
    expect(requests('set')).toHaveLength(2)
  })

  it('checks the active worker and endpoint again even for a retained code grant', async () => {
    const { serviceWorker, status, requests, settled } = await setup('granted', true)
    status.current = { ...binding, sources: [{ ...off, verificationGrant: 'code' }] }
    await chooseMenu('Manage', 'Refresh')
    await settled('Manage')
    const worker = await serviceWorker.ready
    worker.active.postMessage.mockImplementationOnce((_, [port]) => port.postMessage({ version: 1 }))
    fireEvent.click(modeButton('Show code'))
    await settled('Manage')
    expect(screen.getByText(/Update the push worker/)).toBeVisible()
    expect(requests('set')).toHaveLength(0)
    fireEvent.click(modeButton('Show code'))
    await settled('Manage')
    expect(requests('set')).toEqual([{ ...local, sources: [mailbox], mode: 'code', workerVersion: 2 }])
    vi.spyOn(worker.pushManager, 'getSubscription').mockResolvedValueOnce(null)
    fireEvent.click(modeButton('Alert only'))
    await settled('Manage')
    expect(screen.getByText(/Subscription or permission changed/)).toBeVisible()
    expect(requests('set')).toHaveLength(1)
  })

  it('fails closed when the active worker does not answer the capabilities probe', async () => {
    const { serviceWorker, requests, settled } = await setup('granted', true)
    await screen.findByRole('group', { name: 'All mailboxes (1)' })
    const worker = await serviceWorker.ready
    worker.active.postMessage.mockImplementationOnce(() => {})
    fireEvent.click(modeButton('Show code'))
    prove()
    vi.useFakeTimers()
    try {
      click('Confirm permission')
      await act(async () => { await vi.advanceTimersByTimeAsync(3_100) })
    } finally {
      vi.useRealTimers()
    }
    await settled('Manage')
    expect(screen.getByText(/Update the push worker/)).toBeVisible()
    expect(requests('set')).toHaveLength(0)
  })

  it('reads a remote revision while confirming and discards the stale proof', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] })
    try {
      const { status, requests } = await setup('granted', true)
      await screen.findByRole('group', { name: 'All mailboxes (1)' })
      fireEvent.click(modeButton('Show code'))
      prove()
      status.current = { ...binding, revision: 3, sources: [off] }
      const reads = requests('get').length
      await act(async () => { await vi.advanceTimersByTimeAsync(30_001) })
      expect(requests('get').length).toBeGreaterThan(reads)
      await screen.findByText(/Subscription or permission changed/)
      expect(screen.queryByLabelText('Current local password')).toBeNull()
      expect(screen.queryByRole('button', { name: 'Confirm permission' })).toBeNull()
      expect(requests('set')).toHaveLength(0)
    } finally {
      vi.useRealTimers()
    }
  })

  it('reads back a lost code-mode reply without replaying proof or trusting the old grant', async () => {
    const { status, requests, change, settled } = await setup('granted', true)
    await screen.findByRole('group', { name: 'All mailboxes (1)' })
    change.mockImplementationOnce(() => {
      status.current = { ...binding, revision: 3, sources: [code] }
      return new Response('', { status: 502 })
    })
    fireEvent.click(modeButton('Show code'))
    prove()
    click('Confirm permission')
    await settled('Manage')
    expect(screen.getByText(/Confirmation was lost/)).toBeVisible()
    expect(modeButton('Show code')).toHaveAttribute('aria-checked', 'true')
    expect(screen.queryByLabelText('Current local password')).toBeNull()
    await chooseMenu('Manage', 'Refresh')
    await settled('Manage')
    expect(requests('set')).toHaveLength(1)
  })
})
