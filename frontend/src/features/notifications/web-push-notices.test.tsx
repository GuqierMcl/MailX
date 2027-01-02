import { afterEach, describe, expect, it, vi } from 'vitest'
import { QueryClientProvider } from '@tanstack/react-query'
import { act, render, waitFor } from '@/test/render'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { setActiveCsrfToken } from '@/features/web-auth/auth-api'
import { WebInstanceSecurityContext, WebSessionContext } from '@/features/web-auth/web-instance-security-context'
import { createQueryClient } from '@/lib/query-client'
import * as http from '@/lib/http-client'
import type { NewMail } from '@/generated/accounts'
import { WebNotificationsSync } from './web-notifications'
import { useWebPushStatus } from './web-push-status'
import { rememberPushInboxForOidc, watchPushClicks, watchWebNotices } from './web-push-notices'
import { pushCapability } from './browser-push'

const displayId = '8ae75605-add1-4207-b60d-627b98de0420'
const countOnly = { decision: 'countOnly', version: 1, displayId }
const session = {
  instanceId: 'instance', sessionGeneration: 1, owner: { email: 'user@example.test', displayName: 'User', totpEnabled: false },
  loginMethod: 'local' as const, updateSession: vi.fn(), notifyOtherTabs: vi.fn(), onLoggedOut: vi.fn(),
}
const success = (data: unknown) => Response.json({ ok: true, data })

function SettingsPoll() {
  useWebPushStatus({ poll: true })
  return null
}

afterEach(() => {
  setActiveCsrfToken(null)
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  history.replaceState(null, '', '/')
})

