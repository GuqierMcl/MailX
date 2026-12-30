import { fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import type { DraftSummary, EmailDetail, EmailPage, EmailSummary, Folder, MailProfile, OutboxItem } from '@/generated/accounts'
import { exampleAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { Toaster } from '@/components/ui/toast'
import { expandAccount } from '@/test/sidebar'
import { withTitleBar } from '@/test/title-bar'
import { Workbench } from './workbench'

const work = exampleAccount({
  id: 'work',
  displayName: '工作邮箱',
  emailAddress: 'work@example.com',
  color: '#2563eb',
})
const personal = exampleAccount({
  id: 'personal',
  displayName: '个人邮箱',
  emailAddress: 'personal@example.org',
  color: '#16a34a',
})
const solo = exampleAccount({
  id: 'solo',
  displayName: '测试邮箱',
  emailAddress: 'solo@example.net',
  color: '#ea580c',
})

function folder(accountId: string, role: Folder['role'], overrides: Partial<Folder> = {}): Folder {
  return {
    id: `${accountId}-${role}`,
    accountId,
    parentId: null,
    name: role.toUpperCase(),
    role,
    selectable: true,
    countsKnown: true,
    unreadCount: 0,
    totalCount: 0,
    archivedCount: 0,
    archivedUnreadCount: 0,
    origin: 'remote',
    ...overrides,
  }
}

function makeEmail(id: string, accountId: string, folderId: string, overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    senderGroup: null,
    id,
    accountId,
    folderId,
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

function makePage(items: EmailSummary[]): EmailPage {
  return {
    items,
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

describe('Header account scope subtitle switcher (#942)', () => {
  it('switches between All accounts and individual account inboxes directly from the subtitle dropdown', async () => {
    const user = userEvent.setup()
    const client = testClient([work, personal])
    const workInbox = folder(work.id, 'inbox', { unreadCount: 3, totalCount: 5 })
    const personalInbox = folder(personal.id, 'inbox', { unreadCount: 2, totalCount: 4 })
    client.listFolders.mockImplementation(async (accountId) => (
      accountId === work.id ? [workInbox] : [personalInbox]
    ))
    client.listSyncStates.mockResolvedValue([
      exampleSyncState({ accountId: work.id, folders: [exampleFolderSyncState(workInbox.id)] }),
      exampleSyncState({ accountId: personal.id, folders: [exampleFolderSyncState(personalInbox.id)] }),
    ])
    const workMail = makeEmail('w1', work.id, workInbox.id, { subject: '工作收件箱邮件' })
    const personalMail = makeEmail('p1', personal.id, personalInbox.id, { subject: '个人收件箱邮件' })
    client.listEmails.mockImplementation(async (query) => {
      if (query.folderId === workInbox.id) return makePage([workMail])
      if (query.folderId === personalInbox.id) return makePage([personalMail])
      return makePage([workMail, personalMail])
    })

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)

    const list = await screen.findByRole('list', { name: '邮件列表' })
    expect(within(list).getByText('工作收件箱邮件')).toBeInTheDocument()
    expect(within(list).getByText('个人收件箱邮件')).toBeInTheDocument()

    // Click the second-line scope subtitle to open the account switcher.
    await user.click(screen.getByRole('button', { name: '切换邮箱范围，当前为全部账号' }))
    const allItem = await screen.findByRole('menuitemradio', { name: /全部账号/ })
    expect(allItem).toHaveTextContent('5')
    const workItem = screen.getByRole('menuitemradio', { name: /工作邮箱/ })
    expect(workItem).toHaveTextContent('work@example.com')
    expect(workItem).toHaveTextContent('3')
    const personalItem = screen.getByRole('menuitemradio', { name: /个人邮箱/ })
    expect(personalItem).toHaveTextContent('2')

    // Switch to Work account inbox.
    await user.click(workItem)
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ folderId: workInbox.id })))
    expect(screen.getByRole('button', { name: '切换邮箱范围，当前为工作邮箱' })).toBeInTheDocument()
    expect(await screen.findByText('工作收件箱邮件')).toBeInTheDocument()
    expect(screen.queryByText('个人收件箱邮件')).not.toBeInTheDocument()

    // Switch back to All accounts (served from cache or refetched).
    await user.click(screen.getByRole('button', { name: '切换邮箱范围，当前为工作邮箱' }))
    await user.click(await screen.findByRole('menuitemradio', { name: /全部账号/ }))
    expect(await screen.findByRole('button', { name: '切换邮箱范围，当前为全部账号' })).toBeInTheDocument()
    expect(await screen.findByText('工作收件箱邮件')).toBeInTheDocument()
    expect(await screen.findByText('个人收件箱邮件')).toBeInTheDocument()
  })

  it('keeps the active Focused category sub-view when switching accounts and clears cross-account auto-preview', async () => {
    const user = userEvent.setup()
    const client = testClient([work, personal])
    const workInbox = folder(work.id, 'inbox', { unreadCount: 1, totalCount: 1 })
    const personalInbox = folder(personal.id, 'inbox', { unreadCount: 1, totalCount: 1 })
    client.listFolders.mockImplementation(async (accountId) => (
      accountId === work.id ? [workInbox] : [personalInbox]
    ))
    client.listSyncStates.mockResolvedValue([
      exampleSyncState({ accountId: work.id, folders: [exampleFolderSyncState(workInbox.id)] }),
      exampleSyncState({ accountId: personal.id, folders: [exampleFolderSyncState(personalInbox.id)] }),
    ])
    const personalNotif = makeEmail('pn1', personal.id, personalInbox.id, {
      subject: '个人通知邮件',
      from: { name: 'GitHub', address: 'notifications@github.com' },
      category: 'notifications',
    })
    const workNotif = makeEmail('wn1', work.id, workInbox.id, {
      subject: '工作通知邮件',
      from: { name: 'Linear', address: 'notifications@linear.app' },
      category: 'notifications',
    })
    const notifGroup: EmailSummary = {
      ...personalNotif,
      categoryGroup: { category: 'notifications', total: 2, unread: 2, senders: ['GitHub', 'Linear'] },
    }
    client.listEmails.mockImplementation(async (query) => {
      if (query.category === 'notifications') {
        if (query.folderId === workInbox.id) return makePage([workNotif])
        if (query.folderId === personalInbox.id) return makePage([personalNotif])
        return makePage([personalNotif, workNotif])
      }
      return makePage([notifGroup])
    })
    client.getEmail.mockImplementation(async (id): Promise<EmailDetail> => {
      const summary = id === personalNotif.id ? personalNotif : workNotif
      return { summary, to: [], cc: [], replyTo: [], body: null, receivedAs: null, bodyFailure: null, attachments: [] }
    })

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)

    const list = await screen.findByRole('list', { name: '邮件列表' })
    await user.click(within(list).getByText('通知'))
    await waitFor(() => expect(screen.getByRole('heading', { level: 1, name: '通知' })).toBeInTheDocument())
    expect(await screen.findByRole('heading', { level: 2, name: '个人通知邮件' })).toBeInTheDocument()

    // Switch account scope to Work while staying inside Notifications sub-view.
    await user.click(screen.getByRole('button', { name: '切换邮箱范围，当前为全部账号' }))
    await user.click(await screen.findByRole('menuitemradio', { name: /工作邮箱/ }))

    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({
      folderId: workInbox.id,
      category: 'notifications',
    })))
    expect(screen.getByRole('heading', { level: 1, name: '通知' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '切换邮箱范围，当前为工作邮箱' })).toBeInTheDocument()
    // Cross-account previewOnly message from Personal is cleared.
    await waitFor(() => expect(screen.queryByRole('heading', { level: 2, name: '个人通知邮件' })).not.toBeInTheDocument())
  })

  it('supports scope switching across Unread, Archived (local & server), Drafts, and Outbox', async () => {
    const user = userEvent.setup()
    const client = testClient([work, personal])
    const workInbox = folder(work.id, 'inbox', { unreadCount: 2, archivedUnreadCount: 1 })
    const workArchive = folder(work.id, 'archive', { name: 'Archive', unreadCount: 4 })
    const personalInbox = folder(personal.id, 'inbox', { unreadCount: 1, archivedUnreadCount: 2 })
    const personalArchive = folder(personal.id, 'archive', { name: 'Archive', unreadCount: 1 })
    client.listFolders.mockImplementation(async (accountId) => (
      accountId === work.id ? [workInbox, workArchive] : [personalInbox, personalArchive]
    ))
    const workDraft: DraftSummary = {
      id: 'd-work',
      accountId: work.id,
      senderAddress: null,
      kind: 'new',
      sourceEmailId: null,
      to: [],
      subject: '工作草稿',
      preview: '',
      updatedAt: '2026-10-18T08:00:00.000Z',
      revision: 1,
      origin: 'user',
    }
    const personalDraft: DraftSummary = {
      id: 'd-personal',
      accountId: personal.id,
      senderAddress: null,
      kind: 'new',
      sourceEmailId: null,
      to: [],
      subject: '个人草稿',
      preview: '',
      updatedAt: '2026-10-18T07:00:00.000Z',
      revision: 1,
      origin: 'user',
    }
    const workOutbox: OutboxItem = {
      id: 'o-work',
      draftId: 'od-work',
      accountId: work.id,
      senderEmailAddress: work.emailAddress,
      messageId: '<o-work@example.com>',
      subject: '工作待发',
      recipients: ['a@example.com'],
      recipientCount: 1,
      state: 'queued',
      notBefore: '2026-10-18T08:00:00.000Z',
      scheduledAt: null,
      dataStartedAt: null,
      attempts: 0,
      nextAttemptAt: null,
      firstQueuedAt: '2026-10-18T08:00:00.000Z',
      error: null,
      acceptedAt: null,
      serverReply: null,
      serverCopyMessageId: null,
      copyStatus: 'pending',
      copyError: null,
      resolution: null,
      supersededBy: null,
      createdAt: '2026-10-18T08:00:00.000Z',
      updatedAt: '2026-10-18T08:00:00.000Z',
    }
    const personalOutbox: OutboxItem = {
      id: 'o-personal',
      draftId: 'od-personal',
      accountId: personal.id,
      senderEmailAddress: personal.emailAddress,
      messageId: '<o-personal@example.org>',
      subject: '个人待发',
      recipients: ['b@example.com'],
      recipientCount: 1,
      state: 'queued',
      notBefore: '2026-10-18T08:00:00.000Z',
      scheduledAt: null,
      dataStartedAt: null,
      attempts: 0,
      nextAttemptAt: null,
      firstQueuedAt: '2026-10-18T08:00:00.000Z',
      error: null,
      acceptedAt: null,
      serverReply: null,
      serverCopyMessageId: null,
      copyStatus: 'pending',
      copyError: null,
      resolution: null,
      supersededBy: null,
      createdAt: '2026-10-18T08:00:00.000Z',
      updatedAt: '2026-10-18T08:00:00.000Z',
    }
    client.listDrafts.mockResolvedValue([workDraft, personalDraft])
    client.listOutbox.mockResolvedValue([workOutbox, personalOutbox])
    client.listEmails.mockResolvedValue(makePage([]))

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    const nav = within(await screen.findByRole('navigation', { name: '邮箱导航' }))

    // 1. Unread view
    await user.click(nav.getByRole('button', { name: '未读' }))
    await user.click(await screen.findByRole('button', { name: '切换邮箱范围，当前为全部账号' }))
    await user.click(await screen.findByRole('menuitemradio', { name: /个人邮箱/ }))
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({
      unread: true,
      accountIds: [personal.id],
    })))

    // 2. Archived (local -> server -> narrow to Work)
    await user.click(nav.getByRole('button', { name: '更多' }))
    await user.click(nav.getByRole('button', { name: '归档' }))
    await user.click(await screen.findByRole('tab', { name: '服务器' }))
    await user.click(screen.getByRole('button', { name: '切换邮箱范围，当前为全部账号' }))
    await user.click(await screen.findByRole('menuitemradio', { name: /工作邮箱/ }))
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({
      folderRole: 'archive',
      accountIds: [work.id],
    })))

    // 3. Drafts
    await user.click(nav.getByRole('button', { name: '草稿' }))
    expect(await screen.findByText('工作草稿')).toBeInTheDocument()
    expect(screen.getByText('个人草稿')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: '切换邮箱范围，当前为全部账号' }))
    await user.click(await screen.findByRole('menuitemradio', { name: /工作邮箱/ }))
    expect(screen.getByText('工作草稿')).toBeInTheDocument()
    expect(screen.queryByText('个人草稿')).not.toBeInTheDocument()

    // 4. Outbox
    await user.click(nav.getByRole('button', { name: '发件箱' }))
    expect(await screen.findByText('工作待发')).toBeInTheDocument()
    expect(screen.getByText('个人待发')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: '切换邮箱范围，当前为全部账号' }))
    await user.click(await screen.findByRole('menuitemradio', { name: /个人邮箱/ }))
    expect(screen.getByText('个人待发')).toBeInTheDocument()
    expect(screen.queryByText('工作待发')).not.toBeInTheDocument()
  })

  it('respects active profile membership and stays static for single-account, single-account profile, and custom folders', async () => {
    const user = userEvent.setup()
    const multiProfile: MailProfile = { id: 'p-multi', name: 'WorkGroup', color: '#2563eb', accountIds: [work.id, personal.id], defaultSenderAccountId: null }
    const singleProfile: MailProfile = { id: 'p-single', name: 'SoloGroup', color: '#ea580c', accountIds: [solo.id], defaultSenderAccountId: null }
    const client = testClient([work, personal, solo])
    const workInbox = folder(work.id, 'inbox', { unreadCount: 1 })
    const workCustom = folder(work.id, 'other', { id: 'work-custom', name: '项目A' })
    const workJunk = folder(work.id, 'junk', { id: 'work-junk', name: 'Junk' })
    const personalInbox = folder(personal.id, 'inbox', { unreadCount: 2 })
    const soloInbox = folder(solo.id, 'inbox', { unreadCount: 1 })
    client.listFolders.mockImplementation(async (accountId) => {
      if (accountId === work.id) return [workInbox, workCustom, workJunk]
      if (accountId === personal.id) return [personalInbox]
      return [soloInbox]
    })
    await client.updateSettings({
      profiles: { profiles: [multiProfile, singleProfile], activeProfileId: multiProfile.id, shortcutSlots: [] },
    })

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)

    // Multi-account active profile shows only profile members in the subtitle switcher.
    await user.click(await screen.findByRole('button', { name: '切换邮箱范围，当前为WorkGroup' }))
    expect(await screen.findByRole('menuitemradio', { name: /WorkGroup（分组内全部）/ })).toBeInTheDocument()
    expect(screen.getByRole('menuitemradio', { name: /工作邮箱/ })).toBeInTheDocument()
    expect(screen.getByRole('menuitemradio', { name: /个人邮箱/ })).toBeInTheDocument()
    expect(screen.queryByRole('menuitemradio', { name: /测试邮箱/ })).not.toBeInTheDocument()
    await user.keyboard('{Escape}')

    // Custom folder stays static (no scope switcher button).
    await expandAccount(work.displayName)
    await user.click(await screen.findByRole('button', { name: '项目A' }))
    expect(await screen.findByRole('heading', { level: 1, name: '项目A' })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: /^切换邮箱范围/ })).not.toBeInTheDocument()

    // Switching to single-account profile degrades Inbox subtitle to static text.
    fireEvent.click(screen.getByRole('button', { name: '切换邮箱分组，当前为WorkGroup' }))
    fireEvent.click(await screen.findByRole('menuitemradio', { name: 'SoloGroup' }))
    await screen.findByRole('button', { name: '切换邮箱分组，当前为SoloGroup' })
    await user.click(within(screen.getByRole('navigation', { name: '邮箱导航' })).getAllByRole('button', { name: /收件箱/ })[0])
    await screen.findByRole('heading', { level: 1, name: '收件箱' })
    expect(screen.queryByRole('button', { name: /^切换邮箱范围/ })).not.toBeInTheDocument()
  })

  it('excludes Gmail virtualSummary folders from Unread counts, renders AccountBar markers, and keeps Drafts empty-state switcher usable', async () => {
    const user = userEvent.setup()
    const client = testClient([work, personal])
    const workInbox = folder(work.id, 'inbox', { unreadCount: 3 })
    const workAllMail = folder(work.id, 'other', {
      id: 'work-all-mail',
      name: '[Gmail]/All Mail',
      unreadCount: 10,
      virtualSummary: true,
      onDemandSync: false,
      countsKnown: false,
    })
    const personalInbox = folder(personal.id, 'inbox', { unreadCount: 2 })
    client.listFolders.mockImplementation(async (accountId) => (
      accountId === work.id ? [workInbox, workAllMail] : [personalInbox]
    ))
    const workDraft: DraftSummary = {
      id: 'd-only-work',
      accountId: work.id,
      senderAddress: null,
      kind: 'new',
      sourceEmailId: null,
      to: [],
      subject: '仅有工作草稿',
      preview: '',
      updatedAt: '2026-10-18T08:00:00.000Z',
      revision: 1,
      origin: 'user',
    }
    client.listDrafts.mockResolvedValue([workDraft])
    client.listEmails.mockResolvedValue(makePage([]))

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    const nav = within(await screen.findByRole('navigation', { name: '邮箱导航' }))

    // Unread view should count 3 (Work) + 2 (Personal) = 5, ignoring [Gmail]/All Mail virtualSummary.
    await user.click(nav.getByRole('button', { name: '未读' }))
    await user.click(await screen.findByRole('button', { name: '切换邮箱范围，当前为全部账号' }))
    const allUnreadItem = await screen.findByRole('menuitemradio', { name: /全部账号/ })
    expect(allUnreadItem).toHaveTextContent('5')
    const workUnreadItem = screen.getByRole('menuitemradio', { name: /工作邮箱/ })
    expect(workUnreadItem).toHaveTextContent('3')
    expect(workUnreadItem.querySelector('[data-slot="account-bar"]')).toBeInTheDocument()
    await user.keyboard('{Escape}')

    // Drafts: switch to Personal (which has 0 drafts -> EmptyShell) and verify switcher remains available to return.
    await user.click(nav.getByRole('button', { name: '草稿' }))
    expect(await screen.findByText('仅有工作草稿')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: '切换邮箱范围，当前为全部账号' }))
    await user.click(await screen.findByRole('menuitemradio', { name: /个人邮箱/ }))
    expect(screen.queryByText('仅有工作草稿')).not.toBeInTheDocument()
    await user.click(await screen.findByRole('button', { name: '切换邮箱范围，当前为个人邮箱' }))
    await user.click(await screen.findByRole('menuitemradio', { name: /全部账号/ }))
    expect(await screen.findByText('仅有工作草稿')).toBeInTheDocument()
  })

  it('supports Sent, Starred, Snoozed (including watchReply without inbox & 0-count omission), Set Aside, and Blocked', async () => {
    const user = userEvent.setup()
    const client = testClient([work, personal, solo])
    const workInbox = folder(work.id, 'inbox', { unreadCount: 1, snoozedCount: 2, setAsideCount: 1 })
    const workSent = folder(work.id, 'sent', { name: 'Sent' })
    // Personal intentionally has NO remote inbox folder, only Sent + watchReply reminder in listReminders.
    const personalSent = folder(personal.id, 'sent', { name: 'Sent' })
    const soloInbox = folder(solo.id, 'inbox', { unreadCount: 0, snoozedCount: 0, setAsideCount: 2 })
    const soloSent = folder(solo.id, 'sent', { name: 'Sent' })
    client.listFolders.mockImplementation(async (accountId) => {
      if (accountId === work.id) return [workInbox, workSent]
      if (accountId === personal.id) return [personalSent]
      return [soloInbox, soloSent]
    })
    client.listReminders.mockResolvedValue({
      due: [],
      upcomingCount: 3,
      accounts: [
        { accountId: work.id, dueCount: 0, upcomingCount: 2 },
        { accountId: personal.id, dueCount: 1, upcomingCount: 0 },
      ],
    })
    client.listSenderRules.mockResolvedValue({
      rules: [{
        address: 'spammer@example.com',
        name: 'Spammer',
        isPriority: false,
        isBlocked: true,
        messageCount: 1,
        latestReceivedAt: '2026-10-18T08:00:00.000Z',
        updatedAt: '2026-10-18T08:00:00.000Z',
      }],
      ownAddresses: [],
    })
    client.listEmails.mockResolvedValue(makePage([]))

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    const nav = within(await screen.findByRole('navigation', { name: '邮箱导航' }))

    // 1. Sent
    await user.click(nav.getByRole('button', { name: '已发送' }))
    await user.click(await screen.findByRole('button', { name: '切换邮箱范围，当前为全部账号' }))
    await user.click(await screen.findByRole('menuitemradio', { name: /个人邮箱/ }))
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ folderId: personalSent.id })))

    // 2. Starred
    await user.click(nav.getByRole('button', { name: '星标' }))
    await user.click(await screen.findByRole('button', { name: '切换邮箱范围，当前为全部账号' }))
    await user.click(await screen.findByRole('menuitemradio', { name: /工作邮箱/ }))
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({
      starred: true,
      accountIds: [work.id],
    })))

    // 3. Snoozed / Reminders: includes Work (2) and Personal (1 via watchReply without inbox), omits 0-count Solo.
    await user.click(nav.getAllByRole('button', { name: /提醒与跟进/ })[0])
    await user.click(await screen.findByRole('button', { name: '切换邮箱范围，当前为全部账号' }))
    expect(await screen.findByRole('menuitemradio', { name: /工作邮箱/ })).toHaveTextContent('2')
    const personalSnoozed = screen.getByRole('menuitemradio', { name: /个人邮箱/ })
    expect(personalSnoozed).toHaveTextContent('1')
    expect(screen.queryByRole('menuitemradio', { name: /测试邮箱/ })).not.toBeInTheDocument()
    await user.click(personalSnoozed)
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({
      reminderFilter: 'all',
      accountIds: [personal.id],
    })))

    // 4. Set Aside: includes Work (1) and Solo (2), omits Personal (0).
    await user.click(nav.getAllByRole('button', { name: /暂放/ })[0])
    await user.click(await screen.findByRole('button', { name: '切换邮箱范围，当前为全部账号' }))
    expect(await screen.findByRole('menuitemradio', { name: /工作邮箱/ })).toHaveTextContent('1')
    const soloSetAside = screen.getByRole('menuitemradio', { name: /测试邮箱/ })
    expect(soloSetAside).toHaveTextContent('2')
    expect(screen.queryByRole('menuitemradio', { name: /个人邮箱/ })).not.toBeInTheDocument()
    await user.click(soloSetAside)
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({
      setAside: 'only',
      accountIds: [solo.id],
    })))

    // 5. Blocked senders
    await user.click(nav.getByRole('button', { name: '更多' }))
    await user.click(nav.getByRole('button', { name: '已屏蔽' }))
    await user.click(await screen.findByRole('button', { name: '切换邮箱范围，当前为全部账号' }))
    await user.click(await screen.findByRole('menuitemradio', { name: /工作邮箱/ }))
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({
      blocked: 'only',
      accountIds: [work.id],
    })))
  })

  it('degrades to static subtitle on single remote account (+ local account), Junk, partial server Archive, and Global Search', async () => {
    const user = userEvent.setup()
    const localAccount = exampleAccount({
      id: 'local',
      displayName: '本机归档',
      emailAddress: 'local@mailx.invalid',
      authentication: { kind: 'local' },
      color: null,
    })
    const singleClient = testClient([work, localAccount])
    const singleInbox = folder(work.id, 'inbox', { unreadCount: 1 })
    const localFolder = folder(localAccount.id, 'other', { id: 'local-2026', name: '2026', origin: 'local' })
    singleClient.listFolders.mockImplementation(async (accountId) => (
      accountId === work.id ? [singleInbox] : [localFolder]
    ))

    const { unmount } = render(<>{withTitleBar(<Workbench client={singleClient} />)}<Toaster /></>)
    await screen.findByRole('heading', { level: 1, name: '收件箱' })
    // 1 remote + 1 local account does NOT activate the remote account scope dropdown.
    expect(screen.queryByRole('button', { name: /^切换邮箱范围/ })).not.toBeInTheDocument()
    unmount()

    // Two remote accounts where only 1 has a remote archive folder -> Server Archive degrades to static; Junk & Global Search also stay static.
    const multiClient = testClient([work, personal])
    const workInbox = folder(work.id, 'inbox', { unreadCount: 1 })
    const workArchive = folder(work.id, 'archive', { name: 'Archive' })
    const workJunk = folder(work.id, 'junk', { name: 'Junk' })
    const personalInbox = folder(personal.id, 'inbox', { unreadCount: 1 })
    multiClient.listFolders.mockImplementation(async (accountId) => (
      accountId === work.id ? [workInbox, workArchive, workJunk] : [personalInbox]
    ))
    multiClient.listEmails.mockResolvedValue(makePage([]))

    render(<>{withTitleBar(<Workbench client={multiClient} />)}<Toaster /></>)
    const nav = within(await screen.findByRole('navigation', { name: '邮箱导航' }))

    // Server Archive with only 1 eligible account stays static.
    await user.click(nav.getByRole('button', { name: '更多' }))
    await user.click(nav.getByRole('button', { name: '归档' }))
    await user.click(await screen.findByRole('tab', { name: '服务器' }))
    expect(screen.queryByRole('button', { name: /^切换邮箱范围/ })).not.toBeInTheDocument()

    // Junk stays static.
    await expandAccount(work.displayName)
    await user.click(screen.getAllByRole('button', { name: '垃圾邮件' })[0])
    expect(await screen.findByRole('heading', { level: 1, name: '垃圾邮件' })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: /^切换邮箱范围/ })).not.toBeInTheDocument()

    // Global Search stays static.
    await user.click(nav.getAllByRole('button', { name: /收件箱/ })[0])
    expect(await screen.findByRole('button', { name: '切换邮箱范围，当前为全部账号' })).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: '搜索邮件' }))
    await user.type(await screen.findByRole('combobox'), 'invoice')
    await user.click(await screen.findByRole('option', { name: '在 全部邮件 中搜索「invoice」' }))
    expect(await screen.findByRole('heading', { level: 1, name: '全部邮件' })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: /^切换邮箱范围/ })).not.toBeInTheDocument()
  })
})
