import { afterEach, expect, it, vi } from 'vitest'
import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import { testClient } from '@/features/accounts/test-fixtures'
import userEvent from '@testing-library/user-event'
import { SettingsDialog } from '@/features/settings/settings-dialog'
import { applyLanguage } from '@/i18n/locale'
import { WebSessionContext, type WebSession } from './web-instance-security-context'
import { WebLoginAlerts } from './login-alerts'
import { LoginHistoryDialog } from './login-history'
import { HistoryAlertProvider } from './web-auth-gate'

const session: WebSession = {
  owner: { email: 'owner@example.test', displayName: 'Owner', totpEnabled: false },
  instanceId: 'test', sessionGeneration: 1, loginMethod: 'local',
  updateSession: vi.fn(), notifyOtherTabs: vi.fn(), onLoggedOut: vi.fn(),
}
const alert = { id: '10', claimId: 'lease', at: 2000, loginIp: '192.0.2.5', browser: 'Firefox', loginMethod: 'local', count: 3 }
function response(data: object) { return Response.json({ ok: true, data }) }

afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

it('waits for visibility, renders a combined alert before ack and opens the matching login', async () => {
  await applyLanguage('zh-CN')
  const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true)
  let visibleAtAck = false
  const fetch = vi.fn().mockImplementation(async (url: string) => {
    if (url.endsWith('/ack')) {
      visibleAtAck = !!screen.queryByText(/3 次新登录/)
      return response({ acknowledged: true })
    }
    if (url.includes('/login-history')) return response({ events: [{ ...alert, reason: 'local_login', kind: 'success', count: 1 }] })
    return response({ alert: visibleAtAck ? null : alert })
  })
  vi.stubGlobal('fetch', fetch)
  render(<WebSessionContext.Provider value={session}><WebLoginAlerts client={testClient()} /></WebSessionContext.Provider>)
  await act(async () => { window.dispatchEvent(new Event('focus')) })
  expect(fetch).not.toHaveBeenCalled()
  hidden.mockReturnValue(false)
  fireEvent(document, new Event('visibilitychange'))
  await waitFor(() => expect(visibleAtAck).toBe(true))
  expect(JSON.parse(fetch.mock.calls[1][1].body)).toEqual({ claimId: 'lease' })
  fireEvent.click(screen.getByText('查看登录记录'))
  expect(await screen.findByRole('dialog')).toBeVisible()
  expect((await screen.findByText(/192.0.2.5/)).closest('[aria-current]')).toBeTruthy()
})

it('shows a new sign-in below the open history list and reviews it in the same dialog', async () => {
  await applyLanguage('zh-CN')
  const client = testClient()
  let claimed = false
  const fetch = vi.fn().mockImplementation(async (url: string) => {
    if (url.endsWith('/ack')) return response({ acknowledged: true })
    if (url.endsWith('/claim')) {
      if (claimed) return response({ alert: null })
      claimed = true
      return response({ alert })
    }
    const entry = { ...alert, firstAt: alert.at, reason: 'local_login', kind: 'success', count: 1 }
    return response({ events: url.includes('kind=success') ? [entry] : [], nextCursor: null })
  })
  vi.stubGlobal('fetch', fetch)
  render(<WebSessionContext.Provider value={session}><HistoryAlertProvider>
    <WebLoginAlerts client={client} />
    <LoginHistoryDialog close={vi.fn()} />
  </HistoryAlertProvider></WebSessionContext.Provider>)
  const dialog = await screen.findByRole('dialog')
  const review = await within(dialog).findByRole('button', { name: '查看登录记录' })
  expect(screen.getByRole('region')).not.toContainElement(review)
  fireEvent.click(review)
  expect((await within(dialog).findByText('192.0.2.5')).closest('[aria-current]')).toBeTruthy()
  expect(screen.getAllByRole('dialog')).toHaveLength(1)
  expect(screen.getByLabelText('事件类型')).toHaveValue('success')
  expect(screen.queryByText('关闭登录提醒')).toBeNull()
})

