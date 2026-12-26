import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, type MockInstance } from 'vitest'
import type { AccountSyncState, AttachmentSummary, EmailDeletion, EmailDetail, EmailPage, EmailSummary, Folder, MailStateChanged } from '@/generated/accounts'
import { exampleAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { Toaster } from '@/components/ui/toast'
import { MailxClientError } from '@/lib/mailx-client'
import { expandAccount } from '@/test/sidebar'
import { withTitleBar } from '@/test/title-bar'
import { Workbench } from './workbench'

const NOTICE = '这封邮件已在服务器上更新或移除'
/** The refresh after a sync waits for the burst to settle first. */
const SETTLED = { timeout: 3000 }

const account = exampleAccount({ emailAddress: 'work@example.com' })
const inbox: Folder = {
  id: 'inbox', accountId: account.id, parentId: null, name: 'INBOX', role: 'inbox',
  selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
}
const trash: Folder = { ...inbox, id: 'trash', name: 'Trash', role: 'trash', totalCount: 1 }
const localFolder: Folder = { ...inbox, id: 'local-1', accountId: 'local', name: '资料', role: 'other', origin: 'local' }

function email(id: string, overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    senderGroup: null,
    id, accountId: account.id, folderId: inbox.id, subject: `主题 ${id}`,
    from: { name: '王芳', address: 'wang@example.com' }, preview: `预览 ${id}`,
    receivedAt: '2026-12-25T08:00:00.000Z', isRead: true, isStarred: false,
    hasAttachment: true, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', pendingChanges: false, matchSnippet: null,
    to: { addresses: [], total: 0 }, localOnly: false, archived: false, ...overrides,
  }
}

const report = (emailId: string): AttachmentSummary => ({
  id: `${emailId}:2`, filename: `${emailId}.pdf`, mimeType: 'application/pdf', size: 1024, isInline: false,
})

const detail = (summary: EmailSummary): EmailDetail => ({
  summary, to: [], cc: [], replyTo: [], attachments: [report(summary.id)], receivedAs: null, bodyFailure: null,
  body: { text: `正文 ${summary.id}`, hasHtml: false, truncated: false, remoteImagesBlocked: 0 },
})

const page = (items: EmailSummary[]): EmailPage => ({
  items, nextCursor: null,
  coverage: { headersComplete: true, bodiesComplete: false, indexedBodies: 0, syncedAfter: '2026-11-25', syncedBefore: null, windowCapped: false, historyReachedEnd: false },
})

const notFound = () => new MailxClientError({ code: 'notFound', message: '内容不存在。', field: null })

/**
 * A core that answers from `mail`: a message that is no longer there is refused
 * everywhere, as the real one refuses rows a sync marked deleted. All messages
 * belong to one conversation.
 */
function setup(initial: EmailSummary[]) {
  const client = testClient([account])
  let mail = initial
  const existing = (id: string) => {
    const found = mail.find((item) => item.id === id)
    if (!found) throw notFound()
    return found
  }
  client.listFolders.mockResolvedValue([inbox, trash, localFolder])
  client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox')] })])
  client.listEmails.mockImplementation(async (query) => page(mail.filter((item) => (
    query.folderId ? item.folderId === query.folderId : item.folderId === inbox.id
  ))))
  client.getEmail.mockImplementation(async (id) => detail(existing(id)))
  client.getConversation.mockImplementation(async (id) => {
    existing(id)
    return { messages: mail, possiblyIncomplete: false }
  })
  client.saveAttachment.mockImplementation(async (id) => {
    existing(id)
    return { status: 'saved', usedDefaultDirectory: false, fallbackFromMissingDirectory: false }
  })
  let syncListener: (state: AccountSyncState) => void = () => undefined
  client.onSyncState.mockImplementation((listener) => { syncListener = listener; return () => undefined })
  let stateListener: (change: MailStateChanged) => void = () => undefined
  client.onMailStateChanged.mockImplementation((listener) => { stateListener = listener; return () => undefined })
  let revision = 1
  return {
    client,
    /** Changes what the core holds, without telling the window. */
    replace: (next: EmailSummary[]) => { mail = next },
    /** The one event a sync round sends: the account's state, with a newer folder revision. */
    syncEvent: () => act(() => syncListener(exampleSyncState({
      sequence: ++revision, folders: [exampleFolderSyncState('inbox', { dataRevision: revision })],
    }))),
    stateEvent: (change: Partial<MailStateChanged> = {}) => act(() => stateListener({
      accountIds: [account.id], emailIds: [], source: 'user', kind: 'flags', changedCount: 1, undoToken: null, ...change,
    })),
    reads: (id: string) => client.getEmail.mock.calls.filter(([read]) => read === id).length,
  }
}

