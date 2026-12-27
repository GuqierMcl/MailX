import { StrictMode, useContext, useLayoutEffect, useRef } from 'react'
import { useQueryClient, type QueryClient } from '@tanstack/react-query'
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'
import App from '@/App'
import { getCachedBodyHeight, rememberBodyHeight } from '@/features/mail/body-height'
import { loadExpanded, saveExpanded } from '@/features/mail/folder-tree'
import { giveUpPreview, isGivenUp } from '@/features/mail/preview-gave-up'
import { readLastVisit, writeLastVisit } from '@/features/now/visit'
import { readSnoozed, snoozeModule } from '@/features/now/modules/snooze'
import { applySessionMetadata, getActiveCsrfToken, notifyWebSessionExpired } from '@/features/web-auth/auth-api'
import { WebSessionContext } from '@/features/web-auth/web-instance-security-context'
import { cacheAppearance, cachedAppearance, DEFAULT_APPEARANCE } from './appearance'
import type { MailxClient } from './mailx-client'
import { mailKeys } from './query-client'
import { settingsSession } from './settings-cache'

vi.mock('@/lib/host', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/host')>()),
  transport: 'http',
}))

// Observe the clients the real gate hands to the workbench after startup.
let current: { client: MailxClient; cache: QueryClient; mount: object }
function WorkbenchProbe({ client }: { client: MailxClient }) {
  const cache = useQueryClient()
  const session = useContext(WebSessionContext)!
  const mount = useRef(null)
  useLayoutEffect(() => {
    current = { client, cache, mount }
    return client.onResync(() => undefined)
  }, [client, cache])
  return <span>{session.instanceId}</span>
}
vi.mock('@/features/accounts/account-avatar', () => ({ AccountIconSourceProvider: WorkbenchProbe }))

const firstInstance = '11223344-5566-4788-9900-aabbccddeeff'
const secondInstance = '22334455-6677-4899-aabb-ccddeeff0011'
const owner = { email: 'owner@example.org', displayName: 'Owner', totpEnabled: false }

function session(instanceId: string, csrfToken: string) {
  return { authenticated: true, owner, instanceId, loginMethod: 'local', csrfToken }
}

function success(data: unknown) {
  return Response.json({ ok: true, data })
}

function unavailable(code = 'coreNotReady', status = 503) {
  return Response.json({ ok: false, error: { code, field: null, message: '' } }, { status })
}

const startupFailure = {
  state: 'failed', revision: 1, canRetry: true,
  error: { code: 'storageUnavailable', field: null, message: 'private details' },
}

async function mountWebApp() {
  localStorage.setItem('mailx.language', JSON.stringify({ language: 'zh-CN', effectiveLocale: 'zh-CN' }))
  const fetch = vi.fn<typeof window.fetch>(async (url) => {
    if (url === '/api/v1/startup') return success({ state: 'ready', revision: 1 })
    if (url === '/api/v1/accounts') return success([])
    return success(session(firstInstance, 'original'))
  })
  vi.stubGlobal('fetch', fetch)
  // Flush StartupGate's subscription effect before simulating a restart.
  await act(async () => {
    render(<StrictMode><App /></StrictMode>)
  })
  await screen.findByText(firstInstance)
  return fetch
}

async function interruptWorkbench(fetch: Awaited<ReturnType<typeof mountWebApp>>) {
  fetch.mockResolvedValueOnce(unavailable()).mockResolvedValueOnce(success(startupFailure))
  await act(async () => { await expect(current.client.listAccounts()).rejects.toThrow() })
  expect(await screen.findByRole('button', { name: '重试初始化' })).toBeVisible()
  expect(screen.getByText(firstInstance).closest('[inert]')).toBeInTheDocument()
}

afterEach(() => {
  vi.unstubAllGlobals()
  applySessionMetadata(null)
  window.history.replaceState(null, '', '/')
})

