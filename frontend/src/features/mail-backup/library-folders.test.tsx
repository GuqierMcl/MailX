import { afterEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { act, render, screen, waitFor } from '@/test/render'
import { i18n } from '@/i18n'
import { BackupDialog, BackupManager } from './manager'
import { emailQuery } from '@/features/mail/format'
import { RemovedHits } from './removed-hits'
import { Library } from './library'
import { fixture } from './test-fixtures'

const ref = { collectionId: 'book-club', sourceId: 'pine', sourceVersion: 2 }
const binding = { collectionId: ref.collectionId, sourceId: ref.sourceId, version: ref.sourceVersion }

async function setup() {
  const { api, client, account } = fixture()
  const scope = await api.scope(account.id)
  const notes = { id: 'f1', name: '共读笔记', role: 'other' as const, selectedByDefault: false, onDemand: false }
  api.scope.mockResolvedValue({ ...scope, binding, folders: [...scope.folders, notes] })
  api.scope.mockClear()
  const source = { ...ref, accountId: account.id, displayName: account.displayName, address: account.emailAddress,
    backend: 'imapSmtp', detachedAt: null, copies: 3, bytes: 1024, lastSavedAt: null, latestRun: null,
    removed: 0, historical: 0, damaged: 0, trashed: 0, folders: [
      { folderId: 'INBOX', path: 'INBOX' }, { folderId: 'f1', path: 'Notes' }, { folderId: 'f2', path: 'Old/Reports' },
    ] }
  api.sources.mockResolvedValue([source])
  api.library.mockResolvedValue({ items: [], next: null })
  const user = userEvent.setup()
  const click = async (name: string) => user.click(await screen.findByRole('button', { name }))
  const open = async () => {
    render(<BackupManager api={api} client={client} />)
    await screen.findByRole('progressbar')
    await click('浏览备份')
  }
  const select = async (name: string | RegExp) => {
    await user.click(await screen.findByRole('combobox', { name: '原文件夹' }))
    await user.click(await screen.findByRole('option', { name }))
  }
  return { api, account, client, user, source, scope, open, select, click }
}

afterEach(async () => { await i18n.changeLanguage('zh-CN') })

describe('backup library folder names', () => {
  it('maps removed search hits only when a copy is opened', async () => {
    const { api, account, client, scope, source, click, user } = await setup()
    const folder = { ...scope.folders[0], accountId: account.id, origin: 'remote' as const, parentId: null, selectable: true,
      countsKnown: false, unreadCount: 0, totalCount: 0, archivedCount: 0, archivedUnreadCount: 0 }
    const original = { items: [{ copy: { ...ref, copyId: 'copy', version: 1 }, folders: source.folders,
      header: { subject: 'Report', from: { address: 'a@example.test' }, to: [], cc: [] } }], next: null }
    api.searchRemoved.mockResolvedValue(original)
    api.read.mockResolvedValue({ documentToken: 'test-grant', detail: { text: 'Content', attachments: [] } })
    render(<RemovedHits api={api} client={client} accounts={[account]} folders={[folder]} profileId="p" query={emailQuery({ text: 'Report' })} />)
    await click('原信已移除的备份 · 只读')
    expect(api.scope).not.toHaveBeenCalled()
    expect(api.sources).not.toHaveBeenCalled()
    await user.click(await screen.findByRole('button', { name: /Report/ }))
    expect(await screen.findByText('共读笔记')).toHaveAttribute('title', 'Notes')
    expect(screen.getByText('收件箱')).toBeVisible()
    expect(screen.getByText('Old/Reports')).toBeVisible()
    await click('返回列表')
    api.scope.mockResolvedValue({ ...scope, binding, folders: [...scope.folders,
      { id: 'f1', name: '新笔记', role: 'other', selectedByDefault: false, onDemand: false }] })
    await user.click(await screen.findByRole('button', { name: /Report/ }))
    expect(await screen.findByText('新笔记')).toHaveAttribute('title', 'Notes')
    expect(await screen.findByText('Content')).toBeVisible()
    client.releaseBody.mockClear()
    let finish!: () => void
    const pending = new Promise<typeof original>(resolve => { finish = () => resolve(original) })
    api.searchRemoved.mockReturnValueOnce(pending)
    const refresh = () => act(() => { client.onResync.mock.calls.at(-1)![0]() })
    refresh()
    expect(api.searchRemoved).toHaveBeenCalledTimes(2)
    api.searchRemoved.mockResolvedValue({ items: [{ copy: { ...ref, copyId: 'copy', version: 2 }, folders: source.folders,
      header: { subject: 'Updated report', from: { address: 'a@example.test' }, to: [], cc: [] } }], next: null })
    refresh()
    await act(async () => { finish(); await pending })
    expect(await screen.findByRole('button', { name: /Updated report/ })).toHaveFocus()
    expect(screen.queryByText('Content')).toBeNull()
    expect(client.releaseBody).toHaveBeenCalledWith('copy', 'test-grant')
  })

  it('refreshes the library again when cleanup finishes during an earlier read', async () => {
    const { api, client, open } = await setup()
    const original = { items: [{ copy: { ...ref, copyId: 'copy', version: 1 }, folders: [], size: 1024, indexed: true,
      health: 'healthy', header: { subject: 'Old letter', from: { address: 'a@example.test' }, to: [], cc: [] } }], next: null }
    api.library.mockResolvedValue(original)
    api.read.mockResolvedValue({ documentToken: 'grant', detail: { text: 'Old body', attachments: [] } })
    await open()
    await userEvent.click(await screen.findByRole('button', { name: /Old letter/ }))
    expect(await screen.findByText('Old body')).toBeVisible()
    let finish!: () => void
    const pending = new Promise<typeof original>(resolve => { finish = () => resolve(original) })
    api.library.mockReturnValueOnce(pending).mockResolvedValue({ items: [], next: null })
    const refresh = () => act(() => { client.onResync.mock.calls.at(-1)![0]() })
    refresh()
    expect(api.library).toHaveBeenCalledTimes(2)
    refresh()
    await act(async () => { finish(); await pending })
    await waitFor(() => expect(client.releaseBody).toHaveBeenCalledWith('copy', 'grant'))
    expect(screen.queryByText('Old body')).toBeNull()
    expect(screen.queryByRole('button', { name: '导出 EML 原文' })).toBeNull()
  })

  it('shows the full quick target path before a backup source exists', async () => {
    const { api, account, client, scope } = await setup()
    const root = { ...scope.folders[0], accountId: account.id, origin: 'remote' as const, parentId: null, selectable: true,
      countsKnown: false, unreadCount: 0, totalCount: 0, archivedCount: 0, archivedUnreadCount: 0 }
    const child = { ...root, role: 'other' as const, id: 'child', name: '收据', parentId: root.id }
    api.sources.mockResolvedValue([])
    api.scope.mockResolvedValue({ ...scope, folders: [...scope.folders, child] })
    client.listFolders.mockResolvedValue([root, child])
    render(<BackupDialog api={api} client={client} folder={child} account={account} close={vi.fn()} />)
    expect(await screen.findByText(account.emailAddress + ' · 收件箱 / 收据')).toBeVisible()
    expect(api.preview).toHaveBeenCalledWith(expect.objectContaining({ folderIds: ['child'] }))
  })

  it('maps live and removed paths from the quick backup dialog', async () => {
    const { api, account, client, scope, click, user } = await setup()
    const folder = { ...scope.folders[0], accountId: account.id, origin: 'remote' as const, parentId: null, selectable: true,
      countsKnown: false, unreadCount: 0, totalCount: 0, archivedCount: 0, archivedUnreadCount: 0 }
    render(<BackupDialog api={api} client={client} folder={folder} account={account} close={vi.fn()} />)
    await click('浏览备份')
    await user.click(await screen.findByRole('combobox', { name: '原文件夹' }))
    expect(await screen.findByRole('option', { name: '共读笔记' })).toBeVisible()
    expect(screen.getByRole('option', { name: /Old.*未匹配/ })).toBeVisible()
    expect(screen.getByRole('option', { name: '收件箱' })).toBeVisible()
  })

  it('matches by ID, shows the saved path on request, and keeps the filter across languages', async () => {
    const { open, select, click, api, user } = await setup()
    await open()
    expect(await screen.findByText(/有 1 个文件夹未匹配/)).toBeVisible()
    await select('共读笔记')
    expect(screen.queryByText(/有 1 个文件夹未匹配/)).toBeNull()
    expect(api.library).toHaveBeenLastCalledWith({ ...ref, folderId: 'f1' }, null)
    await click('文件夹名称如何对应？')
    expect(await screen.findByText('Notes')).toBeVisible()
    expect(screen.getByText('邮箱中的名称').nextElementSibling).toHaveTextContent('共读笔记')
    await user.keyboard('{Escape}')
    await select('收件箱')
    await act(async () => { await i18n.changeLanguage('en') })
    expect(screen.getByRole('combobox', { name: 'Original folders' })).toHaveTextContent('Inbox')
    expect(api.library).toHaveBeenLastCalledWith({ ...ref, folderId: 'INBOX' }, null)
    expect(api.scope).toHaveBeenCalledOnce()
  })

  it('keeps copies from an unmatched folder browsable and exportable under their original ID', async () => {
    const { open, select, click, api } = await setup()
    await open()
    await select(/Old\/Reports.*未匹配/)
    expect(await screen.findByText(/当前邮箱中未找到对应文件夹/)).toBeVisible()
    expect(api.library).toHaveBeenLastCalledWith({ ...ref, folderId: 'f2' }, null)
    await click('导出整个文件夹为 MBOX')
    await waitFor(() => expect(api.download).toHaveBeenCalledExactlyOnceWith({ kind: 'mbox', query: { ...ref, folderId: 'f2' } }))
  })

  it('keeps detached sources independent of the current account and does not infer deletions', async () => {
    const { api, client, source, select } = await setup()
    render(<Library api={api} client={client} source={{ ...source, accountId: null, detachedAt: '2026-02-01' }} close={vi.fn()} />)
    expect(screen.getByText(/这是历史邮箱的备份/)).toBeVisible()
    await select('Notes')
    expect(screen.queryByText(/未匹配/)).toBeNull()
    expect(api.scope).not.toHaveBeenCalled()
  })

  it('uses saved paths without unmatched tags if the source version no longer matches', async () => {
    const { open, api, scope, select } = await setup()
    api.scope.mockResolvedValue({ ...scope, binding: { ...binding, version: 3 } })
    await open()
    expect(await screen.findByText(/暂时无法核对当前邮箱的目录/)).toBeVisible()
    await select('INBOX')
    expect(screen.queryByText(/未匹配/)).toBeNull()
  })

  it('does not mark folders as missing if reading the live scope fails', async () => {
    const { api, client, select, click } = await setup()
    api.scope.mockRejectedValue(new Error('offline'))
    render(<BackupManager api={api} client={client} />)
    await click('浏览备份')
    expect(await screen.findByText(/暂时无法核对当前邮箱的目录/)).toBeVisible()
    await select('Notes')
    expect(screen.queryByText(/未匹配/)).toBeNull()
  })

  it('keeps the saved path beside the mapped name in the cleanup preview', async () => {
    const { api, client, select, click } = await setup()
    api.previewCleanup.mockResolvedValue({ id: 'preview', version: 1, expiresAt: new Date().toISOString(), present: 1,
      deleted: 0, unknown: 0, undated: 0, shared: 0, otherFolders: [], folderPaths: ['Notes'], policies: [] })
    render(<BackupManager api={api} client={client} />)
    await screen.findByRole('progressbar')
    await click('清理备份')
    await select('共读笔记')
    await click('预览清理范围')
    expect(await screen.findByText('共读笔记 · Notes')).toBeVisible()
    expect(api.previewCleanup).toHaveBeenCalledWith(expect.objectContaining({ scope: { kind: 'source', binding, folderId: 'f1' } }))
    expect(api.confirmCleanup).not.toHaveBeenCalled()
  })
})
