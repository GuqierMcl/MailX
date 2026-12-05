import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { toast } from '@/components/ui/toast'
import { testClient } from '@/features/accounts/test-fixtures'
import type { Account, Folder } from '@/generated/accounts'
import { LocalFoldersPane } from './local-folders-pane'

vi.mock('@/components/ui/toast', () => ({ toast: { success: vi.fn(), info: vi.fn(), error: vi.fn(), close: vi.fn() } }))

const localAccount: Account = {
  id: 'local', revision: 1, displayName: 'Local Folders', color: null, senderName: null, useProviderIcon: false,
  syncWindow: null, emailAddress: '', providerId: null, mailboxSourceId: 'local',
  authentication: { kind: 'local' }, route: { kind: 'inherit' }, routeRevision: 1, defaultRouteRevision: null,
  connectionStatus: 'unverified', createdAt: '2026-10-16T00:00:00Z', updatedAt: '2026-10-16T00:00:00Z', backend: 'local',
}

const trash: Folder = {
  id: 'local-trash', accountId: 'local', parentId: null, name: 'Trash', role: 'trash', origin: 'local',
  selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, archivedUnreadCount: 0,
}

const archive: Folder = {
  id: 'local-1', accountId: 'local', parentId: null, name: '资料', role: 'other', origin: 'local',
  selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, archivedUnreadCount: 0,
}

function setup(folders: Folder[]) {
  const client = testClient([localAccount])
  client.listFolders.mockImplementation(async (accountId) => folders.filter((row) => row.accountId === accountId))
  render(<LocalFoldersPane client={client} />)
  return { client, folders }
}

describe('local folders settings', () => {
  it('invites creating the first folder and lists it afterwards', async () => {
    const { client, folders } = setup([trash])
    expect(await screen.findByText('还没有本地文件夹。新建后会出现在侧栏的「本地文件夹」分组。')).toBeInTheDocument()
    client.createLocalFolder.mockImplementation(async (name, parentId = null) => {
      const created: Folder = { ...archive, id: 'local-2', name: name.trim(), parentId }
      folders.push(created)
      return created
    })
    await userEvent.click(screen.getByRole('button', { name: '新建文件夹' }))
    const dialog = await screen.findByRole('dialog', { name: '新建本地文件夹' })
    await userEvent.type(within(dialog).getByRole('textbox', { name: '文件夹名称' }), '收据')
    await userEvent.click(within(dialog).getByRole('button', { name: '新建文件夹' }))
    await waitFor(() => expect(client.createLocalFolder).toHaveBeenCalledWith('收据'))
    expect(await screen.findByText('收据')).toBeInTheDocument()
  })

  it('renames a folder in place', async () => {
    const { client } = setup([trash, archive])
    await userEvent.click(await screen.findByRole('button', { name: '重命名「资料」' }))
    const dialog = await screen.findByRole('dialog', { name: '重命名文件夹' })
    const input = within(dialog).getByRole('textbox', { name: '文件夹名称' })
    expect(input).toHaveValue('资料')
    await userEvent.clear(input)
    await userEvent.type(input, '项目')
    await userEvent.click(within(dialog).getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.renameLocalFolder).toHaveBeenCalledWith('local-1', '项目'))
  })

  it('deleting promises that Trash keeps the mail first', async () => {
    const { client } = setup([trash, archive])
    const row = (await screen.findByText('资料')).closest('li') as HTMLElement
    await userEvent.click(within(row).getByRole('button', { name: '删除「资料」' }))
    const dialog = await screen.findByRole('alertdialog', { name: '删除「资料」？' })
    expect(within(dialog).getByText('其中的邮件会先移到「已删除」，清空「已删除」后才永久删除。')).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: '删除' }))
    await waitFor(() => expect(client.deleteLocalFolder).toHaveBeenCalledWith('local-1'))
  })

  it('imports and exports through the host dialogs', async () => {
    const { client } = setup([trash, archive])
    client.importLocalMessages.mockResolvedValue({ batchId: 'batch', folderId: 'local-1', imported: 2, duplicates: 0, failed: 0 })
    await userEvent.click(await screen.findByRole('button', { name: '导入到「资料」' }))
    await waitFor(() => expect(client.importLocalMessages).toHaveBeenCalledWith('local-1'))
    await userEvent.click(screen.getByRole('button', { name: '导出「资料」' }))
    await waitFor(() => expect(client.exportLocalFolder).toHaveBeenCalledWith('local-1'))
  })

  it('says a skipped message is already in the local folders', async () => {
    const { client } = setup([trash, archive])
    client.importLocalMessages.mockResolvedValue({ batchId: 'batch', folderId: 'local-1', imported: 0, duplicates: 1, failed: 0 })
    await userEvent.click(await screen.findByRole('button', { name: '导入到「资料」' }))
    await waitFor(() => expect(toast.info).toHaveBeenCalledWith('1 封邮件已经在本地文件夹中', undefined))
    expect(toast.success).not.toHaveBeenCalled()
  })

  it('toggles the offline marker in the list', async () => {
    const { client } = setup([trash, archive])
    const toggle = await screen.findByRole('switch', { name: '显示离线标记' })
    await waitFor(() => expect(toggle).not.toBeDisabled())
    expect(toggle).toBeChecked()
    await userEvent.click(toggle)
    await waitFor(() => expect(toggle).not.toBeChecked())
    expect(client.updateSettings).toHaveBeenCalledWith(expect.objectContaining({
      appearance: expect.objectContaining({ showOfflineMarker: false }),
    }))
    expect((await client.getSettings()).settings.appearance.showOfflineMarker).toBe(false)
  })

  it('leaves the structural Trash alone', async () => {
    setup([trash, archive])
    const row = (await screen.findByText('已删除')).closest('li') as HTMLElement
    expect(within(row).getByText('系统文件夹')).toBeInTheDocument()
    expect(within(row).queryByRole('button', { name: /删除「/ })).not.toBeInTheDocument()
    expect(within(row).queryByRole('button', { name: /重命名「/ })).not.toBeInTheDocument()
  })
})