describe('Web notice coordination', () => {
  it('distinguishes insecure HTTP, missing APIs, iOS installation and denied permission', () => {
    vi.stubGlobal('isSecureContext', false)
    expect(pushCapability()).toBe('insecure')
    vi.stubGlobal('isSecureContext', true)
    vi.stubGlobal('navigator', { platform: 'MacIntel', maxTouchPoints: 5 })
    expect(pushCapability()).toBe('homeScreen')
    vi.stubGlobal('navigator', { userAgent: 'iPad', standalone: true, serviceWorker: {} })
    vi.stubGlobal('PushManager', undefined)
    expect(pushCapability()).toBe('unsupported')
    vi.stubGlobal('PushManager', class {})
    vi.stubGlobal('crypto', { subtle: {} })
    vi.stubGlobal('Notification', { permission: 'denied', requestPermission: vi.fn() })
    expect(pushCapability()).toBe('denied')
    expect(Notification.requestPermission).not.toHaveBeenCalled()
  })

  it.each(['missing', 'denied', 'denied without worker', 'denied with failed read', 'read failed', 'second read failed', 'version changed'])('rechecks before revoking a lost binding: %s', async scenario => {
    setActiveCsrfToken('token')
    vi.stubGlobal('isSecureContext', true)
    vi.stubGlobal('PushManager', class {})
    vi.stubGlobal('crypto', { subtle: { digest: async () => new Uint8Array(32).fill(170).buffer } })
    const denied = scenario.startsWith('denied')
    vi.stubGlobal('Notification', { permission: denied ? 'denied' : 'granted', requestPermission: vi.fn() })
    const getSubscription = vi.fn(async () => {
      if (scenario === 'read failed' || scenario === 'denied with failed read' ||
          (scenario === 'second read failed' && getSubscription.mock.calls.length === 2)) {
        throw new Error('Unavailable storage')
      }
      return scenario === 'denied' ? { endpoint: 'local' } : null
    })
    const worker = { scope: location.origin + '/', active: { scriptURL: location.origin + '/mailx-push.js' },
      pushManager: { getSubscription }, update: vi.fn() }
    const serviceWorker = Object.assign(new EventTarget(), {
      getRegistration: async () => scenario === 'denied without worker' ? undefined : worker, register: vi.fn(),
    })
    vi.stubGlobal('navigator', { userAgent: 'test', serviceWorker })
    let reads = 0
    let revoked = false
    const fetch = vi.fn<typeof window.fetch>(async (url) => {
      if (String(url).endsWith('instance_revoke_web_push')) {
        revoked = true
        return success({})
      }
      reads++
      const current = { id: 'binding', revision: scenario === 'version changed' ? reads : 1,
        endpointHash: 'a'.repeat(64), sources: [] }
      return success({ available: true, current: revoked ? null : current, others: [] })
    })
    vi.stubGlobal('fetch', fetch)
    const cache = createQueryClient()
    render(<QueryClientProvider client={cache}>
      <WebSessionContext.Provider value={session}>
        <WebInstanceSecurityContext.Provider value={{ csrfToken: 'token' }}>
          <WebNotificationsSync client={testClient()} />
        </WebInstanceSecurityContext.Provider>
      </WebSessionContext.Provider>
    </QueryClientProvider>)
    const lost = scenario === 'missing' || denied
    await waitFor(() => expect(reads).toBe(lost ? 3 : scenario === 'read failed' ? 1 : 2))
    expect(revoked).toBe(lost)
    expect(serviceWorker.register).not.toHaveBeenCalled()
    expect(Notification.requestPermission).not.toHaveBeenCalled()
    if (lost) expect(fetch).toHaveBeenCalledWith('/api/v1/rpc/instance_revoke_web_push',
      expect.objectContaining({ body: JSON.stringify({ id: 'binding', revision: 1 }) }))
  })

  it('allows a legacy preview only after confirming that the mailbox is outside the subscription', async () => {
    setActiveCsrfToken('token')
    const account = exampleAccount()
    const client = testClient([account])
    let receive: (mail: NewMail) => void = vi.fn()
    vi.spyOn(http, 'subscribeWebNewMail').mockImplementation((_, listener) => { receive = listener; return vi.fn() })
    const show = vi.fn()
    vi.stubGlobal('Notification', class {
      static permission = 'granted'
      static requestPermission = vi.fn()
      constructor(title: string) { show(title) }
    })
    vi.spyOn(document, 'hasFocus').mockReturnValue(false)
    let respond: (response: Response) => void = vi.fn()
    const fetch = vi.fn(() => new Promise<Response>(resolve => { respond = resolve }))
    vi.stubGlobal('fetch', fetch)
    const cache = createQueryClient()
    render(<QueryClientProvider client={cache}>
      <WebSessionContext.Provider value={session}>
        <WebInstanceSecurityContext.Provider value={{ csrfToken: 'token' }}>
          <WebNotificationsSync client={client} />
        </WebInstanceSecurityContext.Provider>
      </WebSessionContext.Provider>
    </QueryClientProvider>)
    const mail = { accountId: account.id, accountName: 'private', count: 1, messages: [] }
    receive(mail)
    expect(show).not.toHaveBeenCalled()
    const source = { accountId: account.id, mailboxSourceId: account.mailboxSourceId, verificationMode: 'off', verificationGrant: 'off' }
    respond(success({ available: true, current: { id: 'binding', revision: 1, sources: [source], endpointHash: 'hash' }, others: [] }))
    await waitFor(() => expect(cache.isFetching()).toBe(0))
    await act(async () => {})
    receive(mail)
    expect(show).not.toHaveBeenCalled()
    receive({ ...mail, accountId: 'outside', accountName: 'Outside' })
    expect(show).toHaveBeenCalledExactlyOnceWith('Outside')
    expect(fetch).toHaveBeenCalledTimes(2)
    respond(success({ available: true, current: null, others: [] }))
    await waitFor(() => expect(show).toHaveBeenLastCalledWith('private'))
    await act(async () => {})
    receive(mail)
    await waitFor(() => expect(show).toHaveBeenCalledTimes(3))
    expect(fetch).toHaveBeenCalledTimes(2)
  })

  it.each(['status failed', 'worker blocked'])('keeps page notifications for unsubscribed mailboxes: %s', async scenario => {
    setActiveCsrfToken('token')
    let receive: (mail: NewMail) => void = vi.fn()
    vi.spyOn(http, 'subscribeWebNewMail').mockImplementation((_, listener) => { receive = listener; return vi.fn() })
    const show = vi.fn()
    vi.stubGlobal('Notification', class {
      static permission = 'granted'
      static requestPermission = vi.fn()
      constructor(title: string) { show(title) }
    })
    vi.spyOn(document, 'hasFocus').mockReturnValue(false)
    if (scenario === 'worker blocked') {
      vi.stubGlobal('navigator', { userAgent: 'test', serviceWorker: Object.assign(new EventTarget(), {
        getRegistration: async () => { throw new DOMException('blocked', 'SecurityError') },
      }) })
    }
    vi.stubGlobal('fetch', vi.fn(async () => {
      if (scenario === 'status failed') throw new TypeError('offline')
      return success({ available: true, current: null, others: [] })
    }))
    const cache = createQueryClient()
    render(<QueryClientProvider client={cache}>
      <WebSessionContext.Provider value={session}>
        <WebInstanceSecurityContext.Provider value={{ csrfToken: 'token' }}>
          <WebNotificationsSync client={testClient()} />
        </WebInstanceSecurityContext.Provider>
      </WebSessionContext.Provider>
    </QueryClientProvider>)
    const mail = { accountId: 'outside', accountName: 'Outside', count: 1, messages: [] }
    // The stored preferences are unknown until their first read succeeds.
    receive(mail)
    expect(show).not.toHaveBeenCalled()
    await waitFor(() => expect(cache.isFetching()).toBe(0))
    await act(async () => {})
    receive(mail)
    expect(show).toHaveBeenCalledExactlyOnceWith('Outside')
  })

  it('keeps both notice paths live during a settings poll and discards a poll overtaken by a state change', async () => {
    setActiveCsrfToken('token')
    vi.stubGlobal('isSecureContext', true)
    vi.stubGlobal('PushManager', class {})
    vi.stubGlobal('crypto', { subtle: { digest: async () => new Uint8Array(32).fill(170).buffer } })
    const show = vi.fn()
    vi.stubGlobal('Notification', class {
      static permission = 'granted'
      static requestPermission = vi.fn()
      constructor(title: string) { show(title) }
    })
    vi.spyOn(document, 'hasFocus').mockReturnValue(false)
    const worker = { scope: location.origin + '/', active: { scriptURL: location.origin + '/mailx-push.js' },
      pushManager: { getSubscription: async () => ({ endpoint: 'local' }) }, update: vi.fn() }
    vi.stubGlobal('navigator', { userAgent: 'test', serviceWorker: Object.assign(new EventTarget(), { getRegistration: async () => worker }) })
    const current = { id: 'binding', revision: 1, endpointHash: 'a'.repeat(64), sources: [] }
    const first = { available: true, current, others: [] }
    const latest = { ...first, current: null }
    const replies: ((response: Response) => void)[] = []
    vi.stubGlobal('fetch', vi.fn(async (url: string) => url.endsWith('instance_claim_web_notice')
      ? success({ count: 3 }) : new Promise<Response>(resolve => replies.push(resolve))))
    const notices = vi.spyOn(http, 'subscribeWebNotice').mockReturnValue(vi.fn())
    const mail = vi.spyOn(http, 'subscribeWebNewMail').mockReturnValue(vi.fn())
    const outside = { accountId: 'outside', accountName: 'Outside', count: 1, messages: [] }
    const cache = createQueryClient()
    const key = ['web-push', session.instanceId, session.sessionGeneration]
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] })
    try {
      render(<QueryClientProvider client={cache}>
        <WebSessionContext.Provider value={session}>
          <WebInstanceSecurityContext.Provider value={{ csrfToken: 'token' }}>
            <WebNotificationsSync client={testClient()} />
            <SettingsPoll />
          </WebInstanceSecurityContext.Provider>
        </WebSessionContext.Provider>
      </QueryClientProvider>)
      const receive = mail.mock.calls[0][1]
      receive(outside)
      expect(show).not.toHaveBeenCalled()
      await act(async () => { replies[0](success(first)) })
      await waitFor(() => expect(cache.isFetching()).toBe(0))
      await act(async () => { await vi.advanceTimersByTimeAsync(30_001) })
      expect(replies).toHaveLength(2)
      await act(async () => { await new Promise(resolve => window.setTimeout(resolve, 0)) })
      await act(async () => {
        receive(outside)
        notices.mock.calls[0][1](countOnly)
      })
      expect(show.mock.calls).toEqual([['Outside'], ['MailX']])
      await act(async () => { void cache.invalidateQueries({ queryKey: key }) })
      await waitFor(() => expect(replies).toHaveLength(3))
      await act(async () => { await new Promise(resolve => window.setTimeout(resolve, 0)) })
      // A pending read suspends only the count fallback, never the page path.
      await act(async () => {
        receive(outside)
        notices.mock.calls[0][1]({ ...countOnly, displayId: '9ae75605-add1-4207-b60d-627b98de0421' })
      })
      expect(show.mock.calls).toEqual([['Outside'], ['MailX'], ['Outside']])
      await act(async () => { replies[2](success(latest)) })
      await waitFor(() => expect(cache.getQueryData(key)).toMatchObject(latest))
      await act(async () => { replies[1](success(first)) })
      expect(cache.getQueryData(key)).toMatchObject(latest)
    } finally {
      vi.useRealTimers()
    }
  })

  it('uses the active worker for the winning tab on mobile if the page constructor is unavailable', async () => {
    setActiveCsrfToken('token')
    vi.stubGlobal('isSecureContext', true)
    vi.stubGlobal('PushManager', class {})
    vi.stubGlobal('crypto', { subtle: { digest: async () => new Uint8Array(32).fill(170).buffer } })
    vi.stubGlobal('Notification', class {
      static permission = 'granted'
      static requestPermission = vi.fn()
      constructor() { throw new TypeError('Persistent notifications required') }
    })
    vi.spyOn(document, 'hasFocus').mockReturnValue(false)
    const worker = { scope: location.origin + '/', active: { scriptURL: location.origin + '/mailx-push.js' },
      pushManager: { getSubscription: async () => ({ endpoint: 'local' }) }, update: vi.fn(), showNotification: vi.fn() }
    const serviceWorker = Object.assign(new EventTarget(), { getRegistration: async () => worker })
    vi.stubGlobal('navigator', { userAgent: 'test', serviceWorker })
    const current = { id: 'binding', revision: 1, endpointHash: 'a'.repeat(64), sources: [] }
    vi.stubGlobal('fetch', vi.fn(async (url: string) => url.endsWith('instance_claim_web_notice')
      ? success({ count: 3 }) : success({ available: true, current, others: [] })))
    const listener = vi.spyOn(http, 'subscribeWebNotice').mockReturnValue(vi.fn())
    const cache = createQueryClient()
    render(<QueryClientProvider client={cache}>
      <WebSessionContext.Provider value={session}>
        <WebInstanceSecurityContext.Provider value={{ csrfToken: 'token' }}>
          <WebNotificationsSync client={testClient()} />
        </WebInstanceSecurityContext.Provider>
      </WebSessionContext.Provider>
    </QueryClientProvider>)
    await waitFor(() => expect(cache.isFetching()).toBe(0))
    await act(async () => {})
    listener.mock.calls[0][1](countOnly)
    await waitFor(() => expect(worker.showNotification).toHaveBeenCalledExactlyOnceWith('MailX', {
      body: '3 封新邮件', tag: 'mailx-push-' + displayId,
    }))
  })

  it('acknowledges focus immediately and silently drops duplicate IDs and unknown frames', () => {
    setActiveCsrfToken('token')
    const client = testClient([])
    const fetch = vi.fn(async () => success({ accepted: true }))
    vi.stubGlobal('fetch', fetch)
    const listener = vi.spyOn(http, 'subscribeWebNotice').mockReturnValue(vi.fn())
    const show = vi.fn()
    const stop = watchWebNotices(client, 'token', () => true, () => true, show)
    const receive = listener.mock.calls[0][1]
    for (const frame of [{ ...countOnly, version: 2 }, { version: 1, decision: 'silent' },
      { ...countOnly, decision: 'unknown' }, { ...countOnly, displayId: 'other' }, null]) receive(frame)
    expect(fetch).not.toHaveBeenCalled()
    receive({ ...countOnly, decision: 'push' })
    receive(countOnly)
    expect(fetch).toHaveBeenCalledExactlyOnceWith('/api/v1/rpc/instance_ack_web_push_focus',
      expect.objectContaining({ body: JSON.stringify({ displayId }) }))
    expect(show).not.toHaveBeenCalled()
    stop()
  })

  it('leaves push to the worker and displays only the count granted to the winning tab', async () => {
    setActiveCsrfToken('token')
    const fetch = vi.fn(async () => success({ count: null })).mockResolvedValueOnce(success({ count: 2 }))
    vi.stubGlobal('fetch', fetch)
    const listener = vi.spyOn(http, 'subscribeWebNotice').mockReturnValue(vi.fn())
    const show = vi.fn()
    const stops = [1, 2].map(() => watchWebNotices(testClient([]), 'token', () => false, () => true, show))
    for (const [, receive] of listener.mock.calls) {
      receive({ ...countOnly, decision: 'push', displayId: '8ae75605-add1-4207-b60d-627b98de0421' })
      receive(countOnly)
      receive(countOnly)
    }
    await waitFor(() => expect(show).toHaveBeenCalledOnce())
    expect(show).toHaveBeenCalledWith({ title: 'MailX', body: '2 封新邮件', tag: 'mailx-push-' + displayId,
      open: { accountId: '', emailId: null } })
    expect(fetch).toHaveBeenCalledTimes(2)
    stops.forEach(stop => stop())
  })

  it('discards a count if focus, permission or the mounted session changed while waiting', async () => {
    setActiveCsrfToken('token')
    vi.stubGlobal('fetch', vi.fn(async () => success({ count: 2 })))
    const listener = vi.spyOn(http, 'subscribeWebNotice').mockReturnValue(vi.fn())
    const show = vi.fn()
    let permitted = true
    const first = watchWebNotices(testClient([]), 'token', () => false, () => permitted, show)
    const second = watchWebNotices(testClient([]), 'token', () => false, () => true, show)
    listener.mock.calls.forEach(([, receive]) => receive(countOnly))
    permitted = false
    second()
    await vi.waitFor(() => expect(fetch).toHaveBeenCalledTimes(2))
    await new Promise(resolve => setTimeout(resolve, 0))
    expect(show).not.toHaveBeenCalled()
    first()
  })

  it('waits for a focused but still hidden tab and resolves only its latest live click', async () => {
    setActiveCsrfToken('token')
    const serviceWorker = new EventTarget()
    vi.stubGlobal('navigator', { serviceWorker })
    const visibility = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden')
    const fetch = vi.fn(async () => success({ accountId: 'account', emailId: 'mail' }))
    vi.stubGlobal('fetch', fetch)
    const open = vi.fn()
    const off = http.createHttpClient().onNotificationOpen(open)
    const stop = watchPushClicks(testClient(), 'token')
    const click = (id: string) => serviceWorker.dispatchEvent(Object.assign(new Event('message'), {
      origin: location.origin, source: { scriptURL: location.origin + '/mailx-push.js' },
      data: { type: 'mailx-push-click', displayId: id },
    }))
    try {
      click('8ae75605-add1-4207-b60d-627b98de0421')
      click(displayId)
      expect(fetch).not.toHaveBeenCalled()
      visibility.mockReturnValue('visible')
      document.dispatchEvent(new Event('visibilitychange'))
      await waitFor(() => expect(open).toHaveBeenCalledExactlyOnceWith({ accountId: 'account', emailId: 'mail' }))
      expect(fetch).toHaveBeenCalledExactlyOnceWith('/api/v1/rpc/instance_resolve_web_push_click',
        expect.objectContaining({ body: JSON.stringify({ displayId }) }))

      visibility.mockReturnValue('hidden')
      click(displayId)
      stop()
      visibility.mockReturnValue('visible')
      document.dispatchEvent(new Event('visibilitychange'))
      expect(fetch).toHaveBeenCalledOnce()
    } finally {
      stop()
      off()
    }
  })

  it('consumes a cold-start fragment and accepts clicks only from the same-origin push worker', async () => {
    setActiveCsrfToken('token')
    const serviceWorker = new EventTarget()
    vi.stubGlobal('navigator', { serviceWorker })
    const open = vi.fn()
    const off = http.createHttpClient().onNotificationOpen(open)
    const fetch = vi.fn(async () => success({ accountId: null, emailId: null }))
      .mockResolvedValueOnce(success({ accountId: 'account', emailId: 'mail' }))
    vi.stubGlobal('fetch', fetch)
    history.replaceState(null, '', '/#mailx-push=' + displayId)
    const stop = watchPushClicks(testClient(), 'token')
    const port = { postMessage: vi.fn() }
    serviceWorker.dispatchEvent(Object.assign(new Event('message'), {
      origin: location.origin, source: { scriptURL: location.origin + '/mailx-push.js' },
      ports: [port], data: { type: 'mailx-push-probe' },
    }))
    expect(port.postMessage).toHaveBeenCalledExactlyOnceWith('ready')
    await waitFor(() => expect(open).toHaveBeenCalledExactlyOnceWith({ accountId: 'account', emailId: 'mail' }))
    expect(location.hash).toBe('')
    expect(fetch).toHaveBeenCalledWith('/api/v1/rpc/instance_resolve_web_push_click', expect.objectContaining({ body: JSON.stringify({ displayId }) }))
    const send = (origin: string) => serviceWorker.dispatchEvent(Object.assign(new Event('message'), {
      origin, source: { scriptURL: origin + '/mailx-push.js' }, data: { type: 'mailx-push-click', displayId },
    }))
    send('https://example.test')
    expect(fetch).toHaveBeenCalledOnce()
    send(location.origin)
    await waitFor(() => expect(open).toHaveBeenLastCalledWith({ accountId: '', emailId: null }))
    stop()
    off()
  })

  it('ignores malformed or unrelated fragments and keeps OIDC usable if storage is blocked', async () => {
    const write = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => { throw new Error('blocked') })
    for (const path of ['/#mailx-push=invalid', '/#unrelated', '/oauth/authorize#mailx-push=' + displayId]) {
      history.replaceState(null, '', path)
      rememberPushInboxForOidc()
    }
    expect(write).not.toHaveBeenCalled()
    expect(location.hash).toBe('#mailx-push=' + displayId)
    history.replaceState(null, '', '/#mailx-push=' + displayId)
    expect(rememberPushInboxForOidc).not.toThrow()
    expect(write).toHaveBeenCalledOnce()
    expect(location.hash).toBe('')
    vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => { throw new Error('blocked') })
    const open = vi.fn()
    const off = http.createHttpClient().onNotificationOpen(open)
    history.replaceState(null, '', '/#mailx-push=inbox')
    const stop = watchPushClicks(testClient(), 'token')
    await Promise.resolve()
    stop()
    off()
    expect(open).toHaveBeenCalledExactlyOnceWith({ accountId: '', emailId: null })
  })

  it('routes cold and live count-only clicks to the inbox without a message lookup', async () => {
    const serviceWorker = new EventTarget()
    vi.stubGlobal('navigator', { serviceWorker })
    const fetch = vi.fn()
    vi.stubGlobal('fetch', fetch)
    const open = vi.fn()
    const off = http.createHttpClient().onNotificationOpen(open)
    history.replaceState(null, '', '/#mailx-push=inbox')
    const stop = watchPushClicks(testClient(), 'token')
    try {
      await Promise.resolve()
      expect(open).toHaveBeenCalledExactlyOnceWith({ accountId: '', emailId: null })
      expect(location.hash).toBe('')
      const port = { postMessage: vi.fn() }
      const send = (type: string, id?: string | null) => serviceWorker.dispatchEvent(Object.assign(new Event('message'), {
        origin: location.origin, source: { scriptURL: location.origin + '/mailx-push.js' },
        ports: [port], data: { type, displayId: id },
      }))
      send('mailx-push-inbox-probe')
      expect(port.postMessage).toHaveBeenCalledExactlyOnceWith('ready')
      send('mailx-push-click')
      send('mailx-push-click', 'invalid')
      expect(open).toHaveBeenCalledOnce()
      send('mailx-push-click', null)
      expect(open).toHaveBeenCalledTimes(2)
      expect(open).toHaveBeenLastCalledWith({ accountId: '', emailId: null })
      expect(fetch).not.toHaveBeenCalled()
    } finally {
      stop()
      off()
    }
  })
})