it('recovers when a claim finishes in a hidden tab and drops the old banner on rotation', async () => {
  const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(false)
  let resolve!: (response: Response) => void
  const fetch = vi.fn().mockImplementationOnce(() => new Promise<Response>(done => { resolve = done }))
    .mockResolvedValueOnce(response({ alert }))
    .mockImplementation(async () => response({ alert: null }))
  vi.stubGlobal('fetch', fetch)
  const client = testClient()
  const ui = (sessionGeneration: number) => <WebSessionContext.Provider value={{ ...session, sessionGeneration }}>
    <WebLoginAlerts client={client} />
  </WebSessionContext.Provider>
  const view = render(ui(1))
  await waitFor(() => expect(fetch).toHaveBeenCalledTimes(1))
  hidden.mockReturnValue(true)
  await act(async () => { resolve(response({ alert })) })
  expect(fetch).toHaveBeenCalledTimes(1)
  hidden.mockReturnValue(false)
  fireEvent(window, new Event('online'))
  expect(await screen.findByText(/192.0.2.5/)).toBeVisible()
  view.rerender(ui(2))
  expect(screen.queryByText(/192.0.2.5/)).toBeNull()
})

it('discards a delayed claim after another tab could have reclaimed it', async () => {
  vi.useFakeTimers()
  let resolve!: (response: Response) => void
  const fetch = vi.fn().mockImplementationOnce(() => new Promise<Response>(done => { resolve = done }))
    .mockImplementation(async () => response({ alert: null }))
  vi.stubGlobal('fetch', fetch)
  await act(async () => {
    render(<WebSessionContext.Provider value={session}><WebLoginAlerts client={testClient()} /></WebSessionContext.Provider>)
  })
  await act(async () => vi.advanceTimersByTimeAsync(21_000))
  expect(fetch.mock.calls[0][1].signal.aborted).toBe(true)
  await act(async () => { resolve(response({ alert })) })
  await act(async () => vi.advanceTimersByTimeAsync(1))
  expect(screen.queryByText(/192.0.2.5/)).toBeNull()
  expect(fetch.mock.calls[1][0]).toMatch(/claim$/)
})

it('retries a timed-out acknowledgement with the original claim ID', async () => {
  vi.useFakeTimers()
  const fetch = vi.fn().mockResolvedValueOnce(response({ alert }))
    .mockImplementationOnce((_url, init) => new Promise((_resolve, reject) => {
      init.signal.addEventListener('abort', () => reject(new Error('timeout')))
    })).mockResolvedValueOnce(response({ acknowledged: true }))
    .mockImplementation(async () => response({ alert: null }))
  vi.stubGlobal('fetch', fetch)
  await act(async () => {
    render(<WebSessionContext.Provider value={session}><WebLoginAlerts client={testClient()} /></WebSessionContext.Provider>)
  })
  await act(async () => vi.advanceTimersByTimeAsync(12_001))
  expect(fetch.mock.calls[2][0]).toMatch(/ack$/)
  expect(JSON.parse(fetch.mock.calls[2][1].body)).toEqual({ claimId: 'lease' })
})

it('continues trying the local server when the browser reports no internet connection', async () => {
  vi.spyOn(navigator, 'onLine', 'get').mockReturnValue(false)
  const fetch = vi.fn().mockResolvedValueOnce(response({ alert })).mockResolvedValueOnce(response({ acknowledged: true }))
    .mockImplementation(async () => response({ alert: null }))
  vi.stubGlobal('fetch', fetch)
  render(<WebSessionContext.Provider value={session}><WebLoginAlerts client={testClient()} /></WebSessionContext.Provider>)
  expect(await screen.findByText(/192.0.2.5/)).toBeVisible()
  await waitFor(() => {
    expect(fetch.mock.calls[1]?.[0]).toMatch(/ack$/)
  })
})

it('waits for an unrelated dialog to close before claiming and keeps session events active', async () => {
  const fetch = vi.fn().mockResolvedValueOnce(response({ alert })).mockResolvedValueOnce(response({ acknowledged: true }))
    .mockImplementation(async () => response({ alert: null }))
  vi.stubGlobal('fetch', fetch)
  const client = testClient()
  const changed = vi.fn()
  window.addEventListener('mailx:web-sessions-changed', changed)
  const ui = (open: boolean) => <WebSessionContext.Provider value={session}>
    <WebLoginAlerts client={client} />
    {open && <div role="alertdialog" data-open=""><input aria-label="draft" /></div>}
  </WebSessionContext.Provider>
  const view = render(ui(true))
  const input = screen.getByLabelText('draft')
  input.focus()
  try {
    await act(async () => { window.dispatchEvent(new Event('focus')); client.onResync.mock.calls[0][0]() })
    expect(changed).toHaveBeenCalledOnce()
    expect(fetch).not.toHaveBeenCalled()
    expect(input).toHaveFocus()
    view.rerender(ui(false))
    expect(await screen.findByText(/192.0.2.5/)).toBeVisible()
    expect(client.onResync).toHaveBeenCalledOnce()
    await waitFor(() => {
      expect(fetch.mock.calls[1]?.[0]).toMatch(/ack$/)
      expect(fetch.mock.calls[2]?.[0]).toMatch(/claim$/)
    })
    view.rerender(ui(true))
    await waitFor(() => expect(screen.queryByText(/192.0.2.5/)).toBeNull())
    view.rerender(ui(false))
    expect(await screen.findByText(/192.0.2.5/)).toBeVisible()
    await waitFor(() => {
      expect(fetch.mock.calls[3]?.[0]).toMatch(/claim$/)
    })
    expect(fetch.mock.calls.filter(([url]) => url.endsWith('/ack'))).toHaveLength(1)
  } finally {
    window.removeEventListener('mailx:web-sessions-changed', changed)
  }
})

