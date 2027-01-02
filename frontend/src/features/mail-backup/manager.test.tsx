import { describe, expect, it, vi } from 'vitest'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { act, render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { examplePop3Account } from '@/features/accounts/test-fixtures'
import { OfflineStoragePane } from '@/features/settings/offline-storage-pane'
import { Library } from './library'
import { Cleanup } from './cleanup'
import { Progress } from './progress'
import { useOfflineDownload } from '@/features/mail/use-offline-download'
import { ManualBackup } from './manual'
import { BackupManager } from './manager'
import { dayBoundary } from './date'
import { fixture } from './test-fixtures'

describe('manual backup', () => {
  it('waits for the backup form before offering its search anchor', async () => {
    const { api, client } = fixture()
    let finish!: () => void
    api.sources.mockReturnValueOnce(new Promise(resolve => { finish = () => resolve([]) }))
    const { container } = render(<BackupManager client={client} api={api} />)
    const anchor = () => container.querySelector('[data-settings-anchor="offlineStorage.backups"]')
    await waitFor(() => expect(api.sources).toHaveBeenCalledOnce())
    expect(anchor()).toBeNull()
    await act(async () => { finish() })
    const start = await screen.findByRole('button', { name: '立即备份' })
    expect(anchor()).toContainElement(start)
  })

  it('keeps the search anchor with no sources and does not load a policy', async () => {
    const { api, client } = fixture()
    client.listAccounts.mockResolvedValue([])
    render(<BackupManager client={client} api={api} />)
    const empty = await screen.findByText('添加邮箱后即可备份已同步的邮件。')
    expect(empty.closest('[data-settings-anchor]')).toHaveAttribute('data-settings-anchor', 'offlineStorage.backups')
    expect(api.policy).not.toHaveBeenCalled()
    expect(api.preview).not.toHaveBeenCalled()
  })

  it('recovers from a failed read without submitting a task', async () => {
    const { api, client } = fixture()
    const user = userEvent.setup()
    api.sources.mockRejectedValueOnce(new Error('offline'))
    render(<BackupManager client={client} api={api} />)
    expect(await screen.findByRole('alert')).toHaveTextContent('请刷新后重试')
    await user.click(screen.getByRole('button', { name: '刷新' }))
    expect(await screen.findByRole('button', { name: '立即备份' })).toBeVisible()
    expect(api.sources).toHaveBeenCalledTimes(2)
    expect(api.start).not.toHaveBeenCalled()
    expect(api.updatePolicy).not.toHaveBeenCalled()
  })

  it('offers only all dates or one start day in the folder shortcut', async () => {
    const { account, api } = fixture()
    render(<ManualBackup quick api={api} account={account} folderId="Archive" onStarted={vi.fn()} />)
    expect(await screen.findByRole('radio', { name: '指定日期' })).toBeVisible()
    expect(screen.getAllByRole('radio')).toHaveLength(2)
    expect(screen.queryByRole('radio', { name: '从现在开始' })).toBeNull()
    expect(api.policy).not.toHaveBeenCalled()
    expect(api.preview).toHaveBeenCalledWith(expect.objectContaining({ folderIds: ['Archive'] }))
  })

  it('locates the mailbox and keeps the saved policy when opened from a folder', async () => {
    const { client, account, api, policy } = fixture()
    const user = userEvent.setup()
    const since = '2026-07-01T00:00:00.000Z'
    api.policy.mockResolvedValue({ ...policy, state: 'enabled', folderIds: ['INBOX', 'Sent'], since, timeZone: 'UTC' })
    render(<BackupManager client={client} api={api} focus={{ accountId: account.id, folderId: 'Archive' }} />)
    const start = await screen.findByRole('button', { name: '立即备份' })
    await waitFor(() => expect(start).toBeEnabled())
    await user.click(screen.getByText('查看范围明细'))
    expect(screen.getByText(/已知大小 未知/)).toBeVisible()
    expect(api.start).not.toHaveBeenCalled()
    await user.click(start)
    expect(await screen.findByText('本轮已完成')).toBeVisible()
    expect(api.start).toHaveBeenCalledExactlyOnceWith(expect.any(String), { accountId: account.id, mailboxSourceId: account.mailboxSourceId, binding: null, folderIds: ['INBOX', 'Sent'], since, timeZone: 'UTC' })
    expect(client.backupFolderToLocal).not.toHaveBeenCalled()
  })
  it('reopens an existing run without submitting it again', async () => {
    const { client, account, api } = fixture()
    api.sources.mockResolvedValue([{ damaged: 0, historical: 0, removed: 0, trashed: 0, collectionId: 'collection', sourceId: 'source', accountId: account.id, sourceVersion: 1, displayName: account.displayName, address: account.emailAddress, backend: 'imapSmtp', detachedAt: null, latestRun: 'job', copies: 1, bytes: 123, lastSavedAt: null, folders: [] }])
    render(<BackupManager client={client} api={api} />)
    expect(await screen.findByText('本轮已完成')).toBeVisible()
    expect(api.run).toHaveBeenCalledWith('job')
    expect(api.start).not.toHaveBeenCalled()
    expect(screen.getByRole('checkbox', { name: '收件箱' })).toBeChecked()
    expect(screen.getByRole('checkbox', { name: '已发送' })).toBeChecked()
    expect(screen.getByRole('checkbox', { name: '归档' })).toBeChecked()
  })
  it('keeps the manual result on refresh and drops it after a mailbox replacement', async () => {
    const { account, client, api } = fixture()
    const user = userEvent.setup()
    render(<BackupManager client={client} api={api} />)
    const start = await screen.findByRole('button', { name: '立即备份' })
    await waitFor(() => expect(start).toBeEnabled())
    await user.click(start)
    expect(await screen.findByText('本轮已完成')).toBeVisible()
    await user.click(screen.getByRole('button', { name: '刷新' }))
    expect(screen.getByText('本轮已完成')).toBeVisible()
    client.listAccounts.mockResolvedValue([{ ...account, mailboxSourceId: 'replacement' }])
    api.scope.mockResolvedValue({ ...await api.scope(account.id), mailboxSourceId: 'replacement' })
    await user.click(screen.getByRole('button', { name: '刷新' }))
    await waitFor(() => expect(screen.queryByText('本轮已完成')).toBeNull())
    expect(api.start).toHaveBeenCalledTimes(1)
  })
  it('distinguishes coverage from task totals and invalidates a missing start day', async () => {
    const { api, account, client } = fixture()
    const user = userEvent.setup()
    api.preview.mockResolvedValue({ ...await api.preview({ accountId: account.id, mailboxSourceId: account.mailboxSourceId,
      folderIds: [], since: null, timeZone: null, binding: null }), protectedCopies: 8, failed: 1, waiting: 1, positions: 99 })
    render(<BackupManager client={client} api={api} />)
    const bar = await screen.findByRole('progressbar')
    expect(bar).toHaveAttribute('aria-valuenow', '8')
    expect(bar).toHaveAttribute('aria-valuemax', '10')
    await user.click(screen.getByRole('radio', { name: '指定日期' }))
    expect(screen.queryByRole('progressbar')).toBeNull()
    expect(screen.getByRole('button', { name: '立即备份' })).toBeDisabled()
    await user.click(screen.getByRole('radio', { name: '自动备份' }))
    expect(screen.getByRole('button', { name: '开启自动备份' })).toBeDisabled()
    expect(screen.getByText('请选择起始日期')).toBeVisible()
    expect(api.start).not.toHaveBeenCalled()
  })
  it('uses local midnight for both date boundaries', () => {
    expect(dayBoundary('2026-12-31')).toEqual(new Date(2026, 11, 31).toISOString())
    expect(dayBoundary('2026-12-31', true)).toEqual(new Date(2027, 0, 1).toISOString())
  })
})
describe('managed mail storage', () => {
  it.each([
    ['keepForever', '收信后保留服务器上的邮件。'],
    ['deleteAfterFetch', '收信后立即从服务器删除邮件。'],
    ['deleteAfterDays', '邮件在服务器保留 7 天后删除。'],
  ] as const)('explains the actual POP3 setting for %s', async (leaveOnServer, message) => {
    const { api, client } = fixture()
    const account = examplePop3Account()
    account.pop3.leaveOnServer = leaveOnServer
    if (leaveOnServer === 'deleteAfterDays') account.pop3.leaveOnServerDays = 7
    client.listAccounts.mockResolvedValue([account])
    api.scope.mockResolvedValue({ ...await api.scope(account.id), backend: 'pop3', accountId: account.id,
      mailboxSourceId: account.mailboxSourceId, canFetchOriginal: false, canPrefetch: false })
    render(<BackupManager client={client} api={api} />)
    expect(await screen.findByText(message)).toBeVisible()
    expect(screen.getByText(/备份只使用已收到的 POP3 本地原件/)).toBeVisible()
    expect(screen.queryByText(/先删服/)).toBeNull()
  })

  it('keeps a custom folder name while submitting its stable id', async () => {
    const { api, client, account } = fixture()
    const name = 'Shared/2026/' + 'Archive'.repeat(15)
    api.scope.mockResolvedValue({ ...await api.scope(account.id), folders: [
      { id: 'stable', name, role: 'other', selectedByDefault: true, onDemand: false },
    ] })
    render(<BackupManager client={client} api={api} />)
    await userEvent.setup().click(await screen.findByRole('button', { name: '展开 自建及其他文件夹' }))
    expect(await screen.findByRole('checkbox', { name })).toBeChecked()
    expect(api.preview).toHaveBeenCalledWith(expect.objectContaining({ folderIds: ['stable'] }))
  })

  it('writes only the reviewed source and prefetch field', async () => {
    const { client, api, account } = fixture()
    const user = userEvent.setup()
    render(<BackupManager client={client} api={api} />)
    await user.click(await screen.findByRole('combobox', { name: '此邮箱预取范围' }))
    await user.click(await screen.findByRole('option', { name: '仅打开时加载' }))
    await waitFor(() => expect(api.updateWindow).toHaveBeenCalledWith({ accountId: account.id, mailboxSourceId: account.mailboxSourceId, expected: account.offlineWindow ?? null, window: 'off' }))
    expect(client.updateProfile).not.toHaveBeenCalled()
  })
  it('uses the server clock and cannot start a one-off job for a future-only selection', async () => {
    const { api, client, account } = fixture()
    const user = userEvent.setup()
    render(<BackupManager client={client} api={api} />)
    await user.click(await screen.findByRole('radio', { name: '自动备份' }))
    await user.click(screen.getByRole('radio', { name: '从现在开始' }))
    expect(screen.queryByRole('button', { name: '立即备份' })).toBeNull()
    await user.click(screen.getByRole('button', { name: '开启自动备份' }))
    await waitFor(() => expect(api.updatePolicy).toHaveBeenCalledExactlyOnceWith({
      requestId: expect.any(String), action: 'enable', version: 0, fromNow: true,
      selection: { accountId: account.id, mailboxSourceId: account.mailboxSourceId, binding: null,
        folderIds: ['INBOX', 'Sent', 'Archive'], since: null, timeZone: expect.any(String) },
    }))
    expect(api.start).not.toHaveBeenCalled()
  })

  it('pauses the saved selection, rejects stale edits and resumes only after reload', async () => {
    const { api, client, policy } = fixture()
    const user = userEvent.setup()
    const saved = { ...policy, state: 'enabled' as const, version: 2, folderIds: ['Sent'], since: new Date(0).toISOString(), timeZone: 'Unknown/Zone' }
    api.policy.mockResolvedValue(saved)
    render(<BackupManager client={client} api={api} />)
    await user.click(await screen.findByRole('radio', { name: '自动备份' }))
    const archive = await screen.findByRole('checkbox', { name: '归档' })
    expect(screen.queryByRole('button', { name: '应用所选范围' })).toBeNull()
    await user.click(archive)
    expect(screen.getByRole('button', { name: '应用所选范围' })).toBeInTheDocument()
    api.policy.mockResolvedValue({ ...saved, state: 'paused', version: 4 })
    await user.click(screen.getByRole('button', { name: '暂停自动备份' }))
    expect(await screen.findByText(/其他设备已更新/)).toBeVisible()
    expect(api.updatePolicy).toHaveBeenCalledWith(expect.objectContaining({ action: 'pause', version: 2, selection: expect.objectContaining({ folderIds: ['Sent'] }) }))
    await user.click(screen.getByRole('button', { name: '重新载入' }))
    expect(screen.getByRole('checkbox', { name: '归档' })).not.toBeChecked()
    await user.click(await screen.findByRole('button', { name: '恢复自动备份' }))
    await waitFor(() => expect(api.updatePolicy).toHaveBeenLastCalledWith(expect.objectContaining({ action: 'resume', version: 4 })))
  })

  it('explains why a historical run cannot retry without hiding failures', async () => {
    const { api, run } = fixture()
    api.failures.mockResolvedValue([])
    api.run.mockResolvedValue({ ...run, state: 'partial', automatic: true, failed: 1, retryBlockedReason: 'sourceDetached' })
    render(<Progress api={api} id="job" />)
    expect(await screen.findByText('邮箱来源已移除，仅保留任务记录。')).toBeVisible()
    expect(screen.queryByText('重试可恢复项')).toBeNull()
  })

  it('keeps over-limit items visible after the five waiting items succeed', async () => {
    const { api, run } = fixture()
    const user = userEvent.setup()
    api.failures.mockResolvedValue([])
    const active = { ...run, state: 'running' as const, registered: 10000, saved: 9980, waiting: 5, failed: 15, retryable: 5 }
    api.run.mockResolvedValue(active)
    api.retry.mockResolvedValue({ ...active, version: 3, state: 'partial', waiting: 0, retryable: 0, saved: 9985 })
    render(<Progress api={api} id="job" />)
    expect(await screen.findByText(/尚未备份 20 封/)).toBeVisible()
    await user.click(screen.getByRole('button', { name: '重试可恢复项' }))
    expect(await screen.findByText(/尚未备份 15 封/)).toBeVisible()
    expect(screen.queryByText('本轮已完成')).toBeNull()
    expect(screen.queryByText('重试可恢复项')).toBeNull()
  })

  it('reads back the applied settings and remaining cache after partial failure', async () => {
    const { api, client, account } = fixture()
    const user = userEvent.setup()
    client.listAccounts.mockResolvedValue([{ ...account, offlineWindow: 'all' }])
    client.getOfflineStorage.mockResolvedValue({ totalBytes: 512, totalMessages: 2, folders: [] })
    client.clearAllOfflineCache.mockImplementation(async () => {
      client.listAccounts.mockResolvedValue([{ ...account, offlineWindow: null }])
      throw new Error('disk busy')
    })
    render(<OfflineStoragePane client={{ ...client, backups: api }} />)
    await user.click(await screen.findByRole('button', { name: '清除全部离线缓存' }))
    expect(await screen.findByText(/以下邮箱将改为使用默认范围/)).toHaveTextContent(account.emailAddress)
    await user.click(screen.getByRole('button', { name: '清除全部' }))
    expect(await screen.findByText(/仍启用的账号覆盖有 0 个。缓存从 2 封变为 2 封/)).toBeVisible()
    expect(client.clearAllOfflineCache).toHaveBeenCalledOnce()
    expect(client.onOfflineDownload).not.toHaveBeenCalled()
  })

  it('never polls or subscribes to folder downloads with the server capability', () => {
    const { api, client } = fixture()
    const web = { ...client, backups: api }
    function Monitor({ managed }: { managed: boolean }) {
      useOfflineDownload(managed ? web : client)
      return null
    }
    const ui = render(<Monitor managed />)
    expect(client.listFolderOfflineStatus).not.toHaveBeenCalled()
    expect(client.onOfflineDownload).not.toHaveBeenCalled()
    ui.rerender(<Monitor managed={false} />)
    expect(client.listFolderOfflineStatus).toHaveBeenCalledOnce()
    expect(client.onOfflineDownload).toHaveBeenCalledOnce()
  })
})
describe('choosing a backup destination', () => {
  const previous = { collectionId: 'old-group', sourceId: 'old-source', version: 2 }
  const active = { collectionId: previous.collectionId, sourceId: 'new-source', version: 1 }
  async function history() {
    const { account, client, api } = fixture()
    const scope = await api.scope(account.id)
    api.scope.mockResolvedValue({ ...scope, destinations: { previousSourceId: null, candidates: [previous] } })
    api.sources.mockResolvedValue([{ ...previous, sourceVersion: 2, damaged: 0, historical: 0, removed: 2, trashed: 0,
      accountId: null, displayName: 'Old account', address: account.emailAddress, backend: 'ews',
      detachedAt: '2026-01-10T00:00:00Z', latestRun: null, copies: 2, bytes: 800, lastSavedAt: null, folders: [] }])
    const user = userEvent.setup()
    render(<BackupManager client={client} api={api} focus={{ accountId: account.id, folderId: 'Archive' }} />)
    return { account, api, user, scope }
  }

  it('preserves folder and date drafts across a visit to a historical source', async () => {
    const { user, account } = await history()
    await user.click(await screen.findByRole('checkbox', { name: '收件箱' }))
    await user.click(screen.getByRole('radio', { name: '指定日期' }))
    await user.click(screen.getByRole('combobox', { name: '邮箱或历史来源' }))
    await user.click(await screen.findByRole('option', { name: /历史备份/ }))
    await user.click(await screen.findByRole('combobox', { name: '邮箱或历史来源' }))
    await user.click(await screen.findByRole('option', { name: account.displayName + ' · ' + account.emailAddress }))
    expect(await screen.findByRole('checkbox', { name: '收件箱' })).not.toBeChecked()
    expect(screen.getByRole('radio', { name: '指定日期' })).toBeChecked()
  })

  it('keeps history browsable without applying a policy to the detached source', async () => {
    const { user, api } = await history()
    await user.click(await screen.findByRole('combobox', { name: '邮箱或历史来源' }))
    await user.click(await screen.findByRole('option', { name: /历史备份/ }))
    const browse = await screen.findByRole('button', { name: '浏览备份' })
    expect(browse).toBeVisible()
    await waitFor(() => expect(screen.getByRole('combobox', { name: '邮箱或历史来源' })).toHaveFocus())
    expect(browse.closest('[data-settings-anchor]')).toHaveAttribute('data-settings-anchor', 'offlineStorage.backups')
    expect(screen.queryByRole('button', { name: '立即备份' })).toBeNull()
    expect(screen.queryByRole('button', { name: '开启自动备份' })).toBeNull()
    expect(api.updatePolicy).not.toHaveBeenCalled()
    expect(api.start).not.toHaveBeenCalled()
  })

  it('retains the folder after cancellation and requires a separate start after continuing', async () => {
    const { account, api, user, scope } = await history()
    api.choose.mockImplementation(async () => {
      api.scope.mockResolvedValue({ ...scope, binding: active })
      return active
    })
    // The management entry highlights Archive. Only a user edit narrows the draft.
    await user.click(await screen.findByRole('checkbox', { name: '收件箱' }))
    await user.click(screen.getByRole('checkbox', { name: '已发送' }))
    await user.click(await screen.findByRole('button', { name: '取消选择' }))
    expect(api.choose).not.toHaveBeenCalled()
    await user.click(screen.getByRole('radio', { name: '自动备份' }))
    await user.click(screen.getByRole('radio', { name: '从现在开始' }))
    expect(screen.getByRole('button', { name: '开启自动备份' })).toBeDisabled()
    await user.click(screen.getByRole('radio', { name: '备份一次' }))
    await user.click(screen.getByRole('radio', { name: '不限日期' }))
    await user.click(screen.getByRole('button', { name: '等待确认备份去向' }))
    await user.click(screen.getByRole('button', { name: '接续这份备份' }))
    expect(api.choose).toHaveBeenCalledExactlyOnceWith({ requestId: expect.any(String), accountId: account.id,
      mailboxSourceId: scope.mailboxSourceId, previousSourceId: null, history: previous })
    const start = screen.getByRole('button', { name: '立即备份' })
    await waitFor(() => expect(start).toBeEnabled())
    expect(api.start).not.toHaveBeenCalled()
    expect(api.updatePolicy).not.toHaveBeenCalled()
    await user.click(start)
    await waitFor(() => expect(api.start).toHaveBeenCalledWith(expect.any(String), expect.objectContaining({ folderIds: ['Archive'], binding: active })))
  })

  it('requires a reload when another device chose the destination', async () => {
    const { api, user, scope } = await history()
    await screen.findByRole('button', { name: '接续这份备份' })
    api.scope.mockResolvedValue({ ...scope, binding: active })
    await user.click(screen.getByRole('button', { name: '刷新' }))
    expect(await screen.findByText(/其他设备已更新/)).toBeVisible()
    expect(screen.getByRole('button', { name: '立即备份' })).toBeDisabled()
    expect(api.choose).not.toHaveBeenCalled()
  })
})
describe('backup date ranges', () => {
  const ref = { collectionId: 'group', sourceId: 'source', sourceVersion: 2 }
  const source = { ...ref, damaged: 0, historical: 0, removed: 0, trashed: 0, accountId: 'a', displayName: 'Test',
    address: 'example@test.invalid', backend: 'imapSmtp', detachedAt: null, latestRun: null, copies: 1, bytes: 100,
    lastSavedAt: null, folders: [{ folderId: 'sent', path: 'Custom' }] }
  const day = new Date()
  const today = day.toLocaleDateString('zh-CN', { dateStyle: 'long' })
  const next = new Date(day.getFullYear(), day.getMonth(), day.getDate() + 1)
  const midnight = new Date(day.getFullYear(), day.getMonth(), day.getDate()).toISOString()
  async function pick(user: ReturnType<typeof userEvent.setup>, label: string, name = today) {
    await user.click(screen.getByRole('button', { name: label }))
    await user.click(await screen.findByRole('button', { name }))
  }

  it.each(['cleanup', 'version', 'source', 'failure'])('retires an open grant on %s and does not resurrect it on refresh', async change => {
    const { api, client } = fixture()
    const user = userEvent.setup()
    const cache = new QueryClient({ defaultOptions: { queries: { retry: false } } })
    const entry = { copy: { ...ref, copyId: 'letter', version: 7 }, folders: [], size: 1024, indexed: true, health: 'healthy',
      header: { subject: 'Quarterly report', from: { address: 'sender@example.test' }, to: [], cc: [] } }
    const page = { items: [entry], next: null }
    api.library.mockResolvedValue(page)
    api.read.mockResolvedValue({ documentToken: 'grant-7', detail: { text: 'Body of report', attachments: [] } })
    render(<QueryClientProvider client={cache}><Library api={api} client={client} source={source} close={vi.fn()} /></QueryClientProvider>)
    const row = await screen.findByRole('button', { name: /Quarterly report/ })
    row.focus()
    await user.keyboard('{Enter}')
    expect(await screen.findByText('Body of report')).toBeVisible()
    expect(screen.getByRole('button', { name: '导出 EML 原文' })).toBeEnabled()
    if (change === 'failure') api.library.mockRejectedValueOnce(new Error('offline'))
    else if (change === 'cleanup') api.library.mockResolvedValueOnce({ items: [], next: null })
    else api.library.mockResolvedValueOnce({ items: [{ ...entry, copy: { ...entry.copy, [change === 'version' ? 'version' : 'sourceVersion']: 8 } }], next: null })
    const refresh = () => act(async () => { await cache.invalidateQueries({ queryKey: ['mail-backup'] }) })
    await refresh()
    await waitFor(() => expect(client.releaseBody).toHaveBeenCalledWith('letter', 'grant-7'))
    expect(screen.queryByRole('heading', { name: 'Quarterly report' })).toBeNull()
    expect(screen.queryByRole('button', { name: '导出 EML 原文' })).toBeNull()
    expect(screen.queryByText('Body of report')).toBeNull()
    if (change === 'cleanup' || change === 'failure') {
      expect(screen.queryByRole('button', { name: /Quarterly report/ })).toBeNull()
      expect(screen.getByRole('group', { name: '备份库' })).toHaveFocus()
    } else expect(row).toHaveFocus()
    await refresh()
    expect(await screen.findByRole('button', { name: /Quarterly report/ })).toHaveAttribute('aria-pressed', 'false')
    expect(client.releaseBody).toHaveBeenCalledTimes(1)
    expect(api.read).toHaveBeenCalledTimes(1)
    expect(api.download).not.toHaveBeenCalled()
  })

  it('includes the final day for search and exports the complete folder independently', async () => {
    const { api, client } = fixture()
    const user = userEvent.setup()
    api.library.mockResolvedValue({ items: [], next: null })
    render(<Library api={api} client={client} source={source} close={vi.fn()} />)
    await user.click(screen.getByRole('combobox', { name: '原文件夹' }))
    await user.click(await screen.findByRole('option', { name: 'Custom' }))
    await user.type(screen.getByRole('searchbox'), ' Report ')
    await pick(user, '起始日期')
    await pick(user, '结束日期（含当天）')
    await user.click(screen.getByRole('button', { name: '搜索' }))
    await waitFor(() => expect(api.library).toHaveBeenLastCalledWith({ ...ref, folderId: 'sent', text: 'Report', since: midnight, until: next.toISOString() }, null))
    await user.click(screen.getByRole('button', { name: '导出整个文件夹为 MBOX' }))
    await waitFor(() => expect(api.download).toHaveBeenCalledExactlyOnceWith({ kind: 'mbox', query: { ...ref, folderId: 'sent' } }))
  })

  it('requires a later, exclusive end date for cleanup', async () => {
    const { api } = fixture()
    const user = userEvent.setup()
    render(<Cleanup api={api} sources={[source]} source={source} />)
    await user.click(screen.getByRole('button', { name: '清理备份' }))
    await pick(user, '起始日期（含当天）')
    await pick(user, '截止日期（不含当天）')
    const preview = screen.getByRole('button', { name: '预览清理范围' })
    expect(preview).toBeDisabled()
    await pick(user, '截止日期（不含当天）', next.toLocaleDateString('zh-CN', { dateStyle: 'long' }))
    await user.click(preview)
    await waitFor(() => expect(api.previewCleanup).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ since: midnight, until: next.toISOString() })))
    expect(api.confirmCleanup).not.toHaveBeenCalled()
  })
})

