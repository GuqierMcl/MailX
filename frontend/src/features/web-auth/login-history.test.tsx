import { afterEach, expect, it, vi } from 'vitest'
import { act, fireEvent, render, screen, waitFor } from '@/test/render'
import { toast } from '@/components/ui/toast'
import * as clipboard from '@/lib/clipboard'
import { applyLanguage } from '@/i18n/locale'
import { LoginHistory, LoginHistoryDialog } from './login-history'

const event = { id: '-1', at: 2000, firstAt: 1900, count: 4, loginIp: '2001:db8::1', kind: 'failure', reason: 'credentials', loginMethod: 'local' }
function page(events: unknown[], nextCursor: string | null = null) {
  return Response.json({ ok: true, data: { events, nextCursor, lastLoginAt: 1000, failedLastWeek: 4 } })
}

afterEach(() => {
  vi.useRealTimers()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

it('opens the seven-day failure shortcut, clears all filters in one request and reopens with defaults', async () => {
  await applyLanguage('zh-CN')
  const fetch = vi.fn().mockImplementation(async () => page([event]))
  vi.stubGlobal('fetch', fetch)
  render(<LoginHistory revision={0} />)
  fireEvent.click(await screen.findByRole('button', { name: '近 7 天登录失败 4 次' }))
  await screen.findByText(/2001:db8::1/)
  expect(fetch.mock.calls[1][0]).toMatch(/days=7&kind=failure&method=all$/)
  expect(screen.getByLabelText('时间范围')).toHaveValue('7')
  expect(screen.getByLabelText('事件类型')).toHaveValue('failure')
  fireEvent.click(screen.getByRole('button', { name: '重置' }))
  await screen.findByText(/2001:db8::1/)
  expect(fetch).toHaveBeenCalledTimes(3)
  expect(fetch.mock.calls[2][0]).toMatch(/days=90&kind=all&method=all$/)
  expect(screen.getByLabelText('时间范围')).toHaveFocus()
  expect(screen.queryByText('重置')).toBeNull()
  fireEvent.change(screen.getByLabelText('登录方式'), { target: { value: 'oidc' } })
  await screen.findByText(/2001:db8::1/)
  fireEvent.keyDown(screen.getByRole('dialog'), { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  fireEvent.click(screen.getByRole('button', { name: '查看全部记录' }))
  await screen.findByText(/2001:db8::1/)
  expect(fetch.mock.calls.at(-1)![0]).toMatch(/days=90&kind=all&method=all$/)
})

it('retries a failed summary and makes zero failures informational', async () => {
  await applyLanguage('zh-CN')
  vi.stubGlobal('fetch', vi.fn().mockRejectedValueOnce(new Error()).mockResolvedValueOnce(
    Response.json({ ok: true, data: { events: [], lastLoginAt: null, failedLastWeek: 0 } }),
  ))
  render(<LoginHistory revision={0} />)
  fireEvent.click(await screen.findByRole('button', { name: '重试' }))
  expect(await screen.findByText('暂无登录记录')).toBeVisible()
  expect(screen.getByText('近 7 天无登录失败').closest('button')).toBeNull()
  expect(screen.queryByText('重试')).toBeNull()
})

it('distinguishes failures without any successful sign-ins from an empty history', async () => {
  await applyLanguage('zh-CN')
  vi.stubGlobal('fetch', vi.fn().mockResolvedValueOnce(
    Response.json({ ok: true, data: { events: [event], lastLoginAt: null, failedLastWeek: 4 } }),
  ))
  render(<LoginHistory revision={0} />)
  expect(await screen.findByText('暂无成功登录记录')).toBeVisible()
  expect(screen.getByText('近 7 天登录失败 4 次')).toBeVisible()
})

it('offers a clear shortcut only when an empty result is filtered', async () => {
  await applyLanguage('en')
  const fetch = vi.fn().mockImplementation(async () => page([]))
  vi.stubGlobal('fetch', fetch)
  render(<LoginHistoryDialog close={vi.fn()} />)
  await screen.findByText('No matching records in this period.')
  expect(screen.queryByRole('heading', { level: 3 })).toBeNull()
  expect(screen.queryByText('Clear filters')).toBeNull()
  fireEvent.change(screen.getByLabelText('Sign-in method'), { target: { value: 'oidc' } })
  fireEvent.click(await screen.findByRole('button', { name: 'Clear filters' }))
  await screen.findByText('No matching records in this period.')
  expect(screen.queryByText('Clear filters')).toBeNull()
  expect(fetch.mock.calls[2][0]).toMatch(/days=90&kind=all&method=all$/)
})

it('keeps the first page on error, retries the same cursor and resets it on filter changes', async () => {
  await applyLanguage('zh-CN')
  const fetch = vi.fn()
    .mockResolvedValueOnce(page([event], '2000:-1'))
    .mockRejectedValueOnce(new Error())
    .mockResolvedValueOnce(page([{ ...event, id: '-2', loginIp: '*' }]))
    .mockResolvedValueOnce(page([]))
  vi.stubGlobal('fetch', fetch)
  render(<LoginHistoryDialog close={vi.fn()} />)
  expect(await screen.findByText(/2001:db8::1/)).toBeVisible()
  expect(screen.getByText('×4').closest('strong')).toHaveTextContent('账号或密码错误')
  expect(screen.getByText('已加载 1 条记录')).toBeVisible()
  fireEvent.click(screen.getByText('加载更多'))
  const retry = await screen.findByText('重试')
  expect(retry).toHaveFocus()
  fireEvent.click(retry)
  expect(await screen.findByText(/其他来源/)).toBeVisible()
  expect(screen.getByText('其他来源').closest('li')).toHaveFocus()
  expect(screen.getByText('已显示全部 2 条记录')).toBeVisible()
  expect(screen.getByRole('heading', { level: 3 })).toHaveTextContent(
    new Date(event.at * 1000).toLocaleDateString('zh-CN', { dateStyle: 'long' }),
  )
  expect(screen.getByText(/2001:db8::1/)).toBeVisible()
  expect(fetch.mock.calls[2][0]).toEqual(fetch.mock.calls[1][0])
  expect(fetch.mock.calls[2][0]).toContain('cursor=2000%3A-1')
  fireEvent.change(screen.getByLabelText('事件类型'), { target: { value: 'ended' } })
  expect(await screen.findByText('此范围内没有相符的记录。')).toBeVisible()
  expect(screen.queryByText(/已显示全部/)).toBeNull()
  expect(fetch.mock.calls[3][0]).toMatch(/kind=ended&method=all$/)
})

it('deduplicates overlapping pages, keeps the scroll offset and respects a changed focus', async () => {
  await applyLanguage('en')
  let finish!: (value: Response) => void
  const fetch = vi.fn().mockResolvedValueOnce(page([event], 'next'))
    .mockImplementationOnce(() => new Promise<Response>(resolve => { finish = resolve }))
  vi.stubGlobal('fetch', fetch)
  render(<LoginHistoryDialog close={vi.fn()} />)
  await screen.findByText('1 record loaded')
  const list = screen.getByRole('region', { name: 'Sign-in history' })
  list.scrollTop = 90
  fireEvent.click(screen.getByText('Load more'))
  expect(screen.queryByText('Load more')).toBeNull()
  const range = screen.getByLabelText('Date range')
  range.focus()
  await act(async () => finish(page([event, { ...event, id: '-5', at: 1890, firstAt: 1890 }])))
  expect(screen.getByText('Showing all 2 records')).toBeVisible()
  expect(screen.getAllByRole('listitem')).toHaveLength(2)
  expect(list.scrollTop).toBe(90)
  expect(range).toHaveFocus()
  expect(fetch).toHaveBeenCalledTimes(2)
})

it('keeps focus on the refreshed list when refresh interrupts pagination', async () => {
  await applyLanguage('zh-CN')
  const fetch = vi.fn().mockResolvedValueOnce(page([event], 'next'))
    .mockResolvedValueOnce(page([{ ...event, count: 5 }], 'next'))
    .mockImplementationOnce(() => new Promise(() => {}))
  vi.stubGlobal('fetch', fetch)
  render(<LoginHistoryDialog close={vi.fn()} />)
  await screen.findByText('×4')
  fireEvent(window, new Event('mailx:web-sessions-changed'))
  const refresh = await screen.findByText('有新记录，点击刷新')
  fireEvent.click(screen.getByText('加载更多'))
  fireEvent.click(refresh)
  expect(await screen.findByText('×5')).toBeVisible()
  expect(fetch.mock.calls[2][1].signal.aborted).toBe(true)
  expect(screen.getByRole('region', { name: '登录记录' })).toHaveFocus()
})

it('aborts outdated requests and highlights the sign-in linked from an alert', async () => {
  await applyLanguage('zh-CN')
  const fetch = vi.fn().mockImplementationOnce(() => new Promise(() => {}))
    .mockResolvedValueOnce(page([{ ...event, id: '99', count: 1, kind: 'success', reason: 'oidc_login' }]))
  vi.stubGlobal('fetch', fetch)
  render(<LoginHistoryDialog close={vi.fn()} highlight="99" />)
  fireEvent.change(screen.getByLabelText('时间范围'), { target: { value: '7' } })
  await waitFor(() => expect(fetch.mock.calls[0][1].signal.aborted).toBe(true))
  expect(fetch.mock.calls[1][0]).toContain('days=7&kind=success')
  expect((await screen.findByText(/2001:db8::1/)).closest('[aria-current]')).toBeTruthy()
})

it('keeps filters, scroll and older pages until the reader chooses to show new records', async () => {
  await applyLanguage('zh-CN')
  const older = { ...event, id: '-2', loginIp: '192.0.2.2' }
  const newer = { ...event, id: '-3', loginIp: '192.0.2.3' }
  const fetch = vi.fn()
    .mockResolvedValueOnce(page([]))
    .mockResolvedValueOnce(page([event], '2000:-1'))
    .mockResolvedValueOnce(page([older]))
    .mockResolvedValueOnce(page([event], '2000:-1'))
    .mockResolvedValueOnce(page([newer, event], '2000:-1'))
  vi.stubGlobal('fetch', fetch)
  render(<LoginHistoryDialog close={vi.fn()} />)
  fireEvent.change(screen.getByLabelText('事件类型'), { target: { value: 'failure' } })
  fireEvent.click(await screen.findByText('加载更多'))
  await screen.findByText(/192.0.2.2/)
  const list = screen.getByRole('region', { name: '登录记录' })
  list.scrollTop = 125
  await act(async () => { window.dispatchEvent(new Event('mailx:web-sessions-changed')) })
  expect(screen.queryByText('有新记录，点击刷新')).toBeNull()
  fireEvent(window, new Event('mailx:web-sessions-changed'))
  const refresh = await screen.findByRole('button', { name: '有新记录，点击刷新' })
  expect(fetch.mock.calls[4][0]).toMatch(/days=90&kind=failure&method=all$/)
  expect(screen.queryByText(/192.0.2.3/)).toBeNull()
  expect(screen.getByText(/192.0.2.2/)).toBeVisible()
  expect(list.scrollTop).toBe(125)
  fireEvent.click(refresh)
  expect(screen.getByText(/192.0.2.3/)).toBeVisible()
  expect(screen.queryByText(/192.0.2.2/)).toBeNull()
  expect(screen.getByLabelText('事件类型')).toHaveValue('failure')
  expect(screen.getByText('加载更多')).toBeVisible()
  expect(list.scrollTop).toBe(0)
  expect(screen.queryByText('有新记录，点击刷新')).toBeNull()
})

it('checks only while visible and detects a growing failure count with the same event ID', async () => {
  await applyLanguage('zh-CN')
  vi.useFakeTimers()
  const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true)
  const fetch = vi.fn().mockResolvedValueOnce(page([event])).mockRejectedValueOnce(new Error('offline'))
    .mockResolvedValueOnce(page([{ ...event, count: 5 }]))
  vi.stubGlobal('fetch', fetch)
  const view = render(<LoginHistoryDialog close={vi.fn()} />)
  await act(async () => vi.advanceTimersByTimeAsync(60_000))
  expect(fetch).toHaveBeenCalledTimes(1)
  hidden.mockReturnValue(false)
  await act(async () => { document.dispatchEvent(new Event('visibilitychange')) })
  expect(screen.getByText('×4')).toBeVisible()
  expect(screen.queryByText('重试')).toBeNull()
  await act(async () => vi.advanceTimersByTimeAsync(60_000))
  fireEvent.click(screen.getByText('有新记录，点击刷新'))
  expect(screen.getByText('×5')).toBeVisible()
  view.unmount()
  await act(async () => vi.advanceTimersByTimeAsync(60_000))
  expect(fetch).toHaveBeenCalledTimes(3)
})

it('discards an old background response after switching filters', async () => {
  await applyLanguage('zh-CN')
  let finish!: (value: Response) => void
  const fetch = vi.fn().mockResolvedValueOnce(page([event]))
    .mockImplementationOnce(() => new Promise<Response>(resolve => { finish = resolve }))
    .mockResolvedValueOnce(page([]))
  vi.stubGlobal('fetch', fetch)
  render(<LoginHistoryDialog close={vi.fn()} />)
  await screen.findByText(/2001:db8::1/)
  fireEvent(window, new Event('mailx:web-sessions-changed'))
  fireEvent.change(screen.getByLabelText('登录方式'), { target: { value: 'oidc' } })
  await screen.findByText('此范围内没有相符的记录。')
  expect(fetch.mock.calls[1][1].signal.aborted).toBe(true)
  await act(async () => { finish(page([event])) })
  expect(screen.queryByText('有新记录，点击刷新')).toBeNull()
})

it('copies only recorded addresses and distinguishes missing device data from a partial device', async () => {
  await applyLanguage('zh-CN')
  const copy = vi.spyOn(clipboard, 'writeClipboardText').mockResolvedValueOnce(true).mockResolvedValueOnce(false)
  const copied = vi.spyOn(toast, 'success').mockReturnValue('copied')
  const failed = vi.spyOn(toast, 'error').mockReturnValue('failed')
  vi.stubGlobal('fetch', vi.fn().mockResolvedValue(page([
    event, { ...event, id: '2', loginIp: '*', browser: 'Safari' },
    { ...event, id: '3', loginIp: null, os: 'Android' }, { ...event, id: '4', loginIp: '192.0.2.10' },
  ])))
  render(<LoginHistoryDialog close={vi.fn()} />)
  expect(await screen.findByText('其他来源')).toBeVisible()
  expect(screen.getByText('未记录')).toBeVisible()
  expect(screen.getAllByText(/设备信息未记录/)).toHaveLength(2)
  expect(screen.getByText('Safari · 本地密码')).toBeVisible()
  const buttons = screen.getAllByRole('button', { name: '复制登录 IP' })
  expect(buttons).toHaveLength(2)
  fireEvent.click(buttons[0])
  await waitFor(() => expect(copied).toHaveBeenCalledWith('已复制登录 IP'))
  fireEvent.click(buttons[1])
  await waitFor(() => expect(failed).toHaveBeenCalledWith('无法复制登录 IP，请手动复制。'))
  expect(copy.mock.calls).toEqual([['2001:db8::1'], ['192.0.2.10']])
})

it('hides the date only after the last page confirms all records are from today', async () => {
  await applyLanguage('zh-CN')
  vi.useFakeTimers()
  vi.setSystemTime(new Date(2026, 0, 1, 23, 59, 59))
  const at = new Date(2026, 0, 1, 12).getTime() / 1000
  const today = { ...event, at, firstAt: at, count: 1 }
  vi.stubGlobal('fetch', vi.fn().mockResolvedValueOnce(page([today], 'next'))
    .mockResolvedValueOnce(page([{ ...today, id: '-2', at: at - 1, firstAt: at - 1 }])))
  render(<LoginHistoryDialog close={vi.fn()} />)
  await act(async () => vi.advanceTimersByTimeAsync(0))
  expect(screen.getByRole('heading', { level: 3 })).toHaveTextContent('今天 · 1月1日')
  fireEvent.click(screen.getByText('加载更多'))
  await act(async () => vi.advanceTimersByTimeAsync(0))
  expect(screen.queryByRole('heading', { level: 3 })).toBeNull()
  expect(screen.getAllByRole('listitem')[1]).toHaveFocus()
  await act(async () => vi.advanceTimersByTimeAsync(1000))
  expect(screen.getByRole('heading', { level: 3 })).toHaveTextContent('昨天 · 1月1日')
})

it('groups by local calendar date across pages and updates relative days at midnight', async () => {
  await applyLanguage('zh-CN')
  vi.useFakeTimers()
  vi.setSystemTime(new Date(2026, 0, 1, 23, 59, 59))
  const onDay = (day: number, hour: number) => {
    const at = new Date(2026, 0, day, hour).getTime() / 1000
    return { ...event, id: String(at), at, firstAt: at, count: 1 }
  }
  vi.stubGlobal('fetch', vi.fn().mockResolvedValueOnce(page([onDay(1, 12), onDay(0, 16)], 'next'))
    .mockResolvedValueOnce(page([onDay(0, 1), onDay(-1, 12)])))
  render(<LoginHistoryDialog close={vi.fn()} />)
  await act(async () => vi.advanceTimersByTimeAsync(0))
  fireEvent.click(screen.getByText('加载更多'))
  await act(async () => vi.advanceTimersByTimeAsync(0))
  const days = () => screen.getAllByRole('heading', { level: 3 }).map(el => el.textContent)
  expect(days()).toEqual(['今天 · 1月1日', '昨天 · 12月31日', '2025年12月30日'])
  expect(screen.getAllByRole('listitem')).toHaveLength(4)
  await act(async () => vi.advanceTimersByTimeAsync(1000))
  expect(days()).toEqual(['昨天 · 1月1日', '2025年12月31日', '2025年12月30日'])
})

function summary(failedLastWeek: number, lastLoginAt: number | null = 1000, events: unknown[] = []) {
  return Response.json({ ok: true, data: { events, lastLoginAt, failedLastWeek, nextCursor: null } })
}

it('refreshes the summary while visible, on return, focus, reconnect, session events and explicit revision', async () => {
  await applyLanguage('zh-CN')
  vi.useFakeTimers()
  const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(false)
  let failures = 0
  const fetch = vi.fn(async () => summary(++failures))
  vi.stubGlobal('fetch', fetch)
  const view = render(<LoginHistory revision={0} />)
  await act(async () => vi.advanceTimersByTimeAsync(60_000))
  expect(screen.getByText('近 7 天登录失败 2 次')).toBeVisible()
  hidden.mockReturnValue(true)
  await act(async () => {
    document.dispatchEvent(new Event('visibilitychange'))
    window.dispatchEvent(new Event('mailx:web-sessions-changed'))
    await vi.advanceTimersByTimeAsync(120_000)
  })
  expect(fetch).toHaveBeenCalledTimes(2)
  hidden.mockReturnValue(false)
  await act(async () => { document.dispatchEvent(new Event('visibilitychange')) })
  for (const type of ['focus', 'online', 'mailx:web-sessions-changed']) {
    await act(async () => { window.dispatchEvent(new Event(type)) })
  }
  await act(async () => { view.rerender(<LoginHistory revision={1} />) })
  expect(screen.getByText('近 7 天登录失败 7 次')).toBeVisible()
  view.unmount()
  await act(async () => vi.advanceTimersByTimeAsync(60_000))
  expect(fetch).toHaveBeenCalledTimes(7)
})

it('retains summary values on a failed refresh and ignores late responses after a retry', async () => {
  await applyLanguage('zh-CN')
  let finish!: (value: Response) => void
  const fetch = vi.fn().mockResolvedValueOnce(summary(2))
    .mockImplementationOnce(() => new Promise<Response>(resolve => { finish = resolve }))
    .mockRejectedValueOnce(new Error('offline')).mockResolvedValueOnce(summary(3))
  vi.stubGlobal('fetch', fetch)
  render(<LoginHistory revision={0} />)
  await screen.findByText('近 7 天登录失败 2 次')
  fireEvent(window, new Event('focus'))
  fireEvent(window, new Event('online'))
  const retry = await screen.findByRole('button', { name: '重试' })
  expect(fetch.mock.calls[1][1].signal.aborted).toBe(true)
  expect(screen.getByText(/最近登录/)).toBeVisible()
  expect(screen.getByText('近 7 天登录失败 2 次')).toBeVisible()
  fireEvent.click(retry)
  await screen.findByText('近 7 天登录失败 3 次')
  await act(async () => finish(summary(1)))
  expect(screen.queryByText('重试')).toBeNull()
  expect(screen.getByText('近 7 天登录失败 3 次')).toBeVisible()
})

it('uses the open dialog’s filtered request to update the global summary without moving the list', async () => {
  await applyLanguage('zh-CN')
  vi.useFakeTimers()
  let finish!: (value: Response) => void
  const fetch = vi.fn().mockResolvedValueOnce(summary(1))
    .mockImplementationOnce(() => new Promise<Response>(resolve => { finish = resolve }))
    .mockResolvedValueOnce(summary(5, 1000, [{ ...event, count: 5 }]))
    .mockResolvedValueOnce(summary(6, 1000, [{ ...event, count: 6 }]))
    .mockResolvedValueOnce(summary(7))
  vi.stubGlobal('fetch', fetch)
  await act(async () => { render(<LoginHistory revision={0} />) })
  fireEvent.click(screen.getByText('近 7 天登录失败 1 次'))
  await act(async () => { window.dispatchEvent(new Event('mailx:web-sessions-changed')) })
  await act(async () => finish(summary(4, 1000, [event])))
  const list = screen.getByRole('region', { name: '登录记录' })
  list.scrollTop = 111
  expect(screen.getByText('近 7 天登录失败 5 次')).toBeInTheDocument()
  await act(async () => vi.advanceTimersByTimeAsync(60_000))
  expect(fetch).toHaveBeenCalledTimes(4)
  expect(fetch.mock.calls.slice(1).every(([url]) => url.endsWith('days=7&kind=failure&method=all'))).toBe(true)
  expect(screen.getByText('近 7 天登录失败 6 次')).toBeInTheDocument()
  expect(screen.getByText('×4')).toBeVisible()
  expect(screen.getByText('有新记录，点击刷新')).toBeVisible()
  expect(list.scrollTop).toBe(111)
  await act(async () => { fireEvent.keyDown(screen.getByRole('dialog'), { key: 'Escape' }) })
  expect(screen.getByText('近 7 天登录失败 7 次')).toBeVisible()
  expect(fetch).toHaveBeenCalledTimes(5)
})

it('labels the original address only on ended sessions and copies the raw recorded IP', async () => {
  await applyLanguage('zh-CN')
  const copy = vi.spyOn(clipboard, 'writeClipboardText').mockResolvedValue(true)
  vi.spyOn(toast, 'success').mockReturnValue('copied')
  const ended = { ...event, count: 1, firstAt: event.at, kind: 'ended' }
  vi.stubGlobal('fetch', vi.fn().mockResolvedValueOnce(page([
    { ...ended, reason: 'revoked' }, { ...ended, id: '10', reason: 'batch', loginIp: null },
    { ...ended, id: '11', reason: 'replaced', loginIp: null },
    { ...event, id: '12', loginIp: '192.0.2.10' },
  ])))
  render(<LoginHistoryDialog close={vi.fn()} />)
  const row = (await screen.findByText('会话结束 · 被单独退出')).closest('li')!
  expect(row).toHaveTextContent('原登录 IP')
  expect(screen.getByText('会话结束 · 被批量退出').closest('li')).not.toHaveTextContent('原登录 IP')
  expect(screen.getByText('会话结束 · 被新登录替换')).toBeVisible()
  expect(screen.getByText('192.0.2.10').closest('li')).not.toHaveTextContent('原登录 IP')
  fireEvent.click(row.querySelector('button')!)
  await waitFor(() => expect(copy).toHaveBeenCalledWith('2001:db8::1'))
})

it.each(['before', 'after'])('never offers an older preview that arrived %s a successful first-page retry', async order => {
  await applyLanguage('zh-CN')
  let finish!: (value: Response) => void
  const old = { ...event, id: '-2', loginIp: '192.0.2.2' }
  const latest = { ...event, id: '-3', loginIp: '192.0.2.3' }
  const fetch = vi.fn().mockRejectedValueOnce(new Error('offline'))
    .mockImplementationOnce(() => new Promise<Response>(resolve => { finish = resolve }))
    .mockResolvedValueOnce(page([latest, event], 'next'))
  vi.stubGlobal('fetch', fetch)
  render(<LoginHistoryDialog close={vi.fn()} />)
  const retry = await screen.findByRole('button', { name: '重试' })
  fireEvent(window, new Event('focus'))
  if (order === 'before') await act(async () => finish(page([event, old], 'older')))
  fireEvent.click(retry)
  expect(await screen.findByText('192.0.2.3')).toBeVisible()
  if (order === 'after') await act(async () => finish(page([event, old], 'older')))
  expect(screen.queryByRole('button', { name: '有新记录，点击刷新' })).toBeNull()
  expect(screen.getByText('192.0.2.3')).toBeVisible()
  expect(screen.queryByText('192.0.2.2')).toBeNull()
})

it('keeps a valid preview when a later pagination request updates the summary first', async () => {
  await applyLanguage('zh-CN')
  let finish!: (value: Response) => void
  const onSummary = vi.fn()
  const older = { ...event, id: '-2', loginIp: '192.0.2.2' }
  const latest = { ...event, id: '-3', loginIp: '192.0.2.3' }
  const fetch = vi.fn().mockResolvedValueOnce(page([event], 'next'))
    .mockImplementationOnce(() => new Promise<Response>(resolve => { finish = resolve }))
    .mockResolvedValueOnce(summary(8, 1000, [older]))
  vi.stubGlobal('fetch', fetch)
  render(<LoginHistoryDialog close={vi.fn()} onSummary={onSummary} />)
  const more = await screen.findByRole('button', { name: '加载更多' })
  fireEvent(window, new Event('focus'))
  fireEvent.click(more)
  expect(await screen.findByText('192.0.2.2')).toBeVisible()
  await act(async () => finish(summary(7, 1000, [latest, event])))
  expect(onSummary).toHaveBeenLastCalledWith(expect.objectContaining({ failedLastWeek: 8 }), false)
  fireEvent.click(screen.getByRole('button', { name: '有新记录，点击刷新' }))
  expect(screen.getByText('192.0.2.3')).toBeVisible()
  expect(screen.queryByText('192.0.2.2')).toBeNull()
})
