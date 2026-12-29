import { fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { testClient } from '@/features/accounts/test-fixtures'
import type { Account, Folder } from '@/generated/accounts'
import { TooltipProvider } from '@/components/ui/tooltip'
import { MailSidebar } from './mail-sidebar'

const localAccount: Account = {
  id: 'local', revision: 1, displayName: 'Local Folders', color: null, senderName: null, useProviderIcon: false,
  syncWindow: null, syncInterval: null, offlineWindow: null, emailAddress: '', providerId: null, mailboxSourceId: 'local',
  authentication: { kind: 'local' }, route: { kind: 'inherit' }, routeRevision: 1, defaultRouteRevision: null,
  connectionStatus: 'unverified', createdAt: '2026-10-16T00:00:00Z', updatedAt: '2026-10-16T00:00:00Z', backend: 'local',
}

const trash = (overrides: Partial<Folder> = {}): Folder => ({
  id: 'local-trash', accountId: 'local', parentId: null, name: 'Trash', role: 'trash', origin: 'local',
  selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, archivedUnreadCount: 0, ...overrides,
})

const folder = (overrides: Partial<Folder> = {}): Folder => ({
  id: 'local-1', accountId: 'local', parentId: null, name: '资料', role: 'other', origin: 'local',
  selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, archivedUnreadCount: 0, ...overrides,
})

function sidebar(folders: Folder[], client = testClient([localAccount]), onFoldersChanged = vi.fn()) {
  render(
    <TooltipProvider>
      <MailSidebar
        accounts={[localAccount]}
        folders={folders}
        loading={false}
        syncStates={{}}
        mailbox={{ kind: 'unified', role: 'inbox' }}
        onSelect={vi.fn()} onOpenAccounts={vi.fn()} onOpenSettings={vi.fn()} onCompose={vi.fn()}
        draftCount={0} outboxCount={0} onRefresh={vi.fn().mockResolvedValue(undefined)}
        client={client} onFoldersChanged={onFoldersChanged}
      />
    </TooltipProvider>,
  )
  return { client, onFoldersChanged }
}

const groupRow = () => screen.getByRole('button', { name: '本地文件夹' }).closest('li') as HTMLElement

describe('local folder group', () => {
  it('stays away until there is a local folder', () => {
    sidebar([trash()])
    expect(screen.queryByRole('button', { name: '本地文件夹' })).not.toBeInTheDocument()
  })

  it('lists the local folders and their Trash once one exists', async () => {
    sidebar([trash(), folder()])
    await userEvent.click(screen.getByRole('button', { name: '本地文件夹' }))
    const row = groupRow()
    expect(await within(row).findByRole('button', { name: '资料' })).toBeInTheDocument()
    expect(within(row).getByRole('button', { name: '已删除' })).toBeInTheDocument()
  })

  it('offers import, export, rename and delete on a local folder', async () => {
    const { client } = sidebar([trash(), folder()])
    await userEvent.click(screen.getByRole('button', { name: '本地文件夹' }))
    fireEvent.contextMenu(await screen.findByRole('button', { name: '资料' }))
    expect(await screen.findByRole('menuitem', { name: '导入 .eml / mbox…' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '导出为 mbox…' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '重命名…' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '删除文件夹…' })).toBeInTheDocument()
    client.importLocalMessages.mockResolvedValue({ batchId: 'batch', folderId: 'local-1', imported: 1, duplicates: 0, failed: 0 })
    await userEvent.click(screen.getByRole('menuitem', { name: '导入 .eml / mbox…' }))
    await waitFor(() => expect(client.importLocalMessages).toHaveBeenCalledWith('local-1'))
  })

  it('leaves import, rename and delete off the Trash menu', async () => {
    sidebar([trash(), folder()])
    await userEvent.click(screen.getByRole('button', { name: '本地文件夹' }))
    fireEvent.contextMenu(await screen.findByRole('button', { name: '已删除' }))
    expect(await screen.findByRole('menuitem', { name: '导出为 mbox…' })).toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '导入 .eml / mbox…' })).not.toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '重命名…' })).not.toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '删除文件夹…' })).not.toBeInTheDocument()
  })

  it('steps aside when only Trash is left', () => {
    // Its mail stays reachable from the unified Trash view.
    sidebar([trash({ totalCount: 2, unreadCount: 1 })])
    expect(screen.queryByRole('button', { name: '本地文件夹' })).not.toBeInTheDocument()
  })

  it('creates a folder from the group', async () => {
    const { client, onFoldersChanged } = sidebar([trash(), folder()])
    await userEvent.click(screen.getByRole('button', { name: '新建本地文件夹' }))
    const dialog = await screen.findByRole('dialog', { name: '新建本地文件夹' })
    await userEvent.type(within(dialog).getByRole('textbox', { name: '文件夹名称' }), ' 收据 ')
    await userEvent.click(within(dialog).getByRole('button', { name: '新建文件夹' }))
    await waitFor(() => expect(client.createLocalFolder).toHaveBeenCalledWith(' 收据 '))
    expect(onFoldersChanged).toHaveBeenCalled()
  })
})