it('waits for protected startup, retries once with CSRF and primes mail only after ready', async () => {
  const fetch = vi.fn<typeof window.fetch>()
    .mockResolvedValueOnce(success(session(firstInstance, 'current')))
    .mockResolvedValueOnce(success({
      state: 'failed', revision: 2, canRetry: true,
      error: { code: 'storageUnavailable', field: null, message: 'private details' },
    }))
  const connected = vi.fn()
  vi.stubGlobal('EventSource', class extends EventTarget {
    constructor() { super(); connected() }
    close() {}
  })
  vi.stubGlobal('fetch', fetch)
  render(<App />)
  expect(await screen.findByRole('alert')).toHaveTextContent('无法读写邮件数据')
  expect(screen.getByRole('alert')).toHaveTextContent('若更改了数据目录配置，请重启服务器')
  expect(screen.queryByText(/private details/)).toBeNull()
  expect(screen.getByRole('button', { name: '退出登录' })).toBeEnabled()
  expect(fetch.mock.calls.map(([url]) => url)).toEqual(['/api/v1/auth/session', '/api/v1/startup'])
  expect(connected).not.toHaveBeenCalled()

  fetch.mockResolvedValueOnce(success({ state: 'initializing', revision: 3 }))
    .mockResolvedValueOnce(success({ state: 'ready', revision: 4 }))
    .mockResolvedValueOnce(success([]))
  const retry = screen.getByRole('button', { name: '重试初始化' })
  fireEvent.click(retry)
  fireEvent.click(retry)
  expect(await screen.findByText('正在准备邮箱工作台…')).toBeVisible()
  expect(screen.getByRole('button', { name: '退出登录' })).toBeEnabled()
  expect(connected).not.toHaveBeenCalled()
  const [, init] = fetch.mock.calls[2]
  expect(init).toMatchObject({ method: 'POST', body: '{}', credentials: 'same-origin' })
  expect(new Headers(init?.headers).get('X-CSRF-Token')).toBe('current')
  expect(await screen.findByText(firstInstance)).toBeVisible()
  expect(fetch.mock.calls.slice(2).map(([url]) => url)).toEqual([
    '/api/v1/startup/retry', '/api/v1/startup', '/api/v1/accounts',
  ])
})

it('returns to startup when the server restarts during the first mailbox read', async () => {
  const fetch = vi.fn<typeof window.fetch>()
    .mockResolvedValueOnce(success(session(firstInstance, 'current')))
    .mockResolvedValueOnce(success({ state: 'ready', revision: 8 }))
    .mockResolvedValueOnce(unavailable())
    .mockResolvedValueOnce(success({
      state: 'failed', revision: 1, canRetry: true,
      error: { code: 'internal', field: null, message: '' },
    }))
  vi.stubGlobal('fetch', fetch)
  render(<App />)
  expect(await screen.findByRole('alert')).toHaveTextContent('内部错误')
  expect(screen.queryByText(firstInstance)).toBeNull()
  expect(fetch.mock.calls.map(([url]) => url)).toEqual([
    '/api/v1/auth/session', '/api/v1/startup', '/api/v1/accounts', '/api/v1/startup',
  ])
  fetch.mockResolvedValueOnce(success({ state: 'ready', revision: 2 })).mockResolvedValueOnce(success([]))
  fireEvent.click(screen.getByRole('button', { name: '重试初始化' }))
  expect(await screen.findByText(firstInstance)).toBeVisible()
  expect(fetch.mock.calls.slice(4).map(([url]) => url)).toEqual(['/api/v1/startup/retry', '/api/v1/accounts'])
})

