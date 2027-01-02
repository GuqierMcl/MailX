import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import type { ConversationPage, EmailDetail, EmailPage, EmailSummary, Folder } from '@/generated/accounts'
import { exampleAccount, exampleEwsAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { MailxClientError } from '@/lib/mailx-client'
import { Toaster } from '@/components/ui/toast'
import { withTitleBar } from '@/test/title-bar'
import { createBodyDownloadQueue } from './body-download-queue'
import { formatFullTime, formatListTime } from './format'
import { Workbench } from './workbench'

const account = exampleAccount({ emailAddress: 'Work@Example.com' })
const inbox: Folder = {
  id: 'inbox', accountId: account.id, parentId: null, name: 'INBOX', role: 'inbox',
  selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
}

function email(id: string, hour: number, overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    senderGroup: null,
    id, accountId: account.id, folderId: inbox.id, subject: id === 'm1' ? '团建地点' : `回复：团建地点`,
    from: { name: '王芳', address: 'wang@example.com' }, preview: `预览 ${id}`,
    receivedAt: `2026-10-18T${String(hour).padStart(2, '0')}:00:00.000Z`, isRead: true, isStarred: false,
    hasAttachment: false, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', pendingChanges: false, matchSnippet: null,
    to: { addresses: [], total: 0 }, localOnly: false, archived: false, ...overrides,
  }
}

const mine = { name: '我自己', address: 'work@example.com' }

const detail = (summary: EmailSummary): EmailDetail => ({
  summary, to: [], cc: [], replyTo: [], attachments: [], receivedAs: null, bodyFailure: null,
  body: { text: `正文 ${summary.id}`, hasHtml: false, truncated: false, remoteImagesBlocked: 0 },
})

const page = (items: EmailSummary[]): EmailPage => ({
  items, nextCursor: null,
  coverage: { headersComplete: true, bodiesComplete: false, indexedBodies: 0, syncedAfter: '2026-09-18', syncedBefore: null, windowCapped: false, historyReachedEnd: false },
})

function setup(thread: EmailSummary[], listed: EmailSummary, options: { possiblyIncomplete?: boolean } = {}) {
  const client = testClient([account])
  client.listFolders.mockResolvedValue([inbox])
  client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox')] })])
  client.listEmails.mockResolvedValue(page([listed]))
  client.getEmail.mockImplementation(async (id) => {
    const found = thread.find((item) => item.id === id) ?? listed
    return detail(found)
  })
  client.getConversation.mockImplementation(async (): Promise<ConversationPage> => ({
    messages: thread, possiblyIncomplete: options.possiblyIncomplete ?? false,
  }))
  return client
}

async function open(client: ReturnType<typeof setup>) {
  render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
  const list = await screen.findByRole('list', { name: '邮件列表' })
  await userEvent.click(within(list).getAllByRole('listitem')[0])
}

/** Collapsed rows in the reader; the list may show the same message as a row of its own. */
const collapsedRows = (id: string) => screen.queryAllByRole('button', { name: new RegExp(`预览 ${id}$`) })
  .filter((button) => !button.closest('[aria-label="邮件列表"]'))

/** The conversation's single scroll container. */
const threadViewport = () => screen.getByRole('group', { name: '这段对话里的邮件' }).parentElement!

/** jsdom has no layout: give each message card a fixed box so the landing scroll is observable. */
function mockCardLayout(boxes: Record<string, [top: number, bottom: number]>) {
  const base = Element.prototype.getBoundingClientRect
  vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function (this: Element) {
    const box = boxes[(this as HTMLElement).dataset?.messageId ?? '']
    if (!box) return base.call(this)
    return DOMRect.fromRect({ x: 0, y: box[0], width: 400, height: box[1] - box[0] })
  })
}

/**
 * Same, but content coordinates move with the reader's scrollTop the way a real
 * browser reports them, so scroll compensation can be observed.
 */
function mockThreadLayout(boxes: Record<string, [top: number, bottom: number]>) {
  const base = Element.prototype.getBoundingClientRect
  vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function (this: Element) {
    const box = boxes[(this as HTMLElement).dataset?.messageId ?? '']
    if (!box) return base.call(this)
    const top = box[0] - threadViewport().scrollTop
    return DOMRect.fromRect({ x: 0, y: top, width: 400, height: box[1] - box[0] })
  })
}

async function setThreadOrder(client: ReturnType<typeof setup>, threadOrder: 'oldestFirst' | 'newestFirst') {
  const snapshot = await client.getSettings()
  await client.updateSettings({
    appearance: { ...snapshot.settings.appearance, threadOrder },
  })
  client.updateSettings.mockClear()
}

const threeMessages = () => [
  email('m1', 8),
  email('m2', 9, { from: mine, subject: 'Re: 团建地点' }),
  email('m3', 10, { isRead: false }),
]