it('does not acknowledge a claim that resolves after an inaccessible dialog opens', async () => {
  let finish!: (value: Response) => void
  const fetch = vi.fn().mockImplementationOnce(() => new Promise<Response>(resolve => { finish = resolve }))
    .mockResolvedValueOnce(response({ alert: { ...alert, claimId: 'new' } }))
    .mockImplementation(async () => response({ alert: null }))
  vi.stubGlobal('fetch', fetch)
  const client = testClient()
  const ui = (open: boolean) => <WebSessionContext.Provider value={session}>
    <WebLoginAlerts client={client} />
    {open && <div role="dialog" aria-modal="true">Sensitive input</div>}
  </WebSessionContext.Provider>
  const view = render(ui(false))
  await waitFor(() => expect(fetch).toHaveBeenCalledOnce())
  view.rerender(ui(true))
  await act(async () => finish(response({ alert })))
  expect(screen.queryByText(/192.0.2.5/)).toBeNull()
  expect(fetch).toHaveBeenCalledOnce()
  view.rerender(ui(false))
  expect(await screen.findByText(/192.0.2.5/)).toBeVisible()
  await waitFor(() => {
    expect(fetch.mock.calls[2]?.[0]).toMatch(/ack$/)
    expect(JSON.parse(fetch.mock.calls[2][1].body)).toEqual({ claimId: 'new' })
  })
})

function renderSettingsAlerts(section: 'webAccount' | 'general' = 'webAccount') {
  const client = testClient()
  let next: typeof alert | null = null
  let offline = false
  const fetch = vi.fn(async (url: string) => {
    if (url.endsWith('/claim')) {
      const result = next
      next = null
      return response({ alert: result })
    }
    if (url.endsWith('/ack')) return response({ acknowledged: true })
    if (url.endsWith('/sessions')) return response({ serverTime: 1000, sessions: [
      { id: 'a', current: true, browser: 'Safari', os: 'macOS', loginAt: 950, lastSeenAt: 980, expiresAt: 9999 },
    ] })
    if (offline) throw new Error('offline')
    const entry = { ...alert, firstAt: alert.at, reason: 'local_login', kind: 'success', count: 1 }
    return response({ events: [entry], nextCursor: null, lastLoginAt: alert.at, failedLastWeek: url.includes('kind=success') ? 3 : 0 })
  })
  vi.stubGlobal('fetch', fetch)
  const ui = (open: boolean) => <WebSessionContext.Provider value={session}>
    <HistoryAlertProvider>
      <WebLoginAlerts client={client} />
      {open && <SettingsDialog client={client} target={{ section }} onClose={vi.fn()} />}
    </HistoryAlertProvider>
  </WebSessionContext.Provider>
  const view = render(ui(true))
  return {
    fetch,
    goOffline: () => { offline = true },
    close: () => view.rerender(ui(false)),
    notify: async () => {
      next = alert
      await act(async () => { client.onResync.mock.calls[0][0]() })
    },
  }
}

