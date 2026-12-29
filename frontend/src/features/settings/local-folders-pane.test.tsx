import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { toast } from '@/components/ui/toast'
import { testClient } from '@/features/accounts/test-fixtures'
import type { Account, Folder } from '@/generated/accounts'
import { removedByUser } from '@/features/mail/own-removals'
import { LocalFoldersPane } from './local-folders-pane'

vi.mock('@/components/ui/toast', () => ({ toast: { success: vi.fn(), info: vi.fn(), error: vi.fn(), close: vi.fn() } }))

const localAccount: Account = {
  id: 'local', revision: 1, displayName: 'Local Folders', color: null, senderName: null, useProviderIcon: false,
  syncWindow: null, syncInterval: null, offlineWindow: null, emailAddress: '', providerId: null, mailboxSourceId: 'local',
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

  it('deleting offers moving mail to Trash by default or deleting permanently', async () => {
    const { client } = setup([trash, archive])
    const row = (await screen.findByText('资料')).closest('li') as HTMLElement
    await userEvent.click(within(row).getByRole('button', { name: '删除「资料」' }))
    const dialog = await screen.findByRole('dialog', { name: '删除「资料」？' })
    expect(within(dialog).getByText('先将邮件移到「已删除」，再删除文件夹')).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: '删除文件夹' }))
    await waitFor(() => expect(client.deleteLocalFolder).toHaveBeenCalledWith('local-1'))

    // Reopen and choose permanent deletion.
    await userEvent.click(within(row).getByRole('button', { name: '删除「资料」' }))
    const dialog2 = await screen.findByRole('dialog', { name: '删除「资料」？' })
    await userEvent.click(within(dialog2).getByText('直接永久删除文件夹及其中所有邮件'))
    await userEvent.click(within(dialog2).getByRole('button', { name: '永久删除' }))
    await waitFor(() => expect(client.deleteFolder).toHaveBeenCalledWith('local-1', 'permanent'))
  })

  it('creates nested subfolders and empties local Trash offline', async () => {
    const { client } = setup([{ ...trash, totalCount: 3 }, archive])
    const row = (await screen.findByText('资料')).closest('li') as HTMLElement
    await userEvent.click(within(row).getByRole('button', { name: '在「资料」下新建子文件夹' }))
    const dialog = await screen.findByRole('dialog', { name: '新建本地文件夹' })
    await userEvent.type(within(dialog).getByRole('textbox', { name: '文件夹名称' }), '2026')
    await userEvent.click(within(dialog).getByRole('button', { name: '新建文件夹' }))
    await waitFor(() => expect(client.createLocalFolder).toHaveBeenCalledWith('2026', 'local-1'))

    const trashRow = (await screen.findByText('已删除')).closest('li') as HTMLElement
    await userEvent.click(within(trashRow).getByRole('button', { name: '清空「已删除」' }))
    const emptyDialog = await screen.findByRole('dialog', { name: '清空「已删除」？' })
    await userEvent.click(within(emptyDialog).getByRole('button', { name: '立即清空' }))
    await waitFor(() => expect(client.emptyFolder).toHaveBeenCalledWith('local-trash'))
  })

  it('imports and exports through the host dialogs', async () => {
    const { client } = setup([trash, archive])
    client.importLocalMessages.mockResolvedValue({ batchId: 'batch', folderId: 'local-1', imported: 2, duplicates: 0, failed: 0 })
    await userEvent.click(await screen.findByRole('button', { name: '导入到「资料」' }))
    await waitFor(() => expect(client.importLocalMessages).toHaveBeenCalledWith('local-1'))
    await userEvent.click(screen.getByRole('button', { name: '导出「资料」' }))
    await waitFor(() => expect(client.exportLocalFolder).toHaveBeenCalledWith('local-1'))
  })

  it('takes an import back as the user\'s own removal', async () => {
    const { client } = setup([trash, archive])
    client.importLocalMessages.mockResolvedValue({ batchId: 'batch', folderId: 'local-1', imported: 2, duplicates: 0, failed: 0 })
    const known: boolean[] = []
    client.undoLocalImport.mockImplementation(async () => {
      known.push(removedByUser(client, { id: 'imported', folderId: 'local-1' }))
      return 2
    })
    await userEvent.click(await screen.findByRole('button', { name: '导入到「资料」' }))
    await waitFor(() => expect(toast.success).toHaveBeenCalled())
    const { action } = vi.mocked(toast.success).mock.lastCall![1] as { action: { onClick: () => void } }
    action.onClick()
    await waitFor(() => expect(client.undoLocalImport).toHaveBeenCalledWith('batch'))
    expect(known).toEqual([true])
  })

  it('says a skipped message is already in the local folders', async () => {
    const { client } = setup([trash, archive])
    client.importLocalMessages.mockResolvedValue({ batchId: 'batch', folderId: 'local-1', imported: 0, duplicates: 1, failed: 0 })
    await userEvent.click(await screen.findByRole('button', { name: '导入到「资料」' }))
    await waitFor(() => expect(toast.info).toHaveBeenCalledWith('1 封邮件已经在本地文件夹中', undefined))
    expect(toast.success).not.toHaveBeenCalled()
  })

  it('leaves the structural Trash alone', async () => {
    setup([trash, archive])
    const row = (await screen.findByText('已删除')).closest('li') as HTMLElement
    expect(within(row).getByText('系统文件夹')).toBeInTheDocument()
    expect(within(row).queryByRole('button', { name: /删除「/ })).not.toBeInTheDocument()
    expect(within(row).queryByRole('button', { name: /重命名「/ })).not.toBeInTheDocument()
  })
})
