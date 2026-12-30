import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { act, render, screen, waitFor } from '@/test/render'
import { setActiveCsrfToken } from '@/features/web-auth/auth-api'
import { TaskDetail } from './task-detail'
import { Files } from './files'
import { Jobs } from './jobs'
import { savedItem, savedJob } from './test-fixtures'

const job = { ...savedJob, total: 2, done: 2, folders: 2, migration: true }
const props = { id: 'j', visible: true, canRetry: true, back: vi.fn(), locate: vi.fn() }
const success = (data: unknown) => Response.json({ ok: true, data })
const button = (name: string) => screen.getByRole('button', { name })
const handle = (fetch: typeof window.fetch) => vi.stubGlobal('fetch', vi.fn(fetch))
beforeEach(() => { setActiveCsrfToken('test') })
afterEach(() => { setActiveCsrfToken(null); vi.unstubAllGlobals() })

it.each([
  { job: { ...job, id: 'other' }, items: [] },
  { job, items: [{ ...savedItem, oldPath: {}, oldName: 'invoice.pdf' }] },
])('rejects an invalid detail page before rendering actions', async page => {
  handle(async () => success({ ...page, hasMore: false }))
  render(<TaskDetail {...props} />)
  expect(await screen.findByText(/请求失败/)).toBeVisible()
  expect(screen.queryByRole('button', { name: '清理已迁移的旧位置' })).toBeNull()
})

it.each([undefined, '   '])('does not offer migration cleanup for an unnamed target (%s)', async label => {
  handle(async url => String(url).endsWith('cleanup-candidates') ? success([{ id: 10, label }])
    : success({ job, items: [], hasMore: false }))
  render(<TaskDetail {...props} />)
  await userEvent.click(await screen.findByRole('button', { name: '清理已迁移的旧位置' }))
  expect(await screen.findByText(/请求失败/)).toBeVisible()
  expect(screen.queryByRole('dialog')).toBeNull()
})

it('waits for slow cleanup to finish before requesting a fresh list of candidates', async () => {
  const targets = [{ id: 10, label: 'A/invoice.pdf' }]
  let done!: () => void
  let cleaned = false
  const requests = vi.fn()
  handle(async url => {
    if (String(url).endsWith('cleanup-candidates')) {
      requests()
      return success(cleaned ? [] : targets)
    }
    if (String(url).endsWith('/cleanup')) return new Promise(resolve => {
      done = () => { cleaned = true; resolve(success([{ id: 10, error: null }])) }
    })
    return success({ job, items: [], hasMore: false })
  })
  const { rerender } = render(<TaskDetail {...props} />)
  const cleanup = () => screen.findByRole('button', { name: '清理已迁移的旧位置' })
  await userEvent.click(await cleanup())
  await userEvent.type(await screen.findByLabelText(/密码/), 'local-test{Enter}')
  await userEvent.click(await screen.findByRole('button', { name: '返回，继续处理' }))
  expect(await cleanup()).toBeDisabled()
  rerender(<TaskDetail {...props} visible={false} />)
  rerender(<TaskDetail {...props} />)
  await userEvent.click(await cleanup())
  expect(requests).toHaveBeenCalledOnce()
  expect(screen.queryByRole('dialog')).toBeNull()
  await act(async () => done())
  await waitFor(() => expect(button('清理已迁移的旧位置')).toBeEnabled())
  await userEvent.click(await cleanup())
  expect(await screen.findByText('没有可清理的旧位置。')).toBeVisible()
  expect(requests).toHaveBeenCalledTimes(2)
  expect(screen.queryByRole('dialog')).toBeNull()
})

