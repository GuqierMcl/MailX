import { fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { Account, Folder } from '@/generated/accounts'
import { TooltipProvider } from '@/components/ui/tooltip'
import { MailSidebar } from './mail-sidebar'
import { MoveToFolderDialog } from './move-to-folder-dialog'
import { EmailList } from './email-list'

const imapAccount: Account = exampleAccount({
  id: 'acc-imap',
  displayName: '工作邮箱',
  emailAddress: 'alice@example.com',
})

const gmailAccount: Account = {
  ...exampleAccount({
    id: 'acc-gmail',
    displayName: 'Gmail',
    emailAddress: 'alice@gmail.com',
  }),
  imap: { host: 'imap.gmail.com', port: 993, tls: 'implicit', username: 'alice@gmail.com' },
}

const pop3Account: Account = {
  id: 'acc-pop3',
  revision: 1,
  displayName: 'POP3',
  color: null,
  senderName: null,
  useProviderIcon: false,
  syncWindow: null,
  emailAddress: 'pop@example.com',
  providerId: null,
  mailboxSourceId: 'src-pop3',
  pop3: { host: 'pop.example.com', port: 995, tls: 'implicit', username: 'pop@example.com', leaveOnServer: 'deleteAfterDays', leaveOnServerDays: 7, deleteOnServerWhenDeletedLocally: false, markHistoryReadOnFirstSync: false },
  smtp: { host: 'smtp.example.com', port: 465, tls: 'implicit', username: 'pop@example.com' },
  authentication: exampleAccount().authentication,
  route: { kind: 'direct' },
  routeRevision: 1,
  defaultRouteRevision: null,
  connectionStatus: 'unverified',
  createdAt: '2026-10-16T00:00:00Z',
  updatedAt: '2026-10-16T00:00:00Z',
  backend: 'pop3',
}

function makeFolder(overrides: Partial<Folder> & { id: string; accountId: string; name: string }): Folder {
  return {
    parentId: null,
    role: 'other',
    origin: 'remote',
    selectable: true,
    countsKnown: true,
    unreadCount: 0,
    totalCount: 0,
    archivedCount: 0,
    archivedUnreadCount: 0,
    ...overrides,
  }
}

describe('mailbox folder operations', () => {
  it('offers New folder on IMAP accounts and hides it on POP3 accounts', async () => {
    const folders = [
      makeFolder({ id: 'imap-inbox', accountId: imapAccount.id, name: 'INBOX', role: 'inbox' }),
      makeFolder({ id: 'pop-inbox', accountId: pop3Account.id, name: 'INBOX', role: 'inbox', origin: 'local', noInferiors: true }),
    ]
    const client = testClient([imapAccount, pop3Account])
    const onFoldersChanged = vi.fn()
    render(
      <TooltipProvider>
        <MailSidebar
          accounts={[imapAccount, pop3Account]}
          folders={folders}
          loading={false}
          syncStates={{}}
          mailbox={{ kind: 'unified', role: 'inbox' }}
          onSelect={vi.fn()}
          onOpenAccounts={vi.fn()}
          onOpenSettings={vi.fn()}
          onCompose={vi.fn()}
          draftCount={0}
          outboxCount={0}
          onRefresh={vi.fn().mockResolvedValue(undefined)}
          client={client}
          onFoldersChanged={onFoldersChanged}
        />
      </TooltipProvider>,
    )

    fireEvent.contextMenu(screen.getByRole('button', { name: '工作邮箱' }))
    const createItem = await screen.findByRole('menuitem', { name: '新建文件夹…' })
    await userEvent.click(createItem)
    const dialog = await screen.findByRole('dialog', { name: '新建文件夹' })
    await userEvent.type(within(dialog).getByRole('textbox', { name: '文件夹名称' }), '财务')
    await userEvent.click(within(dialog).getByRole('button', { name: '新建' }))
    await waitFor(() => expect(client.createFolder).toHaveBeenCalledWith(imapAccount.id, '财务', null))
    expect(onFoldersChanged).toHaveBeenCalled()

    fireEvent.contextMenu(screen.getByRole('button', { name: 'POP3' }))
    await screen.findByRole('menuitem', { name: '立即同步' })
    expect(screen.queryByRole('menuitem', { name: '新建文件夹…' })).not.toBeInTheDocument()
  })

  it('allows managing user \\Noselect containers while protecting [Gmail]', async () => {
    const folders = [
      makeFolder({ id: 'gmail-inbox', accountId: gmailAccount.id, name: 'INBOX', role: 'inbox' }),
      makeFolder({ id: 'gmail-root', accountId: gmailAccount.id, name: '[Gmail]', selectable: false, noInferiors: true, systemProtected: true }),
      makeFolder({ id: 'gmail-all', accountId: gmailAccount.id, parentId: 'gmail-root', name: 'All Mail', systemProtected: true, noInferiors: true }),
      makeFolder({ id: 'user-container', accountId: gmailAccount.id, name: 'Projects', selectable: false }),
      makeFolder({ id: 'user-child', accountId: gmailAccount.id, parentId: 'user-container', name: '2026' }),
    ]
    const client = testClient([gmailAccount])
    render(
      <TooltipProvider>
        <MailSidebar
          accounts={[gmailAccount]}
          folders={folders}
          loading={false}
          syncStates={{}}
          mailbox={{ kind: 'folder', folder: folders[4] }}
          onSelect={vi.fn()}
          onOpenAccounts={vi.fn()}
          onOpenSettings={vi.fn()}
          onCompose={vi.fn()}
          draftCount={0}
          outboxCount={0}
          onRefresh={vi.fn().mockResolvedValue(undefined)}
          client={client}
          onFoldersChanged={vi.fn()}
        />
      </TooltipProvider>,
    )

    // User \Noselect container offers New subfolder, Rename, and Delete (no Open).
    fireEvent.contextMenu(await screen.findByRole('button', { name: 'Projects' }))
    expect(await screen.findByRole('menuitem', { name: '新建子文件夹…' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '重命名…' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '删除文件夹…' })).toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '打开' })).not.toBeInTheDocument()

    // Deleting a Gmail label shows label-only copy instead of Trash/Permanent radios.
    await userEvent.click(screen.getByRole('menuitem', { name: '删除文件夹…' }))
    const dialog = await screen.findByRole('dialog', { name: '删除「Projects」？' })
    expect(within(dialog).getByText(/移除此标签/)).toBeInTheDocument()
    expect(within(dialog).queryByText('直接永久删除文件夹及其中所有邮件')).not.toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: '取消' }))

    // Protected [Gmail] container has no create/rename/delete items.
    fireEvent.contextMenu(screen.getByRole('button', { name: '[Gmail]' }))
    expect(screen.queryByRole('menuitem', { name: '新建子文件夹…' })).not.toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '重命名…' })).not.toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '删除文件夹…' })).not.toBeInTheDocument()
  })

  it('falls back to Inbox when the active folder is deleted and supports Empty Trash', async () => {
    const inbox = makeFolder({ id: 'f-inbox', accountId: imapAccount.id, name: 'INBOX', role: 'inbox' })
    const work = makeFolder({ id: 'f-work', accountId: imapAccount.id, name: 'Work' })
    const trash = makeFolder({ id: 'f-trash', accountId: imapAccount.id, name: 'Trash', role: 'trash', totalCount: 4 })
    const client = testClient([imapAccount])
    const onSelect = vi.fn()
    render(
      <TooltipProvider>
        <MailSidebar
          accounts={[imapAccount]}
          folders={[inbox, work, trash]}
          loading={false}
          syncStates={{}}
          mailbox={{ kind: 'folder', folder: work }}
          onSelect={onSelect}
          onOpenAccounts={vi.fn()}
          onOpenSettings={vi.fn()}
          onCompose={vi.fn()}
          draftCount={0}
          outboxCount={0}
          onRefresh={vi.fn().mockResolvedValue(undefined)}
          client={client}
          onFoldersChanged={vi.fn()}
        />
      </TooltipProvider>,
    )

    fireEvent.contextMenu(await screen.findByRole('button', { name: 'Work' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '删除文件夹…' }))
    const deleteDialog = await screen.findByRole('dialog', { name: '删除「Work」？' })
    await userEvent.click(within(deleteDialog).getByRole('button', { name: '删除文件夹' }))
    await waitFor(() => expect(client.deleteFolder).toHaveBeenCalledWith('f-work', 'moveToTrash'))
    expect(onSelect).toHaveBeenCalledWith({ kind: 'folder', folder: inbox })

    fireEvent.contextMenu(screen.getByRole('button', { name: '已删除' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '清空废纸篓…' }))
    const emptyDialog = await screen.findByRole('dialog', { name: '清空「已删除」？' })
    await userEvent.click(within(emptyDialog).getByRole('button', { name: '立即清空' }))
    await waitFor(() => expect(client.emptyFolder).toHaveBeenCalledWith('f-trash'))
  })

  it('creates and selects a new folder directly inside MoveToFolderDialog', async () => {
    const inbox = makeFolder({ id: 'f-inbox', accountId: imapAccount.id, name: 'INBOX', role: 'inbox' })
    const created = makeFolder({ id: 'f-new', accountId: imapAccount.id, name: '发票' })
    const onPick = vi.fn()
    const onCreateFolder = vi.fn().mockResolvedValue(created)

    render(
      <MoveToFolderDialog
        request={{ items: [{ id: 'm1', accountId: imapAccount.id, folderId: inbox.id }] }}
        folders={[inbox]}
        ability="server"
        onPick={onPick}
        onCancel={vi.fn()}
        onCreateFolder={onCreateFolder}
      />,
    )

    await userEvent.click(await screen.findByText('新建文件夹…'))
    const dialog = await screen.findByRole('dialog', { name: '新建文件夹' })
    await userEvent.type(within(dialog).getByRole('textbox', { name: '文件夹名称' }), '发票')
    await userEvent.click(within(dialog).getByRole('button', { name: '新建' }))
    await waitFor(() => expect(onCreateFolder).toHaveBeenCalledWith('发票'))
    expect(onPick).toHaveBeenCalledWith(created)
  })

  it('renders Empty Trash action in EmailList header when viewing Trash', async () => {
    const onTrigger = vi.fn()
    render(
      <TooltipProvider>
        <EmailList
          title="已删除"
          emails={[]}
          accounts={null}
          loading={false}
          syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
          error={null}
          filter="all"
          search=""
          selectedId={null}
          previewLines="two"
          onFilterChange={vi.fn()}
          onSelect={vi.fn()}
          onLoadMore={vi.fn()}
          hasMore={false}
          loadingMore={false}
          refreshing={false}
          stale={false}
          loadMoreError={null}
          emptyFolderAction={{ label: '清空废纸篓', disabled: false, onTrigger }}
        />
      </TooltipProvider>,
    )

    const button = screen.getByRole('button', { name: '清空废纸篓' })
    await userEvent.click(button)
    expect(onTrigger).toHaveBeenCalledTimes(1)
  })
})