it('covers the mounted workspace on stream loss and resyncs it once after a retry', async () => {
  const streams: EventTarget[] = []
  vi.stubGlobal('EventSource', class extends EventTarget {
    static CLOSED = 2
    readyState = 2
    constructor() { super(); streams.push(this) }
    close() {}
  })
  const fetch = await mountWebApp()
  const first = current
  const resync = vi.fn()
  const unlisten = first.client.onResync(resync)
  const epoch = settingsSession(first.cache)
  first.cache.setQueryData(mailKeys.tree(), 'previous process')
  fetch.mockClear().mockResolvedValueOnce(success(startupFailure))
  const stream = streams.at(-1)!
  stream.dispatchEvent(new Event('open'))
  stream.dispatchEvent(new Event('error'))
  expect(await screen.findByRole('alert')).toHaveTextContent('无法读写邮件数据')
  expect(screen.getByText(firstInstance).closest('[inert]')).toHaveAttribute('aria-hidden', 'true')
  expect(screen.getByRole('button', { name: '退出登录' })).toBeEnabled()
  expect(fetch.mock.calls.map(([url]) => url)).toEqual(['/api/v1/startup'])
  expect(first.cache.getQueryData(mailKeys.tree())).toBe('previous process')
  expect(settingsSession(first.cache)).toBe(epoch)
  expect(resync).not.toHaveBeenCalled()

  fetch.mockResolvedValueOnce(success({ state: 'ready', revision: 2 }))
  fireEvent.click(screen.getByRole('button', { name: '重试初始化' }))
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  expect(screen.getByText(firstInstance).closest('[inert]')).toBeNull()
  expect(current.mount).toBe(first.mount)
  expect(current.cache).toBe(first.cache)
  expect(fetch.mock.calls.slice(1).map(([url]) => url)).toEqual(['/api/v1/startup/retry'])
  expect(new Headers(fetch.mock.calls[1][1]?.headers).get('X-CSRF-Token')).toBe('original')
  const resumed = streams.at(-1)!
  expect(resumed).not.toBe(stream)
  resumed.dispatchEvent(new Event('open'))
  resumed.dispatchEvent(new MessageEvent('ready', { data: JSON.stringify({ reconnected: true }) }))
  expect(resync).toHaveBeenCalledOnce()
  unlisten()
})

it('shares one protected startup check across concurrent coreNotReady responses', async () => {
  const fetch = await mountWebApp()
  let finish!: (response: Response) => void
  const pending = new Promise<Response>((resolve) => { finish = resolve })
  fetch.mockClear().mockImplementation(async (url) => url === '/api/v1/startup' ? pending : unavailable())
  const results = await Promise.allSettled([
    current.client.listAccounts(), current.client.getSettings(), current.client.saveAttachment('id', 'file'),
  ])
  for (const result of results) {
    expect(result).toMatchObject({ status: 'rejected', reason: { failure: { code: 'coreNotReady' } } })
  }
  expect(fetch.mock.calls.filter(([url]) => url === '/api/v1/startup')).toHaveLength(1)
  expect(screen.getByText(firstInstance)).toBeVisible()
  await act(async () => finish(success(startupFailure)))
  expect(await screen.findByRole('button', { name: '重试初始化' })).toBeVisible()
  expect(screen.getByText(firstInstance).closest('[inert]')).toBeInTheDocument()
})

it('keeps the mounted workspace for ordinary failures and unconfirmed interruptions', async () => {
  const fetch = await mountWebApp()
  const first = current
  fetch.mockClear().mockResolvedValueOnce(unavailable('internal'))
    .mockResolvedValueOnce(unavailable('coreNotReady', 400))
    .mockRejectedValueOnce(new Error('offline'))
  for (let index = 0; index < 3; index++) await expect(first.client.listAccounts()).rejects.toThrow()
  expect(fetch.mock.calls.map(([url]) => url)).toEqual(Array(3).fill('/api/v1/accounts'))

  for (const response of [
    success({ state: 'ready', revision: 2 }),
    unavailable('internal'),
    new Response('proxy error', { status: 502 }),
    success({ ...startupFailure, canRetry: false, error: { code: 'coreNotReady' } }),
  ]) {
    fetch.mockClear().mockResolvedValueOnce(unavailable()).mockResolvedValueOnce(response)
    await act(async () => { await expect(first.client.listAccounts()).rejects.toThrow() })
    expect(fetch.mock.calls.map(([url]) => url)).toEqual(['/api/v1/accounts', '/api/v1/startup'])
    expect(screen.getByText(firstInstance)).toBeVisible()
    expect(current.mount).toBe(first.mount)
  }
})

