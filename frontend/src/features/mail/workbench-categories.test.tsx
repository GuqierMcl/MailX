import { act, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import type { AccountSyncState, EmailDetail, EmailPage, EmailSummary, Folder, MailStateChanged } from '@/generated/accounts'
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

async function pickContextSubmenuItem(
  user: ReturnType<typeof userEvent.setup>,
  subTriggerName: string,
  itemName: string,
) {
  const subTrigger = await screen.findByRole('menuitem', { name: subTriggerName })
  subTrigger.focus()
  await user.keyboard('{ArrowRight}')
  const item = await screen.findByRole('menuitem', { name: itemName })
  item.focus()
  await user.keyboard('{Enter}')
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
    const emailById = new Map<string, EmailSummary>([
      [personalMail.id, personalMail],
      [notifGroup.id, { ...notifGroup, categoryGroup: undefined, senderGroup: null }],
      [githubSingle.id, githubSingle],
    ])
    client.getEmail.mockImplementation(async (id): Promise<EmailDetail> => {
      const summary = emailById.get(id)
      if (!summary) throw new Error('not found')
      return { summary, to: [], cc: [], replyTo: [], body: null, receivedAs: null, bodyFailure: null, attachments: [] }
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

    // Click Notifications category row -> enters Notifications sub-view and previews newest mail without auto-marking read.
    await user.click(within(list).getByText('通知'))
    await waitFor(() => expect(screen.getByRole('heading', { level: 1, name: '通知' })).toBeInTheDocument())
    expect(screen.getByRole('button', { name: '返回收件箱' })).toBeInTheDocument()
    expect(await screen.findByRole('heading', { level: 2, name: 'PR #101 merged' })).toBeInTheDocument()
    expect(client.setFlag).not.toHaveBeenCalled()

    // Drill into aggregated GitHub sender inside Notifications sub-view -> opens newest mail normally and marks it read.
    const subList = await screen.findByRole('list', { name: '邮件列表' })
    await user.click(within(subList).getByText('GitHub'))
    await waitFor(() => expect(screen.getByRole('heading', { level: 1, name: 'GitHub' })).toBeInTheDocument())
    expect(screen.getByRole('button', { name: '返回通知' })).toBeInTheDocument()
    await waitFor(() => expect(client.setFlag).toHaveBeenCalledWith('n2', 'read', true))

    // First Escape closes the auto-opened reader, keeping the GitHub sub-view open.
    await user.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('heading', { level: 2, name: 'PR #101 merged' })).not.toBeInTheDocument())
    expect(screen.getByRole('heading', { level: 1, name: 'GitHub' })).toBeInTheDocument()

    // Second Escape returns from GitHub -> Notifications (NOT directly to Inbox).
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

    // Third Escape returns from Notifications -> Inbox.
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

  it('renders Split Inbox category tabs, cycles with [ / ], and queries per-tab categories', async () => {
    const user = userEvent.setup()
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox])
    client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState(inbox.id)] })])
    const settings = await client.getSettings()
    client.getSettings.mockResolvedValue({
      ...settings,
      settings: {
        ...settings.settings,
        mail: { ...settings.settings.mail, inboxView: 'split' },
      },
    })
    client.listMailCategories.mockResolvedValue([
      {
        id: 'personal', isBuiltin: true, name: '', icon: 'user', color: '#2563eb',
        sortOrder: 0, enabled: true, foldInFocused: false, muteNotifications: false,
        inboxUnreadCount: 1, inboxTotalCount: 1, createdAt: '2026-01-01T00:00:00Z', updatedAt: '2026-01-01T00:00:00Z',
      },
      {
        id: 'notifications', isBuiltin: true, name: '', icon: 'notification', color: '#d97706',
        sortOrder: 10, enabled: true, foldInFocused: true, muteNotifications: false,
        inboxUnreadCount: 2, inboxTotalCount: 2, createdAt: '2026-01-01T00:00:00Z', updatedAt: '2026-01-01T00:00:00Z',
      },
      {
        id: 'cat-research', isBuiltin: false, name: '学术', icon: 'academic', color: '#7c3aed',
        sortOrder: 30, enabled: true, foldInFocused: true, muteNotifications: false,
        inboxUnreadCount: 1, inboxTotalCount: 1, createdAt: '2026-01-01T00:00:00Z', updatedAt: '2026-01-01T00:00:00Z',
      },
    ])

    const personalMail = makeEmail('p1', { subject: '个人来信', category: 'personal' })
    const researchMail = makeEmail('r1', { subject: '论文评审邀请', category: 'cat-research' })
    client.listEmails.mockImplementation(async (query) => {
      if (query.category === 'cat-research') return makePage([researchMail])
      if (query.category === 'personal') return makePage([personalMail])
      return makePage([personalMail, researchMail])
    })

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)

    const tablist = await screen.findByRole('tablist', { name: '收件箱分类标签栏' })
    expect(within(tablist).getByRole('tab', { name: /个人/ })).toHaveAttribute('aria-selected', 'true')
    expect(await screen.findByText('个人来信')).toBeInTheDocument()

    // Click custom category tab -> queries focusedInbox: false, category: 'cat-research'.
    await user.click(within(tablist).getByRole('tab', { name: /学术/ }))
    expect(await screen.findByText('论文评审邀请')).toBeInTheDocument()
    expect(client.listEmails).toHaveBeenCalledWith(expect.objectContaining({
      focusedInbox: false,
      category: 'cat-research',
    }))

    // Press ']' cycles from 'cat-research' -> 'all' (category: null).
    await user.keyboard(']')
    await waitFor(() => expect(within(tablist).getByRole('tab', { name: '全部' })).toHaveAttribute('aria-selected', 'true'))
    expect(client.listEmails).toHaveBeenCalledWith(expect.objectContaining({
      focusedInbox: false,
      category: null,
    }))

    // Press '[' steps back to 'cat-research'.
    await user.keyboard('[[')
    await waitFor(() => expect(within(tablist).getByRole('tab', { name: /学术/ })).toHaveAttribute('aria-selected', 'true'))

    // Right-click Personal tab does NOT offer '全部归档', while custom tab does.
    await user.pointer({ keys: '[MouseRight]', target: within(tablist).getByRole('tab', { name: /个人/ }) })
    expect(await screen.findByRole('menuitem', { name: '全部标为已读' })).toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '全部归档' })).not.toBeInTheDocument()
    await user.keyboard('{Escape}')

    await user.pointer({ keys: '[MouseRight]', target: within(tablist).getByRole('tab', { name: /学术/ }) })
    expect(await screen.findByRole('menuitem', { name: '全部归档' })).toBeInTheDocument()
  })

  it('categorizes a single message with Undo and one-click sender escalation', async () => {
    const user = userEvent.setup({ pointerEventsCheck: 0 })
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox])
    client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState(inbox.id)] })])
    client.listMailCategories.mockResolvedValue([
      {
        id: 'personal', isBuiltin: true, name: '', icon: 'user', color: '#2563eb',
        sortOrder: 0, enabled: true, foldInFocused: false, muteNotifications: false,
        inboxUnreadCount: 1, inboxTotalCount: 1, createdAt: '2026-01-01T00:00:00Z', updatedAt: '2026-01-01T00:00:00Z',
      },
      {
        id: 'cat-research', isBuiltin: false, name: '学术', icon: 'academic', color: '#7c3aed',
        sortOrder: 30, enabled: true, foldInFocused: true, muteNotifications: false,
        inboxUnreadCount: 0, inboxTotalCount: 0, createdAt: '2026-01-01T00:00:00Z', updatedAt: '2026-01-01T00:00:00Z',
      },
    ])
    client.setEmailsCategory.mockResolvedValue({
      processedCount: 1,
      changedCount: 1,
      previousOverrides: [{ emailId: 'm1', category: null }],
    })

    const msg = makeEmail('m1', {
      subject: '会议征稿',
      from: { name: 'Prof', address: 'prof@univ.edu' },
      category: 'personal',
    })
    client.listEmails.mockResolvedValue(makePage([msg]))

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)

    const list = await screen.findByRole('list', { name: '邮件列表' })
    const row = within(list).getByText('会议征稿')
    await user.pointer({ keys: '[MouseRight]', target: row })
    await pickContextSubmenuItem(user, '分类为', '学术')

    await waitFor(() => expect(client.setEmailsCategory).toHaveBeenCalledWith({
      emailIds: ['m1'],
      category: 'cat-research',
    }))
    expect(client.setSenderRule).not.toHaveBeenCalled()

    // Toast offers both Undo and Apply-to-sender escalation.
    expect(await screen.findByRole('button', { name: '撤销' })).toBeInTheDocument()
    const applySenderBtn = await screen.findByRole('button', { name: '应用到此发件人' })
    await user.click(applySenderBtn)
    await waitFor(() => expect(client.setSenderRule).toHaveBeenCalledWith(
      'prof@univ.edu',
      false,
      false,
      { categoryOverride: 'cat-research', showInMainList: false, clearMessageOverrides: true },
    ))
  })

  it('clears a sender-level category override from Reset to automatic when no per-message override exists', async () => {
    const user = userEvent.setup({ pointerEventsCheck: 0 })
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox])
    client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState(inbox.id)] })])
    client.listSenderRules.mockResolvedValue({
      rules: [{
        address: 'sender@corp.example',
        name: 'Corp',
        isPriority: false,
        isBlocked: false,
        categoryOverride: 'notifications',
        detectedCategory: 'personal',
        showInMainList: false,
        messageCount: 1,
        latestReceivedAt: '2026-10-18T08:00:00.000Z',
        updatedAt: '2026-10-18T08:00:00.000Z',
      }],
      ownAddresses: [account.emailAddress],
    })
    client.setEmailsCategory.mockResolvedValue({
      processedCount: 1,
      changedCount: 0,
      previousOverrides: [{ emailId: 'm-sender', category: null }],
    })
    const msg = makeEmail('m-sender', {
      subject: '发件人覆盖测试',
      from: { name: 'Corp', address: 'sender@corp.example' },
      category: 'notifications',
    })
    client.listEmails.mockResolvedValue(makePage([msg]))

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)

    const list = await screen.findByRole('list', { name: '邮件列表' })
    await waitFor(() => expect(client.listSenderRules).toHaveBeenCalled())
    await user.pointer({ keys: '[MouseRight]', target: within(list).getByText('发件人覆盖测试') })
    await pickContextSubmenuItem(user, '分类为', '恢复自动判断')

    await waitFor(() => expect(client.setSenderRule).toHaveBeenCalledWith(
      'sender@corp.example',
      false,
      false,
    ))
  })

  it('switches directly to Split List on the target category from the category row context menu', async () => {
    const user = userEvent.setup({ pointerEventsCheck: 0 })
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox])
    client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState(inbox.id)] })])
    client.listMailCategories.mockResolvedValue([
      {
        id: 'personal', isBuiltin: true, name: '', icon: 'user', color: '#2563eb',
        sortOrder: 0, enabled: true, foldInFocused: false, muteNotifications: false,
        inboxUnreadCount: 0, inboxTotalCount: 0, createdAt: '2026-01-01T00:00:00Z', updatedAt: '2026-01-01T00:00:00Z',
      },
      {
        id: 'notifications', isBuiltin: true, name: '', icon: 'notification', color: '#d97706',
        sortOrder: 10, enabled: true, foldInFocused: true, muteNotifications: false,
        inboxUnreadCount: 1, inboxTotalCount: 1, createdAt: '2026-01-01T00:00:00Z', updatedAt: '2026-01-01T00:00:00Z',
      },
    ])
    const notifGroup = makeEmail('n1', {
      subject: 'CI Build 112',
      from: { name: 'Xcode Cloud', address: 'noreply@apple.com' },
      category: 'notifications',
      categoryGroup: { category: 'notifications', total: 1, unread: 1, senders: ['Xcode Cloud'] },
    })
    const notifItem = makeEmail('n1', {
      subject: 'CI Build 112',
      from: { name: 'Xcode Cloud', address: 'noreply@apple.com' },
      category: 'notifications',
    })
    client.listEmails.mockImplementation(async (query) => (
      query.category === 'notifications' ? makePage([notifItem]) : makePage([notifGroup])
    ))

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)

    const list = await screen.findByRole('list', { name: '邮件列表' })
    await user.pointer({ keys: '[MouseRight]', target: within(list).getByText('通知') })
    await user.click(await screen.findByRole('menuitem', { name: '切换为分栏列表' }))

    const tablist = await screen.findByRole('tablist', { name: '收件箱分类标签栏' })
    await waitFor(() => expect(within(tablist).getByRole('tab', { name: /通知/ })).toHaveAttribute('aria-selected', 'true'))
    expect(screen.getByRole('button', { name: '切换收件箱视图模式' })).toHaveTextContent('分栏')
  })

  it('does not auto-open the reader on category or sender group click in single-pane reading mode', async () => {
    const user = userEvent.setup()
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox])
    client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState(inbox.id)] })])
    const settings = await client.getSettings()
    client.getSettings.mockResolvedValue({
      ...settings,
      settings: {
        ...settings.settings,
        layout: { ...settings.settings.layout, readingMode: 'single' },
      },
    })
    const notifGroup = makeEmail('n2', {
      subject: 'PR #101 merged',
      from: { name: 'GitHub', address: 'notifications@github.com' },
      category: 'notifications',
      categoryGroup: { category: 'notifications', total: 2, unread: 1, senders: ['GitHub'] },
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
      return makePage([notifGroup])
    })

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)

    const list = await screen.findByRole('list', { name: '邮件列表' })
    await user.click(within(list).getByText('通知'))
    await waitFor(() => expect(screen.getByRole('heading', { level: 1, name: '通知' })).toBeInTheDocument())
    expect(client.getEmail).not.toHaveBeenCalled()

    const subList = await screen.findByRole('list', { name: '邮件列表' })
    await user.click(within(subList).getByText('GitHub'))
    await waitFor(() => expect(screen.getByRole('heading', { level: 1, name: 'GitHub' })).toBeInTheDocument())
    expect(client.getEmail).not.toHaveBeenCalled()
  })

  it('preserves previewOnly across navigation back/forward and keeps category sub-view open if view save fails', async () => {
    const user = userEvent.setup()
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox])
    client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState(inbox.id)] })])
    const notifGroup = makeEmail('n2', {
      subject: 'PR #101 merged',
      from: { name: 'GitHub', address: 'notifications@github.com' },
      category: 'notifications',
      categoryGroup: { category: 'notifications', total: 1, unread: 1, senders: ['GitHub'] },
    })
    const notifItem = makeEmail('n2', {
      subject: 'PR #101 merged',
      from: { name: 'GitHub', address: 'notifications@github.com' },
      category: 'notifications',
    })
    client.listEmails.mockImplementation(async (query) => (
      query.category === 'notifications' ? makePage([notifItem]) : makePage([notifGroup])
    ))
    client.getEmail.mockImplementation(async (id): Promise<EmailDetail> => {
      if (id !== notifItem.id) throw new Error('not found')
      return { summary: notifItem, to: [], cc: [], replyTo: [], body: null, receivedAs: null, bodyFailure: null, attachments: [] }
    })

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)

    const list = await screen.findByRole('list', { name: '邮件列表' })
    await user.click(within(list).getByText('通知'))
    await waitFor(() => expect(screen.getByRole('heading', { level: 1, name: '通知' })).toBeInTheDocument())
    expect(await screen.findByRole('heading', { level: 2, name: 'PR #101 merged' })).toBeInTheDocument()
    expect(client.setFlag).not.toHaveBeenCalled()

    // Navigate back to Inbox via mouse Back, then forward again: previewOnly must survive and NOT auto-mark read.
    await user.pointer({ keys: '[MouseLeft]', target: document.body })
    const backEvent = new MouseEvent('mouseup', { bubbles: true, button: 3 })
    document.body.dispatchEvent(backEvent)
    await waitFor(() => expect(screen.getByRole('heading', { level: 1, name: '收件箱' })).toBeInTheDocument())
    const forwardEvent = new MouseEvent('mouseup', { bubbles: true, button: 4 })
    document.body.dispatchEvent(forwardEvent)
    await waitFor(() => expect(screen.getByRole('heading', { level: 1, name: '通知' })).toBeInTheDocument())
    expect(await screen.findByRole('heading', { level: 2, name: 'PR #101 merged' })).toBeInTheDocument()
    expect(client.setFlag).not.toHaveBeenCalled()

    // Failed view switch from the category sub-view keeps the user inside Notifications instead of kicking them out.
    client.updateSettings.mockRejectedValueOnce(new Error('disk full'))
    await user.click(screen.getByRole('button', { name: '切换收件箱视图模式' }))
    await user.click(within(await screen.findByRole('radiogroup', { name: '选择您的收件箱视图' })).getByRole('radio', { name: /分栏列表/ }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenCalled())
    expect(screen.getByRole('heading', { level: 1, name: '通知' })).toBeInTheDocument()
  })
})