it('discards slow cleanup candidates after switching tabs', async () => {
  let finish!: (response: Response) => void
  handle(async url => String(url).endsWith('cleanup-candidates') ? new Promise(resolve => { finish = resolve })
    : success({ job, items: [], hasMore: false }))
  const { rerender } = render(<TaskDetail {...props} />)
  await userEvent.click(await screen.findByRole('button', { name: '清理已迁移的旧位置' }))
  await waitFor(() => expect(finish).toBeDefined())
  rerender(<TaskDetail {...props} visible={false} />)
  await act(async () => finish(success([{ id: 10, label: 'A/invoice.pdf' }])))
  rerender(<TaskDetail {...props} />)
  expect(await screen.findByRole('button', { name: '清理已迁移的旧位置' })).toBeEnabled()
  expect(screen.queryByRole('dialog')).toBeNull()
})

it('leaves a location disabled when verification belongs to another file, then lets the user retry', async () => {
  const entry = { ...savedItem, account: 'm', created: 1, size: 42, checked: false, shared: null, problem: null }
  let id = 2
  handle(async url => String(url).endsWith('/files/verify') ? success({ ...entry, id, checked: true, shared: false })
    : success({ items: [entry], accounts: [], hasMore: false }))
  render(<Files />)
  expect(await screen.findByText(/核验未完成/)).toBeVisible()
  expect(screen.getByRole('checkbox')).toBeDisabled()
  id = entry.id
  await userEvent.click(button('刷新'))
  await waitFor(() => expect(screen.getByRole('checkbox')).toBeEnabled())
})

it('rechecks a location after another device removes it', async () => {
  const entry = { ...savedItem, id: 2, account: 'm', created: 1, size: 42, checked: false, kind: 'link', shared: null, problem: null }
  let items = [entry]
  handle(async url => String(url).endsWith('/files/verify') ? success({ ...entry, checked: true, shared: true })
    : success({ items, accounts: [], hasMore: false }))
  const { rerender } = render(<Files location={2} />)
  await waitFor(() => expect(screen.getByRole('checkbox')).toBeEnabled())
  rerender(<Files location={2} active={false} />)
  items = []
  rerender(<Files location={2} />)
  expect(await screen.findByText('没有匹配的转存文件。')).toBeVisible()
  expect(button('刷新')).toBeEnabled()
})

it('keeps selected retries scoped to the checked position while the request is pending', async () => {
  let finish!: (response: Response) => void
  const writes = vi.fn()
  const items = ['A', 'B'].map((path, i) => ({ ...savedItem, location: null, kind: null, id: i + 1, attachment: 'one', base: job.name, name: job.name, path, status: 'failed', error: 'full' }))
  handle(async (url, init) => {
    if (!String(url).endsWith('/retry')) return success({ job: { ...job, migration: false, done: 0, failed: 2 }, items, hasMore: false })
    writes(JSON.parse(String(init?.body)))
    return new Promise(resolve => { finish = resolve })
  })
  render(<TaskDetail {...props} />)
  await userEvent.click(await screen.findByRole('checkbox', { name: /A.*invoice/ }))
  await userEvent.click(button('重试选中失败项'))
  await waitFor(() => expect(writes).toHaveBeenCalledWith({ itemIds: [1] }))
  expect(screen.getByRole('checkbox', { name: /B.*invoice/ })).toBeDisabled()
  expect(screen.getByRole('combobox')).toBeDisabled()
  finish(success({ changed: 1, skipped: 0 }))
  await waitFor(() => expect(button('重试本任务全部失败项')).toBeEnabled())
  expect(writes).toHaveBeenCalledOnce()
})