it('keeps a settings alert reachable by keyboard without stealing focus, then opens nested history', async () => {
  await applyLanguage('zh-CN')
  const { notify, fetch } = renderSettingsAlerts()
  const settings = await screen.findByRole('dialog', { name: '设置' })
  await within(settings).findByText('Safari · macOS')
  const input = within(settings).getByRole('combobox', { name: '搜索设置' })
  input.focus()
  await notify()
  const review = await within(settings).findByRole('button', { name: '查看记录' })
  expect(input).toHaveFocus()
  expect(settings.querySelector('main > header')!).toAppearBefore(review)
  expect(review).toAppearBefore(within(settings).getByText('Safari · macOS'))
  await waitFor(() => {
    expect(fetch.mock.calls.filter(([url]) => url.endsWith('/ack'))).toHaveLength(1)
  })
  const user = userEvent.setup()
  review.focus()
  await user.tab()
  expect(within(settings).getByRole('button', { name: '关闭登录提醒' })).toHaveFocus()
  await user.tab({ shift: true })
  await user.keyboard('{Enter}')
  const history = await screen.findByRole('dialog', { name: '登录记录' })
  expect(history).toHaveAttribute('data-nested')
  expect((await within(history).findByText('192.0.2.5')).closest('li')).toHaveAttribute('aria-current', 'true')
  expect(within(history).getByLabelText('事件类型')).toHaveValue('success')
  await user.keyboard('{Escape}')
  await waitFor(() => expect(history).not.toBeInTheDocument())
  expect(screen.getByRole('dialog', { name: '设置' })).toBeVisible()
  expect(screen.queryByText('查看记录')).toBeNull()
})

it('retains the summary from an alert review if the account refresh fails on close', async () => {
  await applyLanguage('zh-CN')
  const { notify, goOffline } = renderSettingsAlerts()
  const settings = await screen.findByRole('dialog', { name: '设置' })
  await within(settings).findByText('近 7 天无登录失败')
  await notify()
  fireEvent.click(await within(settings).findByRole('button', { name: '查看记录' }))
  const history = await screen.findByRole('dialog', { name: '登录记录' })
  await within(history).findByText('192.0.2.5')
  goOffline()
  fireEvent.keyDown(history, { key: 'Escape' })
  expect(await within(settings).findByRole('button', { name: '重试' })).toBeVisible()
  expect(within(settings).getByText('近 7 天登录失败 3 次')).toBeVisible()
})

it('opens an alert review from other settings sections without switching to the account page', async () => {
  await applyLanguage('zh-CN')
  const { notify } = renderSettingsAlerts('general')
  const settings = await screen.findByRole('dialog', { name: '设置' })
  await within(settings).findByRole('heading', { name: '通用' })
  await notify()
  fireEvent.click(await within(settings).findByRole('button', { name: '查看记录' }))
  const history = await screen.findByRole('dialog', { name: '登录记录' })
  expect((await within(history).findByText('192.0.2.5')).closest('li')).toHaveAttribute('aria-current', 'true')
  fireEvent.keyDown(history, { key: 'Escape' })
  expect(await within(settings).findByRole('heading', { name: '通用' })).toBeVisible()
})

it('defers claiming during password entry, then moves an undismissed alert back to the workbench', async () => {
  await applyLanguage('zh-CN')
  const { notify, fetch, close } = renderSettingsAlerts()
  const settings = await screen.findByRole('dialog', { name: '设置' })
  fireEvent.click(await within(settings).findByRole('button', { name: '修改本地密码' }))
  const form = await screen.findByRole('dialog', { name: '修改本地密码' })
  const password = within(form).getByPlaceholderText('当前本地密码')
  password.focus()
  fireEvent.change(password, { target: { value: 'example' } })
  const before = fetch.mock.calls.filter(([url]) => url.endsWith('/claim')).length
  await notify()
  expect(password).toHaveFocus()
  expect(password).toHaveValue('example')
  expect(fetch.mock.calls.filter(([url]) => url.endsWith('/claim'))).toHaveLength(before)
  expect(fetch.mock.calls.some(([url]) => url.endsWith('/ack'))).toBe(false)
  expect(screen.queryByText(/3 次新登录/)).toBeNull()
  fireEvent.keyDown(form, { key: 'Escape' })
  expect(await within(settings).findByRole('button', { name: '查看记录' })).toBeVisible()
  await waitFor(() => {
    const ackIndex = fetch.mock.calls.findIndex(([url]) => url.endsWith('/ack'))
    expect(ackIndex).toBeGreaterThanOrEqual(0)
    expect(fetch.mock.calls.slice(ackIndex + 1).some(([url]) => url.endsWith('/claim'))).toBe(true)
  })
  close()
  expect(await screen.findByRole('button', { name: '查看登录记录' })).toBeVisible()
  expect(screen.queryByText('查看记录')).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: '关闭登录提醒' }))
  expect(screen.queryByText(/3 次新登录/)).toBeNull()
  await waitFor(() => {
    expect(fetch.mock.calls.filter(([url]) => url.endsWith('/ack'))).toHaveLength(1)
  })
})
