import { fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import type { ConversationPage, EmailDetail, EmailPage, EmailSummary, Folder, SubscriptionSummary } from '@/generated/accounts'
import { exampleAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { Toaster } from '@/components/ui/toast'
import { withTitleBar } from '@/test/title-bar'
import { Workbench } from './workbench'

const account = exampleAccount({ id: 'acc-1', emailAddress: 'me@example.com' })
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

function makeEmail(id: string, senderAddress: string, senderName: string, subject: string, receivedAt: string, overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    senderGroup: null,
    id,
    accountId: account.id,
    folderId: inbox.id,
    subject,
    from: { name: senderName, address: senderAddress },
    preview: `预览 ${id}`,
    receivedAt,
    isRead: false,
    isStarred: false,
    hasAttachment: false,
    bodyState: 'ready',
    previewState: 'ready',
    offlineState: 'offlineReady',
    pendingChanges: false,
    matchSnippet: null,
    to: { addresses: [{ name: 'Me', address: account.emailAddress }], total: 1 },
    localOnly: false,
    archived: false,
    ...overrides,
  }
}

function makeDetail(summary: EmailSummary, unsubscribe?: EmailDetail['unsubscribe']): EmailDetail {
  return {
    summary,
    to: [{ name: 'Me', address: account.emailAddress }],
    cc: [],
    replyTo: [],
    attachments: [],
    receivedAs: null,
    bodyFailure: null,
    body: { text: `正文 ${summary.id}`, hasHtml: false, truncated: false, remoteImagesBlocked: 0 },
    unsubscribe,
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
      syncedAfter: '2026-09-01',
      syncedBefore: null,
      windowCapped: false,
      historyReachedEnd: false,
    },
  }
}

async function openSubscriptionsViaPalette() {
  fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const input = await screen.findByPlaceholderText(/或输入命令/)
  await userEvent.type(input, '管理订阅')
  await userEvent.click(await screen.findByRole('option', { name: '管理订阅' }))
  return await screen.findByRole('heading', { name: '订阅管理' })
}