describe('backup cleanup', () => {
  it('freezes the source and asks separately about possibly unique copies', async () => {
    const { client, account, api } = fixture()
    const user = userEvent.setup()
    api.sources.mockResolvedValue([{ damaged: 0, historical: 0, removed: 0, trashed: 0, collectionId: 'group', sourceId: 'source', accountId: account.id, sourceVersion: 2, displayName: account.displayName, address: account.emailAddress, backend: 'imapSmtp', detachedAt: null, latestRun: null, copies: 10000, bytes: 123, lastSavedAt: null, folders: [{ folderId: 'a', path: 'Archive' }] }])
    api.previewCleanup.mockResolvedValue({ id: 'preview', version: 1, expiresAt: new Date().toISOString(), present: 6000, deleted: 3000, unknown: 1000, undated: 1, shared: 2, otherFolders: ['Work', 'Contract'], folderPaths: ['Archive', 'Old'], policies: [{ sourceId: 'source', count: 1, unknown: 1, folderIds: ['a'], paused: false, since: null, change: null, adjustBlockedReason: 'folderUnavailable' }] })
    api.confirmCleanup.mockResolvedValue('preview')
    render(<BackupManager client={client} api={api} />)
    await user.click(await screen.findByRole('button', { name: '清理备份' }))
    await user.click(screen.getByRole('combobox', { name: '原文件夹' }))
    await user.click(await screen.findByRole('option', { name: 'Archive' }))
    await user.click(screen.getByRole('button', { name: '预览清理范围' }))
    expect(await screen.findByText('移入备份回收站 6000 封，保留 4003 封')).toBeVisible()
    expect(screen.getByText('Work')).toBeVisible()
    expect(screen.getByText('Contract')).toBeVisible()
    expect(api.previewCleanup).toHaveBeenCalledWith(expect.objectContaining({ scope: { kind: 'source', binding: { sourceId: 'source', collectionId: 'group', version: 2 }, folderId: 'a' } }))
    const deleted = screen.getByRole('checkbox', { name: /原信已删除/ })
    const unknown = screen.getByRole('checkbox', { name: /无法确认原信状态/ })
    await user.click(deleted)
    expect(screen.getByText('这些备份可能是仅存的副本。')).toBeVisible()
    expect(screen.getByRole('button', { name: '移入回收站 9000 封' })).toBeEnabled()
    await user.click(deleted)
    expect(screen.queryByText(/可能再次备份/)).not.toBeInTheDocument()
    expect(screen.getByText('Archive · Old')).toBeVisible()
    await user.click(unknown)
    expect(screen.getByText(/可能再次备份/)).toBeVisible()
    expect(screen.getByText(/自动备份范围中有已失效的文件夹/)).toBeVisible()
    expect(screen.queryByText('一并应用以上策略调整')).toBeNull()
    expect(screen.getByRole('button', { name: '移入回收站 7000 封' })).toBeEnabled()
    await user.click(deleted)
    expect(api.confirmCleanup).not.toHaveBeenCalled()
    await user.click(screen.getByRole('button', { name: '移入回收站 10000 封' }))
    await waitFor(() => expect(api.confirmCleanup).toHaveBeenCalledExactlyOnceWith({ count: 10000, action: 'trash', adjust: false, deleted: true, unknown: true, present: true, version: 1, id: 'preview' }))
    expect(await screen.findByText('暂无清理记录。')).toBeVisible()
  })
})
describe('irreversible backup changes', () => {
  it('cancels retention without changing it and confirms only the reviewed version', async () => {
    const { api } = fixture()
    const user = userEvent.setup()
    api.previewRetention.mockResolvedValue({ id: 'impact', version: 1, days: 7, impact: { eligible: 6, deleted: 3, unknown: 1 } })
    api.confirmRetention.mockResolvedValue({ version: 2, days: 7 })
    render(<Cleanup api={api} sources={[]} />)
    await user.click(await screen.findByRole('button', { name: '备份回收站' }))
    const period = await screen.findByRole('combobox', { name: '保留期限' })
    expect(period).toHaveTextContent('永久保留')
    for (const action of ['取消修改', '确认保存期限']) {
      await user.click(period)
      await user.click(await screen.findByRole('option', { name: '7 天' }))
      await user.click(screen.getByRole('button', { name: '预览期限影响' }))
      expect(await screen.findByText(/立即到期.*删除 6.*保留 3.*保留 1/)).toBeVisible()
      expect(api.confirmRetention).not.toHaveBeenCalled()
      await user.click(screen.getByRole('button', { name: action }))
      if (action === '取消修改') expect(period).toHaveTextContent('永久保留')
    }
    expect(api.confirmRetention).toHaveBeenCalledExactlyOnceWith({ id: 'impact', version: 1, days: 7 })
  })

  it('polls just the running batch and refreshes history once on completion', async () => {
    const { api } = fixture()
    const user = userEvent.setup()
    const batch = { id: 'active', version: 1, running: true, confirmedAt: new Date().toISOString(),
      selection: { scope: { kind: 'all' }, action: 'trash' }, logicalBytes: 0, storedBytes: 0, releasedBytes: 0 }
    const done = { ...batch, running: false, version: 2 }
    api.batches.mockResolvedValueOnce([batch, { ...done, id: 'old' }]).mockResolvedValue([done])
    render(<Cleanup api={api} sources={[]} />)
    await user.click(await screen.findByRole('button', { name: '备份回收站' }))
    await waitFor(() => expect(api.batches.mock.calls).toEqual([[null], [null, 'active'], [null]]))
  })

  it('reviews only the selected batch and clears the acknowledgement when risk groups change', async () => {
    const { api } = fixture()
    const user = userEvent.setup()
    api.batches.mockResolvedValue([{ id: 'batch', version: 4, confirmedAt: new Date().toISOString(), selection: { scope: { kind: 'all' }, action: 'trash' },
      remaining: 2, logicalBytes: 120, storedBytes: 60, releasedBytes: 0 }])
    api.previewCleanup.mockResolvedValue({ id: 'review', version: 1, expiresAt: new Date().toISOString(), present: 1, deleted: 0, unknown: 1, undated: 0, shared: 0, otherFolders: [], policies: [] })
    api.confirmCleanup.mockResolvedValue('done')
    render(<Cleanup api={api} sources={[]} />)
    await user.click(await screen.findByRole('button', { name: '备份回收站' }))
    await user.click(await screen.findByRole('button', { name: '预览本批永久删除范围' }))
    expect(api.previewCleanup).toHaveBeenCalledExactlyOnceWith({ scope: { kind: 'trashBatch', batchId: 'batch', version: 4 }, action: 'permanent', since: null, until: null, timeZone: null })
    expect(await screen.findByRole('button', { name: '永久删除 1 封' })).toBeDisabled()
    await user.click(screen.getByRole('checkbox', { name: /无法恢复/ }))
    await user.click(screen.getByRole('checkbox', { name: /无法确认原信状态/ }))
    expect(screen.getByRole('button', { name: '永久删除 2 封' })).toBeDisabled()
    expect(api.confirmCleanup).not.toHaveBeenCalled()
    await user.click(screen.getByRole('checkbox', { name: /无法恢复/ }))
    await user.click(screen.getByRole('button', { name: '永久删除 2 封' }))
    expect(api.confirmCleanup).toHaveBeenCalledExactlyOnceWith({ id: 'review', version: 1, action: 'permanent', present: true, deleted: false, unknown: true, adjust: false, count: 2 })
  })
})
it('can cancel an older manual task after a later automatic receipt arrives', async () => {
  const { client, account, api, run } = fixture()
  api.sources.mockResolvedValue([{ damaged: 0, historical: 0, removed: 0, trashed: 0, collectionId: 'group', sourceId: 'source', accountId: account.id, sourceVersion: 2, displayName: account.displayName, address: account.emailAddress, backend: 'imapSmtp', detachedAt: null, latestRun: 'automatic', copies: 1, bytes: 123, lastSavedAt: null, folders: [] }])
  api.runs.mockResolvedValue([
    { id: 'automatic', state: 'complete', automatic: true, createdAt: '2026-12-31T00:02:00Z' },
    { id: 'old', state: 'running', automatic: false, createdAt: '2026-12-31T00:01:00Z' },
  ])
  api.run.mockImplementation(async id => id === 'old' ? { ...run, id, state: 'running' } : { ...run, id, automatic: true })
  api.cancel.mockResolvedValue({ ...run, id: 'old', state: 'cancelled' })
  const user = userEvent.setup()
  render(<BackupManager client={client} api={api} />)
  const history = await screen.findByRole('combobox', { name: '备份任务记录' })
  await user.click(history)
  await user.click(await screen.findByRole('option', { name: /手动备份/ }))
  await user.click(await screen.findByRole('button', { name: '取消本轮' }))
  await waitFor(() => expect(api.cancel).toHaveBeenCalledWith('old'))
  expect(history).toHaveTextContent('手动备份')
  await user.click(screen.getByRole('button', { name: '立即备份' }))
  await waitFor(() => expect(api.run).toHaveBeenCalledWith('job'))
  expect(screen.queryByRole('button', { name: '取消本轮' })).toBeNull()
})