const listRow = async (id: string) => {
  const list = await screen.findByRole('list', { name: '邮件列表' })
  return within(list).findByText(`主题 ${id}`)
}

async function open(client: ReturnType<typeof testClient>, id: string) {
  render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
  await userEvent.click(await listRow(id))
  await screen.findByText(`正文 ${id}`)
}

const readerClosed = () => waitFor(() => expect(screen.getAllByText('未选择邮件').length).toBeGreaterThan(0), SETTLED)
const notices = () => screen.queryAllByText(NOTICE)
/** The messages the open conversation lists, folded or not. */
const cards = () => [...new Set(Array.from(
  screen.getByRole('group', { name: '这段对话里的邮件' }).querySelectorAll<HTMLElement>('[data-message-id]'),
  (card) => card.dataset.messageId,
))]
/** Holds the core's answers back by message, to choose which refusal is known first. */
function answerAfter<T>(read: MockInstance<(id: string) => Promise<T>>, delays: Record<string, number>) {
  const answer = read.getMockImplementation()!
  read.mockImplementation(async (id) => {
    await new Promise((resolve) => setTimeout(resolve, delays[id] ?? 0))
    return answer(id)
  })
}
const settle = () => act(() => new Promise((resolve) => setTimeout(resolve, 400)))

/** Every way a sync can take the open message away. `rest` is the mail around it. */
const LOSSES: [name: string, after: (rest: EmailSummary[]) => EmailSummary[]][] = [
  ['replaced by a newer version', (rest) => [...rest, email('draft-new')]],
  ['deleted', (rest) => rest],
  ['moved to another folder', (rest) => [...rest, email('draft-moved', { folderId: 'work' })]],
  ['renumbered with its whole folder', (rest) => [...rest, email('draft')].map((item) => ({ ...item, id: `${item.id}-renumbered`, subject: `主题 ${item.id}-renumbered` }))],
]

