import { act, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import type { AccountSyncState, EmailPage, EmailSummary, Folder, MailStateChanged } from '@/generated/accounts'
import { exampleAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { Toaster } from '@/components/ui/toast'
import { withTitleBar } from '@/test/title-bar'
import { Workbench } from './workbench'

const account = exampleAccount({ displayName: '工作邮箱' })
const inbox: Folder = {
  id: 'inbox',
  accountId: account.id,
  parentId: null,
  name: 'INBOX',
  role: 'inbox',
  selectable: true,
  countsKnown: true,
  unreadCount: 2,
  totalCount: 3,
  archivedCount: 0,
  origin: 'remote',
  archivedUnreadCount: 0,
}

function makeEmail(id: string, overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    senderGroup: null,
    id,
    accountId: account.id,
    folderId: inbox.id,
    subject: `主题 ${id}`,
    from: { name: 'Alice', address: 'alice@example.com' },
    preview: `预览 ${id}`,
    receivedAt: '2026-10-18T08:00:00.000Z',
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

function makePage(rows: EmailSummary[]): EmailPage {
  return {
    items: rows,
    nextCursor: null,
    coverage: {
      headersComplete: true,
      bodiesComplete: false,
      indexedBodies: 0,
      syncedAfter: null,
      syncedBefore: null,
      windowCapped: false,
      historyReachedEnd: false,
    },
  }
}

describe('Workbench Focused Inbox category navigation and batch actions', () => {
  it('navigates Inbox -> Notifications -> Sender and returns step-by-step on Escape, and archives category with undo', async () => {
    const user = userEvent.setup()
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox])
    client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState(inbox.id)] })])
    client.archiveInboxCategory.mockResolvedValue({
      processedCount: 2,
      changedCount: 2,
      undoToken: 'undo-cat-1',
      skippedIds: [],
    })

    const personalMail = makeEmail('p1', { subject: '午餐安排', category: 'personal' })
    const notifGroup = makeEmail('n2', {
      subject: 'PR #101 merged',
      from: { name: 'GitHub', address: 'notifications@github.com' },
      category: 'notifications',
      categoryGroup: {
        category: 'notifications',
        total: 2,
        unread: 1,
        senders: ['GitHub'],
      },
    })
    const githubGrouped = makeEmail('n2', {
      subject: 'PR #101 merged',
      from: { name: 'GitHub', address: 'notifications@github.com' },
      category: 'notifications',
      senderGroup: { address: 'notifications@github.com', total: 2, unread: 1 },
    })
    const githubSingle = makeEmail('n1', {
      subject: 'PR #100 opened',
      from: { name: 'GitHub', address: 'notifications@github.com' },
      category: 'notifications',
    })

    client.listEmails.mockImplementation(async (query) => {
      if (query.fromAddress === 'notifications@github.com' || query.correspondentAddresses?.includes('notifications@github.com')) return makePage([githubSingle])
      if (query.category === 'notifications') return makePage([githubGrouped])
      if (query.focusedInbox) return makePage([personalMail, notifGroup])
      return makePage([personalMail, githubSingle])
    })

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)

    // Focused Inbox shows personal row + Notifications category group row.
    const list = await screen.findByRole('list', { name: '邮件列表' })
    expect(within(list).getByText('午餐安排')).toBeInTheDocument()
    expect(within(list).getByText('通知')).toBeInTheDocument()

    // Click Notifications category row -> enters Notifications sub-view.
    await user.click(within(list).getByText('通知'))
    await waitFor(() => expect(screen.getByRole('heading', { level: 1, name: '通知' })).toBeInTheDocument())
    expect(screen.getByRole('button', { name: '返回收件箱' })).toBeInTheDocument()

    // Drill into aggregated GitHub sender inside Notifications sub-view.
    const subList = await screen.findByRole('list', { name: '邮件列表' })
    await user.click(within(subList).getByText('GitHub'))
    await waitFor(() => expect(screen.getByRole('heading', { level: 1, name: 'GitHub' })).toBeInTheDocument())
    expect(screen.getByRole('button', { name: '返回通知' })).toBeInTheDocument()

    // First Escape returns from GitHub -> Notifications (NOT directly to Inbox).
    await user.keyboard('{Escape}')
    await waitFor(() => expect(screen.getByRole('heading', { level: 1, name: '通知' })).toBeInTheDocument())

    // Batch archive inside Notifications sub-view calls archiveInboxCategory with focusedOnly: false and offers Undo.
    await user.click(screen.getByRole('button', { name: '全部归档' }))
    await waitFor(() =>
      expect(client.archiveInboxCategory).toHaveBeenCalledWith({
        category: 'notifications',
        accountId: undefined,
        focusedOnly: false,
      }),
    )
    const undoBtn = await screen.findByRole('button', { name: '撤销' })
    await user.click(undoBtn)
    await waitFor(() => expect(client.undoArchive).toHaveBeenCalledWith('undo-cat-1'))

    // Second Escape returns from Notifications -> Inbox.
    await user.keyboard('{Escape}')
    await waitFor(() => expect(screen.getByRole('heading', { level: 1, name: '收件箱' })).toBeInTheDocument())
  })

  it('auto-refreshes an open Notifications category sub-view when new mail arrives via sync or POP3 state change', async () => {
    const user = userEvent.setup()
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox])
    client.listSyncStates.mockResolvedValue([exampleSyncState({ sequence: 1, folders: [exampleFolderSyncState(inbox.id, { dataRevision: 1 })] })])

    let emitSync: (state: AccountSyncState) => void = () => undefined
    let emitMailState: (change: MailStateChanged) => void = () => undefined
    client.onSyncState.mockImplementation((listener) => {
      emitSync = listener
      return () => undefined
    })
    client.onMailStateChanged.mockImplementation((listener) => {
      emitMailState = listener
      return () => undefined
    })

    const initialNotif = makeEmail('n1', {
      subject: '旧通知',
      from: { name: 'GitHub', address: 'notifications@github.com' },
      category: 'notifications',
    })
    const imapNewNotif = makeEmail('n2', {
      subject: 'IMAP 新通知',
      from: { name: 'GitHub', address: 'notifications@github.com' },
      category: 'notifications',
    })
    const pop3NewNotif = makeEmail('n3', {
      subject: 'POP3 新通知',
      from: { name: 'Sina', address: 'service@sina.com' },
      category: 'notifications',
    })
    let notificationsRows = [initialNotif]

    const notifGroup = makeEmail('n1', {
      subject: '旧通知',
      from: { name: 'GitHub', address: 'notifications@github.com' },
      category: 'notifications',
      categoryGroup: { category: 'notifications', total: 1, unread: 1, senders: ['GitHub'] },
    })

    client.listEmails.mockImplementation(async (query) => {
      if (query.category === 'notifications') return makePage(notificationsRows)
      return makePage([notifGroup])
    })

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)

    const list = await screen.findByRole('list', { name: '邮件列表' })
    await user.click(within(list).getByText('通知'))
    await waitFor(() => expect(screen.getByRole('heading', { level: 1, name: '通知' })).toBeInTheDocument())
    expect(await screen.findByText('旧通知')).toBeInTheDocument()

    // 1. IMAP/EWS sync round bumps inbox dataRevision while Notifications sub-view is open.
    notificationsRows = [imapNewNotif, initialNotif]
    act(() => {
      emitSync(exampleSyncState({ sequence: 2, folders: [exampleFolderSyncState(inbox.id, { dataRevision: 2 })] }))
    })
    expect(await screen.findByText('IMAP 新通知')).toBeInTheDocument()

    // 2. POP3 sync round emits MailStateChanged while Notifications sub-view is open.
    notificationsRows = [pop3NewNotif, imapNewNotif, initialNotif]
    act(() => {
      emitMailState({
        accountIds: [account.id],
        emailIds: [pop3NewNotif.id],
        source: 'user',
        kind: 'flags',
        changedCount: 1,
        undoToken: null,
      })
    })
    expect(await screen.findByText('POP3 新通知')).toBeInTheDocument()
  })
})
