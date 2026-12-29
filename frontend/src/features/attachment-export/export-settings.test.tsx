import { useState } from 'react'
import type { ExportPage } from '@/features/settings/use-export-navigation'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { onlineManager } from '@tanstack/react-query'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor, within } from '@/test/render'
import { setActiveCsrfToken } from '@/features/web-auth/auth-api'
import { WebSessionContext, type WebSession } from '@/features/web-auth/web-instance-security-context'
import { savedItem, savedJob } from './test-fixtures'
import { ExportSettingsPage } from './export-settings'
import { ExportSettingsSummary } from './export-summary'
import { useExportControls } from './save-settings'
import type { Config, Snapshot } from './api'

const old = { id: 'first', path: '存档' }
const next = { id: 'second', path: '工作' }
const initial = { enabled: true, revision: 3, independent: false, folder: old }
const button = (name: string) => screen.getByRole('button', { name })
const choice = (name: string) => screen.findByRole('radio', { name })
const success = (data: unknown) => Response.json({ ok: true, data })
const failure = (field: string) => Response.json({ ok: false, error: { code: 'attachment_export', field } }, { status: 409 })

function Page({ open }: { open?: (initial?: Config) => void }) {
  const controls = useExportControls()
  const [page, navigate] = useState<ExportPage>({ tab: 'settings' })
  return open ? <ExportSettingsSummary controls={controls} open={open} /> : <ExportSettingsPage controls={controls} page={page} navigate={navigate} />
}

async function setup(settings: Config = initial, options: Partial<Snapshot> = {}, open?: (initial?: Config) => void) {
  const session: WebSession = {
    instanceId: 'test', sessionGeneration: 1, loginMethod: 'local',
    owner: { email: 'user@example.test', displayName: 'Test', totpEnabled: false },
    onLoggedOut: vi.fn(), notifyOtherTabs: vi.fn(), updateSession: vi.fn(),
  }
  const snapshot = { settings, mounted: true, problem: null, ...options }
  const writes = vi.fn<(path: string, body: unknown) => Response | Promise<Response>>()
  const folders = [old, next]
  setActiveCsrfToken('active')
  vi.stubGlobal('fetch', vi.fn(async (url, init) => {
    const path = String(url).split('/attachment-exports/')[1]
    if (path === 'settings' && init?.method === 'GET') return success(snapshot)
    if (path.startsWith('directories?id=')) return success({ items: path.includes('id=second') ? [] : folders, trail: path.includes('id=second') ? [next] : [], hasMore: false })
    if (path === 'directories/favorites') return success([])
    if (path === 'jobs/summary') return success({ active: 0, attention: 0, latest: null })
    if (path.startsWith('jobs?')) return success({ items: [], accounts: [], attention: 0, next: null })
    if (path.startsWith('jobs/')) return failure('missing')
    const input = JSON.parse(init.body)
    const response = writes(path, input)
    if (response) return response
    if (path === 'migrations') return success({ id: input.requestId })
    if (path === 'directories') {
      const folder = { id: 'new', path: input.name }
      folders.push(folder)
      return success(folder)
    }
    if (path === 'directories/test') return success({ hardLinks: true })
    if (path !== 'settings') throw new Error(path)
    snapshot.settings = { ...input, folder: folders.find(f => f.id === input.folder), revision: input.revision + 1 }
    return success(snapshot)
  }))
  render(<WebSessionContext.Provider value={session}><Page open={open} /></WebSessionContext.Provider>)
  const toggle = await screen.findByRole('switch', { name: '启用附件转存' })
  return { toggle, writes, snapshot }
}

afterEach(() => { setActiveCsrfToken(null); vi.unstubAllGlobals() })