describe('an open message that a sync takes away', () => {
  it.each(LOSSES)('closes the reader and says why when it was %s', async (_name, after) => {
    const { client, replace, syncEvent } = setup([email('draft')])
    await open(client, 'draft')
    replace(after([]))
    syncEvent()
    await readerClosed()
    expect(screen.queryByText('正文 draft')).not.toBeInTheDocument()
    expect(await screen.findByText(NOTICE)).toBeInTheDocument()
    expect(notices()).toHaveLength(1)
  })

  it('lets the new version of a draft be opened and its attachment saved', async () => {
    const { client, replace, syncEvent } = setup([email('draft')])
    await open(client, 'draft')
    replace([email('draft-new')])
    syncEvent()
    await readerClosed()
    await userEvent.click(await listRow('draft-new'))
    await userEvent.click(await screen.findByRole('button', { name: '保存附件 draft-new.pdf' }))
    await waitFor(() => expect(client.saveAttachment).toHaveBeenCalledWith('draft-new', 'draft-new:2'))
    expect(screen.queryByText('内容不存在或已不可用。')).not.toBeInTheDocument()
  })

  it.each(LOSSES.slice(0, 3))('keeps the rest of a conversation open when it was %s', async (_name, after) => {
    const rest = [email('first'), email('second')]
    const { client, replace, syncEvent } = setup([...rest, email('draft')])
    await open(client, 'draft')
    expect(await screen.findByText('3 封')).toBeInTheDocument()
    const current = after(rest)
    replace(current)
    syncEvent()
    await waitFor(() => expect(screen.queryByText('正文 draft')).not.toBeInTheDocument(), SETTLED)
    await waitFor(() => expect(screen.getByText('正文 second').closest('article')).toHaveAttribute('data-active', 'true'))
    expect(await screen.findByText(NOTICE)).toBeInTheDocument()
    expect(notices()).toHaveLength(1)
    // The conversation is read again from a message that still exists, so a newer version shows up in it.
    expect(await screen.findByText(`${current.length} 封`)).toBeInTheDocument()
  })

  it.each(['对话', '单封'])('keeps up with a conversation when the message it was opened from goes while another is read (%s)', async (view) => {
    const rest = [email('first'), email('second')]
    const { client, replace, syncEvent } = setup([...rest, email('draft')])
    await open(client, 'draft')
    await userEvent.click(await screen.findByText('正文 second'))
    await userEvent.click(screen.getByRole('tab', { name: view }))
    replace([...rest, email('draft-new')])
    syncEvent()
    // It is asked for by the message being read from then on.
    await waitFor(() => expect(client.getConversation).toHaveBeenLastCalledWith('second'), SETTLED)
    expect(await screen.findByText('正文 second')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('tab', { name: '对话' }))
    await waitFor(() => expect(cards()).toEqual(['first', 'second', 'draft-new']))
    expect(screen.getByText('正文 second').closest('article')).toHaveAttribute('data-active', 'true')
    replace([...rest, email('draft-new'), email('reply')])
    syncEvent()
    await waitFor(() => expect(cards()).toEqual(['first', 'second', 'draft-new', 'reply']), SETTLED)
    // The message being read never left, so there is nothing to explain.
    expect(notices()).toHaveLength(0)
  })

  it.each([
    ['at once', 0, 0],
    ['about the conversation first', 0, 150],
    ['about the message being read first', 150, 0],
  ])('keeps the rest open when the message being read and the one it was opened from both go, told %s', async (_name, conversation, message) => {
    const { client, replace, syncEvent } = setup([email('draft'), email('first'), email('second'), email('third')])
    await open(client, 'draft')
    await userEvent.click(await screen.findByText('正文 second'))
    answerAfter(client.getConversation, { draft: conversation })
    answerAfter(client.getEmail, { draft: message, second: message })
    replace([email('first'), email('third'), email('draft-new')])
    syncEvent()
    await waitFor(() => expect(cards()).toEqual(['first', 'third', 'draft-new']), SETTLED)
    await waitFor(() => expect(screen.getByText('正文 third').closest('article')).toHaveAttribute('data-active', 'true'))
    expect(await screen.findByText(NOTICE)).toBeInTheDocument()
    await settle()
    expect(notices()).toHaveLength(1)
  })

  it('closes a conversation whose whole folder was renumbered, with one notice', async () => {
    const rest = [email('first'), email('second')]
    const { client, replace, syncEvent } = setup([...rest, email('draft')])
    await open(client, 'draft')
    await screen.findByText('3 封')
    // The refusals come one after another, so each next message is on screen before it goes too.
    answerAfter(client.getEmail, { draft: 0, second: 150, first: 300 })
    replace(LOSSES[3][1](rest))
    syncEvent()
    await readerClosed()
    expect(await screen.findByText(NOTICE)).toBeInTheDocument()
    await waitFor(() => expect(notices()).toHaveLength(1))
  })

  it('finds out from a refused attachment when no sync event arrived', async () => {
    const { client, replace } = setup([email('draft')])
    await open(client, 'draft')
    replace([email('draft-new')])
    await userEvent.click(screen.getByRole('button', { name: '保存附件 draft.pdf' }))
    await readerClosed()
    expect(await screen.findByText(NOTICE)).toBeInTheDocument()
  })
})

describe('an open message that a sync changes or leaves alone', () => {
  it('shows a star from another device and a reply that just arrived', async () => {
    const { client, replace, syncEvent } = setup([email('first'), email('second')])
    await open(client, 'second')
    await screen.findByText('2 封')
    replace([email('first'), email('second', { isStarred: true }), email('third')])
    syncEvent()
    expect(await screen.findByText('3 封', undefined, SETTLED)).toBeInTheDocument()
    const toolbar = screen.getByRole('toolbar', { name: '邮件操作' })
    expect(await within(toolbar).findByRole('button', { name: '取消星标' })).toBeInTheDocument()
    expect(screen.getByText('正文 second').closest('article')).toHaveAttribute('data-active', 'true')
    expect(notices()).toHaveLength(0)
  })

  it('reads it once more for a burst of syncs, and keeps it open', async () => {
    const { client, syncEvent, reads } = setup([email('steady')])
    await open(client, 'steady')
    const before = reads('steady')
    for (let round = 0; round < 10; round += 1) syncEvent()
    await waitFor(() => expect(reads('steady')).toBe(before + 1), SETTLED)
    await settle()
    expect(reads('steady')).toBe(before + 1)
    expect(screen.getByText('正文 steady')).toBeInTheDocument()
    expect(notices()).toHaveLength(0)
  })
})

