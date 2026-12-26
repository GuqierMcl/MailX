import { StrictMode, useContext, useLayoutEffect, useRef } from 'react'
import { useQueryClient, type QueryClient } from '@tanstack/react-query'
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'
import App from '@/App'
import { applySessionMetadata, getActiveCsrfToken, notifyWebSessionExpired } from '@/features/web-auth/auth-api'
import { WebUserSessionContext } from '@/features/web-auth/web-instance-security-context'
import type { MailxClient } from './mailx-client'
import { mailKeys } from './query-client'
import { settingsSession } from './settings-cache'

vi.mock('@/lib/host', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/host')>()),
  transport: 'http',
}))

// Observe the clients the real gate hands to the workbench, before it starts polling.
let current: { client: MailxClient; cache: QueryClient; mount: object }
function WorkbenchProbe({ client }: { client: MailxClient }) {
  const cache = useQueryClient()
  const session = useContext(WebUserSessionContext)!
  const mount = useRef(null)
  useLayoutEffect(() => {
    current = { client, cache, mount }
  }, [client, cache])
  return <span>{session.user.id}</span>
}
vi.mock('@/features/accounts/account-avatar', () => ({ AccountIconSourceProvider: WorkbenchProbe }))

function session(id: string, csrfToken: string) {
  return { authenticated: true, user: { id, provider: 'local' }, csrfToken }
}

function success(data: unknown) {
  return Response.json({ ok: true, data })
}

async function mountWebApp() {
  const fetch = vi.fn<typeof window.fetch>(async () => success(session('first', 'original')))
  vi.stubGlobal('fetch', fetch)
  render(<StrictMode><App /></StrictMode>)
  await screen.findByText('first')
  return fetch
}

afterEach(() => {
  vi.unstubAllGlobals()
  applySessionMetadata(null)
})

it('keeps the workbench on token rotation and isolates delayed work when the identity changes', async () => {
  const fetch = await mountWebApp()
  const first = current
  const key = mailKeys.tree()
  first.cache.setQueryData(key, 'first tree')
  const epoch = settingsSession(first.cache)

  fetch.mockResolvedValueOnce(success(session('first', 'rotated')))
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
  fetch.mockResolvedValueOnce(success(session('second', 'next')))
  fireEvent(document, new Event('visibilitychange'))
  await screen.findByText('second')
  expect(current.mount).not.toBe(first.mount)
  expect(first.cache.getQueryData(key)).toBeUndefined()
  expect(settingsSession(first.cache)).not.toBe(epoch)
  first.cache.setQueryData(key, 'late first tree')
  expect(current.cache.getQueryData(key)).toBeUndefined()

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

it('discards state immediately on expiry and keeps the previous client revoked through a later login', async () => {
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
  act(() => {
    notifyWebSessionExpired()
    expect(signal?.aborted).toBe(true)
    expect(close).toHaveBeenCalledOnce()
    expect(first.cache.getQueryData(mailKeys.tree())).toBeUndefined()
  })
  unsubscribe()
  const login = await screen.findByRole('button', { name: '使用本地账号登录' })
  fireEvent.change(screen.getByPlaceholderText(/邮箱/), { target: { value: 'second@example.test' } })
  fireEvent.change(screen.getByPlaceholderText(/密码/), { target: { value: 'test' } })
  fetch.mockResolvedValueOnce(success(session('second', 'next')))
  fireEvent.click(login)
  await screen.findByText('second')
  expect(current.cache).not.toBe(first.cache)
  fetch.mockClear()
  resolveRead(success([{ id: 'old account' }]))
  await expect(read).rejects.toMatchObject({ name: 'AbortError' })
  await expect(first.client.listAccounts()).rejects.toMatchObject({ name: 'AbortError' })
  expect(fetch).not.toHaveBeenCalled()
  fetch.mockResolvedValueOnce(success([]))
  await expect(current.client.listAccounts()).resolves.toEqual([])
})
