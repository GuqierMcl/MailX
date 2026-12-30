import { afterEach, expect, it, vi } from 'vitest'
import { act, fireEvent, render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import * as http from '@/lib/http-client'
import { testClient } from '@/features/accounts/test-fixtures'
import { TitleBarSlotsProvider } from '@/features/window-chrome/title-bar'
import { WebSessionContext, type WebSession } from '@/features/web-auth/web-instance-security-context'
import { setActiveCsrfToken } from '@/features/web-auth/auth-api'
import { StartupGate } from '@/features/startup/startup-gate'
import { ExportHost } from './actions'
import { savedItem, savedJob } from './test-fixtures'
import { Files } from './files'
import { TaskDetail } from './task-detail'
import { useExportSettings } from './api'
import { useExportSync } from './export-sync'

const session: WebSession = { instanceId: 'test', sessionGeneration: 1, loginMethod: 'local',
  owner: { email: 'test@example.test', displayName: 'Test', totpEnabled: false },
  onLoggedOut: vi.fn(), notifyOtherTabs: vi.fn(), updateSession: vi.fn() }
const success = (data: unknown) => Response.json({ ok: true, data })
const settings = (revision: number) => success({ mounted: true, problem: null, settings: { enabled: false, folder: null, independent: false, revision } })
function Revision() {
  const query = useExportSettings()
  return <p>{'revision ' + query.data?.settings.revision}</p>
}
function Startup({ client, ready }: { client: ReturnType<typeof testClient>; ready: boolean }) {
  useExportSync(client, ready ? 'stream' : 'startup')
  return <Revision />
}
function mount(fetch: typeof window.fetch, detail = false, standalone?: boolean) {
  const client = testClient()
  const initial = vi.spyOn(http, 'subscribeWebInitialOpen')
  const events = vi.spyOn(http, 'subscribeWebExports')
  const resync = vi.spyOn(client, 'onResync')
  setActiveCsrfToken('session')
  vi.stubGlobal('fetch', vi.fn(fetch))
  render(<WebSessionContext.Provider value={session}><TitleBarSlotsProvider>{standalone !== undefined
    ? <Startup client={client} ready={standalone} /> : <ExportHost client={client}>
    <Revision />
    {detail && <TaskDetail id="j" visible canRetry back={vi.fn()} locate={vi.fn()} />}
  </ExportHost>}</TitleBarSlotsProvider></WebSessionContext.Provider>)
  return { initial, events, resync }
}
afterEach(() => { vi.useRealTimers(); setActiveCsrfToken(null); vi.unstubAllGlobals(); vi.restoreAllMocks() })

it('updates the file list during a continuous batch and after the final event', async () => {
  const client = testClient()
  const events = vi.spyOn(http, 'subscribeWebExports')
  setActiveCsrfToken('session')
  let reads = 0
  vi.stubGlobal('fetch', vi.fn(async url => {
    if (String(url).includes('/files?')) { reads++; return success({ accounts: [], items: [], hasMore: false }) }
    return String(url).endsWith('/settings') ? settings(1) : success({ active: 0, attention: 0, latest: null })
  }))
  render(<WebSessionContext.Provider value={session}><TitleBarSlotsProvider><ExportHost client={client}>
    <Files />
  </ExportHost></TitleBarSlotsProvider></WebSessionContext.Provider>)
  await screen.findByText('没有匹配的转存文件。')
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  for (let i = 0; i < 5; i++) {
    act(() => events.mock.calls.at(-1)![1]({ files: true }))
    await act(async () => vi.advanceTimersByTimeAsync(500))
  }
  expect(reads).toBe(3)
  await act(async () => vi.advanceTimersByTimeAsync(1500))
  expect(reads).toBe(4)
})

it('closes the first SSE gap after a slow initial settings request, merging concurrent changes', async () => {
  let finish!: (response: Response) => void
  let reads = 0
  const { initial, events } = mount(async url => {
    if (!String(url).endsWith('/settings')) return success({ active: 0, attention: 0, latest: null })
    if (++reads === 1) return new Promise(resolve => { finish = resolve })
    return settings(2)
  })
  await waitFor(() => expect(finish).toBeDefined())
  act(() => {
    initial.mock.calls.at(-1)?.[1]()
    for (let i = 0; i < 10; i++) events.mock.calls.at(-1)![1]({ settings: true })
  })
  await act(async () => finish(settings(1)))
  expect(await screen.findByText('revision 2')).toBeVisible()
  expect(reads).toBe(2)
  expect(initial).toHaveBeenCalled()
})

it('keeps all 50 + 14 positions when a reconnect burst overlaps loading more', async () => {
  const job = { ...savedJob, id: 'j', done: 64, failed: 0, cancelled: 0, total: 64, folders: 64, attachments: 1, created: 10, name: 'A' }
  const items = Array.from({ length: 64 }, (_, i) => ({ ...savedItem, originalName: 'A', id: i + 1, path: 'Folder ' + (i + 1), name: 'A', base: 'A', status: 'done', location: i + 1 }))
  const page = (start: number) => success({ job, items: items.slice(start, start + 50), hasMore: start === 0 })
  let finish!: (response: Response) => void
  const pages: number[] = []
  const { resync } = mount(async url => {
    if (String(url).endsWith('/settings')) return settings(1)
    if (!String(url).includes('jobs/j?')) return success({ active: 0, attention: 0, latest: null })
    const start = Number(new URL(String(url), 'https://test.invalid').searchParams.get('after'))
    pages.push(start)
    if (pages.length === 2) return new Promise(resolve => { finish = resolve })
    return page(start)
  }, true)
  await userEvent.click(await screen.findByRole('button', { name: '加载更多位置' }))
  await waitFor(() => expect(finish).toBeDefined())
  act(() => { for (let i = 0; i < 12; i++) resync.mock.calls.at(-1)![0]() })
  await act(async () => finish(page(50)))
  expect(await screen.findByText('Folder 64/A')).toBeVisible()
  await waitFor(() => expect(pages).toEqual([0, 50, 0, 50]))
  expect(screen.getAllByText(/^Folder [0-9]+\/A$/)).toHaveLength(64)
})

it('rechecks the startup settings page on initial open without the workbench', async () => {
  let revision = 1
  const { initial } = mount(async () => settings(revision++), false, true)
  await screen.findByText('revision 1')
  act(() => initial.mock.calls.at(-1)![1]())
  expect(await screen.findByText('revision 2')).toBeVisible()
  expect(revision).toBe(3)
})

it('checks startup settings while the stream is paused without opening a new one', async () => {
  vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] })
  let revision = 1
  const { events } = mount(async () => settings(revision++), false, false)
  await screen.findByText('revision 1')
  await act(async () => vi.advanceTimersByTimeAsync(5000))
  expect(await screen.findByText('revision 2')).toBeVisible()
  expect(events).not.toHaveBeenCalled()
})