describe('an open message the user takes away in MailX', () => {
  it('says nothing about the server when a sync lands before the delete is confirmed', async () => {
    const { client, replace, syncEvent } = setup([email('mine')])
    let finish!: (deletion: EmailDeletion) => void
    client.deleteEmails.mockImplementation(() => new Promise((resolve) => { finish = resolve }))
    await open(client, 'mine')
    const toolbar = screen.getByRole('toolbar', { name: '邮件操作' })
    await userEvent.click(within(toolbar).getByRole('button', { name: '删除' }))
    await waitFor(() => expect(client.deleteEmails).toHaveBeenCalled())
    // The core hides the message at once; its answer is still on the way.
    replace([])
    syncEvent()
    await readerClosed()
    await act(async () => finish({ batchId: 'batch-1', undoUntil: '2099-01-01T00:00:00.000Z', permanent: false, skippedIds: [] }))
    expect(await screen.findByText('已移到“已删除”')).toBeInTheDocument()
    expect(notices()).toHaveLength(0)
  })

  it('speaks up again when that delete failed and a sync takes the message later', async () => {
    const { client, replace, syncEvent } = setup([email('mine')])
    client.deleteEmails.mockRejectedValue(new MailxClientError({ code: 'storageUnavailable', message: '', field: null }))
    await open(client, 'mine')
    await userEvent.click(within(screen.getByRole('toolbar', { name: '邮件操作' })).getByRole('button', { name: '删除' }))
    await screen.findAllByText('删除失败')
    replace([])
    syncEvent()
    await readerClosed()
    expect(await screen.findByText(NOTICE)).toBeInTheDocument()
  })

  it('says nothing when the user saves it to a local folder and has the original deleted', async () => {
    const { client, replace } = setup([email('mine')])
    client.saveEmailsToLocal.mockImplementation(async () => {
      replace([])
      return { copiedIds: ['copy'], deletion: { batchId: 'batch-1', undoUntil: '2099-01-01T00:00:00.000Z', permanent: false, skippedIds: [] } }
    })
    await open(client, 'mine')
    await userEvent.click(within(screen.getByRole('toolbar', { name: '邮件操作' })).getByRole('button', { name: '更多操作' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '保存到本地文件夹…' }))
    const dialog = await screen.findByRole('dialog', { name: '保存到本地文件夹' })
    await userEvent.click(within(dialog).getByRole('checkbox', { name: /保存后从原位置删除/ }))
    await userEvent.click(within(dialog).getByRole('button', { name: '资料' }))
    await readerClosed()
    await settle()
    expect(notices()).toHaveLength(0)
  })

  it('says nothing when the user empties the folder the message is in', async () => {
    const { client, replace, stateEvent } = setup([email('binned', { folderId: trash.id })])
    client.emptyFolder.mockImplementation(async (folderId) => {
      replace([])
      // The core announces the change before it answers.
      stateEvent()
      return { folderId, deletedCount: 1 }
    })
    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    await expandAccount(account.displayName)
    await userEvent.click(await screen.findByRole('button', { name: '已删除' }))
    await userEvent.click(await listRow('binned'))
    await screen.findByText('正文 binned')
    fireEvent.contextMenu(screen.getByRole('button', { name: '已删除' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '清空废纸篓…' }))
    const dialog = await screen.findByRole('dialog', { name: '清空「已删除」？' })
    await userEvent.click(within(dialog).getByRole('button', { name: '立即清空' }))
    await readerClosed()
    await settle()
    expect(notices()).toHaveLength(0)
  })
})
