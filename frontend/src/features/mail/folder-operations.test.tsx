import { fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { Account, Folder } from '@/generated/accounts'
import { TooltipProvider } from '@/components/ui/tooltip'
import { expandAccount } from '@/test/sidebar'
import { MailSidebar } from './mail-sidebar'
import { MoveToFolderDialog } from './move-to-folder-dialog'
import { EmailList } from './email-list'
import { canManageRemoteFolders } from './folder-capabilities'
import { accountMoveAbility } from './use-move-email'
import { buildFolderTree, partitionFolderTree } from './folder-tree'
import { resolveMailDrop } from './folder-dnd'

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

  it('allows managing user \\Noselect containers while hiding the [Gmail] namespace container', async () => {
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

    // The provider-managed [Gmail] container is hidden; its child sits at the account root.
    expect(screen.queryByRole('button', { name: '[Gmail]' })).not.toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'All Mail' })).toBeInTheDocument()
  })

  it('shows lifted Gmail folders at the root and keeps their stored ids for select, rename and delete', async () => {
    const inbox = makeFolder({ id: 'gmail-inbox', accountId: gmailAccount.id, name: 'INBOX', role: 'inbox' })
    const container = makeFolder({ id: 'gmail-root', accountId: gmailAccount.id, name: '[Gmail]', selectable: false, countsKnown: false, systemProtected: true, noInferiors: true })
    const drafts = makeFolder({ id: 'gmail-drafts', accountId: gmailAccount.id, parentId: 'gmail-root', name: '草稿', role: 'drafts' })
    const sent = makeFolder({ id: 'gmail-sent', accountId: gmailAccount.id, parentId: 'gmail-root', name: '已发邮件', role: 'sent' })
    const project = makeFolder({ id: 'gmail-project', accountId: gmailAccount.id, parentId: 'gmail-root', name: 'Project' })
    const folders = [inbox, container, drafts, sent, project]
    const before = JSON.stringify(folders)
    const client = testClient([gmailAccount])
    const onSelect = vi.fn()
    render(
      <TooltipProvider>
        <MailSidebar
          accounts={[gmailAccount]}
          folders={folders}
          loading={false}
          syncStates={{}}
          mailbox={{ kind: 'folder', folder: sent }}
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

    await expandAccount('Gmail')
    const accountRow = screen.getByRole('button', { name: 'Gmail' }).closest('li')!
    // The namespace container is gone; its children show at the account root.
    expect(within(accountRow).queryByRole('button', { name: '[Gmail]' })).not.toBeInTheDocument()
    expect(within(accountRow).getByRole('button', { name: '草稿' })).toBeInTheDocument()
    expect(within(accountRow).getByRole('button', { name: '已发送' })).toBeInTheDocument()
    expect(within(accountRow).getByRole('button', { name: 'Project' })).toBeInTheDocument()

    await userEvent.click(within(accountRow).getByRole('button', { name: '草稿' }))
    expect(onSelect).toHaveBeenLastCalledWith({ kind: 'folder', folder: drafts })

    // Rename targets the lifted folder's own id, not a display path.
    fireEvent.contextMenu(within(accountRow).getByRole('button', { name: 'Project' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '重命名…' }))
    const renameDialog = await screen.findByRole('dialog', { name: '重命名文件夹' })
    const input = within(renameDialog).getByRole('textbox', { name: '文件夹名称' })
    await userEvent.clear(input)
    await userEvent.type(input, 'Projects')
    await userEvent.click(within(renameDialog).getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.renameFolder).toHaveBeenCalledWith('gmail-project', 'Projects'))

    // Delete targets that same id and leaves the other Gmail folders alone.
    fireEvent.contextMenu(within(accountRow).getByRole('button', { name: 'Project' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '删除文件夹…' }))
    const deleteDialog = await screen.findByRole('dialog', { name: '删除「Project」？' })
    await userEvent.click(within(deleteDialog).getByRole('button', { name: '删除文件夹' }))
    await waitFor(() => expect(client.deleteFolder).toHaveBeenCalledWith('gmail-project', 'moveToTrash'))

    // Display flattening never rewrote the folder records themselves.
    expect(JSON.stringify(folders)).toBe(before)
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

  it('flattens the Gmail namespace in MoveToFolderDialog', async () => {
    const inbox = makeFolder({ id: 'g-inbox', accountId: gmailAccount.id, name: 'INBOX', role: 'inbox' })
    const container = makeFolder({ id: 'g-root', accountId: gmailAccount.id, name: '[Gmail]', selectable: false, countsKnown: false, systemProtected: true, noInferiors: true })
    const archive = makeFolder({ id: 'g-archive', accountId: gmailAccount.id, parentId: 'g-root', name: '历史归档', role: 'archive' })
    render(
      <MoveToFolderDialog
        request={{ items: [{ id: 'm1', accountId: gmailAccount.id, folderId: inbox.id }] }}
        folders={[inbox, container, archive]}
        ability="server"
        flattenGmailNamespace
        onPick={vi.fn()}
        onCancel={vi.fn()}
      />,
    )
    expect(await screen.findByText('历史归档')).toBeInTheDocument()
    expect(screen.queryByText('[Gmail]')).not.toBeInTheDocument()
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

  it('enables remote folder management for Graph accounts and server moves for EWS accounts', () => {
    const graphAccount: Account = {
      ...exampleAccount({ id: 'acc-graph', displayName: 'Microsoft 365', emailAddress: 'alice@contoso.com' }),
      backend: 'graph',
    }
    const ewsAccount: Account = {
      id: 'acc-ews',
      revision: 1,
      displayName: 'Exchange',
      color: null,
      senderName: null,
      useProviderIcon: false,
      syncWindow: null,
      emailAddress: 'alice@corp.example',
      providerId: 'exchange',
      mailboxSourceId: 'src-ews',
      ews: { url: 'https://mail.corp.example/EWS/Exchange.asmx', username: 'alice@corp.example' },
      authentication: exampleAccount().authentication,
      route: { kind: 'direct' },
      routeRevision: 1,
      defaultRouteRevision: null,
      connectionStatus: 'unverified',
      createdAt: '2026-10-16T00:00:00Z',
      updatedAt: '2026-10-16T00:00:00Z',
      backend: 'ews',
    }

    expect(canManageRemoteFolders(graphAccount)).toBe(true)
    expect(canManageRemoteFolders(ewsAccount)).toBe(true)
    expect(canManageRemoteFolders(pop3Account)).toBe(false)
    expect(accountMoveAbility(ewsAccount)).toBe('server')
    expect(accountMoveAbility(graphAccount)).toBe('server')
    expect(accountMoveAbility(pop3Account)).toBe('local')
  })

  it('assigns and resets a special folder role from the sidebar context menu', async () => {
    const inbox = makeFolder({ id: 'f-inbox', accountId: imapAccount.id, name: 'INBOX', role: 'inbox' })
    const customArchive = makeFolder({ id: 'f-custom-arch', accountId: imapAccount.id, name: '历史存档', role: 'other' })
    const overriddenSent = makeFolder({ id: 'f-custom-sent', accountId: imapAccount.id, name: '已发送备份', role: 'sent', roleOverridden: true })
    const client = testClient([imapAccount])
    const onFoldersChanged = vi.fn()

    render(
      <TooltipProvider>
        <MailSidebar
          accounts={[imapAccount]}
          folders={[inbox, customArchive, overriddenSent]}
          loading={false}
          syncStates={{}}
          mailbox={{ kind: 'folder', folder: inbox }}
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

    fireEvent.contextMenu(await screen.findByRole('button', { name: '历史存档' }))
    const submenuTrigger = await screen.findByRole('menuitem', { name: '设为特殊文件夹' })
    await userEvent.hover(submenuTrigger)
    await userEvent.click(await screen.findByRole('menuitem', { name: '归档' }))
    await waitFor(() => expect(client.setFolderRoleOverride).toHaveBeenCalledWith(imapAccount.id, 'archive', 'f-custom-arch'))
    expect(onFoldersChanged).toHaveBeenCalled()

    // Overridden folder shows "Reset to automatic" inside the submenu.
    const sentButtons = screen.getAllByRole('button', { name: '已发送' })
    fireEvent.contextMenu(sentButtons[sentButtons.length - 1]!)
    const resetTrigger = await screen.findByRole('menuitem', { name: '设为特殊文件夹' })
    await userEvent.hover(resetTrigger)
    await userEvent.click(await screen.findByRole('menuitem', { name: '恢复自动识别' }))
    await waitFor(() => expect(client.setFolderRoleOverride).toHaveBeenCalledWith(imapAccount.id, 'sent', null))
  })

  it('partitions hidden folder subtrees without promoting children or leaking unread counts', () => {
    const inbox = makeFolder({ id: 'f-inbox', accountId: imapAccount.id, name: 'INBOX', role: 'inbox', unreadCount: 2 })
    const projects = makeFolder({ id: 'f-proj', accountId: imapAccount.id, name: 'Projects', role: 'other', unreadCount: 1, hidden: true })
    const child = makeFolder({ id: 'f-child', accountId: imapAccount.id, parentId: 'f-proj', name: 'Alpha', role: 'other', unreadCount: 5 })
    const visible = makeFolder({ id: 'f-vis', accountId: imapAccount.id, name: 'Clients', role: 'other', unreadCount: 3, sortOrder: 0 })

    const partitioned = partitionFolderTree([inbox, projects, child, visible])
    expect(partitioned.visible.map((n) => n.folder.id)).toEqual(['f-vis', 'f-inbox'])
    expect(partitioned.hidden.map((n) => n.folder.id)).toEqual(['f-proj'])
    expect(partitioned.hidden[0]!.children.map((n) => n.folder.id)).toEqual(['f-child'])
    expect(partitioned.hiddenCount).toBe(1)
    // Visible tree rollup excludes the hidden subtree's 1 + 5 unread messages.
    const visibleUnread = partitioned.visible.reduce((sum, n) => sum + n.unreadWithChildren, 0)
    expect(visibleUnread).toBe(5)

    // Custom sibling sortOrder overrides default role+name order.
    const ordered = buildFolderTree([
      makeFolder({ id: 'f-a', accountId: imapAccount.id, name: 'Alpha', role: 'other', sortOrder: 1 }),
      makeFolder({ id: 'f-b', accountId: imapAccount.id, name: 'Beta', role: 'other', sortOrder: 0 }),
    ])
    expect(ordered.map((n) => n.folder.id)).toEqual(['f-b', 'f-a'])
  })

  it('validates email drag-and-drop outcomes for same-account move, remote-to-local copy, and cross-remote rejection', () => {
    const otherImap = exampleAccount({ id: 'acc-imap-2', displayName: 'Personal', emailAddress: 'p@example.com' })
    const localAccount: Account = {
      ...exampleAccount({ id: 'acc-local', displayName: 'Local Folders', emailAddress: 'local@mailx.local' }),
      authentication: { kind: 'local' },
      backend: 'local',
    }
    const accountsById = new Map([imapAccount, otherImap, localAccount].map((a) => [a.id, a]))
    const srcInbox = makeFolder({ id: 'f-src-inbox', accountId: imapAccount.id, name: 'INBOX', role: 'inbox' })
    const sameTarget = makeFolder({ id: 'f-src-proj', accountId: imapAccount.id, name: 'Projects', role: 'other' })
    const crossTarget = makeFolder({ id: 'f-other-proj', accountId: otherImap.id, name: 'Other', role: 'other' })
    const localArchive = makeFolder({ id: 'f-local-arch', accountId: localAccount.id, name: '2026', role: 'other', origin: 'local' })
    const drafts = makeFolder({ id: 'f-drafts', accountId: imapAccount.id, name: 'Drafts', role: 'drafts' })
    const allFolders = [srcInbox, sameTarget, crossTarget, localArchive, drafts]
    const item = { id: 'msg-1', accountId: imapAccount.id, folderId: srcInbox.id }

    expect(resolveMailDrop([item], sameTarget, accountsById, allFolders)).toEqual({
      kind: 'move',
      items: [item],
      target: sameTarget,
    })
    expect(resolveMailDrop([item], localArchive, accountsById, allFolders)).toEqual({
      kind: 'copyToLocal',
      emailIds: ['msg-1'],
      target: localArchive,
    })
    expect(resolveMailDrop([item], crossTarget, accountsById, allFolders)).toBeNull()
    expect(resolveMailDrop([item], drafts, accountsById, allFolders)).toBeNull()
    expect(resolveMailDrop([item], srcInbox, accountsById, allFolders)).toBeNull()
  })

  it('pins, aliases, hides/reveals, pauses sync, and resets folder order in the sidebar', async () => {
    const inbox = makeFolder({ id: 'f-inbox', accountId: imapAccount.id, name: 'INBOX', role: 'inbox', unreadCount: 1 })
    const pinned = makeFolder({ id: 'f-pin', accountId: imapAccount.id, name: 'Newsletters', role: 'other', pinnedPosition: 0, pinnedAlias: 'Tech', unreadCount: 4 })
    const hidden = makeFolder({ id: 'f-hid', accountId: imapAccount.id, name: 'OldArchive', role: 'other', hidden: true, unreadCount: 9 })
    const normal = makeFolder({ id: 'f-norm', accountId: imapAccount.id, name: 'Work', role: 'other', sortOrder: 0 })
    const client = testClient([imapAccount])
    const onFoldersChanged = vi.fn()

    render(
      <TooltipProvider>
        <MailSidebar
          accounts={[imapAccount]}
          folders={[inbox, pinned, hidden, normal]}
          loading={false}
          syncStates={{}}
          mailbox={{ kind: 'folder', folder: inbox }}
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

    // Pinned section shows the custom alias and unread count.
    const pinnedGroup = document.querySelector('[data-slot="sidebar-pinned-group"]') as HTMLElement
    expect(pinnedGroup).not.toBeNull()
    const pinnedButton = within(pinnedGroup).getByRole('button', { name: 'Tech' })
    expect(pinnedButton).toBeInTheDocument()

    // Edit pinned alias from the Pinned row's context menu.
    fireEvent.contextMenu(pinnedButton)
    await userEvent.click(await screen.findByRole('menuitem', { name: '设置置顶简称…' }))
    const aliasInput = await screen.findByLabelText('显示简称')
    await userEvent.clear(aliasInput)
    await userEvent.type(aliasInput, 'Weekly')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.setFolderPreferences).toHaveBeenCalledWith({
      folderId: 'f-pin',
      pinnedAlias: 'Weekly',
    }))

    // Pause background sync on a regular folder.
    fireEvent.contextMenu(screen.getByRole('button', { name: 'Work' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '暂停后台同步' }))
    await waitFor(() => expect(client.setFolderPreferences).toHaveBeenCalledWith({
      folderId: 'f-norm',
      syncPaused: true,
    }))

    // Hidden folder stays out of the visible tree until the inline toggle is clicked, then can be unhidden.
    expect(screen.queryByRole('button', { name: 'OldArchive' })).not.toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '显示已隐藏文件夹 (1)' }))
    const revealedHidden = await screen.findByRole('button', { name: 'OldArchive' })
    fireEvent.contextMenu(revealedHidden)
    await userEvent.click(await screen.findByRole('menuitem', { name: '取消隐藏' }))
    await waitFor(() => expect(client.setFolderPreferences).toHaveBeenCalledWith({
      folderId: 'f-hid',
      hidden: false,
    }))

    // Account context menu offers resetting custom folder order.
    fireEvent.contextMenu(screen.getByRole('button', { name: imapAccount.displayName }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '恢复默认文件夹排序' }))
    await waitFor(() => expect(client.resetFolderOrder).toHaveBeenCalledWith(imapAccount.id, null))
  })

  it('offers offline save, one-shot download, progress and cache clear in the folder menu', async () => {
    const inbox = makeFolder({ id: 'f-inbox', accountId: imapAccount.id, name: 'INBOX', role: 'inbox' })
    const work = makeFolder({ id: 'f-work', accountId: imapAccount.id, name: 'Work' })
    const archive = makeFolder({ id: 'f-archive', accountId: imapAccount.id, name: 'Archive', keepOffline: true })
    const failedOnly = makeFolder({ id: 'f-failed', accountId: imapAccount.id, name: 'FailedOnly' })
    const client = testClient([imapAccount])
    const onFoldersChanged = vi.fn()
    client.listFolderOfflineStatus.mockResolvedValue([
      {
        folderId: 'f-archive',
        accountId: imapAccount.id,
        keepOffline: true,
        phase: 'downloading',
        done: 1,
        total: 4,
        failed: 1,
        bytes: 1024,
        estimatedBytes: 512,
        failureReasons: [{ code: 'tooLarge', count: 1 }],
      },
      {
        folderId: 'f-failed',
        accountId: imapAccount.id,
        keepOffline: false,
        phase: 'complete',
        done: 0,
        total: 1,
        failed: 1,
        bytes: 0,
        estimatedBytes: 0,
        failureReasons: [{ code: 'corrupt', count: 1 }],
      },
    ])
    client.estimateFolderOffline.mockImplementation(async (folderId) => ({
      folderId,
      accountId: imapAccount.id,
      keepOffline: false,
      total: 5,
      ready: 1,
      pending: 4,
      failed: 0,
      estimatedBytes: 2048,
      diskFreeBytes: 10_000_000,
      historyComplete: false,
    }))

    render(
      <TooltipProvider>
        <MailSidebar
          accounts={[imapAccount]}
          folders={[inbox, work, archive, failedOnly]}
          loading={false}
          syncStates={{}}
          mailbox={{ kind: 'folder', folder: inbox }}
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

    // Folder row shows throttled progress and a separate failure count.
    expect(await screen.findByText('下载中 25%')).toBeInTheDocument()
    expect(screen.getAllByText('失败 1').length).toBeGreaterThan(0)

    // Enabling keep-offline first shows the size/disk estimate and backfill hint.
    fireEvent.contextMenu(screen.getByRole('button', { name: 'Work' }))
    await userEvent.hover(await screen.findByRole('menuitem', { name: /^离线/ }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '离线保存此文件夹' }))
    const enableDialog = await screen.findByRole('dialog', { name: '离线保存「Work」？' })
    expect(within(enableDialog).getByText('2 KB')).toBeInTheDocument()
    expect(within(enableDialog).getByText(/还有历史邮件尚未同步/)).toBeInTheDocument()
    expect(within(enableDialog).getByRole('button', { name: '同步更早的邮件' })).toBeInTheDocument()
    await userEvent.click(within(enableDialog).getByRole('button', { name: '开始离线保存' }))
    await waitFor(() => expect(client.setFolderPreferences).toHaveBeenCalledWith({ folderId: 'f-work', keepOffline: true }))
    expect(onFoldersChanged).toHaveBeenCalled()

    // One-shot download does not change the switch and reuses the same dialog.
    fireEvent.contextMenu(screen.getByRole('button', { name: 'Work' }))
    await userEvent.hover(await screen.findByRole('menuitem', { name: /^离线/ }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '立即下载离线正文' }))
    const downloadDialog = await screen.findByRole('dialog', { name: '下载「Work」的离线正文？' })
    await userEvent.click(within(downloadDialog).getByRole('button', { name: '开始下载' }))
    await waitFor(() => expect(client.downloadFolderOffline).toHaveBeenCalledWith('f-work'))

    // The menu exposes the skip reason and turns the switch off without deleting content.
    fireEvent.contextMenu(screen.getByRole('button', { name: /^Archive/ }))
    await userEvent.hover(await screen.findByRole('menuitem', { name: /^离线/ }))
    expect(await screen.findByText('1 封失败：超出大小限制 1 封')).toBeInTheDocument()
    await userEvent.click(await screen.findByRole('menuitem', { name: '取消离线保存' }))
    await waitFor(() => expect(client.setFolderPreferences).toHaveBeenCalledWith({ folderId: 'f-archive', keepOffline: false }))

    // Clearing the folder's offline cache asks for confirmation first.
    fireEvent.contextMenu(screen.getByRole('button', { name: /^Archive/ }))
    await userEvent.hover(await screen.findByRole('menuitem', { name: /^离线/ }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '清除本文件夹离线缓存' }))
    const clearDialog = await screen.findByRole('dialog', { name: '清除「Archive」的离线缓存？' })
    await userEvent.click(within(clearDialog).getByRole('button', { name: '清除离线缓存' }))
    await waitFor(() => expect(client.clearFolderOfflineCache).toHaveBeenCalledWith('f-archive'))

    // A one-shot folder left with permanent failures can still be cleared to dismiss the reasons.
    fireEvent.contextMenu(screen.getByRole('button', { name: /^FailedOnly/ }))
    await userEvent.hover(await screen.findByRole('menuitem', { name: /^离线/ }))
    const clearFailed = await screen.findByRole('menuitem', { name: '清除本文件夹离线缓存' })
    expect(clearFailed).not.toHaveAttribute('aria-disabled', 'true')
    await userEvent.click(clearFailed)
    const failedClearDialog = await screen.findByRole('dialog', { name: '清除「FailedOnly」的离线缓存？' })
    await userEvent.click(within(failedClearDialog).getByRole('button', { name: '取消' }))
  })
})