describe('Workbench Subscription Manager integration', () => {
  it('exits multi-select, reader preview, and subscriptions view on separate Escape presses', async () => {
    const personal = makeEmail('personal-1', 'friend@example.com', 'Friend', 'Lunch?', '2026-12-10T10:00:00.000Z')
    const newsletter = makeEmail('news-1', 'digest@news.example.com', 'Weekly Digest', 'Issue #1', '2026-12-09T10:00:00.000Z')
    const sub: SubscriptionSummary = {
      accountId: account.id,
      senderAddress: 'digest@news.example.com',
      senderName: 'Weekly Digest',
      totalCount: 1,
      unreadCount: 1,
      recent30dCount: 1,
      latestReceivedAt: newsletter.receivedAt,
      sampleEmailId: newsletter.id,
      unsubscribeEmailId: newsletter.id,
      capabilities: { oneClick: true, webUrl: 'https://news.example.com/u', webIsHttp: false, mailtoUrl: null },
      state: 'active',
      method: null,
      unsubscribedAt: null,
      resumedAfterUnsubscribe: false,
      isBlocked: false,
    }
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox])
    client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox')] })])
    client.listEmails.mockResolvedValue(makePage([personal, newsletter]))
    client.listSubscriptions.mockResolvedValue([sub])
    client.getEmail.mockImplementation(async (id) => makeDetail(id === personal.id ? personal : newsletter))
    client.getConversation.mockImplementation(async (id): Promise<ConversationPage> => ({
      messages: [id === personal.id ? personal : newsletter],
      possiblyIncomplete: false,
    }))

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    await screen.findByRole('list', { name: '邮件列表' })
    await openSubscriptionsViaPalette()

    // Click row to open sample preview in right reading pane.
    const row = await screen.findByText('Weekly Digest')
    await userEvent.click(row)
    expect(await screen.findByText('正文 news-1')).toBeInTheDocument()

    // Enter subscription multi-select mode.
    await userEvent.click(screen.getByRole('button', { name: '选择' }))
    expect(screen.getByText('已选 0 项')).toBeInTheDocument()

    // 1st Escape: clears multi-select ONLY; reader preview and subscriptions view stay open.
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(screen.queryByText('已选 0 项')).not.toBeInTheDocument()
    expect(screen.getByText('正文 news-1')).toBeInTheDocument()
    expect(screen.getByRole('heading', { name: '订阅管理' })).toBeInTheDocument()

    // 2nd Escape: closes reader preview ONLY; subscriptions view stays open.
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitFor(() => expect(screen.queryByText('正文 news-1')).not.toBeInTheDocument())
    expect(screen.getByRole('heading', { name: '订阅管理' })).toBeInTheDocument()

    // 3rd Escape: exits subscriptions view.
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitFor(() => expect(screen.queryByRole('heading', { name: '订阅管理' })).not.toBeInTheDocument())
  })

  it('does not advance to hidden EmailList messages when archiving a subscription sample via single-key shortcut', async () => {
    const personal = makeEmail('personal-2', 'boss@example.com', 'Boss', 'Budget', '2026-12-10T10:00:00.000Z')
    const newsletter = makeEmail('news-2', 'updates@news.example.com', 'Updates', 'Release', '2026-12-09T10:00:00.000Z')
    const sub: SubscriptionSummary = {
      accountId: account.id,
      senderAddress: 'updates@news.example.com',
      senderName: 'Updates',
      totalCount: 1,
      unreadCount: 1,
      recent30dCount: 1,
      latestReceivedAt: newsletter.receivedAt,
      sampleEmailId: newsletter.id,
      unsubscribeEmailId: newsletter.id,
      capabilities: { oneClick: false, webUrl: 'https://news.example.com/u', webIsHttp: false, mailtoUrl: null },
      state: 'active',
      method: null,
      unsubscribedAt: null,
      resumedAfterUnsubscribe: false,
      isBlocked: false,
    }
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox])
    client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox')] })])
    client.listEmails.mockResolvedValue(makePage([newsletter, personal]))
    client.listSubscriptions.mockResolvedValue([sub])
    client.getEmail.mockImplementation(async (id) => makeDetail(id === personal.id ? personal : newsletter))
    client.getConversation.mockImplementation(async (id): Promise<ConversationPage> => ({
      messages: [id === personal.id ? personal : newsletter],
      possiblyIncomplete: false,
    }))
    client.archiveEmails.mockResolvedValue({
      changedCount: 1,
      processedCount: 1,
      skippedIds: [],
      undoToken: 'arch-1',
    })

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    await screen.findByRole('list', { name: '邮件列表' })
    await openSubscriptionsViaPalette()

    await userEvent.click(await screen.findByText('Updates'))
    expect(await screen.findByText('正文 news-2')).toBeInTheDocument()

    // Press single-key archive shortcut `e`: archives news-2 and closes reader without opening personal-2.
    fireEvent.keyDown(window, { key: 'e' })
    await waitFor(() => expect(client.archiveEmails).toHaveBeenCalledWith(['news-2']))
    await waitFor(() => expect(screen.queryByText('正文 news-2')).not.toBeInTheDocument())
    expect(screen.queryByText('正文 personal-2')).not.toBeInTheDocument()
  })

  it('closes a multi-message newsletter conversation preview after archive cleanup even when entered from Archived view', async () => {
    const m1 = makeEmail('thread-m1', 'bulk@news.example.com', 'Bulk Digest', 'Weekly', '2026-12-08T10:00:00.000Z')
    const m2 = makeEmail('thread-m2', 'bulk@news.example.com', 'Bulk Digest', 'Weekly', '2026-12-09T10:00:00.000Z')
    const sub: SubscriptionSummary = {
      accountId: account.id,
      senderAddress: 'bulk@news.example.com',
      senderName: 'Bulk Digest',
      totalCount: 2,
      unreadCount: 2,
      recent30dCount: 2,
      latestReceivedAt: m2.receivedAt,
      sampleEmailId: m2.id,
      unsubscribeEmailId: m2.id,
      capabilities: { oneClick: true, webUrl: 'https://bulk.example.com/u', webIsHttp: false, mailtoUrl: null },
      state: 'active',
      method: null,
      unsubscribedAt: null,
      resumedAfterUnsubscribe: false,
      isBlocked: false,
    }
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox])
    client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox')] })])
    client.listEmails.mockResolvedValue(makePage([m2]))
    client.listSubscriptions.mockResolvedValue([sub])
    client.getEmail.mockImplementation(async (id) => makeDetail(
      id === m1.id ? m1 : m2,
      { webUrl: 'https://bulk.example.com/u', mailtoUrl: null, oneClick: true },
    ))
    client.getConversation.mockResolvedValue({
      messages: [m1, m2],
      possiblyIncomplete: false,
    })
    client.cleanupSubscriptions.mockResolvedValue({
      action: 'archive',
      changedCount: 2,
      skippedNoTrashCount: 0,
      archiveUndoToken: 'undo-bulk',
      deletion: null,
    })

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    // Enter Archived view first so `archivedView === true` before opening Subscriptions via Cmd/Ctrl+K.
    const nav = await screen.findByRole('navigation', { name: '邮箱导航' })
    const more = within(nav).queryByRole('button', { name: '更多' })
    if (more) await userEvent.click(more)
    await userEvent.click(within(nav).getByRole('button', { name: /归档/ }))

    await openSubscriptionsViaPalette()
    await userEvent.click(await screen.findByText('Bulk Digest'))
    expect(await screen.findByText('正文 thread-m2')).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '选择' }))
    await userEvent.click(screen.getByRole('button', { name: '全选' }))
    await userEvent.click(screen.getByRole('button', { name: '归档历史邮件' }))

    await waitFor(() => expect(client.cleanupSubscriptions).toHaveBeenCalledTimes(1))
    await waitFor(() => {
      expect(screen.queryByText('正文 thread-m2')).not.toBeInTheDocument()
      expect(screen.queryByText('正文 thread-m1')).not.toBeInTheDocument()
    })
  })

  it('closes a multi-message newsletter conversation preview after reader-header One-Click archive outside Subscriptions view', async () => {
    const m1 = makeEmail('inbox-m1', 'digest@news.example.com', 'Weekly Digest', 'Issue #1', '2026-12-08T10:00:00.000Z')
    const m2 = makeEmail('inbox-m2', 'digest@news.example.com', 'Weekly Digest', 'Issue #1', '2026-12-09T10:00:00.000Z')
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox])
    client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox')] })])
    client.listEmails.mockResolvedValue(makePage([m2]))
    client.getEmail.mockImplementation(async (id) => makeDetail(
      id === m1.id ? m1 : m2,
      { webUrl: 'https://news.example.com/u', mailtoUrl: null, oneClick: true },
    ))
    client.getConversation.mockResolvedValue({
      messages: [m1, m2],
      possiblyIncomplete: false,
    })
    client.unsubscribeOneClick.mockResolvedValue({
      status: 'completed',
      httpStatus: 200,
      failure: null,
      unsubscribedAt: '2026-12-10T10:00:00.000Z',
    })
    client.cleanupSubscriptions.mockResolvedValue({
      action: 'archive',
      changedCount: 2,
      skippedNoTrashCount: 0,
      archiveUndoToken: 'undo-inbox',
      deletion: null,
    })

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    const list = await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(within(list).getByText('Issue #1'))
    expect(await screen.findByText('正文 inbox-m2')).toBeInTheDocument()

    const unsubscribeButtons = await screen.findAllByRole('button', { name: '退订' })
    await userEvent.click(unsubscribeButtons[0]!)
    const dialog = await screen.findByRole('alertdialog')
    await userEvent.click(within(dialog).getByRole('radio', { name: '归档' }))
    await userEvent.click(within(dialog).getByRole('button', { name: '一键退订' }))

    await waitFor(() => expect(client.unsubscribeOneClick).toHaveBeenCalledTimes(1))
    await waitFor(() => expect(client.cleanupSubscriptions).toHaveBeenCalledWith({
      targets: [{ accountId: account.id, senderAddress: 'digest@news.example.com' }],
      action: 'archive',
    }))
    await waitFor(() => {
      expect(screen.queryByText('正文 inbox-m2')).not.toBeInTheDocument()
      expect(screen.queryByText('正文 inbox-m1')).not.toBeInTheDocument()
    })
  })
})