describe('conversation reader', () => {
  it('does not archive an inbox sibling opened inside a server archive thread', async () => {
    const thread = [email('m1', 9), email('m2', 10, { folderId: 'archive' })]
    const client = setup(thread, thread[1])
    client.listAccounts.mockResolvedValue([exampleEwsAccount(account)])
    client.listFolders.mockResolvedValue([inbox, { ...inbox, id: 'archive', name: 'Stored', role: 'archive' }])
    client.listEmails.mockImplementation(async (query) => page(query.folderRole === 'archive' ? [thread[1]] : []))
    render(withTitleBar(<Workbench client={client} />))
    await userEvent.click(await screen.findByRole('button', { name: '更多' }))
    await userEvent.click(screen.getByRole('button', { name: '归档' }))
    await userEvent.click(await screen.findByRole('tab', { name: '服务器' }))
    await userEvent.click(within(await screen.findByRole('list', { name: '邮件列表' })).getByRole('listitem'))
    await screen.findByText('正文 m2')
    const sibling = await screen.findByText('正文 m1')
    await userEvent.click(sibling)
    const siblingArticle = sibling.closest('article')!
    expect(siblingArticle).toHaveAttribute('data-active', 'true')
    const moreBtn = siblingArticle.querySelector('[data-card-more="true"]')!
    await userEvent.click(moreBtn)
    await screen.findByRole('menu')
    expect(screen.queryByRole('menuitem', { name: '归档' })).not.toBeInTheDocument()
    await userEvent.click(moreBtn)
    await waitFor(() => expect(screen.queryByRole('menu')).not.toBeInTheDocument())
    await userEvent.keyboard('e')
    expect(client.archiveEmails).not.toHaveBeenCalled()
    expect(client.unarchiveEmails).toHaveBeenCalledWith(['m2'])
  })

  it('shows the thread header once, count, and expands all messages by default for short threads', async () => {
    const thread = threeMessages()
    await open(setup(thread, thread[2]))
    expect(await screen.findByRole('tablist', { name: '阅读方式' })).toBeInTheDocument()
    expect(screen.getByText('3 封')).toBeInTheDocument()
    expect(screen.getAllByRole('heading', { name: '团建地点' })).toHaveLength(1)
    // Short threads (<= 10 messages) expand every card by default.
    expect(await screen.findByText('正文 m1')).toBeInTheDocument()
    expect(await screen.findByText('正文 m2')).toBeInTheDocument()
    expect(await screen.findByText('正文 m3')).toBeInTheDocument()
    expect(screen.getByText('正文 m3').closest('article')).toHaveAttribute('data-active', 'true')
  })

  it('transfers active selection when clicking an expanded card without collapsing or remounting, and collapses cleanly via the collapse button', async () => {
    const thread = threeMessages()
    const client = setup(thread, thread[2])
    await open(client)
    const m3Body = await screen.findByText('正文 m3')
    const m3Card = m3Body.closest('article')!
    const m1Body = await screen.findByText('正文 m1')
    const m1Card = m1Body.closest('article')!
    const asked = client.getConversation.mock.calls.length

    // Clicking non-active m1 card body activates it without collapsing or remounting m3.
    await userEvent.click(m1Body)
    expect(m1Card).toHaveAttribute('data-active', 'true')
    expect(m3Card).not.toHaveAttribute('data-active')
    expect(screen.getByText('正文 m3').closest('article')).toBe(m3Card)
    expect(client.getConversation.mock.calls.slice(0, asked).every(([id]) => id === 'm3')).toBe(true)
    expect(client.getConversation.mock.calls.every(([id]) => id === 'm3')).toBe(true)

    // Clicking non-active m3 card header activates it without collapsing it.
    const m3Header = m3Card.querySelector('[data-card-header="true"]') as HTMLElement
    await userEvent.click(m3Header)
    expect(m3Card).toHaveAttribute('data-active', 'true')
    expect(m1Card).not.toHaveAttribute('data-active')
    expect(screen.getByText('正文 m3')).toBeInTheDocument()

    // Clicking non-active m1 card header activates m1 without collapsing it.
    const m1Header = m1Card.querySelector('[data-card-header="true"]') as HTMLElement
    await userEvent.click(m1Header)
    expect(m1Card).toHaveAttribute('data-active', 'true')
    expect(screen.getByText('正文 m1')).toBeInTheDocument()

    // Clicking m1's explicit collapse button collapses only m1 and shifts focus back to an open card.
    await userEvent.click(within(m1Card).getByRole('button', { name: '收起这封邮件' }))
    await waitFor(() => expect(collapsedRows('m1')).toHaveLength(1))
    expect(screen.getByText('正文 m3')).toBeInTheDocument()
    // Re-expanding collapsed m1 brings it back alongside m3.
    await userEvent.click(collapsedRows('m1')[0])
    expect(await screen.findByText('正文 m1')).toBeInTheDocument()
    expect(screen.getByText('正文 m3')).toBeInTheDocument()
  })

  it('auto-expands unread messages when opening a thread and marks them read', async () => {
    const thread = threeMessages()
    thread[0] = { ...thread[0], isRead: false }
    const client = setup(thread, thread[2])
    await open(client)
    expect(await screen.findByText('正文 m3')).toBeInTheDocument()
    expect(await screen.findByText('正文 m1')).toBeInTheDocument()
    await waitFor(() => {
      expect(client.setFlag).toHaveBeenCalledWith('m1', 'read', true)
      expect(client.setFlag).toHaveBeenCalledWith('m3', 'read', true)
    })
  })

  it('auto-expands unread messages in a thread without marking them read when auto-mark-as-read is off', async () => {
    const thread = threeMessages()
    thread[0] = { ...thread[0], isRead: false }
    const client = setup(thread, thread[2])
    const snapshot = await client.getSettings()
    await client.updateSettings({ mail: { ...snapshot.settings.mail, autoMarkAsRead: false } })
    await open(client)
    expect(await screen.findByText('正文 m3')).toBeInTheDocument()
    expect(await screen.findByText('正文 m1')).toBeInTheDocument()
    await new Promise((resolve) => setTimeout(resolve, 50))
    expect(client.setFlag).not.toHaveBeenCalled()
    // Manual mark-read from the toolbar still works.
    const markReadButtons = screen.getAllByRole('button', { name: '标为已读' })
      .filter((button) => !button.closest('[aria-label="邮件列表"]'))
    expect(markReadButtons).toHaveLength(1)
    await userEvent.click(markReadButtons[0])
    await waitFor(() => expect(client.setFlag).toHaveBeenCalledWith('m3', 'read', true))
  })

  it('does not retroactively mark a previously active unread card read after re-enabling and clicking another card', async () => {
    const thread = threeMessages()
    const client = setup(thread, thread[2])
    let notifySettings: (event: { revision: number }) => void = () => undefined
    client.onSettingsChanged.mockImplementation(async (listener) => { notifySettings = listener; return () => undefined })
    const snapshot = await client.getSettings()
    await client.updateSettings({ mail: { ...snapshot.settings.mail, autoMarkAsRead: false } })
    await open(client)
    expect(await screen.findByText('正文 m3')).toBeInTheDocument()
    expect(await screen.findByText('正文 m1')).toBeInTheDocument()
    await new Promise((resolve) => setTimeout(resolve, 40))
    expect(client.setFlag).not.toHaveBeenCalled()

    // Turn auto-mark-as-read back on while the thread stays open, then focus another card.
    const next = await client.updateSettings({ mail: { ...snapshot.settings.mail, autoMarkAsRead: true } })
    const beforeCalls = client.getSettings.mock.calls.length
    act(() => notifySettings({ revision: next.revision }))
    await waitFor(() => expect(client.getSettings.mock.calls.length).toBeGreaterThan(beforeCalls))
    await userEvent.click(screen.getByText('正文 m1'))
    await new Promise((resolve) => setTimeout(resolve, 40))
    expect(client.setFlag).not.toHaveBeenCalledWith('m3', 'read', true)
  })

  it('respects autoMarkAsReadDelaySeconds for opened messages and expanded thread cards, cancelling if closed early', async () => {
    const thread = threeMessages()
    thread[0] = { ...thread[0], isRead: false }
    const client = setup(thread, thread[2])
    const snapshot = await client.getSettings()
    await client.updateSettings({
      mail: { ...snapshot.settings.mail, autoMarkAsRead: true, autoMarkAsReadDelaySeconds: 1 },
    })

    await open(client)
    expect(await screen.findByText('正文 m3')).toBeInTheDocument()
    expect(await screen.findByText('正文 m1')).toBeInTheDocument()

    // Still unread well before the 1s delay elapses.
    await new Promise((resolve) => setTimeout(resolve, 150))
    expect(client.setFlag).not.toHaveBeenCalled()

    // Closing the reader before the delay finishes cancels both the active and expanded card timers.
    await userEvent.click(screen.getByRole('button', { name: '关闭邮件' }))
    await new Promise((resolve) => setTimeout(resolve, 1100))
    expect(client.setFlag).not.toHaveBeenCalled()

    // Re-opening and staying past the 1s delay marks both unread cards as read.
    const list = await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(within(list).getAllByRole('listitem')[0])
    expect(await screen.findByText('正文 m3')).toBeInTheDocument()
    await waitFor(() => {
      expect(client.setFlag).toHaveBeenCalledWith('m3', 'read', true)
      expect(client.setFlag).toHaveBeenCalledWith('m1', 'read', true)
    }, { timeout: 2500 })
  })

  it('expands all cards up to 16 messages and folds long middle runs on threads over 16 messages', async () => {
    const sixteen = Array.from({ length: 16 }, (_, index) => email(`s${index + 1}`, index + 1))
    const { unmount } = render(<>{withTitleBar(<Workbench client={setup(sixteen, sixteen[15])} />)}<Toaster /></>)
    const list16 = await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(within(list16).getAllByRole('listitem')[0])
    expect(await screen.findByText('正文 s16')).toBeInTheDocument()
    expect(await screen.findByText('正文 s1')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: /展开中间的/ })).not.toBeInTheDocument()
    unmount()

    const thread = Array.from({ length: 18 }, (_, index) => email(`m${index + 1}`, index + 1))
    await open(setup(thread, thread[17]))
    await screen.findByText('正文 m18')
    // Latest 5 (m14..m18) are expanded; m1 (root) and m13 (adjacent to m14) stay visible; m2..m12 fold into one pill.
    expect(collapsedRows('m1')).toHaveLength(1)
    expect(collapsedRows('m2')).toHaveLength(0)
    expect(collapsedRows('m12')).toHaveLength(0)
    expect(collapsedRows('m13')).toHaveLength(1)
    await userEvent.click(screen.getByRole('button', { name: '展开中间的 11 封邮件' }))
    expect(collapsedRows('m2')).toHaveLength(1)
    expect(collapsedRows('m12')).toHaveLength(1)
    expect(screen.queryByRole('button', { name: '展开中间的 11 封邮件' })).not.toBeInTheDocument()
  })

  it('lists every collapsed row directly without middle folding when collapseLongThreads is false', async () => {
    const thread = Array.from({ length: 18 }, (_, index) => email(`m${index + 1}`, index + 1))
    const client = setup(thread, thread[17])
    const snapshot = await client.getSettings()
    await client.updateSettings({
      appearance: { ...snapshot.settings.appearance, collapseLongThreads: false },
    })
    await open(client)
    await screen.findByText('正文 m18')
    expect(screen.queryByRole('button', { name: /展开中间的/ })).not.toBeInTheDocument()
    expect(collapsedRows('m1')).toHaveLength(1)
    expect(collapsedRows('m2')).toHaveLength(1)
    expect(collapsedRows('m12')).toHaveLength(1)
    expect(collapsedRows('m13')).toHaveLength(1)
  })

  it('collapses all back to the active message and expands all again from the thread toolbar', async () => {
    const thread = threeMessages()
    await open(setup(thread, thread[2]))
    await screen.findByText('正文 m3')
    await userEvent.click(screen.getByRole('button', { name: '全部折叠' }))
    await waitFor(() => expect(collapsedRows('m1')).toHaveLength(1))
    expect(collapsedRows('m2')).toHaveLength(1)
    expect(screen.getByText('正文 m3')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '全部展开' }))
    expect(await screen.findByText('正文 m1')).toBeInTheDocument()
    expect(await screen.findByText('正文 m2')).toBeInTheDocument()
    expect(screen.getByText('正文 m3')).toBeInTheDocument()
  })

  it('keeps the conversation open and migrates the anchor when deleting the anchor message', async () => {
    const thread = threeMessages()
    const client = setup(thread, thread[2])
    const trash: Folder = {
      id: 'trash', accountId: account.id, parentId: null, name: 'Trash', role: 'trash',
      selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
    }
    client.listFolders.mockResolvedValue([inbox, trash])
    client.deleteEmails.mockResolvedValue({ batchId: 'b1', skippedIds: [], permanent: false, undoUntil: new Date(Date.now() + 5000).toISOString() })
    client.getConversation.mockImplementation(async (seedId): Promise<ConversationPage> => ({
      messages: seedId === 'm2' ? thread.slice(0, 2) : thread,
      possiblyIncomplete: false,
    }))
    await open(client)
    await screen.findByText('正文 m3')
    const m3Card = screen.getByText('正文 m3').closest('article')!
    // jsdom has no layout, so pointerdown at (0, 0) is claimed by the panel resize handle;
    // fireEvent.click opens Base UI menus just as in mail-rail.test.tsx.
    fireEvent.click(within(m3Card).getByRole('button', { name: '更多操作' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '删除' }))
    // Anchor migrated from m3 to m2; conversation stays open with surviving messages.
    expect(await screen.findByText('正文 m2')).toBeInTheDocument()
    expect(screen.queryByText('正文 m3')).not.toBeInTheDocument()
    expect(screen.getByText('2 封')).toBeInTheDocument()
  })

  it('switches to the single reader and back', async () => {
    const thread = threeMessages()
    await open(setup(thread, thread[2]))
    await screen.findByText('正文 m3')
    await userEvent.click(screen.getByRole('tab', { name: '单封' }))
    expect(screen.queryByText('正文 m1')).not.toBeInTheDocument()
    expect(screen.getByText('正文 m3')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('tab', { name: '对话' }))
    expect(await screen.findByText('正文 m1')).toBeInTheDocument()
  })

  it('keeps the normal reader for a one-message thread', async () => {
    const only = email('m1', 8)
    await open(setup([only], only))
    expect(await screen.findByText('正文 m1')).toBeInTheDocument()
    expect(screen.queryByRole('tablist', { name: '阅读方式' })).not.toBeInTheDocument()
    expect(screen.queryByText('1 封')).not.toBeInTheDocument()
  })

  it('keeps the normal reader when the thread cannot be read', async () => {
    const thread = threeMessages()
    const client = setup(thread, thread[2])
    client.getConversation.mockRejectedValue(new MailxClientError({ code: 'notFound', message: '内容不存在。', field: null }))
    await open(client)
    expect(await screen.findByText('正文 m3')).toBeInTheDocument()
    expect(screen.queryByRole('tablist', { name: '阅读方式' })).not.toBeInTheDocument()
  })

  it('keeps the normal reader for a solo local-only copy and opens threads for linked local-only replies', async () => {
    const solo = email('local-sent:solo', 10, { localOnly: true })
    await open(setup([solo], solo))
    expect(await screen.findByText('正文 local-sent:solo')).toBeInTheDocument()
    expect(screen.queryByRole('tablist', { name: '阅读方式' })).not.toBeInTheDocument()
  })

  it('says quietly when earlier messages may be missing', async () => {
    const thread = threeMessages()
    await open(setup(thread, thread[2], { possiblyIncomplete: true }))
    expect(await screen.findByText('本机可能没有这段对话的全部邮件')).toBeInTheDocument()
  })

  it('limits concurrent body downloads per account and prioritizes visible cards', async () => {
    const queue = createBodyDownloadQueue(2)
    let active = 0
    let peak = 0
    const order: string[] = []
    const resolvers: (() => void)[] = []
    const makeTask = (name: string) => () => new Promise<string>((resolve) => {
      active += 1
      peak = Math.max(peak, active)
      order.push(name)
      resolvers.push(() => { active -= 1; resolve(name) })
    })
    const p1 = queue.enqueue({ accountId: 'a1', priority: 0, run: makeTask('t1') })
    const p2 = queue.enqueue({ accountId: 'a1', priority: 0, run: makeTask('t2') })
    const p3 = queue.enqueue({ accountId: 'a1', priority: 0, run: makeTask('t3-low') })
    const p4 = queue.enqueue({ accountId: 'a1', priority: 2, run: makeTask('t4-high') })
    await vi.waitFor(() => expect(resolvers).toHaveLength(2))
    expect(peak).toBe(2)
    resolvers.shift()!()
    await vi.waitFor(() => expect(order).toHaveLength(3))
    // High-priority visible card runs ahead of low-priority offscreen card.
    expect(order[2]).toBe('t4-high')
    while (resolvers.length > 0) resolvers.shift()!()
    await vi.waitFor(() => expect(order).toHaveLength(4))
    while (resolvers.length > 0) resolvers.shift()!()
    expect(await Promise.all([p1, p2, p3, p4])).toEqual(['t1', 't2', 't3-low', 't4-high'])
  })

  it('keeps the conversation stream open when activating a local-only sent card inside a thread', async () => {
    const thread = threeMessages()
    thread[1] = { ...thread[1], localOnly: true }
    await open(setup(thread, thread[2]))
    await screen.findByText('正文 m3')
    const m2Body = await screen.findByText('正文 m2')
    await userEvent.click(m2Body)
    // Thread stream stays intact rather than collapsing back to single reader.
    expect(m2Body.closest('article')).toHaveAttribute('data-active', 'true')
    expect(screen.getByText('正文 m3')).toBeInTheDocument()
    expect(screen.getByRole('tablist', { name: '阅读方式' })).toBeInTheDocument()
  })

  it('shifts active focus to another open card when collapsing the active card, without stealing focus when collapsing a non-active card', async () => {
    const thread = threeMessages()
    await open(setup(thread, thread[2]))
    await screen.findByText('正文 m3')
    const m1Body = await screen.findByText('正文 m1')
    await userEvent.click(m1Body)
    // m1 is now active; collapsing non-active m3 keeps m1 active.
    const m3Card = screen.getByText('正文 m3').closest('article')!
    const m1Card = m1Body.closest('article')!
    expect(m1Card).toHaveAttribute('data-active', 'true')
    await userEvent.click(within(m3Card).getByRole('button', { name: '收起这封邮件' }))
    await waitFor(() => expect(collapsedRows('m3')).toHaveLength(1))
    expect(screen.getByText('正文 m1').closest('article')).toHaveAttribute('data-active', 'true')

    // Activate m2, then collapse active m2 -> focus moves back to open m1.
    const m2Body = await screen.findByText('正文 m2')
    await userEvent.click(m2Body)
    const m2Card = m2Body.closest('article')!
    expect(m2Card).toHaveAttribute('data-active', 'true')
    await userEvent.click(within(m2Card).getByRole('button', { name: '收起这封邮件' }))
    await waitFor(() => expect(collapsedRows('m2')).toHaveLength(1))
    expect(screen.getByText('正文 m1').closest('article')).toHaveAttribute('data-active', 'true')
  })

  it('acts on a non-active card from its portaled More menu without stealing selection (mark unread and delete)', async () => {
    const thread = threeMessages()
    thread[2] = { ...thread[2], isRead: true }
    const trash: Folder = {
      id: 'trash', accountId: account.id, parentId: null, name: 'Trash', role: 'trash',
      selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
    }
    const client = setup(thread, thread[2])
    client.listFolders.mockResolvedValue([inbox, trash])
    client.deleteEmails.mockResolvedValue({
      batchId: 'del-m1', skippedIds: [], permanent: false, undoUntil: new Date(Date.now() + 5_000).toISOString(),
    })
    await open(client)
    await screen.findByText('正文 m3')
    const m1Card = (await screen.findByText('正文 m1')).closest('article')!
    const m3Card = screen.getByText('正文 m3').closest('article')!
    expect(m3Card).toHaveAttribute('data-active', 'true')

    // Mark non-active m1 unread via its More menu -> m3 stays active and m1 is NOT immediately re-marked read.
    fireEvent.click(within(m1Card).getByRole('button', { name: '更多操作' }))
    fireEvent.click(await screen.findByRole('menuitem', { name: '标为未读' }))
    await waitFor(() => expect(client.setFlag).toHaveBeenCalledWith('m1', 'read', false))
    expect(m3Card).toHaveAttribute('data-active', 'true')
    expect(m1Card).not.toHaveAttribute('data-active')
    expect(client.setFlag).not.toHaveBeenCalledWith('m1', 'read', true)

    // Delete non-active m1 via its More menu -> m3 stays active and conversation remains open.
    fireEvent.click(within(m1Card).getByRole('button', { name: '更多操作' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '删除' }))
    await waitFor(() => expect(client.deleteEmails).toHaveBeenCalledWith(['m1'], false))
    expect(screen.getByText('正文 m3').closest('article')).toHaveAttribute('data-active', 'true')
    expect(screen.getByRole('tablist', { name: '阅读方式' })).toBeInTheDocument()
  })

  it('keeps the active card expanded when clicking Expand All on a thread over 16 messages', async () => {
    const thread = Array.from({ length: 18 }, (_, index) => email(`m${index + 1}`, (index % 20) + 1))
    await open(setup(thread, thread[0]))
    expect(await screen.findByText('正文 m1')).toBeInTheDocument()
    expect(screen.getByText('正文 m1').closest('article')).toHaveAttribute('data-active', 'true')

    await userEvent.click(screen.getByRole('button', { name: '全部展开' }))
    await waitFor(() => expect(screen.getByText('正文 m1')).toBeInTheDocument())
    expect(screen.getByText('正文 m1').closest('article')).toHaveAttribute('data-active', 'true')
    expect(screen.getByText('正文 m18')).toBeInTheDocument()
  })

  it('opens a short, fully read conversation on the message the user opened', async () => {
    const thread = threeMessages().map((message) => ({ ...message, isRead: true }))
    mockCardLayout({ m1: [100, 600], m2: [612, 1000], m3: [1012, 1400] })
    await open(setup(thread, thread[2]))
    expect(await screen.findByText('正文 m3')).toBeInTheDocument()
    // The newest card is brought to the top instead of leaving the oldest message in view.
    await waitFor(() => expect(threadViewport().scrollTop).toBe(1004))
  })

  it('opens a short conversation at the first unread message, not the oldest', async () => {
    const thread = threeMessages()
    thread[1] = { ...thread[1], isRead: false }
    mockCardLayout({ m1: [100, 600], m2: [612, 1000], m3: [1012, 1400] })
    await open(setup(thread, thread[2]))
    expect(await screen.findByText('正文 m2')).toBeInTheDocument()
    await waitFor(() => expect(threadViewport().scrollTop).toBe(604))
  })

  it('shows the newest message first when the reader is set to newest-on-top', async () => {
    const thread = threeMessages()
    const client = setup(thread, thread[2])
    await setThreadOrder(client, 'newestFirst')
    await open(client)
    await screen.findByText('正文 m3')
    expect(screen.getAllByRole('article').map((article) => article.getAttribute('data-message-id')))
      .toEqual(['m3', 'm2', 'm1'])
  })

  it('toggles conversation order from the toolbar icon button, updates scroll position, and persists the setting', async () => {
    const thread = threeMessages().map((message) => ({ ...message, isRead: true }))
    mockCardLayout({ m1: [100, 600], m2: [612, 1000], m3: [1012, 1400] })
    const client = setup(thread, thread[2])
    await open(client)
    expect(await screen.findByText('正文 m3')).toBeInTheDocument()
    await waitFor(() => expect(threadViewport().scrollTop).toBe(1004))
    expect(screen.getAllByRole('article').map((article) => article.getAttribute('data-message-id')))
      .toEqual(['m1', 'm2', 'm3'])

    const savedThreadOrders = () => client.updateSettings.mock.calls
      .map(([patch]) => patch.appearance?.threadOrder)
      .filter((order): order is 'oldestFirst' | 'newestFirst' => order !== undefined)

    await userEvent.click(screen.getByRole('button', { name: '排序：最新在下，点击切换到最新在上' }))
    await waitFor(() => expect(screen.getAllByRole('article').map((article) => article.getAttribute('data-message-id')))
      .toEqual(['m3', 'm2', 'm1']))
    expect(threadViewport().scrollTop).toBe(0)
    await waitFor(() => expect(savedThreadOrders()).toEqual(['newestFirst']))

    await userEvent.click(screen.getByRole('button', { name: '排序：最新在上，点击切换到最新在下' }))
    await waitFor(() => expect(screen.getAllByRole('article').map((article) => article.getAttribute('data-message-id')))
      .toEqual(['m1', 'm2', 'm3']))
    expect(threadViewport().scrollTop).toBe(1004)
    await waitFor(() => expect(savedThreadOrders()).toEqual(['newestFirst', 'oldestFirst']))
  })

  it('shows the sort order icon button even for a two-message thread while hiding expand/collapse all', async () => {
    const thread = [email('m1', 8), email('m2', 9)]
    await open(setup(thread, thread[1]))
    await screen.findByText('正文 m2')
    expect(screen.getByRole('button', { name: '排序：最新在下，点击切换到最新在上' })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '全部折叠' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '全部展开' })).not.toBeInTheDocument()
  })

  it('rolls back conversation order and reports an error when saving the toggled order fails', async () => {
    const thread = threeMessages()
    const client = setup(thread, thread[2])
    const originalUpdate = client.updateSettings.getMockImplementation()!
    client.updateSettings.mockImplementation(async (patch) => {
      if (patch.appearance) {
        throw new MailxClientError({ code: 'storageUnavailable', message: '写入失败', field: null })
      }
      return originalUpdate(patch)
    })
    await open(client)
    await screen.findByText('正文 m3')

    await userEvent.click(screen.getByRole('button', { name: '排序：最新在下，点击切换到最新在上' }))
    await waitFor(() => expect(screen.getAllByRole('article').map((article) => article.getAttribute('data-message-id')))
      .toEqual(['m1', 'm2', 'm3']))
    expect((await screen.findAllByText('未能保存设置')).length).toBeGreaterThan(0)
  })

  it('keeps a newest-on-top conversation at the top when opening', async () => {
    const thread = threeMessages()
    mockCardLayout({ m1: [100, 600], m2: [612, 1000], m3: [1012, 1400] })
    const client = setup(thread, thread[2])
    await setThreadOrder(client, 'newestFirst')
    await open(client)
    expect(await screen.findByText('正文 m3')).toBeInTheDocument()
    await waitFor(() => expect(threadViewport().scrollTop).toBe(0))
  })

  it('keeps the reading position when a reply arrives above a scrolling reader', async () => {
    const thread = threeMessages()
    const boxes: Record<string, [number, number]> = { m3: [100, 500], m2: [512, 900], m1: [912, 1200] }
    mockThreadLayout(boxes)
    const client = setup(thread, thread[2])
    await setThreadOrder(client, 'newestFirst')
    let current = [...thread]
    client.getConversation.mockImplementation(async (): Promise<ConversationPage> => ({
      messages: current, possiblyIncomplete: false,
    }))
    await open(client)
    await screen.findByText('正文 m1')
    const viewport = threadViewport()
    await act(async () => { viewport.scrollTop = 400 })

    // A new reply is inserted above; everything else moves down by its height.
    boxes.m4 = [100, 200]
    boxes.m3 = [200, 600]
    boxes.m2 = [612, 1000]
    boxes.m1 = [1012, 1300]
    current = [...thread, email('m4', 11)]
    client.onMailStateChanged.mock.calls[0]?.[0]?.({
      kind: 'flags', source: 'user', accountIds: [account.id], emailIds: ['m4'],
      changedCount: 1, undoToken: null,
    })

    expect(await screen.findByRole('button', { name: /预览 m4$/ })).toBeInTheDocument()
    await waitFor(() => expect(viewport.scrollTop).toBe(500))
  })

  it('lets a reply arrive at the top when the reader is already there', async () => {
    const thread = threeMessages()
    const boxes: Record<string, [number, number]> = { m3: [100, 500], m2: [512, 900], m1: [912, 1200] }
    mockThreadLayout(boxes)
    const client = setup(thread, thread[2])
    await setThreadOrder(client, 'newestFirst')
    let current = [...thread]
    client.getConversation.mockImplementation(async (): Promise<ConversationPage> => ({
      messages: current, possiblyIncomplete: false,
    }))
    await open(client)
    await screen.findByText('正文 m1')
    const viewport = threadViewport()
    await act(async () => { viewport.scrollTop = 40 })

    boxes.m4 = [100, 200]
    boxes.m3 = [200, 600]
    boxes.m2 = [612, 1000]
    boxes.m1 = [1012, 1300]
    current = [...thread, email('m4', 11)]
    client.onMailStateChanged.mock.calls[0]?.[0]?.({
      kind: 'flags', source: 'user', accountIds: [account.id], emailIds: ['m4'],
      changedCount: 1, undoToken: null,
    })

    expect(await screen.findByRole('button', { name: /预览 m4$/ })).toBeInTheDocument()
    await waitFor(() => expect(viewport.scrollTop).toBe(40))
  })

  it('keeps the conversation open when background sync refreshes the thread before the active card reports notFound', async () => {
    const thread = threeMessages()
    let currentThread = [...thread]
    let rejectM3: ((err: Error) => void) | null = null
    let m3Gone = false
    const client = setup(thread, thread[2])
    client.getConversation.mockImplementation(async (): Promise<ConversationPage> => ({
      messages: currentThread, possiblyIncomplete: false,
    }))
    client.getEmail.mockImplementation(async (id) => {
      if (id === 'm3' && m3Gone) {
        return new Promise<EmailDetail>((_, reject) => { rejectM3 = reject })
      }
      const found = thread.find((item) => item.id === id) ?? thread[2]
      return detail(found)
    })
    await open(client)
    expect(await screen.findByText('正文 m3')).toBeInTheDocument()

    // Simulate background sync removing m3: conversation list updates first, then detail reports notFound.
    const callsBefore = client.getConversation.mock.calls.length
    currentThread = [thread[0], thread[1]]
    m3Gone = true
    const onChanged = client.onMailStateChanged.mock.calls[0]?.[0]
    expect(onChanged).toBeTypeOf('function')
    onChanged?.({
      kind: 'flags', source: 'user', accountIds: [account.id], emailIds: ['m3'],
      changedCount: 1, undoToken: null,
    })

    // Wait for the refreshed conversation list (without m3) to settle first.
    await waitFor(() => expect(client.getConversation.mock.calls.length).toBeGreaterThan(callsBefore))
    await waitFor(() => expect(rejectM3).not.toBeNull())
    // Now m3 detail fails with notFound.
    rejectM3!(new MailxClientError({ code: 'notFound', message: '内容不存在。', field: null }))

    // Conversation migrates focus to surviving m2 instead of closing the reader.
    await waitFor(() => expect(screen.getByText('正文 m2').closest('article')).toHaveAttribute('data-active', 'true'))
    expect(screen.getByRole('tablist', { name: '阅读方式' })).toBeInTheDocument()
  })

  it('keeps ReaderToolbar mounted as the same DOM node and shows fallback subject when switching conversations', async () => {
    const threadA = [
      email('a1', 8, { subject: '项目方案评审' }),
      email('a2', 9, { subject: 'Re: 项目方案评审' }),
    ]
    const threadBHead = email('b1', 10, { subject: '下周排期确认' })
    const threadB = [
      threadBHead,
      email('b2', 11, { subject: 'Re: 下周排期确认' }),
    ]

    let resolveConvB: ((value: ConversationPage) => void) | null = null
    let resolveDetailB: ((value: EmailDetail) => void) | null = null
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox])
    client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox')] })])
    client.listEmails.mockResolvedValue(page([threadA[1], threadB[1]]))
    client.getConversation.mockImplementation(async (id) => {
      if (id === 'b2') {
        return new Promise<ConversationPage>((resolve) => { resolveConvB = resolve })
      }
      return { messages: threadA, possiblyIncomplete: false }
    })
    client.getEmail.mockImplementation(async (id) => {
      if (id === 'b2') {
        return new Promise<EmailDetail>((resolve) => { resolveDetailB = resolve })
      }
      const found = [...threadA, ...threadB].find((item) => item.id === id) ?? threadA[1]
      return detail(found)
    })

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    const list = await screen.findByRole('list', { name: '邮件列表' })
    const rows = within(list).getAllByRole('listitem')

    await userEvent.click(rows[0])
    expect(await screen.findByText('正文 a2')).toBeInTheDocument()
    const toolbarBefore = screen.getByRole('toolbar', { name: '邮件操作' })

    // Switch to the second conversation while both getConversation and getEmail are still pending.
    await userEvent.click(rows[1])
    expect(screen.getByRole('toolbar', { name: '邮件操作' })).toBe(toolbarBefore)
    await waitFor(() => expect(resolveConvB).not.toBeNull())
    expect(screen.getByRole('toolbar', { name: '邮件操作' })).toBe(toolbarBefore)
    // Tabs remain pinned and single-message EmailView does not transiently mount while thread resolves.
    expect(screen.getByRole('tablist', { name: '阅读方式' })).toBeInTheDocument()
    expect(screen.getByRole('heading', { name: 'Re: 下周排期确认' })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '展开收件人详情' })).not.toBeInTheDocument()

    // Resolve conversation & detail for thread B and verify toolbar identity never remounted.
    act(() => {
      resolveConvB?.({ messages: threadB, possiblyIncomplete: false })
      resolveDetailB?.(detail(threadB[1]))
    })
    expect(await screen.findByText('正文 b2')).toBeInTheDocument()
    expect(screen.getByRole('toolbar', { name: '邮件操作' })).toBe(toolbarBefore)
  })

  it('expands only unread messages when threadExpand is unreadAndLatest, and only the newest/entry message when all are read', async () => {
    const unreadThread = [
      email('m1', 8, { isRead: true }),
      email('m2', 9, { from: mine, subject: 'Re: 团建地点', isRead: false }),
      email('m3', 10, { isRead: false }),
    ]
    const unreadClient = setup(unreadThread, unreadThread[2])
    const snapshot = await unreadClient.getSettings()
    await unreadClient.updateSettings({
      appearance: { ...snapshot.settings.appearance, threadExpand: 'unreadAndLatest' },
    })

    const { unmount } = render(<>{withTitleBar(<Workbench client={unreadClient} />)}<Toaster /></>)
    const list = await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(within(list).getAllByRole('listitem')[0])

    expect(await screen.findByText('正文 m3')).toBeInTheDocument()
    expect(await screen.findByText('正文 m2')).toBeInTheDocument()
    expect(screen.queryByText('正文 m1')).not.toBeInTheDocument()
    expect(collapsedRows('m1')).toHaveLength(1)

    unmount()

    const allReadThread = [email('m1', 8), email('m2', 9), email('m3', 10)]
    const readClient = setup(allReadThread, allReadThread[2])
    const readSnapshot = await readClient.getSettings()
    await readClient.updateSettings({
      appearance: { ...readSnapshot.settings.appearance, threadExpand: 'unreadAndLatest' },
    })

    render(<>{withTitleBar(<Workbench client={readClient} />)}<Toaster /></>)
    const readList = await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(within(readList).getAllByRole('listitem')[0])

    expect(await screen.findByText('正文 m3')).toBeInTheDocument()
    expect(screen.queryByText('正文 m1')).not.toBeInTheDocument()
    expect(screen.queryByText('正文 m2')).not.toBeInTheDocument()
    expect(collapsedRows('m1')).toHaveLength(1)
    expect(collapsedRows('m2')).toHaveLength(1)
  })

  it('expands the newest message and shows full timestamps on expanded cards when opening a read thread from an older folder entry', async () => {
    const thread = [
      email('m1', 8),
      email('m2', 9),
      email('m3', 10, { folderId: 'sent', from: mine, subject: 'Re: 团建地点' }),
    ]
    // List row in Inbox points to m2 (e.g. newest reply m3 lives in Sent).
    const client = setup(thread, thread[1])
    const snapshot = await client.getSettings()
    await client.updateSettings({
      appearance: { ...snapshot.settings.appearance, threadExpand: 'unreadAndLatest' },
    })

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    const list = await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(within(list).getAllByRole('listitem')[0])

    expect(await screen.findByText('正文 m3')).toBeInTheDocument()
    expect(screen.queryByText('正文 m1')).not.toBeInTheDocument()
    expect(screen.queryByText('正文 m2')).not.toBeInTheDocument()

    // Expanded card displays the full timestamp.
    expect(screen.getByText(formatFullTime(thread[2].receivedAt))).toBeInTheDocument()

    // Collapsed rows keep the compact list timestamp with a full-timestamp tooltip.
    const rowM1 = collapsedRows('m1')[0]
    const timeM1 = within(rowM1).getByText(formatListTime(thread[0].receivedAt))
    expect(timeM1).toHaveAttribute('title', formatFullTime(thread[0].receivedAt))
  })

  it('uses the latest non-empty thread subject on normal open while keeping entryId heading for preferEntry search hits', async () => {
    // 1) Normal Inbox open (`preferEntry = false`): entryId is older received m1 ('旧主题'),
    // while our newer local-sent reply changed the subject to 'Re: 新主题' and a trailing
    // prefix-only reply ('Re:  ') must not clobber the heading.
    const updatedThread = [
      email('m1', 8, { subject: '旧主题' }),
      email('local-sent:o1', 9, { from: mine, subject: 'Re: 新主题', localOnly: true }),
      email('m3', 10, { from: mine, subject: 'Re:  ', folderId: 'sent' }),
    ]
    const normalClient = setup(updatedThread, updatedThread[0])
    const view1 = render(<>{withTitleBar(<Workbench client={normalClient} />)}<Toaster /></>)
    const normalList = await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(within(normalList).getAllByRole('listitem')[0])

    // Top conversation heading adopts the newest message with a non-empty base subject ('新主题').
    expect(await screen.findByRole('heading', { name: '新主题' })).toBeInTheDocument()
    expect(await screen.findByText('正文 local-sent:o1')).toBeInTheDocument()
    expect(await screen.findByText('正文 m1')).toBeInTheDocument()

    // Older card with different base subject ('旧主题') displays its distinct sub-subject,
    // while the latest sent card matches the heading and does not duplicate it.
    const oldCard = screen.getByText('正文 m1').closest('article')!
    const sentCard = screen.getByText('正文 local-sent:o1').closest('article')!
    expect(oldCard.querySelector('[data-slot="card-distinct-subject"]')).toHaveTextContent('主题：旧主题')
    expect(sentCard.querySelector('[data-slot="card-distinct-subject"]')).toBeNull()
    view1.unmount()

    // 2) Active search open (`preferEntry = true`): clicking middle hit `local-sent:o1` anchors
    // the conversation heading on `entryId` ('测试222的方法') rather than newer `m3` ('Re: 测试222').
    const searchThread = [
      email('m1', 8, { subject: '测试222' }),
      email('local-sent:o1', 9, { from: mine, subject: 'Re: 测试222的方法', localOnly: true }),
      email('m3', 10, { subject: 'Re: 测试222' }),
    ]
    const searchClient = setup(searchThread, searchThread[1])
    render(<>{withTitleBar(<Workbench client={searchClient} />)}<Toaster /></>)
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(screen.getByRole('button', { name: '搜索邮件' }))
    const searchInput = await screen.findByRole('combobox')
    await userEvent.type(searchInput, '测试222的方法{Enter}')

    const searchList = await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(within(searchList).getAllByRole('listitem')[0])

    expect(await screen.findByRole('heading', { name: '测试222的方法' })).toBeInTheDocument()
    expect(await screen.findByText('正文 local-sent:o1')).toBeInTheDocument()
    expect(await screen.findByText('正文 m1')).toBeInTheDocument()

    const m1Card = screen.getByText('正文 m1').closest('article')!
    const localCard = screen.getByText('正文 local-sent:o1').closest('article')!
    const m3Card = screen.getByText('正文 m3').closest('article')!
    expect(m1Card.querySelector('[data-slot="card-distinct-subject"]')).toHaveTextContent('主题：测试222')
    expect(localCard.querySelector('[data-slot="card-distinct-subject"]')).toBeNull()
    expect(m3Card.querySelector('[data-slot="card-distinct-subject"]')).toHaveTextContent('主题：Re: 测试222')
  })

  it('opens in single-message mode by default when conversationMode is off and supports listAndReader thread rows', async () => {
    const thread = [
      email('m1', 8, { isRead: false, subject: '项目排期' }),
      email('m2', 9, { from: mine, subject: 'Re: 项目排期', folderId: 'sent' }),
    ]
    const threadRow: EmailSummary = {
      ...thread[0],
      threadGroup: {
        conversationId: 'conv-1',
        total: 2,
        unread: 1,
        participants: [
          { name: '王芳', address: 'wang@example.com', isSelf: false, hasUnread: true },
          { name: '我自己', address: 'work@example.com', isSelf: true, hasUnread: false },
        ],
        participantCount: 2,
        counterpart: { name: '王芳', address: 'wang@example.com' },
        members: [{
          id: 'm1', accountId: account.id, folderId: inbox.id, isRead: false, isStarred: false, archived: false, localOnly: false,
        }],
      },
    }
    const client = setup(thread, threadRow)
    const trash: Folder = { ...inbox, id: 'trash', name: 'Trash', role: 'trash' }
    client.listFolders.mockResolvedValue([inbox, trash])
    const snapshot = await client.getSettings()
    await client.updateSettings({
      appearance: { ...snapshot.settings.appearance, conversationMode: 'listAndReader' },
    })

    const { unmount } = render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    const list = await screen.findByRole('list', { name: '邮件列表' })
    const row = within(list).getAllByRole('listitem')[0]
    expect(row).toHaveAttribute('data-thread-group')
    expect(row.querySelector('[data-slot="thread-count-badge"]')).toHaveTextContent('2')
    expect(row.querySelector('[data-slot="thread-participants"]')).toHaveTextContent('王芳、我')
    expect(row.querySelector('[data-slot="bundle-chevron"]')).toBeNull()

    // Deleting the collapsed Inbox thread row only deletes the in-scope Inbox member (m1), never Sent m2.
    await userEvent.hover(row)
    await new Promise((resolve) => setTimeout(resolve, 250))
    await userEvent.click(within(row).getByRole('button', { name: '删除' }))
    await waitFor(() => expect(client.deleteEmails).toHaveBeenCalledWith(['m1'], false))

    unmount()

    // When conversationMode is 'off', opening a multi-message email defaults to single-message view.
    const offClient = setup(thread, thread[0])
    const offSnap = await offClient.getSettings()
    await offClient.updateSettings({
      appearance: { ...offSnap.settings.appearance, conversationMode: 'off' },
    })
    await open(offClient)
    expect(await screen.findByText('正文 m1')).toBeInTheDocument()
    expect(screen.queryByText('正文 m2')).not.toBeInTheDocument()
  })

  it('keeps server thread actions available when the newest row is a local-sent echo, filters localOnly members on setFlags, updates participant unread state, and preserves newest participants', async () => {
    const serverMsg = email('m1', 8, { isRead: false, subject: '合作确认' })
    const localReply = email('local-sent:o1', 9, {
      from: mine,
      subject: 'Re: 合作确认',
      folderId: 'sent',
      localOnly: true,
      isRead: true,
    })
    const threadRow: EmailSummary = {
      ...localReply,
      isRead: false,
      threadGroup: {
        conversationId: 'conv-mixed-local',
        total: 4,
        unread: 1,
        participants: [
          { name: '王芳', address: 'wang@example.com', isSelf: false, hasUnread: true },
          { name: '李明', address: 'li@example.com', isSelf: false, hasUnread: false },
          { name: '张华', address: 'zhang@example.com', isSelf: false, hasUnread: false },
          { name: '我自己', address: 'work@example.com', isSelf: true, hasUnread: false },
        ],
        participantCount: 4,
        counterpart: { name: '王芳', address: 'wang@example.com' },
        members: [
          {
            id: 'local-sent:o1', accountId: account.id, folderId: 'sent',
            isRead: true, isStarred: false, archived: false, localOnly: true,
            senderAddress: 'work@example.com',
          },
          {
            id: 'm1', accountId: account.id, folderId: inbox.id,
            isRead: false, isStarred: false, archived: false, localOnly: false,
            senderAddress: 'wang@example.com',
          },
        ],
      },
    }
    const client = setup([serverMsg, localReply], threadRow)
    const snapshot = await client.getSettings()
    await client.updateSettings({
      appearance: { ...snapshot.settings.appearance, conversationMode: 'listAndReader' },
    })
    client.setFlags.mockResolvedValue({ results: [{ emailId: 'm1', outcome: 'queued', code: null }] })

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    const list = await screen.findByRole('list', { name: '邮件列表' })
    const row = within(list).getAllByRole('listitem')[0]

    // 4-participant chain preserves initiator + 2 newest with middle ellipsis.
    const chain = row.querySelector('[data-slot="thread-participants"]')!
    expect(chain).toHaveTextContent('王芳、…、张华、我')
    expect(within(chain as HTMLElement).getByText('王芳')).toHaveClass('font-medium')

    // Hover actions still expose mark-read / star / delete (not treated as pure localOnly).
    await userEvent.hover(row)
    await new Promise((resolve) => setTimeout(resolve, 250))
    const markRead = within(row).getByRole('button', { name: '标为已读' })
    expect(within(row).getByRole('button', { name: '删除' })).toBeInTheDocument()
    expect(within(row).queryByRole('button', { name: '从本机移除' })).not.toBeInTheDocument()

    // Marking read only sends server member ['m1'] (never local-sent:o1) and clears participant unread styling.
    await userEvent.click(markRead)
    await waitFor(() => expect(client.setFlags).toHaveBeenCalledWith(['m1'], 'read', true))
    await waitFor(() => expect(within(chain as HTMLElement).getByText('王芳')).not.toHaveClass('font-medium'))
    expect(screen.queryByText(/未能更改/)).not.toBeInTheDocument()
  })

  it('deletes the whole conversation from the top toolbar while preserving Sent copies, keeps per-card delete single, and restores single mode on Single tab', async () => {
    const sent: Folder = { ...inbox, id: 'sent', name: 'Sent', role: 'sent' }
    const trash: Folder = { ...inbox, id: 'trash', name: 'Trash', role: 'trash' }
    const thread = [
      email('m1', 8, { subject: '需求评审' }),
      email('m2', 9, { from: mine, subject: 'Re: 需求评审', folderId: sent.id }),
      email('m3', 10, { subject: 'Re: 需求评审' }),
    ]
    const client = setup(thread, thread[2])
    client.listFolders.mockResolvedValue([inbox, sent, trash])
    client.deleteEmails.mockResolvedValue({
      batchId: 'del-batch-1',
      permanent: false,
      undoUntil: new Date(Date.now() + 8_000).toISOString(),
      skippedIds: [],
    })

    await open(client)
    await screen.findByText('正文 m3')

    const toolbar = within(screen.getByRole('toolbar', { name: '邮件操作' }))
    expect(toolbar.getByRole('button', { name: '删除对话' })).toBeEnabled()
    expect(toolbar.getByRole('button', { name: '归档对话' })).toBeEnabled()
    expect(toolbar.getByRole('button', { name: '移动对话到…' })).toBeEnabled()

    // Switching to Single tab restores single-message labels on the top toolbar.
    await userEvent.click(screen.getByRole('tab', { name: '单封' }))
    expect(toolbar.getByRole('button', { name: '删除' })).toBeEnabled()
    expect(toolbar.getByRole('button', { name: '归档' })).toBeEnabled()
    expect(toolbar.getByRole('button', { name: '移动到…' })).toBeEnabled()

    // Switch back to Conversation tab and trigger top-toolbar Delete conversation.
    await userEvent.click(screen.getByRole('tab', { name: '对话' }))
    await userEvent.click(toolbar.getByRole('button', { name: '删除对话' }))
    const dialog = await screen.findByRole('alertdialog')
    await userEvent.click(within(dialog).getByRole('button', { name: '删除' }))

    // Only Inbox members m1 & m3 are deleted when "include Sent" stays unchecked; Sent copy m2 is preserved, and the reader closes instead of stranding on m2.
    await waitFor(() => expect(client.deleteEmails).toHaveBeenCalledWith(['m1', 'm3'], false, true))
    await waitFor(() => expect(screen.queryByRole('heading', { name: '需求评审' })).not.toBeInTheDocument())
    expect(screen.queryByText('正文 m2')).not.toBeInTheDocument()
  })

  it('deletes the inbox sibling and closes the reader even when the active card in a 2-message thread is the Sent reply, while per-card delete stays single', async () => {
    const sent: Folder = { ...inbox, id: 'sent', name: 'Sent', role: 'sent' }
    const trash: Folder = { ...inbox, id: 'trash', name: 'Trash', role: 'trash' }
    const thread = [
      email('m1', 8, { subject: '报价单' }),
      email('m2', 9, { from: mine, subject: 'Re: 报价单', folderId: sent.id }),
    ]
    const client = setup(thread, thread[0])
    client.listFolders.mockResolvedValue([inbox, sent, trash])
    client.deleteEmails.mockResolvedValue({
      batchId: 'del-one-1',
      permanent: false,
      undoUntil: new Date(Date.now() + 8_000).toISOString(),
      skippedIds: [],
    })

    await open(client)
    const sentBody = await screen.findByText('正文 m2')
    await userEvent.click(sentBody)
    expect(sentBody.closest('article')).toHaveAttribute('data-active', 'true')

    // Top toolbar Archive and Delete remain enabled for the whole conversation even when the Sent card is focused.
    const toolbar = within(screen.getByRole('toolbar', { name: '邮件操作' }))
    expect(toolbar.getByRole('button', { name: '归档对话' })).toBeEnabled()
    await userEvent.click(toolbar.getByRole('button', { name: '删除对话' }))
    const dialog = await screen.findByRole('alertdialog')
    await userEvent.click(within(dialog).getByRole('button', { name: '删除' }))

    await waitFor(() => expect(client.deleteEmails).toHaveBeenCalledWith(['m1'], false))
    await waitFor(() => expect(screen.queryByText('正文 m2')).not.toBeInTheDocument())
  })

  it('archives and moves the whole conversation from the top toolbar and closes the reader', async () => {
    const sent: Folder = { ...inbox, id: 'sent', name: 'Sent', role: 'sent' }
    const project: Folder = { ...inbox, id: 'proj', name: 'Project', role: 'other' }
    const thread = [
      email('m1', 8, { subject: '季度总结' }),
      email('m2', 9, { from: mine, subject: 'Re: 季度总结', folderId: sent.id }),
      email('m3', 10, { subject: 'Re: 季度总结' }),
    ]
    const client = setup(thread, thread[2])
    client.listFolders.mockResolvedValue([inbox, sent, project])
    client.archiveEmails.mockResolvedValue({ processedCount: 2, changedCount: 2, undoToken: 'undo-arch-1', skippedIds: [] })
    client.moveEmails.mockResolvedValue({
      batchId: 'move-batch-1',
      undoUntil: new Date(Date.now() + 8_000).toISOString(),
      undoable: true,
      skippedIds: [],
      serverCopiesGone: 0,
    })

    const { unmount } = render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    const list = await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(within(list).getAllByRole('listitem')[0])
    const sentBody = await screen.findByText('正文 m2')
    await userEvent.click(sentBody)

    const toolbar = within(screen.getByRole('toolbar', { name: '邮件操作' }))
    await userEvent.click(toolbar.getByRole('button', { name: '归档对话' }))
    await waitFor(() => expect(client.archiveEmails).toHaveBeenCalledWith(['m1', 'm3'], true))
    await waitFor(() => expect(screen.queryByText('正文 m2')).not.toBeInTheDocument())
    unmount()

    // Reopen and test Move conversation to…
    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    const list2 = await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(within(list2).getAllByRole('listitem')[0])
    await screen.findByText('正文 m3')
    const toolbar2 = within(screen.getByRole('toolbar', { name: '邮件操作' }))
    await userEvent.click(toolbar2.getByRole('button', { name: '移动对话到…' }))
    const dialog = await screen.findByRole('dialog')
    await userEvent.click(within(dialog).getByRole('option', { name: 'Project' }))
    await waitFor(() => expect(client.moveEmails).toHaveBeenCalledWith(['m1', 'm3'], project.id, true))
    await waitFor(() => expect(screen.queryByText('正文 m3')).not.toBeInTheDocument())
  })

  it('never deletes live Inbox or Sent siblings when deleting a Trash conversation member from Trash', async () => {
    const sent: Folder = { ...inbox, id: 'sent', name: 'Sent', role: 'sent' }
    const trash: Folder = { ...inbox, id: 'trash', name: 'Trash', role: 'trash' }
    const trashThread = [
      email('m1', 8, { subject: '合同草案', folderId: inbox.id }),
      email('m2', 9, { from: mine, subject: 'Re: 合同草案', folderId: sent.id }),
      email('m3', 10, { subject: 'Re: 合同草案', folderId: trash.id }),
    ]
    const client = setup(trashThread, trashThread[2])
    client.listFolders.mockResolvedValue([inbox, sent, trash])
    client.listEmails.mockImplementation(async (query) => page(query.folderRole === 'trash' ? [trashThread[2]] : []))
    client.deleteEmails.mockResolvedValue({
      batchId: 'del-trash-1',
      permanent: true,
      undoUntil: new Date(Date.now() + 8_000).toISOString(),
      skippedIds: [],
    })

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    await userEvent.click(await screen.findByRole('button', { name: '更多' }))
    await userEvent.click(screen.getByRole('button', { name: '已删除' }))
    const list = await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(within(list).getAllByRole('listitem')[0])
    await screen.findByText('正文 m3')

    const toolbar = within(screen.getByRole('toolbar', { name: '邮件操作' }))
    // In Trash with only 1 Trash member, top toolbar keeps single "删除" label and asks to permanently delete only m3.
    await userEvent.click(toolbar.getByRole('button', { name: '删除' }))
    const dialog = await screen.findByRole('alertdialog')
    await userEvent.click(within(dialog).getByRole('button', { name: '永久删除' }))

    await waitFor(() => expect(client.deleteEmails).toHaveBeenCalledWith(['m3'], true))
    expect(client.deleteEmails).not.toHaveBeenCalledWith(expect.arrayContaining(['m1']), expect.anything(), expect.anything())
    expect(client.deleteEmails).not.toHaveBeenCalledWith(expect.arrayContaining(['m2']), expect.anything(), expect.anything())
  })

  it('acts on the whole conversation row and advances to the next row for Delete, Archive (e), and Move (v) shortcuts', async () => {
    const sent: Folder = { ...inbox, id: 'sent', name: 'Sent', role: 'sent' }
    const trash: Folder = { ...inbox, id: 'trash', name: 'Trash', role: 'trash' }
    const project: Folder = { ...inbox, id: 'proj', name: 'Project', role: 'other' }
    const m1 = email('m1', 8, { subject: '方案讨论' })
    const m2 = email('m2', 9, { from: mine, subject: 'Re: 方案讨论', folderId: sent.id })
    const m3 = email('m3', 10, { subject: 'Re: 方案讨论' })
    const threadRow: EmailSummary = {
      ...m3,
      threadGroup: {
        conversationId: 'conv-shortcut',
        total: 3,
        unread: 0,
        participants: [
          { name: '王芳', address: 'wang@example.com', isSelf: false, hasUnread: false },
          { name: '我自己', address: 'work@example.com', isSelf: true, hasUnread: false },
        ],
        participantCount: 2,
        counterpart: { name: '王芳', address: 'wang@example.com' },
        members: [
          { id: 'm1', accountId: account.id, folderId: inbox.id, isRead: true, isStarred: false, archived: false, localOnly: false },
          { id: 'm3', accountId: account.id, folderId: inbox.id, isRead: true, isStarred: false, archived: false, localOnly: false },
        ],
      },
    }
    const nextRow = email('m4', 11, { subject: '下一封邮件' })
    const allById = new Map([m1, m2, m3, nextRow].map((item) => [item.id, item]))

    const makeClient = () => {
      const client = testClient([account])
      client.listFolders.mockResolvedValue([inbox, sent, trash, project])
      client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox')] })])
      client.listEmails.mockResolvedValue(page([threadRow, nextRow]))
      client.getEmail.mockImplementation(async (id) => detail(allById.get(id) ?? nextRow))
      client.getConversation.mockImplementation(async (id): Promise<ConversationPage> => ({
        messages: id === 'm4' ? [nextRow] : [m1, m2, m3],
        possiblyIncomplete: false,
      }))
      client.deleteEmails.mockResolvedValue({
        batchId: 'del-k', permanent: false, undoUntil: new Date(Date.now() + 8_000).toISOString(), skippedIds: [],
      })
      client.archiveEmails.mockResolvedValue({ processedCount: 2, changedCount: 2, undoToken: 'arch-k', skippedIds: [] })
      client.moveEmails.mockResolvedValue({
        batchId: 'move-k', undoUntil: new Date(Date.now() + 8_000).toISOString(), undoable: true, skippedIds: [], serverCopiesGone: 0,
      })
      return client
    }

    // 1) Delete key deletes [m1, m3] and advances to nextRow (m4).
    const deleteClient = makeClient()
    const view1 = render(<>{withTitleBar(<Workbench client={deleteClient} />)}<Toaster /></>)
    await userEvent.click(within(await screen.findByRole('list', { name: '邮件列表' })).getAllByRole('listitem')[0])
    await screen.findByText('正文 m3')
    act(() => (document.activeElement as HTMLElement | null)?.blur())
    await userEvent.keyboard('{Delete}')
    await waitFor(() => expect(deleteClient.deleteEmails).toHaveBeenCalledWith(['m1', 'm3'], false, true))
    expect(await screen.findByRole('heading', { name: '下一封邮件' })).toBeInTheDocument()
    view1.unmount()

    // 2) 'e' key archives [m1, m3] and advances to nextRow (m4).
    const archiveClient = makeClient()
    const view2 = render(<>{withTitleBar(<Workbench client={archiveClient} />)}<Toaster /></>)
    await userEvent.click(within(await screen.findByRole('list', { name: '邮件列表' })).getAllByRole('listitem')[0])
    await screen.findByText('正文 m3')
    act(() => (document.activeElement as HTMLElement | null)?.blur())
    await userEvent.keyboard('e')
    await waitFor(() => expect(archiveClient.archiveEmails).toHaveBeenCalledWith(['m1', 'm3'], true))
    expect(await screen.findByRole('heading', { name: '下一封邮件' })).toBeInTheDocument()
    view2.unmount()

    // 3) 'v' key opens move picker for [m1, m3] and advances to nextRow (m4) after picking Project.
    const moveClient = makeClient()
    const view3 = render(<>{withTitleBar(<Workbench client={moveClient} />)}<Toaster /></>)
    await userEvent.click(within(await screen.findByRole('list', { name: '邮件列表' })).getAllByRole('listitem')[0])
    await screen.findByText('正文 m3')
    act(() => (document.activeElement as HTMLElement | null)?.blur())
    await userEvent.keyboard('v')
    const dialog = await screen.findByRole('dialog')
    await userEvent.click(within(dialog).getByRole('option', { name: 'Project' }))
    await waitFor(() => expect(moveClient.moveEmails).toHaveBeenCalledWith(['m1', 'm3'], project.id, true))
    expect(await screen.findByRole('heading', { name: '下一封邮件' })).toBeInTheDocument()
    view3.unmount()
  })

  it('keeps per-card More menu delete single while top toolbar deletes the conversation, and protects Trash/Sent siblings across Split-view folder switches', async () => {
    const sent: Folder = { ...inbox, id: 'sent', name: 'Sent', role: 'sent' }
    const trash: Folder = { ...inbox, id: 'trash', name: 'Trash', role: 'trash' }
    const m1 = email('m1', 8, { subject: '验收清单' })
    const m2 = email('m2', 9, { from: mine, subject: 'Re: 验收清单', folderId: sent.id })
    const m3 = email('m3', 10, { subject: 'Re: 验收清单', folderId: trash.id })
    const client = setup([m1, m2, m3], m3)
    client.listFolders.mockResolvedValue([inbox, sent, trash])
    client.listEmails.mockImplementation(async (query) => {
      if (query.folderRole === 'trash') return page([m3])
      if (query.folderRole === 'inbox') return page([m1])
      return page([])
    })
    client.deleteEmails.mockResolvedValue({
      batchId: 'del-trash-split',
      permanent: true,
      undoUntil: new Date(Date.now() + 8_000).toISOString(),
      skippedIds: [],
    })

    const view = render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    await userEvent.click(await screen.findByRole('button', { name: '更多' }))
    await userEvent.click(screen.getByRole('button', { name: '已删除' }))
    await userEvent.click(within(await screen.findByRole('list', { name: '邮件列表' })).getAllByRole('listitem')[0])
    await screen.findByText('正文 m3')

    // In Trash, Archive is disabled and pressing 'e' must NOT archive live Inbox sibling m1.
    const toolbar = within(screen.getByRole('toolbar', { name: '邮件操作' }))
    expect(toolbar.getByRole('button', { name: '归档' })).toBeDisabled()
    act(() => (document.activeElement as HTMLElement | null)?.blur())
    await userEvent.keyboard('e')
    expect(client.archiveEmails).not.toHaveBeenCalled()

    // Switch sidebar to Inbox in Split view while keeping the Trash thread open:
    // Trash delete still targets ONLY m3 and cancelling the confirmation preserves the thread cleanly.
    await userEvent.click(screen.getByRole('button', { name: '收件箱' }))
    await userEvent.click(toolbar.getByRole('button', { name: '删除' }))
    const confirm1 = await screen.findByRole('alertdialog')
    await userEvent.click(within(confirm1).getByRole('button', { name: '取消' }))
    expect(screen.getByText('正文 m3')).toBeInTheDocument()

    // Deleting again and confirming deletes ONLY m3, never live Inbox m1 or Sent m2.
    await userEvent.click(toolbar.getByRole('button', { name: '删除' }))
    const confirm2 = await screen.findByRole('alertdialog')
    await userEvent.click(within(confirm2).getByRole('button', { name: '永久删除' }))
    await waitFor(() => expect(client.deleteEmails).toHaveBeenCalledWith(['m3'], true))
    view.unmount()

    // Verify per-card More menu delete stays single-message and keeps the conversation open.
    const mA = email('m1', 8, { subject: '逐封删除' })
    const mB = email('m2', 9, { subject: 'Re: 逐封删除' })
    const singleClient = setup([mA, mB], mB)
    singleClient.listFolders.mockResolvedValue([inbox, trash])
    singleClient.deleteEmails.mockResolvedValue({
      batchId: 'del-card-1',
      permanent: false,
      undoUntil: new Date(Date.now() + 8_000).toISOString(),
      skippedIds: [],
    })
    await open(singleClient)
    const m2Card = (await screen.findByText('正文 m2')).closest('article')!
    await userEvent.click(within(m2Card).getByRole('button', { name: '更多操作' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '删除' }))
    await waitFor(() => expect(singleClient.deleteEmails).toHaveBeenCalledWith(['m2'], false))
    expect(await screen.findByText('正文 m1')).toBeInTheDocument()
  })

  it('skips same-thread sibling rows when advancing via Delete shortcut in readerOnly mode and migrates safely on partial batch failure', async () => {
    const sent: Folder = { ...inbox, id: 'sent', name: 'Sent', role: 'sent' }
    const trash: Folder = { ...inbox, id: 'trash', name: 'Trash', role: 'trash' }
    const m1 = email('m1', 8, { subject: '长对话' })
    const m2 = email('m2', 9, { from: mine, subject: 'Re: 长对话', folderId: sent.id })
    const m3 = email('m3', 10, { subject: 'Re: 长对话' })
    const m4 = email('m4', 11, { subject: 'Re: 长对话' })
    const nextSolo = email('m5', 12, { subject: '另一段对话' })

    // 1) readerOnly mode: list shows [m4, m3, m1, m5]; pressing Delete deletes [m1, m3, m4] and skips m3/m1 to open m5.
    const allById = new Map([m1, m2, m3, m4, nextSolo].map((item) => [item.id, item]))
    const readerOnlyClient = testClient([account])
    readerOnlyClient.listFolders.mockResolvedValue([inbox, sent, trash])
    readerOnlyClient.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox')] })])
    readerOnlyClient.listEmails.mockResolvedValue(page([m4, m3, m1, nextSolo]))
    readerOnlyClient.getEmail.mockImplementation(async (id) => detail(allById.get(id) ?? nextSolo))
    readerOnlyClient.getConversation.mockImplementation(async (id): Promise<ConversationPage> => ({
      messages: id === 'm5' ? [nextSolo] : [m1, m2, m3, m4],
      possiblyIncomplete: false,
    }))
    const snap = await readerOnlyClient.getSettings()
    await readerOnlyClient.updateSettings({
      appearance: { ...snap.settings.appearance, conversationMode: 'readerOnly' },
    })
    readerOnlyClient.deleteEmails.mockResolvedValue({
      batchId: 'del-ro', permanent: false, undoUntil: new Date(Date.now() + 8_000).toISOString(), skippedIds: [],
    })

    const view1 = render(<>{withTitleBar(<Workbench client={readerOnlyClient} />)}<Toaster /></>)
    await userEvent.click(within(await screen.findByRole('list', { name: '邮件列表' })).getAllByRole('listitem')[0])
    await screen.findByText('正文 m4')
    act(() => (document.activeElement as HTMLElement | null)?.blur())
    await userEvent.keyboard('{Delete}')
    const deleteDialog = await screen.findByRole('alertdialog')
    await userEvent.click(within(deleteDialog).getByRole('button', { name: '删除' }))
    await waitFor(() => expect(readerOnlyClient.deleteEmails).toHaveBeenCalledWith(['m1', 'm3', 'm4'], false, true))
    expect(await screen.findByRole('heading', { name: '另一段对话' })).toBeInTheDocument()
    view1.unmount()

    // 2) Partial-batch failure: m3 (active) and m4 (its oldestFirst neighbor) succeed while m1 is skipped ->
    //    sync openedRef update prevents stranding on deleted m4 and keeps surviving [m1, m2] active.
    const deletedIds = new Set<string>()
    const partialClient = testClient([account])
    partialClient.listFolders.mockResolvedValue([inbox, sent, trash])
    partialClient.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox')] })])
    partialClient.listEmails.mockResolvedValue(page([m4]))
    partialClient.getEmail.mockImplementation(async (id) => detail(allById.get(id) ?? m1))
    partialClient.getConversation.mockImplementation(async () => ({
      messages: [m1, m2, m3, m4].filter((item) => !deletedIds.has(item.id)),
      possiblyIncomplete: false,
    }))
    partialClient.deleteEmails.mockImplementation(async (ids) => {
      for (const id of ids) {
        if (id !== 'm1') deletedIds.add(id)
      }
      return {
        batchId: 'del-partial',
        permanent: false,
        undoUntil: new Date(Date.now() + 8_000).toISOString(),
        skippedIds: ['m1'],
      }
    })

    render(<>{withTitleBar(<Workbench client={partialClient} />)}<Toaster /></>)
    await userEvent.click(within(await screen.findByRole('list', { name: '邮件列表' })).getAllByRole('listitem')[0])
    const m3Body = await screen.findByText('正文 m3')
    await userEvent.click(m3Body)
    expect(m3Body.closest('article')).toHaveAttribute('data-active', 'true')

    const toolbar = within(screen.getByRole('toolbar', { name: '邮件操作' }))
    await userEvent.click(toolbar.getByRole('button', { name: '删除对话' }))
    const partialDialog = await screen.findByRole('alertdialog')
    await userEvent.click(within(partialDialog).getByRole('button', { name: '删除' }))
    await waitFor(() => expect(partialClient.deleteEmails).toHaveBeenCalledWith(['m1', 'm3', 'm4'], false, true))
    // Conversation remains open on surviving [m1, m2] instead of stranding on deleted m4.
    await waitFor(() => expect(screen.queryByText('正文 m3')).not.toBeInTheDocument())
    expect(screen.queryByText('正文 m4')).not.toBeInTheDocument()
    expect(screen.getByText('正文 m1')).toBeInTheDocument()
    expect(screen.getByText('正文 m2').closest('article')).toHaveAttribute('data-active', 'true')
  })

  it('skips the confirmation dialog for conversations without Sent replies, and prompts with optional Sent deletion and remember-choice when Sent replies exist', async () => {
    const sent: Folder = { ...inbox, id: 'sent', name: 'Sent', role: 'sent' }
    const trash: Folder = { ...inbox, id: 'trash', name: 'Trash', role: 'trash' }

    // 1) Conversation without any Sent reply deletes immediately with zero dialog.
    const noSentThread = [
      email('n1', 8, { subject: '纯来信对话' }),
      email('n2', 9, { subject: 'Re: 纯来信对话' }),
    ]
    const noSentClient = setup(noSentThread, noSentThread[1])
    noSentClient.listFolders.mockResolvedValue([inbox, sent, trash])
    noSentClient.deleteEmails.mockResolvedValue({
      batchId: 'del-no-sent',
      permanent: false,
      undoUntil: new Date(Date.now() + 8_000).toISOString(),
      skippedIds: [],
    })
    const viewNoSent = render(<>{withTitleBar(<Workbench client={noSentClient} />)}<Toaster /></>)
    await userEvent.click(within(await screen.findByRole('list', { name: '邮件列表' })).getAllByRole('listitem')[0])
    await screen.findByText('正文 n2')
    await userEvent.click(within(screen.getByRole('toolbar', { name: '邮件操作' })).getByRole('button', { name: '删除对话' }))
    await waitFor(() => expect(noSentClient.deleteEmails).toHaveBeenCalledWith(['n1', 'n2'], false, true))
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
    viewNoSent.unmount()

    // 2) Collapsed 1-Inbox + 1-Sent list row (`sentMembers`) prompts, includes Sent when checked,
    //    persists `includeSent` when "remember" is checked, and skips the dialog on the next conversation.
    const m1 = email('m1', 8, { subject: '含已发送对话' })
    const m2 = email('m2', 9, { from: mine, subject: 'Re: 含已发送对话', folderId: sent.id })
    const row1: EmailSummary = {
      ...m1,
      threadGroup: {
        conversationId: 'conv-with-sent-1',
        total: 2,
        unread: 0,
        participants: [
          { name: '王芳', address: 'wang@example.com', isSelf: false, hasUnread: false },
          { name: '我自己', address: 'work@example.com', isSelf: true, hasUnread: false },
        ],
        participantCount: 2,
        counterpart: { name: '王芳', address: 'wang@example.com' },
        members: [
          { id: 'm1', accountId: account.id, folderId: inbox.id, isRead: true, isStarred: false, archived: false, localOnly: false },
        ],
        sentMembers: [
          { id: 'm2', accountId: account.id, folderId: sent.id, isRead: true, isStarred: false, archived: false, localOnly: false },
        ],
      },
    }
    const m3 = email('m3', 10, { subject: '第二段含已发送对话' })
    const row2: EmailSummary = {
      ...m3,
      threadGroup: {
        conversationId: 'conv-with-sent-2',
        total: 2,
        unread: 0,
        participants: row1.threadGroup!.participants,
        participantCount: 2,
        counterpart: row1.threadGroup!.counterpart,
        members: [
          { id: 'm3', accountId: account.id, folderId: inbox.id, isRead: true, isStarred: false, archived: false, localOnly: false },
        ],
        sentMembers: [
          { id: 'm4', accountId: account.id, folderId: sent.id, isRead: true, isStarred: false, archived: false, localOnly: false },
        ],
      },
    }
    const listClient = testClient([account])
    listClient.listFolders.mockResolvedValue([inbox, sent, trash])
    listClient.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox')] })])
    listClient.listEmails.mockResolvedValue(page([row1, row2]))
    listClient.getEmail.mockImplementation(async (id) => detail(id === 'm3' ? m3 : m1))
    listClient.getConversation.mockImplementation(async (id): Promise<ConversationPage> => ({
      messages: id === 'm3' ? [m3, email('m4', 11, { from: mine, folderId: sent.id })] : [m1, m2],
      possiblyIncomplete: false,
    }))
    listClient.deleteEmails.mockResolvedValue({
      batchId: 'del-with-sent',
      permanent: false,
      undoUntil: new Date(Date.now() + 8_000).toISOString(),
      skippedIds: [],
    })

    let revision = 2
    let refresh = () => {}
    listClient.onSyncState.mockImplementation((listener) => {
      refresh = () => listener(exampleSyncState({ sequence: ++revision, folders: [exampleFolderSyncState('inbox', { dataRevision: revision })] }))
      return () => {}
    })
    const viewList = render(<>{withTitleBar(<Workbench client={listClient} />)}<Toaster /></>)
    let items = within(await screen.findByRole('list', { name: '邮件列表' })).getAllByRole('listitem')
    await userEvent.hover(items[0]!)
    await userEvent.click(await within(items[0]!).findByRole('button', { name: '删除' }))

    let confirmDialog = await screen.findByRole('alertdialog')
    expect(within(confirmDialog).getByText('删除这段对话？')).toBeInTheDocument()
    await userEvent.click(within(confirmDialog).getByRole('checkbox', { name: '同时删除对话中的已发送邮件（1 封）' }))
    // An ordinary refresh can remove just the extra sent member.
    listClient.listEmails.mockResolvedValue(page([{ ...m1, subject: '刷新后的会话' }, row2]))
    await act(async () => refresh())
    await screen.findByText('刷新后的会话')
    expect(confirmDialog).not.toBeInTheDocument()
    expect(listClient.deleteEmails).not.toHaveBeenCalled()
    listClient.listEmails.mockResolvedValue(page([row1, row2]))
    await act(async () => refresh())
    await waitFor(() => expect(screen.queryByText('刷新后的会话')).not.toBeInTheDocument())
    items = within(await screen.findByRole('list', { name: '邮件列表' })).getAllByRole('listitem')
    await userEvent.hover(items[0]!)
    await userEvent.click(await within(items[0]!).findByRole('button', { name: '删除' }))
    confirmDialog = await screen.findByRole('alertdialog')
    await userEvent.click(within(confirmDialog).getByRole('checkbox', { name: '同时删除对话中的已发送邮件（1 封）' }))
    await userEvent.click(within(confirmDialog).getByRole('checkbox', { name: /记住我的选择，不再提示/ }))
    await userEvent.click(within(confirmDialog).getByRole('button', { name: '删除' }))

    await waitFor(() => expect(listClient.deleteEmails).toHaveBeenCalledWith(['m1', 'm2'], false, true))
    await waitFor(() => expect(listClient.updateSettings).toHaveBeenCalledWith(expect.objectContaining({
      mail: expect.objectContaining({ conversationDeleteSent: 'includeSent' }),
    })))

    // Next conversation row deletes Inbox + Sent directly without popping the dialog again.
    await userEvent.hover(items[1]!)
    await userEvent.click(await within(items[1]!).findByRole('button', { name: '删除' }))
    await waitFor(() => expect(listClient.deleteEmails).toHaveBeenCalledWith(['m3', 'm4'], false, true))
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
    viewList.unmount()

    // 3) Including a local-only sent copy shows the inline warning and completes in a single confirmation (no second dialog).
    const localReply = email('local-sent:o1', 9, { from: mine, subject: 'Re: 本机已发送', folderId: sent.id, localOnly: true })
    const inboxLocalSeed = email('l1', 8, { subject: '本机已发送' })
    const localClient = setup([inboxLocalSeed, localReply], inboxLocalSeed)
    localClient.listFolders.mockResolvedValue([inbox, sent, trash])
    localClient.deleteEmails.mockResolvedValue({
      batchId: 'del-local-mix',
      permanent: false,
      undoUntil: new Date(Date.now() + 8_000).toISOString(),
      skippedIds: [],
    })
    localClient.removeLocalCopy.mockResolvedValue(undefined)

    const viewLocal = render(<>{withTitleBar(<Workbench client={localClient} />)}<Toaster /></>)
    await userEvent.click(within(await screen.findByRole('list', { name: '邮件列表' })).getAllByRole('listitem')[0])
    await screen.findByText('正文 local-sent:o1')
    await userEvent.click(within(screen.getByRole('toolbar', { name: '邮件操作' })).getByRole('button', { name: '删除对话' }))

    const localDialog = await screen.findByRole('alertdialog')
    await userEvent.click(within(localDialog).getByRole('checkbox', { name: '同时删除对话中的已发送邮件（1 封）' }))
    expect(within(localDialog).getByText('包含 1 封本机已发送副本，将直接从本机移除且无法撤销。')).toBeInTheDocument()
    await userEvent.click(within(localDialog).getByRole('button', { name: '删除' }))

    await waitFor(() => expect(localClient.deleteEmails).toHaveBeenCalledWith(['l1'], false, true))
    await waitFor(() => expect(localClient.removeLocalCopy).toHaveBeenCalledWith('local-sent:o1'))
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
    viewLocal.unmount()

    // 4) Cancelling DeleteConversationDialog leaves the conversation untouched without calling deleteEmails.
    const cancelClient = setup([inboxLocalSeed, m2], inboxLocalSeed)
    cancelClient.listFolders.mockResolvedValue([inbox, sent, trash])
    const viewCancel = render(<>{withTitleBar(<Workbench client={cancelClient} />)}<Toaster /></>)
    await userEvent.click(within(await screen.findByRole('list', { name: '邮件列表' })).getAllByRole('listitem')[0])
    await screen.findByText('正文 m2')
    await userEvent.click(within(screen.getByRole('toolbar', { name: '邮件操作' })).getByRole('button', { name: '删除对话' }))
    const cancelDialog = await screen.findByRole('alertdialog')
    await userEvent.click(within(cancelDialog).getByRole('button', { name: '取消' }))
    await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument())
    expect(cancelClient.deleteEmails).not.toHaveBeenCalled()
    expect(screen.getByText('正文 m2')).toBeInTheDocument()
    viewCancel.unmount()
  })
})
