import { useState } from 'react'
import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { DragDropProvider } from '@dnd-kit/react'
import { Accessibility } from '@dnd-kit/dom'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { Account, EmailSummary, Folder, SidebarSettings } from '@/generated/accounts'
import { TooltipProvider } from '@/components/ui/tooltip'
import { MailSidebar } from './mail-sidebar'
import { MoveToFolderDialog } from './move-to-folder-dialog'
import { EmailList } from './email-list'
import { canManageRemoteFolders } from './folder-capabilities'
import { accountMoveAbility } from './use-move-email'
import type { SelectionActions } from './selection-header'
import type { ListSelection } from './use-list-selection'
import { buildFolderTree, partitionFolderTree } from './folder-tree'
import {
  dragExpandableAccountIds,
  MAIL_POINTER_SENSOR,
  MailDndContext,
  resolveMailDrop,
  resolveSidebarDrop,
  type ActiveMailDrag,
  type MailDragItem,
} from './folder-dnd'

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
  syncInterval: null,
  offlineWindow: null,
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
  it('offers New folder and move history on IMAP accounts and hides both on POP3 accounts', async () => {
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
    expect(screen.getByRole('menuitem', { name: '移动记录与恢复' })).toBeVisible()
    await userEvent.click(createItem)
    const dialog = await screen.findByRole('dialog', { name: '新建文件夹' })
    await userEvent.type(within(dialog).getByRole('textbox', { name: '文件夹名称' }), '财务')
    await userEvent.click(within(dialog).getByRole('button', { name: '新建' }))
    await waitFor(() => expect(client.createFolder).toHaveBeenCalledWith(imapAccount.id, '财务', null))
    expect(onFoldersChanged).toHaveBeenCalled()

    fireEvent.contextMenu(screen.getByRole('button', { name: 'POP3' }))
    await screen.findByRole('menuitem', { name: '立即同步' })
    expect(screen.queryByRole('menuitem', { name: '新建文件夹…' })).not.toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '移动记录与恢复' })).not.toBeInTheDocument()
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
      syncInterval: null,
      offlineWindow: null,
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

  it('resolves drops onto unified Inbox, Trash, Junk, Archive, Starred, Tags, POP3 restore, and eligible auto-expand accounts', () => {
    const otherImap = exampleAccount({ id: 'acc-imap-2', displayName: 'Personal', emailAddress: 'p@example.com' })
    const localAccount: Account = {
      ...exampleAccount({ id: 'acc-local', displayName: 'Local Folders', emailAddress: 'local@mailx.local' }),
      authentication: { kind: 'local' },
      backend: 'local',
    }
    const accountsById = new Map([imapAccount, otherImap, pop3Account, localAccount].map((a) => [a.id, a]))
    const srcInbox = makeFolder({ id: 'f-src-inbox', accountId: imapAccount.id, name: 'INBOX', role: 'inbox' })
    const srcTrash = makeFolder({ id: 'f-src-trash', accountId: imapAccount.id, name: 'Trash', role: 'trash' })
    const srcJunk = makeFolder({ id: 'f-src-junk', accountId: imapAccount.id, name: 'Junk', role: 'junk' })
    const srcWork = makeFolder({ id: 'f-src-work', accountId: imapAccount.id, name: 'Work', role: 'other' })
    const otherInbox = makeFolder({ id: 'f-other-inbox', accountId: otherImap.id, name: 'INBOX', role: 'inbox' })
    const otherTrash = makeFolder({ id: 'f-other-trash', accountId: otherImap.id, name: 'Trash', role: 'trash' })
    const popInbox = makeFolder({ id: 'f-pop-inbox', accountId: pop3Account.id, name: 'INBOX', role: 'inbox', origin: 'remote' })
    const popTrash = makeFolder({ id: 'f-pop-trash', accountId: pop3Account.id, name: 'Trash', role: 'trash', origin: 'local' })
    const localArchive = makeFolder({ id: 'f-local-arch', accountId: localAccount.id, name: '2026', role: 'other', origin: 'local' })
    const allFolders = [srcInbox, srcTrash, srcJunk, srcWork, otherInbox, otherTrash, popInbox, popTrash, localArchive]

    const inboxMail: MailDragItem = { id: 'm-inbox', accountId: imapAccount.id, folderId: srcInbox.id, archived: false, isStarred: false, tagIds: [] }
    const archivedMail: MailDragItem = { id: 'm-arch', accountId: imapAccount.id, folderId: srcInbox.id, archived: true, isStarred: true, tagIds: ['tag-1'] }
    const trashMail: MailDragItem = { id: 'm-trash', accountId: imapAccount.id, folderId: srcTrash.id, archived: false, isStarred: false, tagIds: [] }
    const otherInboxMail: MailDragItem = { id: 'm-other', accountId: otherImap.id, folderId: otherInbox.id, archived: false, isStarred: false, tagIds: [] }
    const popTrashMail: MailDragItem = { id: 'm-pop-trash', accountId: pop3Account.id, folderId: popTrash.id, archived: false, isStarred: false, tagIds: [] }

    // Unified & per-account Inbox: rejects unarchived inbox mail, unarchives locally archived mail, moves Trash/POP3 Trash mail back.
    expect(resolveSidebarDrop([inboxMail], { kind: 'unifiedRole', role: 'inbox' }, accountsById, allFolders)).toBeNull()
    expect(resolveSidebarDrop([archivedMail], { kind: 'unifiedRole', role: 'inbox' }, accountsById, allFolders)).toEqual({
      kind: 'unarchive',
      items: [archivedMail],
    })
    expect(resolveSidebarDrop([archivedMail], { kind: 'folder', folder: srcInbox }, accountsById, allFolders)).toEqual({
      kind: 'unarchive',
      items: [archivedMail],
    })
    expect(resolveSidebarDrop([trashMail], { kind: 'unifiedRole', role: 'inbox' }, accountsById, allFolders)).toEqual({
      kind: 'move',
      items: [trashMail],
      target: srcInbox,
    })
    expect(resolveSidebarDrop([popTrashMail], { kind: 'folder', folder: popInbox }, accountsById, allFolders)).toEqual({
      kind: 'move',
      items: [popTrashMail],
      target: popInbox,
    })

    // Unified Trash: single-account moves to Trash, multi-account uses trashBatch, and mail already in Trash
    // or from accounts without a selectable Trash folder is rejected (never permanently deleted).
    const noTrashAccount = exampleAccount({ id: 'acc-no-trash', displayName: 'NoTrash', emailAddress: 'nt@example.com' })
    const noTrashInbox = makeFolder({ id: 'f-nt-inbox', accountId: noTrashAccount.id, name: 'INBOX', role: 'inbox' })
    const noTrashMail: MailDragItem = { id: 'm-nt', accountId: noTrashAccount.id, folderId: noTrashInbox.id, archived: false, isStarred: false, tagIds: [] }
    const extendedAccounts = new Map([...accountsById, [noTrashAccount.id, noTrashAccount]])
    const extendedFolders = [...allFolders, noTrashInbox]

    expect(resolveSidebarDrop([inboxMail], { kind: 'unifiedRole', role: 'trash' }, extendedAccounts, extendedFolders)).toEqual({
      kind: 'move',
      items: [inboxMail],
      target: srcTrash,
    })
    expect(resolveSidebarDrop([inboxMail, otherInboxMail], { kind: 'unifiedRole', role: 'trash' }, extendedAccounts, extendedFolders)).toEqual({
      kind: 'trashBatch',
      items: [inboxMail, otherInboxMail],
    })
    expect(resolveSidebarDrop([trashMail], { kind: 'unifiedRole', role: 'trash' }, extendedAccounts, extendedFolders)).toBeNull()
    expect(resolveSidebarDrop([noTrashMail], { kind: 'unifiedRole', role: 'trash' }, extendedAccounts, extendedFolders)).toBeNull()
    expect(resolveSidebarDrop([inboxMail, noTrashMail], { kind: 'unifiedRole', role: 'trash' }, extendedAccounts, extendedFolders)).toEqual({
      kind: 'move',
      items: [inboxMail],
      target: srcTrash,
    })

    // Mixed non-Inbox + locally-archived Inbox dropped onto Inbox moves the non-Inbox mail and unarchives the archived mail.
    const workMail: MailDragItem = { id: 'm-work', accountId: imapAccount.id, folderId: srcWork.id, archived: false, isStarred: false, tagIds: [] }
    expect(resolveSidebarDrop([workMail, archivedMail], { kind: 'folder', folder: srcInbox }, accountsById, allFolders)).toEqual({
      kind: 'moveByAccount',
      moves: [{ items: [workMail], target: srcInbox }],
      unarchiveItems: [archivedMail],
    })

    // Local Container same-container move vs mixed Local Container + online account drop onto a Local Folder (rejected).
    const localArchive2 = makeFolder({ id: 'f-local-2025', accountId: localAccount.id, name: '2025', role: 'other', origin: 'local' })
    const localFolders = [...allFolders, localArchive2]
    const localMail: MailDragItem = { id: 'm-local', accountId: localAccount.id, folderId: localArchive2.id, archived: false, isStarred: false, tagIds: [] }
    expect(resolveSidebarDrop([localMail], { kind: 'folder', folder: localArchive }, accountsById, localFolders)).toEqual({
      kind: 'move',
      items: [localMail],
      target: localArchive,
    })
    expect(resolveSidebarDrop([localMail, inboxMail], { kind: 'folder', folder: localArchive }, accountsById, localFolders)).toBeNull()

    // Unified Junk: moves to Junk for IMAP and rejects POP3 (no junk folder).
    expect(resolveSidebarDrop([inboxMail], { kind: 'unifiedRole', role: 'junk' }, accountsById, allFolders)).toEqual({
      kind: 'move',
      items: [inboxMail],
      target: srcJunk,
    })
    expect(resolveSidebarDrop([popTrashMail], { kind: 'unifiedRole', role: 'junk' }, accountsById, allFolders)).toBeNull()

    // Archive (unified and per-account): accepts unarchived Inbox mail only, respects accountId.
    expect(resolveSidebarDrop([inboxMail], { kind: 'archive', accountId: null }, accountsById, allFolders)).toEqual({
      kind: 'archive',
      items: [inboxMail],
    })
    expect(resolveSidebarDrop([inboxMail], { kind: 'archive', accountId: otherImap.id }, accountsById, allFolders)).toBeNull()
    expect(resolveSidebarDrop([archivedMail], { kind: 'archive', accountId: null }, accountsById, allFolders)).toBeNull()
    expect(resolveSidebarDrop([trashMail], { kind: 'archive', accountId: null }, accountsById, allFolders)).toBeNull()

    // Starred (unified and per-account): accepts unstarred mail, rejects already starred or wrong account.
    expect(resolveSidebarDrop([inboxMail], { kind: 'star', accountId: null }, accountsById, allFolders)).toEqual({
      kind: 'star',
      items: [inboxMail],
    })
    expect(resolveSidebarDrop([archivedMail], { kind: 'star', accountId: null }, accountsById, allFolders)).toBeNull()
    expect(resolveSidebarDrop([inboxMail], { kind: 'star', accountId: otherImap.id }, accountsById, allFolders)).toBeNull()

    // Tags: applies tag when missing and rejects when every dragged message already has it.
    expect(resolveSidebarDrop([inboxMail], { kind: 'tag', tagId: 'tag-1' }, accountsById, allFolders)).toEqual({
      kind: 'tag',
      emailIds: ['m-inbox'],
      tagId: 'tag-1',
    })
    expect(resolveSidebarDrop([archivedMail], { kind: 'tag', tagId: 'tag-1' }, accountsById, allFolders)).toBeNull()

    // Auto-expandable accounts: only the dragged mail's source account + Local Folders (not unrelated online accounts).
    expect([...dragExpandableAccountIds([inboxMail], accountsById, allFolders)].sort()).toEqual([imapAccount.id, localAccount.id].sort())
    expect([...dragExpandableAccountIds([inboxMail, otherInboxMail], accountsById, allFolders)]).toEqual([localAccount.id])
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
    const downloadDialog = await screen.findByRole('dialog', { name: '离线保存「Work」中已同步的邮件？' })
    await userEvent.click(within(downloadDialog).getByRole('button', { name: '保存一次' }))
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

describe('mail and folder pointer drag-and-drop', () => {
  const originalPointerEvent = globalThis.PointerEvent
  const originalIntersectionObserver = globalThis.IntersectionObserver
  const originalElementFromPoint = document.elementFromPoint
  const originalDocumentGetAnimations = document.getAnimations
  const originalElementGetAnimations = Element.prototype.getAnimations
  const originalAnimate = Element.prototype.animate
  const originalSetPointerCapture = Element.prototype.setPointerCapture
  const originalReleasePointerCapture = Element.prototype.releasePointerCapture

  beforeEach(() => {
    // jsdom lacks PointerEvent, pointer capture, IntersectionObserver, elementFromPoint, and Web Animations;
    // @dnd-kit/dom's PointerSensor, Scroller, Feedback, and PositionObserver rely on them once drag starts.
    if (typeof globalThis.PointerEvent === 'undefined') {
      class TestPointerEvent extends MouseEvent {
        readonly pointerId: number
        readonly pointerType: string
        readonly isPrimary: boolean
        constructor(type: string, init: PointerEventInit = {}) {
          super(type, init)
          this.pointerId = init.pointerId ?? 1
          this.pointerType = init.pointerType ?? 'mouse'
          this.isPrimary = init.isPrimary ?? true
        }
      }
      vi.stubGlobal('PointerEvent', TestPointerEvent)
    }
    if (typeof globalThis.IntersectionObserver === 'undefined') {
      class TestIntersectionObserver {
        observe() {}
        unobserve() {}
        disconnect() {}
        takeRecords() { return [] }
      }
      vi.stubGlobal('IntersectionObserver', TestIntersectionObserver)
    }
    document.elementFromPoint = vi.fn(() => null)
    document.getAnimations = vi.fn(() => [])
    Element.prototype.getAnimations = vi.fn(() => [])
    Element.prototype.animate = vi.fn(() => ({
      finished: Promise.resolve(),
      cancel: vi.fn(),
      finish: vi.fn(),
    }) as unknown as Animation)
    Element.prototype.setPointerCapture = vi.fn()
    Element.prototype.releasePointerCapture = vi.fn()
  })

  afterEach(() => {
    if (originalPointerEvent) vi.stubGlobal('PointerEvent', originalPointerEvent)
    else Reflect.deleteProperty(globalThis, 'PointerEvent')
    if (originalIntersectionObserver) vi.stubGlobal('IntersectionObserver', originalIntersectionObserver)
    else Reflect.deleteProperty(globalThis, 'IntersectionObserver')
    document.elementFromPoint = originalElementFromPoint
    document.getAnimations = originalDocumentGetAnimations
    if (originalElementGetAnimations) Element.prototype.getAnimations = originalElementGetAnimations
    else Reflect.deleteProperty(Element.prototype, 'getAnimations')
    Element.prototype.animate = originalAnimate
    Element.prototype.setPointerCapture = originalSetPointerCapture
    Element.prototype.releasePointerCapture = originalReleasePointerCapture
  })

  function dispatchPointer(target: Document | Element, type: 'pointerdown' | 'pointermove' | 'pointerup', x: number, y: number) {
    const event = new PointerEvent(type, {
      bubbles: true,
      cancelable: true,
      button: 0,
      pointerId: 1,
      pointerType: 'mouse',
      isPrimary: true,
      clientX: x,
      clientY: y,
    })
    fireEvent(target, event)
  }

  function sampleEmail(id: string, overrides: Partial<EmailSummary> = {}): EmailSummary {
    return {
      senderGroup: null,
      id,
      accountId: imapAccount.id,
      folderId: 'f-inbox',
      subject: '季度预算评审',
      from: { name: 'Alice', address: 'alice@example.com' },
      preview: '请查收本季度预算拆分详情',
      receivedAt: '2026-12-20T08:00:00Z',
      isRead: false,
      isStarred: false,
      hasAttachment: false,
      bodyState: 'ready',
      previewState: 'ready',
      offlineState: 'offlineReady',
      pendingChanges: false,
      matchSnippet: null,
      to: { addresses: [], total: 0 },
      localOnly: false,
      archived: false,
      ...overrides,
    }
  }

  it('activates drag from EmailCard subject and preview text, skips hover quick-actions, and keeps normal clicks working', async () => {
    const onDragStart = vi.fn()
    const onSelect = vi.fn()
    const onFlag = vi.fn()
    const idleSelection: ListSelection = {
      active: false,
      count: 0,
      items: [],
      isSelected: () => false,
      allSelected: false,
      unreadSelected: false,
      truncated: false,
      start: vi.fn(),
      enter: vi.fn(),
      exit: vi.fn(),
      toggle: vi.fn(),
      extend: vi.fn(),
      deselectAll: vi.fn(),
      selectAll: vi.fn(),
      selectUnread: vi.fn(),
      drop: vi.fn(),
      keep: vi.fn(),
      updateTags: vi.fn(),
    }
    const idleSelectionActions: SelectionActions = {
      busy: false,
      archiveMode: 'archive',
      canArchiveItem: () => true,
      canMovePicked: false,
      canRestorePicked: false,
      canSavePicked: false,
      onSelectAll: vi.fn(),
      onFlag: vi.fn(),
      onArchive: vi.fn(),
      onDelete: vi.fn(),
    }
    render(
      <TooltipProvider>
        <DragDropProvider
          sensors={[MAIL_POINTER_SENSOR]}
          plugins={(defaults) => defaults.filter((plugin) => plugin !== Accessibility)}
          onDragStart={onDragStart}
        >
          <EmailList
            title="收件箱"
            emails={[sampleEmail('m-1')]}
            accounts={null}
            loading={false}
            syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
            error={null}
            filter="all"
            search=""
            selectedId={null}
            previewLines="one"
            canDragEmails
            selection={idleSelection}
            selectionActions={idleSelectionActions}
            onFlag={onFlag}
            onFilterChange={vi.fn()}
            onSelect={onSelect}
            onLoadMore={vi.fn()}
            hasMore={false}
            loadingMore={false}
            refreshing={false}
            stale={false}
            loadMoreError={null}
          />
        </DragDropProvider>
      </TooltipProvider>,
    )

    // Normal click (< 6px movement) opens the message and does not start a drag.
    const subject = screen.getByText('季度预算评审')
    await userEvent.click(subject)
    expect(onSelect).toHaveBeenCalledTimes(1)
    expect(onDragStart).not.toHaveBeenCalled()

    // Dragging > 6px starting on the subject text inside the main row <button> activates drag.
    act(() => {
      dispatchPointer(subject, 'pointerdown', 120, 40)
      dispatchPointer(document, 'pointermove', 150, 40)
    })
    await waitFor(() => expect(onDragStart).toHaveBeenCalledTimes(1))
    const row = screen.getByRole('listitem')
    await waitFor(() => expect(row).toHaveAttribute('data-dragging', ''))
    act(() => {
      dispatchPointer(document, 'pointerup', 150, 40)
    })
    await waitFor(() => expect(row).not.toHaveAttribute('data-dragging'))
    // A stray synthetic click firing right after drag end is swallowed.
    onSelect.mockClear()
    fireEvent.click(subject)
    expect(onSelect).not.toHaveBeenCalled()

    // Dragging > 6px starting on the sender avatar button also activates drag without toggling selection.
    const avatarButton = row.querySelector('[data-slot="email-avatar-select"]') as HTMLElement
    expect(avatarButton).not.toBeNull()
    onDragStart.mockClear()
    act(() => {
      dispatchPointer(avatarButton, 'pointerdown', 40, 40)
      dispatchPointer(document, 'pointermove', 70, 40)
    })
    await waitFor(() => expect(onDragStart).toHaveBeenCalledTimes(1))
    await waitFor(() => expect(row).toHaveAttribute('data-dragging', ''))
    act(() => {
      dispatchPointer(document, 'pointerup', 70, 40)
    })
    await waitFor(() => expect(row).not.toHaveAttribute('data-dragging'))
    fireEvent.click(avatarButton)
    expect(onSelect).not.toHaveBeenCalled()
    expect(idleSelection.start).not.toHaveBeenCalled()

    // Dragging from a hover quick-action button (e.g. Star) does NOT start dragging the row.
    fireEvent.mouseEnter(row)
    const starButton = await screen.findByRole('button', { name: '加星标' })
    onDragStart.mockClear()
    act(() => {
      dispatchPointer(starButton, 'pointerdown', 240, 40)
      dispatchPointer(document, 'pointermove', 280, 40)
      dispatchPointer(document, 'pointerup', 280, 40)
    })
    expect(onDragStart).not.toHaveBeenCalled()
  })

  it.each(['pinned', 'sibling'])('suspends sidebar motion while sorting a %s folder by its label', async kind => {
    const onDragStart = vi.fn()
    const inbox = makeFolder({ id: 'f-inbox', accountId: imapAccount.id, name: 'INBOX', role: 'inbox' })
    const pinA = makeFolder({ id: 'f-pin-a', accountId: imapAccount.id, name: 'Projects', pinnedPosition: 0 })
    const pinB = makeFolder({ id: 'f-pin-b', accountId: imapAccount.id, name: 'Finance', pinnedPosition: 1 })
    const client = testClient([imapAccount])
    const dndValue = {
      hasProvider: true,
      activeMailDrag: null,
      canDropOnFolder: () => null,
      canDropOnTarget: () => null,
    }

    render(
      <TooltipProvider>
        <MailDndContext.Provider value={dndValue}>
          <DragDropProvider
            sensors={[MAIL_POINTER_SENSOR]}
            plugins={(defaults) => defaults.filter((plugin) => plugin !== Accessibility)}
            onDragStart={onDragStart}
          >
            <MailSidebar
              accounts={[imapAccount]}
              folders={[inbox, pinA, pinB]}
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
            />
          </DragDropProvider>
        </MailDndContext.Provider>
      </TooltipProvider>,
    )

    const sidebar = document.querySelector<HTMLElement>('[data-slot="mail-sidebar"]')!
    const account = within(sidebar).getByRole('button', { name: imapAccount.displayName })
    if (kind === 'sibling') fireEvent.click(account)
    const group = kind === 'sibling' ? account.closest('li')! : sidebar.querySelector<HTMLElement>('[data-slot="sidebar-pinned-group"]')!
    const label = within(group).getByText('Projects')
    expect(label.closest('button')).toHaveAttribute('data-nav-sortable')
    expect(sidebar).toHaveAttribute('data-sidebar-motion')
    act(() => {
      dispatchPointer(label, 'pointerdown', 60, 80)
      dispatchPointer(document, 'pointermove', 60, 110)
    })
    await waitFor(() => expect(onDragStart).toHaveBeenCalledTimes(1))
    await waitFor(() => expect(sidebar).toHaveAttribute('data-sidebar-drag'))
    expect(sidebar).not.toHaveAttribute('data-sidebar-motion')
    expect(sidebar).not.toHaveAttribute('data-gliding')
    act(() => {
      dispatchPointer(document, 'pointerup', 60, 110)
    })
    await waitFor(() => expect(sidebar).toHaveAttribute('data-sidebar-motion'))
    expect(sidebar).not.toHaveAttribute('data-sidebar-drag')
  })

  it('temporarily expands only eligible accounts during an active mail drag and restores without persisting', () => {
    const otherImap = exampleAccount({ id: 'acc-imap-2', displayName: '个人邮箱', emailAddress: 'other@example.com' })
    const localAccount: Account = {
      ...exampleAccount({ id: 'acc-local', displayName: 'Local Folders', emailAddress: 'local@mailx.local' }),
      authentication: { kind: 'local' },
      backend: 'local',
    }
    const folders = [
      makeFolder({ id: 'f-1-inbox', accountId: imapAccount.id, name: 'INBOX', role: 'inbox' }),
      makeFolder({ id: 'f-1-work', accountId: imapAccount.id, name: 'WorkProj', role: 'other' }),
      makeFolder({ id: 'f-2-inbox', accountId: otherImap.id, name: 'INBOX', role: 'inbox' }),
      makeFolder({ id: 'f-2-other', accountId: otherImap.id, name: 'OtherSecret', role: 'other' }),
      makeFolder({ id: 'f-local-2026', accountId: localAccount.id, name: 'Archive2026', role: 'other', origin: 'local' }),
    ]
    const accountsById = new Map([imapAccount, otherImap, localAccount].map((a) => [a.id, a]))

    const renderSidebar = (activeMailDrag: ActiveMailDrag | null) => (
      <TooltipProvider>
        <MailDndContext.Provider
          value={{
            hasProvider: true,
            activeMailDrag,
            canDropOnFolder: (folder) => (activeMailDrag ? resolveMailDrop(activeMailDrag.items, folder, accountsById, folders) : null),
            canDropOnTarget: (target) => (activeMailDrag ? resolveSidebarDrop(activeMailDrag.items, target, accountsById, folders) : null),
          }}
        >
          <DragDropProvider
            sensors={[MAIL_POINTER_SENSOR]}
            plugins={(defaults) => defaults.filter((plugin) => plugin !== Accessibility)}
          >
            <MailSidebar
              accounts={[imapAccount, otherImap, localAccount]}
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
            />
          </DragDropProvider>
        </MailDndContext.Provider>
      </TooltipProvider>
    )

    // Initially all accounts are collapsed.
    const { rerender } = render(renderSidebar(null))
    expect(screen.queryByRole('button', { name: 'WorkProj' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'OtherSecret' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Archive2026' })).not.toBeInTheDocument()

    // While dragging an email from imapAccount, only imapAccount and Local Folders expand.
    rerender(renderSidebar({
      items: [{ id: 'm-1', accountId: imapAccount.id, folderId: 'f-1-inbox', archived: false, isStarred: false, tagIds: [] }],
      label: '季度预算评审',
      fromSelection: false,
    }))
    expect(screen.getByRole('button', { name: 'WorkProj' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Archive2026' })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'OtherSecret' })).not.toBeInTheDocument()

    // On drop/cancel, accounts restore immediately and nothing is persisted to localStorage.
    rerender(renderSidebar(null))
    expect(screen.queryByRole('button', { name: 'WorkProj' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Archive2026' })).not.toBeInTheDocument()
    expect(localStorage.getItem('mailx.sidebar.expanded')).toBeNull()
  })

  it('reorders remote accounts directly in the sidebar, ignores arrow/refresh drags, and suspends motion', async () => {
    const otherImap = exampleAccount({ id: 'acc-imap-2', displayName: '个人邮箱', emailAddress: 'other@example.com' })
    const folders = [
      makeFolder({ id: 'f-1-inbox', accountId: imapAccount.id, name: 'INBOX', role: 'inbox' }),
      makeFolder({ id: 'f-2-inbox', accountId: otherImap.id, name: 'INBOX', role: 'inbox' }),
    ]
    const onDragStart = vi.fn()
    const onReorderAccounts = vi.fn().mockResolvedValue(undefined)
    const flushDragFrame = () => act(async () => {
      await new Promise((resolve) => requestAnimationFrame(resolve))
    })
    const getRectSpy = vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function (this: Element) {
      const li = this.closest('[data-sidebar="menu-item"]')
      if (li?.parentElement) {
        const isPlaceholder = li.hasAttribute('data-dnd-placeholder')
        const target = isPlaceholder
          ? (li.parentElement.querySelector(':scope > [data-dragging="true"]') ?? li)
          : li
        const siblings = [...li.parentElement.children].filter((el) => !el.hasAttribute('data-dnd-placeholder'))
        const idx = siblings.indexOf(target)
        if (idx >= 0) {
          const rawTranslate = !isPlaceholder
            ? ((li as HTMLElement).style.getPropertyValue('--dnd-translate') || (li as HTMLElement).style.translate || '')
            : ''
          const [rawTx = '0', rawTy = '0'] = rawTranslate.trim().split(/\s+/)
          const tx = Number.parseFloat(rawTx) || 0
          const ty = Number.parseFloat(rawTy) || 0
          return DOMRect.fromRect({ x: 10 + tx, y: 100 + idx * 36 + ty, width: 200, height: 32 })
        }
      }
      return DOMRect.fromRect({ x: 0, y: 0, width: 1024, height: 768 })
    })
    const getClientRectsSpy = vi.spyOn(Element.prototype, 'getClientRects').mockImplementation(function (this: Element) {
      return [this.getBoundingClientRect()] as unknown as DOMRectList
    })
    const clientWidthSpy = vi.spyOn(document.documentElement, 'clientWidth', 'get').mockReturnValue(1024)
    const clientHeightSpy = vi.spyOn(document.documentElement, 'clientHeight', 'get').mockReturnValue(768)

    try {
      const dndValue = {
        hasProvider: true,
        activeMailDrag: null,
        canDropOnFolder: () => null,
        canDropOnTarget: () => null,
      }
      const { rerender } = render(
        <TooltipProvider>
          <MailDndContext.Provider value={dndValue}>
            <DragDropProvider
              sensors={[MAIL_POINTER_SENSOR]}
              plugins={(defaults) => defaults.filter((plugin) => plugin !== Accessibility)}
              onDragStart={onDragStart}
            >
              <MailSidebar
                accounts={[imapAccount]}
                folders={[folders[0]]}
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
                onReorderAccounts={onReorderAccounts}
              />
            </DragDropProvider>
          </MailDndContext.Provider>
        </TooltipProvider>,
      )
      // Single account is not sortable.
      expect(screen.getByRole('button', { name: imapAccount.displayName })).not.toHaveAttribute('data-nav-sortable')

      rerender(
        <TooltipProvider>
          <MailDndContext.Provider value={dndValue}>
            <DragDropProvider
              sensors={[MAIL_POINTER_SENSOR]}
              plugins={(defaults) => defaults.filter((plugin) => plugin !== Accessibility)}
              onDragStart={onDragStart}
            >
              <MailSidebar
                accounts={[imapAccount, otherImap]}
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
                onReorderAccounts={onReorderAccounts}
              />
            </DragDropProvider>
          </MailDndContext.Provider>
        </TooltipProvider>,
      )

      const sidebar = document.querySelector<HTMLElement>('[data-slot="mail-sidebar"]')!
      const workButton = within(sidebar).getByRole('button', { name: imapAccount.displayName })
      const otherButton = within(sidebar).getByRole('button', { name: otherImap.displayName })
      expect(workButton).toHaveAttribute('data-nav-sortable', 'true')
      expect(otherButton).toHaveAttribute('data-nav-sortable', 'true')

      // Dragging starting on the left disclosure arrow or right refresh button does not start an account drag.
      const chevron = within(sidebar).getByRole('button', { name: `展开${imapAccount.displayName}` })
      const refresh = within(sidebar).getByRole('button', { name: `立即同步 ${imapAccount.displayName}` })
      for (const control of [chevron, refresh]) {
        act(() => {
          dispatchPointer(control, 'pointerdown', 20, 110)
          dispatchPointer(document, 'pointermove', 20, 150)
          dispatchPointer(document, 'pointerup', 20, 150)
        })
      }
      expect(onDragStart).not.toHaveBeenCalled()

      // Dragging the first account past the second account reorders and persists via onReorderAccounts.
      // First pointermove crosses the 6px activation threshold; the next moves +36px onto row 1.
      const workLabel = within(workButton).getByText(imapAccount.displayName)
      act(() => {
        dispatchPointer(workLabel, 'pointerdown', 60, 110)
        dispatchPointer(document, 'pointermove', 60, 118)
      })
      await waitFor(() => expect(onDragStart).toHaveBeenCalledTimes(1))
      await waitFor(() => expect(sidebar).toHaveAttribute('data-sidebar-drag'))
      await flushDragFrame()
      act(() => {
        dispatchPointer(document, 'pointermove', 60, 158)
      })
      await flushDragFrame()
      await waitFor(() => {
        const headers = [...sidebar.querySelectorAll<HTMLElement>('[data-slot="sidebar-mailboxes-group"] [data-sidebar="menu-item"]:not([data-dnd-placeholder]) [data-slot="account-row-header"] .sidebar-account-name')]
          .map((el) => el.textContent?.trim())
        expect(headers).toEqual([otherImap.displayName, imapAccount.displayName])
      })
      act(() => {
        dispatchPointer(document, 'pointerup', 60, 158)
      })
      await waitFor(() => expect(onReorderAccounts).toHaveBeenCalledWith([otherImap.id, imapAccount.id]))
      await waitFor(() => expect(sidebar).not.toHaveAttribute('data-sidebar-drag'))
    } finally {
      getRectSpy.mockRestore()
      getClientRectsSpy.mockRestore()
      clientWidthSpy.mockRestore()
      clientHeightSpy.mockRestore()
    }
  })

  it('allows dragging per-account Archived below Sent, persists placement, and resets via Reset folder order', async () => {
    localStorage.clear()
    const inbox = makeFolder({ id: 'f-inbox', accountId: imapAccount.id, name: 'INBOX', role: 'inbox' })
    const drafts = makeFolder({ id: 'f-drafts', accountId: imapAccount.id, name: 'Drafts', role: 'drafts' })
    const sent = makeFolder({ id: 'f-sent', accountId: imapAccount.id, name: 'Sent', role: 'sent' })
    const trash = makeFolder({ id: 'f-trash', accountId: imapAccount.id, name: 'Trash', role: 'trash' })
    const client = testClient([imapAccount])
    const flushDragFrame = () => act(async () => {
      await new Promise((resolve) => requestAnimationFrame(resolve))
    })
    const getRectSpy = vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function (this: Element) {
      const li = this.closest('[data-sidebar="menu-item"]')
      if (li?.parentElement) {
        const isPlaceholder = li.hasAttribute('data-dnd-placeholder')
        const target = isPlaceholder
          ? (li.parentElement.querySelector(':scope > [data-dragging="true"]') ?? li)
          : li
        const siblings = [...li.parentElement.children].filter((el) => !el.hasAttribute('data-dnd-placeholder'))
        const idx = siblings.indexOf(target)
        if (idx >= 0) {
          const rawTranslate = !isPlaceholder
            ? ((li as HTMLElement).style.getPropertyValue('--dnd-translate') || (li as HTMLElement).style.translate || '')
            : ''
          const [rawTx = '0', rawTy = '0'] = rawTranslate.trim().split(/\s+/)
          const tx = Number.parseFloat(rawTx) || 0
          const ty = Number.parseFloat(rawTy) || 0
          return DOMRect.fromRect({ x: 20 + tx, y: 100 + idx * 36 + ty, width: 180, height: 32 })
        }
      }
      return DOMRect.fromRect({ x: 0, y: 0, width: 1024, height: 768 })
    })
    const getClientRectsSpy = vi.spyOn(Element.prototype, 'getClientRects').mockImplementation(function (this: Element) {
      return [this.getBoundingClientRect()] as unknown as DOMRectList
    })
    const clientWidthSpy = vi.spyOn(document.documentElement, 'clientWidth', 'get').mockReturnValue(1024)
    const clientHeightSpy = vi.spyOn(document.documentElement, 'clientHeight', 'get').mockReturnValue(768)

    let persistedSidebar: SidebarSettings = { header: [], main: [], more: [], hidden: [] }
    const onUpdateSidebar = vi.fn((next: SidebarSettings) => {
      persistedSidebar = next
    })

    function Harness() {
      const [sidebarState, setSidebarState] = useState<SidebarSettings>(() => persistedSidebar)
      return (
        <TooltipProvider>
          <MailDndContext.Provider
            value={{
              hasProvider: true,
              activeMailDrag: null,
              canDropOnFolder: () => null,
              canDropOnTarget: () => null,
            }}
          >
            <DragDropProvider
              sensors={[MAIL_POINTER_SENSOR]}
              plugins={(defaults) => defaults.filter((plugin) => plugin !== Accessibility)}
            >
              <MailSidebar
                accounts={[imapAccount]}
                folders={[inbox, drafts, sent, trash]}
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
                sidebar={sidebarState}
                onUpdateSidebar={(next) => {
                  onUpdateSidebar(next)
                  setSidebarState(next)
                }}
              />
            </DragDropProvider>
          </MailDndContext.Provider>
        </TooltipProvider>
      )
    }

    try {
      const { unmount } = render(<Harness />)
      await userEvent.click(screen.getByRole('button', { name: `展开${imapAccount.displayName}` }))
      const accountTree = screen.getByRole('button', { name: imapAccount.displayName }).closest('li')!
      const folderOrder = () => [...accountTree.querySelectorAll<HTMLElement>('[data-sidebar="menu-sub"] > li:not([data-dnd-placeholder]) > [data-sidebar="menu-button"]')]
        .map((btn) => btn.textContent?.trim())
      expect(folderOrder()).toEqual(['收件箱', '已归档', '草稿', '已发送', '已删除'])

      const archivedButton = within(accountTree).getByRole('button', { name: '已归档' })
      expect(archivedButton).toHaveAttribute('data-nav-sortable', 'true')

      const sidebar = document.querySelector<HTMLElement>('[data-slot="mail-sidebar"]')!
      // Drag 已归档 (index 1, y=136) down past 草稿 (172) and 已发送 (208).
      const archivedLabel = within(archivedButton).getByText('已归档')
      act(() => {
        dispatchPointer(archivedLabel, 'pointerdown', 60, 146)
        dispatchPointer(document, 'pointermove', 60, 154)
      })
      await waitFor(() => expect(sidebar).toHaveAttribute('data-sidebar-drag'))
      await flushDragFrame()
      act(() => {
        dispatchPointer(document, 'pointermove', 60, 192)
      })
      await flushDragFrame()
      await waitFor(() => expect(folderOrder()).toEqual(['收件箱', '草稿', '已归档', '已发送', '已删除']))
      act(() => {
        dispatchPointer(document, 'pointermove', 60, 228)
      })
      await flushDragFrame()
      await waitFor(() => expect(folderOrder()).toEqual(['收件箱', '草稿', '已发送', '已归档', '已删除']))
      act(() => {
        dispatchPointer(document, 'pointerup', 60, 228)
      })
      await waitFor(() => expect(persistedSidebar.archivedPlacement).toEqual({ [imapAccount.id]: sent.id }))
      expect(onUpdateSidebar).toHaveBeenCalled()
      expect(client.reorderFolders).not.toHaveBeenCalled()

      // Persists across remounts via SidebarSettings and enables Reset folder order in the account context menu.
      unmount()
      render(<Harness />)
      const remountedSidebar = document.querySelector<HTMLElement>('[data-slot="mail-sidebar"]')!
      const remountedTree = screen.getByRole('button', { name: imapAccount.displayName }).closest('li')!
      const remountedOrder = () => [...remountedTree.querySelectorAll<HTMLElement>('[data-sidebar="menu-sub"] > li:not([data-dnd-placeholder]) > [data-sidebar="menu-button"]')]
        .map((btn) => btn.textContent?.trim())
      expect(remountedOrder()).toEqual(['收件箱', '草稿', '已发送', '已归档', '已删除'])

      fireEvent.contextMenu(screen.getByRole('button', { name: imapAccount.displayName }))
      await userEvent.click(await screen.findByRole('menuitem', { name: '恢复默认文件夹排序' }))
      await waitFor(() => expect(client.resetFolderOrder).toHaveBeenCalledWith(imapAccount.id, null))
      await waitFor(() => expect(remountedOrder()).toEqual(['收件箱', '已归档', '草稿', '已发送', '已删除']))
      expect(persistedSidebar.archivedPlacement).toBeUndefined()

      // Dragging an unrelated root folder (已删除 at index 4 above 已发送 at index 3) does NOT call onUpdateSidebar.
      onUpdateSidebar.mockClear()
      const trashLabel = within(remountedTree).getByText('已删除')
      act(() => {
        dispatchPointer(trashLabel, 'pointerdown', 60, 256)
        dispatchPointer(document, 'pointermove', 60, 248)
      })
      await waitFor(() => expect(remountedSidebar).toHaveAttribute('data-sidebar-drag'))
      await flushDragFrame()
      act(() => {
        dispatchPointer(document, 'pointermove', 60, 212)
      })
      await flushDragFrame()
      await waitFor(() => expect(remountedOrder()).toEqual(['收件箱', '已归档', '草稿', '已删除', '已发送']))
      act(() => {
        dispatchPointer(document, 'pointerup', 60, 212)
      })
      await waitFor(() => expect(client.reorderFolders).toHaveBeenCalledWith(
        imapAccount.id,
        null,
        [inbox.id, drafts.id, trash.id, sent.id],
      ))
      expect(onUpdateSidebar).not.toHaveBeenCalled()

      // Dragging 已发送 (index 3, y=208) up between 收件箱 (100) and 已归档 (136) achieves 收件箱 → 已发送 → 已归档.
      const sentLabel = within(remountedTree).getByText('已发送')
      act(() => {
        dispatchPointer(sentLabel, 'pointerdown', 60, 220)
        dispatchPointer(document, 'pointermove', 60, 212)
      })
      await waitFor(() => expect(remountedSidebar).toHaveAttribute('data-sidebar-drag'))
      await flushDragFrame()
      act(() => {
        dispatchPointer(document, 'pointermove', 60, 174)
      })
      await flushDragFrame()
      await waitFor(() => expect(remountedOrder()).toEqual(['收件箱', '已归档', '已发送', '草稿', '已删除']))
      act(() => {
        dispatchPointer(document, 'pointermove', 60, 138)
      })
      await flushDragFrame()
      await waitFor(() => expect(remountedOrder()).toEqual(['收件箱', '已发送', '已归档', '草稿', '已删除']))
      act(() => {
        dispatchPointer(document, 'pointerup', 60, 138)
      })
      await waitFor(() => expect(client.reorderFolders).toHaveBeenCalledWith(
        imapAccount.id,
        null,
        [inbox.id, sent.id, drafts.id, trash.id],
      ))
      expect(persistedSidebar.archivedPlacement).toEqual({ [imapAccount.id]: sent.id })
    } finally {
      getRectSpy.mockRestore()
      getClientRectsSpy.mockRestore()
      clientWidthSpy.mockRestore()
      clientHeightSpy.mockRestore()
      localStorage.clear()
    }
  })
})