it('polls the startup overlay when a mounted workspace loses its stream, then hands it back on recovery', async () => {
  vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] })
  setActiveCsrfToken('session')
  const client = testClient()
  const interrupt = vi.spyOn(http, 'subscribeWebStartupInterruption')
  const events = vi.spyOn(http, 'subscribeWebExports')
  let reads = 0
  vi.stubGlobal('fetch', vi.fn(async () => settings(++reads)))
  render(<WebSessionContext.Provider value={session}><StartupGate client={client}><Revision /></StartupGate></WebSessionContext.Provider>)
  await screen.findByText('revision 1')
  act(() => interrupt.mock.calls.at(-1)![1]({ state: 'failed', revision: 2, canRetry: true,
    error: { code: 'storageUnavailable', field: null, message: 'test' } }))
  fireEvent.click(await screen.findByRole('button', { name: '服务端设置' }))
  await act(async () => vi.advanceTimersByTimeAsync(5000))
  expect(reads).toBe(2)
  await screen.findByText('revision 2')
  await act(async () => { window.dispatchEvent(new Event('focus')) })
  await screen.findByRole('button', { name: '进入工作台' })
  const before = reads
  await act(async () => vi.advanceTimersByTimeAsync(10000))
  expect(reads).toBe(before)
  expect(events).not.toHaveBeenCalled()
})
