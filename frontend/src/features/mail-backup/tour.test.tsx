import { afterEach, describe, expect, it, vi } from 'vitest'
import { fireEvent, render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import * as host from '@/lib/host'
import { SettingsDialog } from '@/features/settings/settings-dialog'
import { exampleAccount, examplePop3Account } from '@/features/accounts/test-fixtures'
import { fixture } from './test-fixtures'

afterEach(() => vi.restoreAllMocks())

function open(data = fixture(), web = true) {
  const { api, client } = data
  vi.spyOn(host, 'supports').mockImplementation(name => web && name === 'mailBackups')
  const close = vi.fn()
  render(<SettingsDialog client={{ ...client, backups: api }} target={{ section: 'offlineStorage' }} onClose={close} />)
  const user = userEvent.setup()
  const click = async (name: string) => user.click(await screen.findByRole('button', { name }))
  const noWrites = () => {
    for (const action of [api.start, api.updatePolicy, api.choose, api.retry, api.cancel, api.updateWindow, api.previewCleanup,
      api.confirmCleanup, api.restore, api.previewRetention, api.confirmRetention, api.download, client.updateSettings, client.clearAllOfflineCache]) {
      expect(action).not.toHaveBeenCalled()
    }
  }
  return { user, api, click, close, noWrites }
}

describe('storage settings search', () => {
  it('checks cache availability again when settings reopen after account changes', async () => {
    const { client, api, account } = fixture()
    const pop = examplePop3Account({ id: 'pop' })
    vi.spyOn(host, 'supports').mockImplementation(name => name === 'mailBackups')
    const dialog = (open: boolean) => <SettingsDialog client={{ ...client, backups: api }}
      target={open ? { section: 'general' } : null} onClose={vi.fn()} />
    const { rerender } = render(dialog(false))
    const user = userEvent.setup()
    for (const [index, accounts] of [[pop], [pop, account], [pop]].entries()) {
      client.listAccounts.mockResolvedValue(accounts)
      rerender(dialog(true))
      await waitFor(() => expect(client.listAccounts).toHaveBeenCalledTimes(index + 1))
      const input = await screen.findByRole('combobox', { name: '搜索设置' })
      await user.type(input, '离线缓存总占用')
      const result = document.querySelector('[data-settings-search-option="offlineStorage.total"]')
      expect(!!result).toBe(accounts.length === 2)
      rerender(dialog(false))
      await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    }
  })

  it.each(['empty', 'local', 'POP3', 'IMAP'])('only offers visible cache controls for %s', async mode => {
    const { client, api, account } = fixture()
    const local = exampleAccount({ id: 'local', authentication: { kind: 'local' } })
    client.listAccounts.mockResolvedValue(mode === 'empty' ? [] : mode === 'local' ? [local]
      : mode === 'POP3' ? [examplePop3Account()] : [account])
    vi.spyOn(host, 'supports').mockImplementation(name => name === 'mailBackups')
    render(<SettingsDialog client={{ ...client, backups: api }} target={{ section: 'general' }} onClose={vi.fn()} />)
    const user = userEvent.setup()
    const input = await screen.findByRole('combobox', { name: '搜索设置' })
    async function offered(label: string, id: string) {
      await user.clear(input)
      await user.type(input, label)
      return !!document.querySelector('[data-settings-search-option="offlineStorage.' + id + '"]')
    }
    expect(await offered('备份设置', 'backups')).toBe(true)
    expect(await offered('离线下载时间范围', 'syncOfflineCache')).toBe(true)
    expect(await offered('提前下载离线邮件', 'reading')).toBe(mode === 'IMAP')
    expect(await offered('离线缓存总占用', 'total')).toBe(mode === 'IMAP')
    expect(await offered('按文件夹占用', 'folders')).toBe(mode === 'IMAP')
  })
})

describe('backup tour', () => {
  it('practices nested folders and bulk confirmation with no mailbox writes', async () => {
    const { click, user, noWrites } = open()
    await screen.findByText('立即备份')
    await click('操作引导')
    await click('其他教程')
    await click('怎样一次设置多个邮箱？')
    await click('用示例练习')
    await click('全选邮箱')
    await click('展开 自建及其他文件夹')
    await user.click(screen.getByRole('checkbox', { name: '春季画册' }))
    expect(screen.getByRole('checkbox', { name: '客户项目' })).toBePartiallyChecked()
    await click('模拟核对')
    expect(screen.getByText(/客户项目 .*城市展览/)).not.toHaveTextContent('春季画册')
    await click('模拟确认')
    await screen.findByText(/已模拟提交 2 个邮箱/)
    noWrites()
  })

  it('leaves desktop settings unchanged', async () => {
    open(fixture(), false)
    await screen.findByRole('button', { name: '立即备份' })
    expect(screen.queryByRole('button', { name: '操作引导' })).toBeNull()
  })

  it('uses the live range, blocks submissions and returns focus without closing settings', async () => {
    const { user, api, click, noWrites, close } = open()
    const start = await screen.findByRole('button', { name: '立即备份' })
    await waitFor(() => expect(start).toBeEnabled())
    const trigger = screen.getByRole('button', { name: '操作引导' })
    await user.click(trigger)
    expect(start).toBeDisabled()
    fireEvent.click(start)
    expect(screen.queryByRole('button', { name: '开启自动备份' })).toBeNull()
    await click('下一步')
    await click('下一步')
    await user.click(screen.getByText('收件箱'))
    await waitFor(() => expect(api.preview).toHaveBeenLastCalledWith(expect.objectContaining({ folderIds: ['Sent', 'Archive'] })))
    await click('下一步')
    await screen.findByText(/已覆盖 0 \/ 1.*还有 1 份等待/)
    await click('下一步')
    await click('查看自动备份')
    await click('下一步')
    await click('上一步')
    await user.keyboard('{Escape}')
    await waitFor(() => expect(trigger).toHaveFocus())
    expect(close).not.toHaveBeenCalled()
    expect(start).toBeEnabled()
    expect(screen.getByRole('checkbox', { name: '收件箱' })).not.toBeChecked()
    noWrites()
    await user.click(start)
    await waitFor(() => expect(api.start).toHaveBeenCalledOnce())
  })

  it('waits for a deliberate read, prevents exports and releases the document on return', async () => {
    const data = fixture()
    const { api, client, account } = data
    const ref = { collectionId: 'group', sourceId: 'source', sourceVersion: 2 }
    const folders = [{ folderId: 'sent', path: 'Custom' }]
    api.sources.mockResolvedValue([{ ...ref, damaged: 0, historical: 0, removed: 0, trashed: 0, accountId: account.id,
      displayName: 'Test', address: account.emailAddress, backend: 'imapSmtp', detachedAt: null, latestRun: null,
      copies: 1, bytes: 100, lastSavedAt: null, folders }])
    const copy = { ...ref, copyId: 'copy', version: 1 }
    api.library.mockResolvedValue({ items: [{ copy, folders, header: { subject: 'Report', from: { address: 'a@example.test' },
      to: [], cc: [], encrypted: true }, health: 'healthy', indexed: true, size: 12 }], next: null })
    api.read.mockResolvedValue({ documentToken: 'test-grant', detail: { text: 'Content', attachments: [] } })
    const { user, click, noWrites } = open(data)
    await screen.findByText('浏览备份')
    await click('操作引导')
    await click('其他教程')
    await click('怎样查找、阅读和导出备份？')
    await click('进入备份库')
    await user.click(await screen.findByRole('combobox', { name: '原文件夹' }))
    await user.click(await screen.findByRole('option', { name: 'Custom' }))
    expect(screen.getByText('导出整个文件夹为 MBOX')).toBeDisabled()
    await user.type(screen.getByRole('searchbox'), 'Report{Enter}')
    await waitFor(() => expect(api.library).toHaveBeenLastCalledWith(expect.objectContaining({ text: 'Report', folderId: 'sent' }), null))
    expect(api.read).not.toHaveBeenCalled()
    await user.click(await screen.findByText('Report'))
    await screen.findByText('Content')
    expect(api.read).toHaveBeenCalledExactlyOnceWith(copy, false)
    expect(screen.getByText('解密阅读')).toBeDisabled()
    expect(screen.getByText('导出 EML 原文')).toBeDisabled()
    await click('了解整夹导出')
    expect(client.releaseBody).toHaveBeenCalledWith('copy', 'test-grant')
    await click('完成')
    await waitFor(() => expect(screen.getByRole('button', { name: '操作引导' })).toHaveFocus())
    noWrites()
  })

  it('keeps cleanup, retention, restore and permanent removal entirely in the example', async () => {
    const { user, api, click, noWrites } = open()
    await screen.findByText('立即备份')
    await click('操作引导')
    await click('其他教程')
    await click('怎样清理或恢复备份？')
    await click('开始清理演练')
    await screen.findByText(/示例演练 · 不会影响/)
    await click('模拟预览')
    expect(screen.getByRole('checkbox', { name: /仍有对应原信/ })).toBeChecked()
    const risky = screen.getByRole('checkbox', { name: /原信已删除/ })
    expect(risky).not.toBeChecked()
    await user.click(risky)
    expect(screen.getByRole('alert')).toHaveTextContent('仅存的副本')
    await click('模拟移入 95 封')
    await click('模拟恢复 95 封')
    await click('下一步')
    await user.click(screen.getByRole('combobox', { name: '保留期限' }))
    await user.click(await screen.findByRole('option', { name: '30 天' }))
    expect(screen.getByText(/核验后可删 80 封/)).toBeVisible()
    await click('模拟保存期限')
    await click('下一步')
    const remove = screen.getByRole('button', { name: '模拟永久删除 2 封' })
    expect(remove).toBeDisabled()
    await user.click(screen.getByRole('checkbox', { name: /无法恢复/ }))
    await user.click(remove)
    expect(screen.getByText(/实际释放 0 B/)).toBeVisible()
    await click('重新开始')
    await click('模拟预览')
    expect(screen.getByRole('checkbox', { name: /原信已删除/ })).not.toBeChecked()
    expect(api.batches).not.toHaveBeenCalled()
    expect(api.retention).not.toHaveBeenCalled()
    noWrites()
  })

  it('allows practice with no real copies, without issuing a read or exporting files', async () => {
    const { user, api, click, noWrites } = open()
    await click('操作引导')
    await click('其他教程')
    await click('怎样查找、阅读和导出备份？')
    await click('用示例练习')
    await user.type(screen.getByRole('searchbox'), '画册')
    await click('画册打样确认')
    await click('模拟导出 EML')
    await click('模拟下载附件')
    await user.click(screen.getByRole('combobox', { name: '示例文件夹' }))
    await user.click(await screen.findByRole('option', { name: '收件箱' }))
    await click('模拟导出 MBOX')
    expect(screen.getByText(/导出整个文件夹，搜索词/)).toBeVisible()
    expect(api.library).not.toHaveBeenCalled()
    expect(api.read).not.toHaveBeenCalled()
    noWrites()
  })

  it('explains invalid ranges and from-now without starting or previewing a one-time backup', async () => {
    const { user, click, api, noWrites } = open()
    await screen.findByText('立即备份')
    await click('操作引导')
    await click('下一步')
    api.preview.mockClear()
    await user.click(screen.getByRole('radio', { name: '指定日期' }))
    await screen.findByText(/请选一个起始日/)
    await user.click(screen.getByRole('radio', { name: '自动备份' }))
    await user.click(screen.getByRole('radio', { name: '从现在开始' }))
    expect(screen.getByRole('button', { name: '开启自动备份' })).toBeDisabled()
    await click('下一步')
    await click('下一步')
    expect(screen.getByText(/只用于自动备份/)).toBeVisible()
    await click('下一步')
    expect(screen.queryByText('查看立即备份')).toBeNull()
    expect(api.preview).not.toHaveBeenCalled()
    noWrites()
  })

  it('keeps the menu available on a failed scope and resumes the same step after a detour', async () => {
    const data = fixture()
    data.api.scope.mockRejectedValue(new Error('offline'))
    const { click, noWrites } = open(data)
    await screen.findByRole('alert')
    await click('操作引导')
    await screen.findByText(/暂时无法读取。退出引导后/)
    await click('下一步')
    await click('其他教程')
    await click('备份失败了怎么办？')
    await click('用示例练习')
    await click('模拟重试')
    await screen.findByText(/重试成功/)
    await click('返回教程')
    await click('下一步')
    await click('下一步')
    await click('返回入门')
    expect(screen.getByText('2 / 6')).toBeVisible()
    noWrites()
  })

  it('explains an empty account list and can restart without a stored step', async () => {
    const data = fixture()
    data.client.listAccounts.mockResolvedValue([])
    const { click, noWrites } = open(data)
    await click('操作引导')
    await screen.findByText(/还没有邮箱。先添加/)
    await click('下一步')
    await click('跳过')
    await click('操作引导')
    expect(screen.getByText('1 / 6')).toBeVisible()
    noWrites()
  })
})