it('preserves a filtered history cursor as new tasks arrive and scopes actions to the visible page', async () => {
  let latest = 'j'
  const writes = vi.fn()
  handle(async (url, init) => {
    const path = String(url)
    if (path.endsWith('/summary')) return success({ latest, attention: 1, active: 0 })
    if (path.endsWith('/batch')) { writes(JSON.parse(String(init?.body))); return success([{ changed: 1, skipped: 0 }]) }
    const second = path.includes('cursor=1%3A2')
    return success({ items: [{ ...job, migration: false, id: second ? 'old' : 'j', name: second ? 'old.pdf' : 'first.pdf' }], next: second ? null : '1:2', accounts: [], attention: 1 })
  })
  render(<Jobs {...props} clear={vi.fn()} open={vi.fn()} />)
  await userEvent.click(await screen.findByRole('button', { name: '下一页' }))
  expect(await screen.findByText('old.pdf')).toBeVisible()
  expect(screen.getByText('第 2 页 · 1 个任务')).toBeVisible()
  expect(screen.getByRole('checkbox', { name: '全选本页' })).not.toBeChecked()
  latest = 'new'
  await userEvent.click(button('刷新'))
  expect(await screen.findByText('有新任务，返回首页')).toBeVisible()
  await userEvent.click(screen.getByRole('checkbox', { name: '全选本页' }))
  await userEvent.click(button('移出记录'))
  await userEvent.click(screen.getAllByRole('button', { name: '移出记录' }).at(-1)!)
  await waitFor(() => expect(writes).toHaveBeenCalledWith({ action: 'hide', ids: ['old'] }))
})

it('keeps page selection mixed until every visible task is checked and resets it on a new filter', async () => {
  const user = userEvent.setup()
  const items = [job, { ...job, id: 'other', name: 'other.pdf' }]
  handle(async url => String(url).endsWith('/summary') ? success({ latest: 'other', attention: 5, active: 0 })
    : success({ items, accounts: [], attention: 0, next: null }))
  render(<Jobs {...props} folder={{ id: 'a', path: 'A' }} clear={vi.fn()} open={vi.fn()} />)
  const all = await screen.findByRole('checkbox', { name: '全选本页' })
  expect(screen.getByText('第 1 页 · 2 个任务')).toBeVisible()
  const rows = screen.getAllByRole('checkbox', { name: /^选择任务/ })
  await user.click(rows[0])
  expect(all).toBePartiallyChecked()
  expect(screen.getByText('已选 1 个任务')).toBeVisible()
  expect(button('移出记录')).toBeEnabled()
  await user.click(all)
  expect(all).toBeChecked()
  expect(all).not.toBePartiallyChecked()
  expect(screen.getByText('已选 2 个任务')).toBeVisible()
  await user.keyboard(' ')
  expect(all).not.toBeChecked()
  expect(rows[0]).not.toBeChecked()
  expect(rows[1]).not.toBeChecked()
  expect(screen.queryByText('移出记录')).toBeNull()
  await user.click(rows[1])
  await user.type(screen.getByRole('searchbox', { name: '文件名' }), 'pdf{Enter}')
  expect(await screen.findByText('第 1 页 · 2 个任务')).toBeVisible()
  expect(screen.getByRole('checkbox', { name: '全选本页' })).not.toBePartiallyChecked()
})

it('uses the list count for the attention filter, including zero, without changing the global summary', async () => {
  const user = userEvent.setup()
  handle(async url => {
    const path = String(url)
    if (path.endsWith('/summary')) return success({ latest: 'j', attention: 5, active: 0 })
    const filtered = path.includes('folder=OK')
    return success({ items: filtered ? [] : [job], attention: filtered ? 0 : 2, accounts: [], next: null })
  })
  render(<Jobs {...props} folder={{ id: 'b', path: 'B' }} clear={vi.fn()} open={vi.fn()} />)
  await user.click(await screen.findByRole('button', { name: /^需处理\s*2$/ }))
  await user.type(screen.getByRole('searchbox', { name: '目录名称' }), 'OK{Enter}')
  expect(await screen.findByText('没有匹配的任务。')).toBeVisible()
  expect(screen.getByRole('button', { name: /^需处理\s*0$/ })).toHaveAttribute('aria-pressed', 'true')
  expect(screen.queryByRole('checkbox', { name: '全选本页' })).toBeNull()
})

it('shows unfinished cancellation until the temporary file is gone', async () => {
  const items = [{ ...savedItem, location: null, kind: null, originalName: 'one.pdf', id: 1, attachment: 'one', name: 'one.pdf', path: 'A', status: 'cancelling', error: 'offline' }]
  handle(async () => success({ job: { ...job, migration: false, done: 1, cancelling: 1, pending: true }, items, hasMore: false }))
  render(<TaskDetail {...props} />)
  expect(await screen.findByText('待清理临时文件 1 个')).toBeVisible()
  expect(screen.getByRole('progressbar')).toHaveAttribute('value', '1')
  expect(screen.queryByRole('checkbox')).toBeNull()
})