it('checks startup before OAuth consent and resumes at the original URL after a restart', async () => {
  window.history.replaceState(null, '', '/oauth/authorize?client_id=example&state=original')
  let restarted = false
  const fetch = vi.fn<typeof window.fetch>(async (url) => {
    if (url === '/api/v1/auth/session') return success(session(firstInstance, 'current'))
    if (url === '/api/v1/startup') {
      return success(restarted ? { state: 'ready', revision: 1 } : {
        state: 'failed', revision: 7, canRetry: false,
        error: { code: 'secretStoreUnavailable', field: null, message: 'private details' },
      })
    }
    return Response.json({ ok: false, error: { code: 'validation' } }, { status: 400 })
  })
  vi.stubGlobal('fetch', fetch)
  // Install the failure screen's focus listener before simulating a restart.
  await act(async () => { render(<App />) })
  expect(await screen.findByRole('alert')).toHaveTextContent('无法访问凭据库')
  expect(screen.getByRole('alert')).toHaveTextContent('若更改了密钥配置，请重启服务器')
  expect(screen.queryByRole('button', { name: '重试初始化' })).toBeNull()
  expect(fetch.mock.calls.map(([url]) => url)).toEqual(['/api/v1/auth/session', '/api/v1/startup'])
  restarted = true
  fireEvent.focus(window)
  const requests = () => fetch.mock.calls.map(([url]) => url)
  await waitFor(() => expect(requests()).toContain(
    '/api/v1/mcp/oauth/authorize-context?client_id=example&state=original',
  ))
  expect(requests().filter(url => url === '/api/v1/startup')).toHaveLength(2)
  expect(requests()).not.toContain('/api/v1/accounts')
  expect(requests()).not.toContain('/api/v1/startup/retry')
})

it('isolates browser caches when the same owner replaces an instance at the same origin', async () => {
  const fetch = await mountWebApp()
  const previous = current.client
  const noon = new Date(2026, 10, 14, 12)
  saveExpanded(new Set(['folder']))
  rememberBodyHeight(previous, 'message', 310)
  giveUpPreview('message')
  writeLastVisit(noon)
  snoozeModule('drafts', 'message', noon)
  cacheAppearance({ ...DEFAULT_APPEARANCE, theme: 'dark' })

  fetch.mockResolvedValueOnce(success(session(secondInstance, 'replacement')))
  fireEvent.focus(window)
  await screen.findByText(secondInstance)
  expect(loadExpanded().size).toBe(0)
  expect(getCachedBodyHeight(current.client, 'message')).toBeNull()
  expect(isGivenUp('message')).toBe(false)
  expect(readLastVisit(noon)).toBe(new Date(2026, 10, 14).toISOString())
  expect(readSnoozed(noon)).toEqual({})
  expect(cachedAppearance().theme).toBe(DEFAULT_APPEARANCE.theme)
  rememberBodyHeight(previous, 'message', 400)
  expect(getCachedBodyHeight({}, 'message')).toBeNull()

  fireEvent.focus(window)
  await screen.findByText(firstInstance)
  expect(loadExpanded()).toEqual(new Set(['folder']))
  expect(getCachedBodyHeight(current.client, 'message')).toBe(400)
  expect(readLastVisit(noon)).toBe(noon.toISOString())
  expect(readSnoozed(noon).drafts.signature).toBe('message')
  expect(cachedAppearance().theme).toBe('dark')
})

it('keeps the workbench on token rotation and isolates delayed work after instance replacement', async () => {
  const fetch = await mountWebApp()
  const first = current
  const key = mailKeys.tree()
  first.cache.setQueryData(key, 'first tree')
  const epoch = settingsSession(first.cache)

  fetch.mockResolvedValueOnce(success(session(firstInstance, 'rotated')))
  fireEvent.focus(window)
  await waitFor(() => expect(getActiveCsrfToken()).toBe('rotated'))
  // StrictMode can replay the layout effect without remounting the workbench.
  expect(current.mount).toBe(first.mount)
  expect(current.client).toBe(first.client)
  expect(current.cache).toBe(first.cache)
  expect(current.cache.getQueryData(key)).toBe('first tree')
  fetch.mockResolvedValueOnce(success(null))
  await first.client.setInlineComposer('draft')
  expect(new Headers(fetch.mock.calls.at(-1)![1]?.headers).get('X-CSRF-Token')).toBe('rotated')

  const upload = first.client.addAttachments('draft', 1)
  const picker = document.querySelector<HTMLInputElement>('input[type=file]')!
  await interruptWorkbench(fetch)
  fetch.mockImplementation(async (url) => {
    if (url === '/api/v1/auth/session') return success(session(secondInstance, 'next'))
    if (url === '/api/v1/startup') return success({ state: 'ready', revision: 2 })
    return success([])
  })
  fireEvent(document, new Event('visibilitychange'))
  await screen.findByText(secondInstance)
  expect(screen.queryByText(firstInstance)).toBeNull()
  expect(screen.queryByRole('dialog')).toBeNull()
  expect(current.mount).not.toBe(first.mount)
  expect(first.cache.getQueryData(key)).toBeUndefined()
  expect(settingsSession(first.cache)).not.toBe(epoch)
  first.cache.setQueryData(key, 'late first tree')
  expect(current.cache.getQueryData(key)).toEqual({ accounts: [], folders: [] })

  fetch.mockClear()
  fireEvent.change(picker, { target: { files: [new File(['data'], 'file.txt')] } })
  await expect(upload).rejects.toMatchObject({ name: 'AbortError' })
  await expect(first.client.setInlineComposer(null)).rejects.toMatchObject({ name: 'AbortError' })
  await expect(first.client.saveAttachmentArchive('email', ['file'])).rejects.toMatchObject({ name: 'AbortError' })
  expect(fetch).not.toHaveBeenCalled()
  fetch.mockResolvedValueOnce(success(null))
  await current.client.setInlineComposer('second draft')
  expect(new Headers(fetch.mock.calls[0][1]?.headers).get('X-CSRF-Token')).toBe('next')
})