describe('attachment export settings', () => {
  it.each([
    ['文件', { items: [], hasMore: false }],
    ['文件', { items: [{ id: 3, checked: true }], accounts: [], hasMore: false }],
    ['任务', { items: null, accounts: [], next: null, attention: 0 }],
    ['任务', { items: [{ id: 'broken' }], accounts: [], next: null, attention: 0 }],
    ['目录', { items: [], trail: [null], hasMore: false }],
    ['目录', { favorites: 'invalid' }],
  ] as const)('keeps navigation usable when %s receives an invalid page', async (tab, data) => {
    await setup()
    const normal = vi.mocked(fetch).getMockImplementation()!
    vi.mocked(fetch).mockImplementation(async (url, init) => {
      const path = String(url).split('/attachment-exports/')[1]
      const match = tab === '文件' ? 'files?' : tab === '任务' ? 'jobs?' : 'favorites' in data ? 'directories/favorites' : 'directories?'
      return path.startsWith(match) ? success(data) : normal(url, init)
    })
    await userEvent.click(screen.getByRole('tab', { name: tab }))
    expect(await screen.findByText(/请求失败/)).toBeVisible()
    expect(screen.queryByRole('checkbox')).toBeNull()
    if (tab === '文件') {
      vi.mocked(fetch).mockImplementation(async () => success({ items: [], hasMore: false, accounts: [] }))
      await userEvent.click(button('刷新'))
      expect(await screen.findByText('没有匹配的转存文件。')).toBeVisible()
    }
    await userEvent.click(screen.getByRole('tab', { name: '设置' }))
    expect(button('更改默认目录')).toBeVisible()
  })

  it('shows only the confirmed summary and directly toggles an existing default', async () => {
    const open = vi.fn()
    const { toggle, writes } = await setup(initial, {}, open)
    expect(screen.getAllByText('存档').some(el => !el.closest('[hidden]'))).toBe(true)
    expect(screen.getByText('优先使用硬链接')).toBeVisible()
    expect(screen.queryByRole('radio')).toBeNull()
    expect(screen.queryByText('转存任务')).toBeNull()
    expect(writes).not.toHaveBeenCalled()
    await userEvent.click(toggle)
    await waitFor(() => expect(toggle).not.toBeChecked())
    expect(writes).toHaveBeenCalledWith('settings', { ...initial, enabled: false, folder: old.id })
    await userEvent.click(button('配置附件转存'))
    expect(open).toHaveBeenCalledWith()
  })
  it.each([false, true])('opens the chooser before enabling an absent or invalid folder (repair=%s)', async repair => {
    const open = vi.fn()
    const current = { ...initial, enabled: false, folder: repair ? old : null }
    const { toggle, writes } = await setup(current, { problem: repair ? 'changed' : null }, open)
    expect(button(repair ? '修复配置' : '配置附件转存')).toBeEnabled()
    await userEvent.click(toggle)
    expect(open).toHaveBeenCalledWith(current)
    expect(writes).not.toHaveBeenCalled()
    expect(toggle).not.toBeChecked()
  })
  it('keeps the stored summary available when the share goes offline', async () => {
    const { toggle } = await setup({ ...initial, enabled: false }, { mounted: false, problem: 'offline' }, vi.fn())
    expect(screen.getByText('未连接')).toBeVisible()
    expect(button('查看配置')).toBeEnabled()
    expect(toggle).toHaveAttribute('aria-disabled', 'true')
  })
  it('shows an explicit first-run action and enables only after confirmation', async () => {
    const { toggle, writes } = await setup({ ...initial, enabled: false, folder: null })
    expect(button('设置默认目录')).toBeEnabled()
    await userEvent.click(toggle)
    expect(screen.getByRole('tab', { name: '目录' })).toHaveAttribute('aria-selected', 'true')
    await userEvent.click(button('取消'))
    expect(toggle).not.toBeChecked()
    expect(writes).not.toHaveBeenCalled()
    await userEvent.click(button('设置默认目录'))
    await userEvent.type(screen.getByRole('textbox'), '合同')
    await userEvent.click(button('新建目录'))
    expect(await within(screen.getByRole('dialog')).findByText('合同')).toBeVisible()
    await userEvent.click(button('设为默认目录并启用'))
    await waitFor(() => expect(toggle).toBeChecked())
    expect(writes).toHaveBeenLastCalledWith('settings', { ...initial, folder: 'new' })
    expect(button('更改默认目录')).toBeEnabled()
  })
  it('separates browsing, testing, selection and saving', async () => {
    const { writes } = await setup()
    await userEvent.click(button('更改默认目录'))
    const pane = within(screen.getByRole('tabpanel', { name: '目录' }))
    await userEvent.click(await pane.findByRole('button', { name: '进入 工作' }))
    expect(screen.queryByRole('dialog')).toBeNull()
    await userEvent.click(await pane.findByRole('button', { name: '上一级' }))
    await userEvent.click(await pane.findByRole('button', { name: '更多操作 工作' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '检测目录' }))
    await pane.findByText(/读写正常/)
    writes.mockReturnValueOnce(failure('permission'))
    await userEvent.click(button('更多操作 工作'))
    await userEvent.click(await screen.findByRole('menuitem', { name: '检测目录' }))
    await pane.findByText(/权限不足/)
    expect(pane.queryByText(/读写正常/)).toBeNull()
    await userEvent.click(button('设为默认 工作'))
    const dialog = within(screen.getByRole('dialog'))
    expect(dialog.queryByRole('textbox')).toBeNull()
    await userEvent.click(dialog.getByRole('button', { name: '取消' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    await userEvent.click(button('取消'))
    expect(writes).toHaveBeenCalledTimes(2)
    expect(writes).toHaveBeenCalledWith('directories/test', { id: 'second' })
    expect(screen.getAllByText('存档').some(el => !el.closest('[hidden]'))).toBe(true)
  })
  it('saves only the global strategy and preserves it when switching without a preview', async () => {
    const { writes } = await setup()
    await userEvent.click(await choice('始终创建独立副本'))
    expect(await screen.findByRole('status')).toHaveTextContent('已保存')
    expect(writes).toHaveBeenCalledWith('settings', { ...initial, independent: true, folder: 'first' })
    await userEvent.click(button('更改默认目录'))
    await userEvent.click(await screen.findByRole('button', { name: '设为默认 工作' }))
    await userEvent.click(button('确认更改'))
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    expect(writes).toHaveBeenCalledTimes(2)
    expect(writes).toHaveBeenLastCalledWith('settings', { ...initial, independent: true, folder: 'second', revision: 4 })
    expect(await choice('始终创建独立副本')).toBeChecked()
  })
  it('blocks concurrent changes and keeps the confirmed method on failure', async () => {
    const { toggle, writes } = await setup()
    let finish!: (response: Response) => void
    writes.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    const copy = await choice('始终创建独立副本')
    await userEvent.click(copy)
    expect(copy).toBeDisabled()
    expect(button('更改默认目录')).toBeDisabled()
    await userEvent.click(toggle)
    expect(writes).toHaveBeenCalledTimes(1)
    finish(failure('permission'))
    await screen.findByText(/权限不足/)
    expect(await choice('优先使用硬链接')).toBeChecked()
    expect(copy).toBeEnabled()
  })
  it.each([0, 1001, 'busy'] as const)('keeps switching available for preview result %s', async count => {
    const { writes } = await setup()
    await userEvent.click(button('更改默认目录'))
    await userEvent.click(await screen.findByRole('button', { name: '设为默认 工作' }))
    expect(await choice('仅更改默认目录')).toBeChecked()
    expect(writes).not.toHaveBeenCalled()
    writes.mockReturnValueOnce(count === 'busy' ? failure('busy') : success({ count, token: 't', bytes: 12, links: true, skipped: [] }))
    await userEvent.click(await choice('同时迁移历史文件'))
    await screen.findByText(count === 'busy' ? /正在处理文件/ : count ? /每次最多迁移/ : /没有可迁移/)
    expect(button('更改并开始迁移')).toBeDisabled()
    await userEvent.click(await choice('仅更改默认目录'))
    await userEvent.click(button('确认更改'))
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    expect(writes.mock.calls.map(([path]) => path)).toEqual(['migrations/preview', 'settings'])
  })
  it('requires a complete preview before applying a migration', async () => {
    const { writes } = await setup()
    await userEvent.click(button('更改默认目录'))
    await userEvent.click(await screen.findByRole('button', { name: '设为默认 工作' }))
    const plan = { count: 1, links: true, token: 't', bytes: 12 }
    writes.mockReturnValueOnce(success(plan))
    await userEvent.click(await choice('同时迁移历史文件'))
    expect(await screen.findByText(/请求失败/)).toBeVisible()
    expect(button('更改并开始迁移')).toBeDisabled()
    writes.mockReturnValueOnce(success({ ...plan, skipped: [] }))
    await userEvent.click(button('重新预览'))
    await screen.findByText(/可迁移 1 个文件/)
    expect(button('更改并开始迁移')).toBeEnabled()
    expect(writes.mock.calls.map(([path]) => path)).toEqual(['migrations/preview', 'migrations/preview'])
  })
  it('does not open a different task when the migration receipt is inconsistent', async () => {
    const { writes } = await setup()
    await userEvent.click(button('更改默认目录'))
    await userEvent.click(await screen.findByRole('button', { name: '设为默认 工作' }))
    writes.mockReturnValueOnce(success({ count: 1, links: true, token: 't', bytes: 12, skipped: [] }))
    await userEvent.click(await choice('同时迁移历史文件'))
    await screen.findByText(/可迁移 1 个文件/)
    writes.mockReturnValueOnce(success({ id: 'different-job' }))
    await userEvent.click(button('更改并开始迁移'))
    expect(await screen.findByText(/请求失败/)).toBeVisible()
    await userEvent.click(button('取消'))
    expect(await screen.findByText(/请刷新并核对设置/)).toBeVisible()
    expect(vi.mocked(fetch).mock.calls.some(([url]) => String(url).includes('jobs/different-job'))).toBe(false)
    expect(writes).toHaveBeenCalledTimes(2)
  })
  it('discards obsolete previews and only applies the last reviewed token', async () => {
    const { writes } = await setup({ ...initial, independent: true })
    await userEvent.click(button('更改默认目录'))
    const destination = { folder: next.id, independent: true, revision: 3 }
    for (const token of ['first', 'final']) {
      await userEvent.click(await screen.findByRole('button', { name: '设为默认 工作' }))
      writes.mockReturnValueOnce(success({ count: 1, bytes: 22, links: true, token, skipped: [{ name: 'old.pdf', problem: 'changed' }] }))
      await userEvent.click(await choice('同时迁移历史文件'))
      await screen.findByText(/可迁移 1 个文件/)
      expect(writes).toHaveBeenLastCalledWith('migrations/preview', destination)
      if (token === 'first') {
        await userEvent.click(button('取消'))
        await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
        expect(screen.queryByText(/可迁移 1 个文件/)).toBeNull()
        expect(screen.queryByRole('button', { name: '确认更改' })).toBeNull()
      }
    }
    await userEvent.click(button('更改并开始迁移'))
    await waitFor(() => expect(screen.getByRole('tab', { name: '任务' })).toHaveAttribute('aria-selected', 'true'))
    expect(writes).toHaveBeenLastCalledWith('migrations', { requestId: expect.any(String), token: 'final', destination })
    expect(writes).toHaveBeenCalledTimes(3)
  })
  it.each([true, false])('allows leaving the default folder dialog while pending (migration %s)', async migrate => {
    const { writes } = await setup()
    await userEvent.click(button('更改默认目录'))
    await userEvent.click(await screen.findByRole('button', { name: '设为默认 工作' }))
    if (migrate) {
      writes.mockReturnValueOnce(success({ count: 1, bytes: 22, links: true, token: 'checked', skipped: [] }))
      await userEvent.click(await choice('同时迁移历史文件'))
      await screen.findByText(/可迁移 1 个文件/)
    }
    let finish!: (reply: Response) => void
    writes.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    await userEvent.click(button(migrate ? '更改并开始迁移' : '确认更改'))
    await userEvent.click(await screen.findByRole('button', { name: '返回，继续处理' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    expect(await screen.findByText(/仍在处理/)).toBeVisible()
    finish(migrate ? success({ id: (writes.mock.calls.at(-1)![1] as { requestId: string }).requestId }) : failure('permission'))
    if (migrate) expect(await screen.findByRole('button', { name: '查看任务详情' })).toBeVisible()
    else expect(await screen.findByText(/目录不可写或权限不足/)).toBeVisible()
    expect(writes).toHaveBeenCalledTimes(migrate ? 2 : 1)
  })
  it('returns a located file to its original task after navigating elsewhere', async () => {
    await setup()
    const job = (id: string) => ({ ...savedJob, id, name: id + '.txt' })
    vi.mocked(fetch).mockImplementation(async url => {
      const path = String(url).split('/attachment-exports/')[1]
      if (path.startsWith('jobs?')) return success({ items: [job('one'), job('two')], accounts: [], attention: 0, next: null })
      if (path.startsWith('files?')) return success({ items: [], accounts: [], hasMore: false })
      if (path === 'jobs/summary') return success({ active: 0, attention: 0, latest: null })
      const id = path.split('/')[1].split('?')[0]
      return success({ job: job(id), hasMore: false, items: [{ ...savedItem, id: 1, name: id + '.txt', base: 'safe', originalName: 'a:b?.txt', status: 'done', location: 1, path: 'A' }] })
    })
    const tab = (name: string) => userEvent.click(screen.getByRole('tab', { name }))
    await tab('任务')
    await userEvent.click(await screen.findByText('one.txt'))
    await userEvent.click(await screen.findByRole('button', { name: '定位文件' }))
    await tab('任务')
    await userEvent.click(await screen.findByRole('button', { name: /返回任务列表/ }))
    await userEvent.click(await screen.findByText('two.txt'))
    await screen.findByText('A/two.txt')
    await tab('文件')
    await userEvent.click(await screen.findByRole('button', { name: /返回任务详情/ }))
    expect(await screen.findByText('A/one.txt')).toBeVisible()
    expect(screen.getByText('a:b?.txt')).toBeVisible()
  })
  it('retains the candidate and blocks stale submissions when another session changes settings', async () => {
    const { writes, snapshot } = await setup()
    await userEvent.click(button('更改默认目录'))
    await userEvent.click(await screen.findByRole('button', { name: '设为默认 工作' }))
    snapshot.settings = { ...initial, revision: 4, independent: true }
    writes.mockReturnValueOnce(failure('conflict'))
    await userEvent.click(button('确认更改'))
    await screen.findByText(/转存设置或挂载已变化/)
    expect(button('确认更改')).toBeDisabled()
    expect(within(screen.getByRole('dialog')).getByText('工作')).toBeVisible()
    await userEvent.click(button('取消'))
    await userEvent.click(screen.getByRole('tab', { name: '设置' }))
    expect(await choice('始终创建独立副本')).toBeChecked()
  })
  it('allows replacing a read-only default while disabled and retains the storage method', async () => {
    const { toggle, writes } = await setup({ ...initial, enabled: false, independent: true })
    writes.mockReturnValueOnce(failure('permission'))
    await userEvent.click(toggle)
    await screen.findByText(/权限不足/)
    expect(toggle).not.toBeChecked()
    await userEvent.click(button('更改默认目录'))
    await userEvent.click(await screen.findByRole('button', { name: '设为默认 工作' }))
    await userEvent.click(button('设为默认目录并启用'))
    await waitFor(() => expect(toggle).toBeChecked())
    expect(writes).toHaveBeenLastCalledWith('settings', { ...initial, independent: true, folder: next.id })
    expect(await choice('始终创建独立副本')).toBeChecked()
  })
  it.each(['directories', 'settings', 'migrations'])('does not queue %s offline or trap the dialog', async path => {
    const { writes } = await setup()
    await userEvent.click(button('更改默认目录'))
    if (path !== 'directories') await userEvent.click(await screen.findByRole('button', { name: '设为默认 工作' }))
    let submit = path === 'directories' ? button('新建目录') : button('确认更改')
    if (path === 'directories') {
      await userEvent.type(screen.getByRole('textbox'), '合同')
      submit = button('新建目录')
    } else if (path === 'migrations') {
      writes.mockReturnValueOnce(success({ count: 1, bytes: 22, links: true, token: 't', skipped: [] }))
      await userEvent.click(await choice('同时迁移历史文件'))
      await screen.findByText(/可迁移 1 个文件/)
      submit = button('更改并开始迁移')
    }
    writes.mockClear().mockRejectedValueOnce(new TypeError('offline'))
    onlineManager.setOnline(false)
    try {
      await userEvent.click(submit)
      await waitFor(() => expect(writes).toHaveBeenCalledWith(path, expect.anything()))
      await waitFor(() => expect(button('取消')).toBeEnabled())
      await userEvent.keyboard('{Escape}')
      await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    } finally {
      onlineManager.setOnline(true)
    }
    expect(writes).toHaveBeenCalledTimes(1)
    expect(screen.getAllByText('存档').some(el => !el.closest('[hidden]'))).toBe(true)
  })
  it('allows disabling while disconnected, leaving management accessible', async () => {
    const { toggle, writes } = await setup(initial, { mounted: false, problem: 'offline' })
    await userEvent.click(toggle)
    await waitFor(() => expect(toggle).not.toBeChecked())
    expect(writes).toHaveBeenCalledWith('settings', { ...initial, enabled: false, folder: old.id })
    expect(screen.getByRole('tab', { name: '文件' })).toBeEnabled()
    expect(toggle).toHaveAttribute('aria-disabled', 'true')
    expect(screen.getAllByText('存档').some(el => !el.closest('[hidden]'))).toBe(true)
  })
})