it.each(['shelve', 'unshelve'])('confirms %s for only the eligible checked location', async action => {
  const shelved = action === 'unshelve'
  const writes = vi.fn()
  const items = ['A', 'B', 'C'].map((path, i) => ({ ...savedItem, location: null, kind: null, id: i + 1, attachment: 'one', name: job.name, base: job.name, path,
    status: i === 0 ? 'done' : i === 1 && shelved ? 'shelved' : 'failed', canShelve: i === 1 && !shelved,
    error: i === 2 ? 'full' : i === 1 && !shelved ? 'unverified' : null }))
  handle(async (url, init) => {
    if (init?.method === 'POST') {
      writes(String(url).split('jobs/')[1], JSON.parse(String(init.body)))
      return success({ changed: 1, skipped: 0 })
    }
    return success({ job: { ...job, total: 3, done: 1, failed: shelved ? 1 : 2, pending: true, shelved: Number(shelved), migration: false }, items, hasMore: false })
  })
  render(<TaskDetail {...props} />)
  for (const box of await screen.findAllByRole('checkbox')) await userEvent.click(box)
  await userEvent.click(button(shelved ? '恢复 1 个位置' : '搁置 1 个位置'))
  const dialog = screen.getByRole('dialog')
  expect(dialog).toHaveTextContent('B/invoice.pdf')
  expect(dialog).not.toHaveTextContent('C/invoice.pdf')
  expect(writes).not.toHaveBeenCalled()
  await userEvent.click(button(shelved ? '确认恢复' : '确认搁置'))
  await waitFor(() => expect(writes).toHaveBeenCalledExactlyOnceWith('j/' + action, { itemIds: [2] }))
})

it('never offers a recovery action supplied by an unchecked file list', async () => {
  const row = { ...savedItem, checked: false, recovery: 'staged', size: 10, account: 'm', created: 1 }
  handle(async url => String(url).endsWith('/files/verify') ? success(null)
    : success({ items: [row], accounts: [], hasMore: false }))
  render(<Files />)
  expect(await screen.findByText(/请求失败/)).toBeVisible()
  expect(screen.queryByText('还原文件')).toBeNull()
  expect(screen.queryByText('继续删除')).toBeNull()
})

it.each(['stay', 'leave', 'remount', 'lost reply'])('retires stale recovery controls across a slow restore (%s)', async mode => {
  const records = [1, 2, 3].map(id => ({ id, account: 'm', folder: 'a', path: 'A', size: 10, name: id + '.txt', kind: 'copy', checked: false, created: 1 }))
  const reads: number[] = []
  const finish: (() => void)[] = []
  let restore!: () => void
  let restored = false
  handle(async (url, init) => {
    if (String(url).endsWith('/restore')) return new Promise((resolve, reject) => {
      restore = () => {
        restored = true
        if (mode === 'lost reply') reject(new TypeError('offline'))
        else resolve(success([{ id: 1, error: null }]))
      }
    })
    if (!String(url).endsWith('/files/verify')) return success({ items: records, accounts: [], hasMore: false })
    const { id } = JSON.parse(String(init?.body))
    reads.push(id)
    const entry = { ...records[id - 1], checked: true, shared: false, problem: null }
    if (id === 1) return success({ ...entry, recovery: restored ? undefined : 'staged' })
    return new Promise(resolve => finish.push(() => resolve(success(entry))))
  })
  const { rerender } = render(<Files key="first" />)
  await userEvent.click(await screen.findByRole('button', { name: '还原文件' }))
  expect(reads).toEqual([1, 2, 3])
  await userEvent.type(screen.getByLabelText(/密码/), 'local-test{Enter}')
  await waitFor(() => expect(restore).toBeDefined())
  if (mode === 'leave' || mode === 'remount') {
    await userEvent.click(await screen.findByRole('button', { name: '返回，继续处理' }))
    if (mode === 'remount') {
      rerender(<Files key="next" />)
      await waitFor(() => expect(reads.slice(3)).toEqual([1, 2, 3]))
    }
    expect(screen.queryByText('还原文件')).toBeNull()
    expect(screen.queryByText('继续删除')).toBeNull()
    expect(screen.getByRole('checkbox', { name: /1.txt/ })).toBeDisabled()
    expect(screen.getByText('服务器仍在处理')).toBeVisible()
  }
  const before = reads.length
  await act(async () => restore())
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  await waitFor(() => expect(button('刷新')).toBeEnabled())
  expect(screen.queryByText('还原文件')).toBeNull()
  expect(screen.queryByText('继续删除')).toBeNull()
  expect(screen.getByRole('checkbox', { name: /1.txt/ })).toBeDisabled()
  await act(async () => { for (const done of finish) done() })
  await waitFor(() => expect(screen.getByRole('checkbox', { name: /1.txt/ })).toBeEnabled())
  expect(reads[before]).toBe(1)
})