it('discards the interrupted workbench on logout and revokes the previous client', async () => {
  const fetch = await mountWebApp()
  const first = current
  first.cache.setQueryData(mailKeys.tree(), 'first tree')
  await interruptWorkbench(fetch)
  fetch.mockResolvedValueOnce(success(null)).mockResolvedValueOnce(success({ authenticated: false, owner: null, instanceId: null, loginMethod: null }))
  fireEvent.click(screen.getByRole('button', { name: '退出登录' }))
  await screen.findByRole('button', { name: '使用本地账号登录' })
  expect(screen.queryByText(firstInstance)).toBeNull()
  expect(screen.queryByRole('dialog')).toBeNull()
  expect(first.cache.getQueryData(mailKeys.tree())).toBeUndefined()
  await expect(first.client.listAccounts()).rejects.toMatchObject({ name: 'AbortError' })
})

it('discards interrupted state on expiry and keeps the previous client revoked when the same owner signs in again', async () => {
  const close = vi.fn()
  vi.stubGlobal('EventSource', class extends EventTarget { close = close })
  const fetch = await mountWebApp()
  const first = current
  const unsubscribe = first.client.onResync(vi.fn())
  close.mockClear()
  first.cache.setQueryData(mailKeys.tree(), 'first tree')
  let resolveRead!: (response: Response) => void
  fetch.mockReturnValueOnce(new Promise((resolve) => { resolveRead = resolve }))
  const read = first.client.listAccounts()
  const signal = fetch.mock.calls.at(-1)![1]?.signal
  await interruptWorkbench(fetch)
  act(() => {
    notifyWebSessionExpired()
    expect(signal?.aborted).toBe(true)
    expect(close).toHaveBeenCalledOnce()
    expect(first.cache.getQueryData(mailKeys.tree())).toBeUndefined()
  })
  unsubscribe()
  const login = await screen.findByRole('button', { name: '使用本地账号登录' })
  expect(screen.queryByText(firstInstance)).toBeNull()
  expect(screen.queryByRole('dialog')).toBeNull()
  fireEvent.change(screen.getByPlaceholderText(/邮箱/), { target: { value: owner.email } })
  fireEvent.change(screen.getByPlaceholderText(/密码/), { target: { value: 'test' } })
  fetch.mockResolvedValueOnce(success(session(firstInstance, 'next')))
  fireEvent.click(login)
  await screen.findByText(firstInstance)
  expect(current.cache).not.toBe(first.cache)
  fetch.mockClear()
  resolveRead(success([{ id: 'old account' }]))
  await expect(read).rejects.toMatchObject({ name: 'AbortError' })
  await expect(first.client.listAccounts()).rejects.toMatchObject({ name: 'AbortError' })
  expect(fetch).not.toHaveBeenCalled()
  fetch.mockResolvedValueOnce(success([]))
  await expect(current.client.listAccounts()).resolves.toEqual([])
})