it.each(['success', 'lost reply'])('discards stale verification after a slow restore (%s)', async mode => {
  const entry = { ...savedItem, checked: false, size: 10, account: 'm', created: 1 }
  const staged = { ...entry, checked: true, shared: false, problem: null, recovery: 'staged' }
  const checks: ((response: Response) => void)[] = []
  let restore!: () => void
  handle(async url => {
    if (String(url).endsWith('/restore')) return new Promise((resolve, reject) => {
      restore = () => mode === 'success' ? resolve(success([{ id: entry.id, error: null }])) : reject(new TypeError('offline'))
    })
    if (String(url).endsWith('/files/verify')) return new Promise(resolve => checks.push(resolve))
    return success({ items: [entry], accounts: [], hasMore: false })
  })
  render(<Files />)
  await waitFor(() => expect(checks).toHaveLength(1))
  await act(async () => checks[0](success(staged)))
  await userEvent.click(button('还原文件'))
  await userEvent.type(screen.getByLabelText(/密码/), 'local-test{Enter}')
  await userEvent.click(await screen.findByRole('button', { name: '返回，继续处理' }))
  await userEvent.click(button('刷新'))
  await waitFor(() => expect(checks).toHaveLength(2))
  await act(async () => restore())
  await act(async () => checks[1](success(staged)))
  await waitFor(() => expect(checks).toHaveLength(3))
  expect(screen.queryByText('继续删除')).toBeNull()
  await act(async () => checks[2](success({ ...staged, recovery: undefined })))
  expect(screen.getByRole('checkbox')).toBeEnabled()
})

it('lists metadata immediately, verifies only two rows and stops on leaving the page', async () => {
  const records = [1, 2, 3, 4, 5].map(id => ({ id, account: 'm', folder: 'a', path: 'A', size: 100, name: id + '.txt', kind: 'copy', checked: false, created: 1 }))
  const inflight: { id: number; finish: (response: Response) => void; signal?: AbortSignal | null }[] = []
  handle(async (url, init) => {
    if (String(url).endsWith('/files/verify')) return new Promise(resolve => {
      inflight.push({ id: JSON.parse(String(init?.body)).id, finish: resolve, signal: init?.signal })
    })
    expect(String(url)).toContain('files?offset=0')
    return success({ items: records, accounts: [], hasMore: false })
  })
  const { rerender } = render(<Files />)
  expect(await screen.findByText('A/5.txt')).toBeVisible()
  expect(screen.getAllByText('正在核验内容…')).toHaveLength(2)
  expect(screen.getAllByText('等待核验')).toHaveLength(3)
  for (const box of screen.getAllByRole('checkbox')) expect(box).toBeDisabled()
  await waitFor(() => expect(inflight.map(r => r.id)).toEqual([1, 2]))
  await act(async () => inflight[1].finish(success({ ...records[1], checked: true, shared: false, problem: null })))
  expect(screen.getByText('已检查 1 / 5')).toBeVisible()
  expect(screen.getByRole('checkbox', { name: /2.txt/ })).toBeEnabled()
  expect(inflight.map(r => r.id)).toEqual([1, 2, 3])
  rerender(<Files active={false} />)
  expect(inflight[0].signal?.aborted).toBe(true)
  await act(async () => inflight[0].finish(success({ ...records[0], checked: true, shared: false, problem: null })))
  expect(inflight).toHaveLength(3)
})

it('keeps slow file checks moving across repeated metadata reads and merges a trailing check', async () => {
  const records = [1, 2, 3].map(id => ({ id, account: 'mail', folder: 'a', path: 'A', size: 100, name: id + '.txt', kind: 'copy', checked: false, created: 1 }))
  const calls: { id: number; finish: (problem?: string) => void; signal?: AbortSignal | null }[] = []
  let reads = 0
  let active = 0
  let peak = 0
  handle(async (url, init) => {
    if (!String(url).endsWith('/files/verify')) {
      reads++
      return success({ items: records, accounts: [], hasMore: true })
    }
    const { id } = JSON.parse(String(init?.body))
    return new Promise(resolve => {
      peak = Math.max(peak, ++active)
      calls.push({ id, signal: init?.signal, finish(problem) {
        active--
        resolve(success({ ...records[id - 1], checked: true, shared: false, problem: problem ?? null }))
      } })
    })
  })
  render(<Files />)
  await waitFor(() => expect(calls).toHaveLength(2))
  for (let i = 0; i < 3; i++) {
    await userEvent.click(button('刷新'))
    await waitFor(() => expect(button('刷新')).toBeEnabled())
  }
  expect(reads).toBe(4)
  expect(calls[0].signal?.aborted).toBe(false)
  await act(async () => calls[1].finish())
  expect(calls.map(c => c.id)).toEqual([1, 2, 3])
  await act(async () => { calls[0].finish(); calls[2].finish() })
  expect(calls).toHaveLength(5)
  expect(screen.getByText('已检查 3 / 3')).toBeVisible()
  expect(screen.getAllByText('正在核验内容…')).toHaveLength(2)
  await act(async () => { calls[3].finish('changed'); calls[4].finish() })
  await act(async () => calls[5].finish())
  expect(calls.map(c => c.id)).toEqual([1, 2, 3, 1, 2, 3])
  expect(screen.getByRole('checkbox', { name: /1.txt/ })).toBeDisabled()
  expect(peak).toBe(2)
  await userEvent.click(button('刷新'))
  await waitFor(() => expect(calls).toHaveLength(8))
  await userEvent.click(button('下一页'))
  await waitFor(() => expect(calls[7].signal?.aborted).toBe(true))
})

it('skips departed rows and checks a new location before repeating earlier file checks', async () => {
  let ids = [4, 3, 2, 1]
  const entry = (id: number) => ({ id, account: 'm', folder: 'a', path: 'A', size: 10, name: id + '.txt', kind: 'link', checked: false, created: 1 })
  const calls: { id: number; finish: () => void }[] = []
  handle(async (url, init) => {
    if (!String(url).endsWith('/files/verify')) return success({ items: ids.map(entry), accounts: [], hasMore: false })
    const id = JSON.parse(String(init?.body)).id
    return new Promise(resolve => calls.push({ id, finish: () => resolve(success({ ...entry(id), checked: true, shared: true, problem: null })) }))
  })
  render(<Files />)
  await waitFor(() => expect(calls).toHaveLength(2))
  ids = [5, 4, 3, 2]
  await userEvent.click(button('刷新'))
  expect(await screen.findByText('A/5.txt')).toBeVisible()
  expect(screen.queryByText('A/1.txt')).toBeNull()
  await act(async () => { calls[0].finish(); calls[1].finish() })
  expect(calls.map(c => c.id)).toEqual([4, 3, 2])
  await act(async () => calls[2].finish())
  expect(calls[3].id).toBe(5)
})
