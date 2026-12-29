import { act, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import type { Account, EmailDetail, EmailPage, EmailSummary, Folder } from '@/generated/accounts'
import { exampleAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { Toaster } from '@/components/ui/toast'
import { withTitleBar } from '@/test/title-bar'
import { Workbench } from './workbench'

const account = exampleAccount({ displayName: '工作邮箱' })
function folder(id: string, role: Folder['role'], name = id, parentId: string | null = null): Folder {
  return { id, accountId: account.id, parentId, name, role, selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0 }
}
const inbox = folder('inbox', 'inbox')
const trash = folder('trash', 'trash')
const drafts = folder('drafts', 'drafts', '草稿箱')
const projects = folder('projects', 'other', '项目')
const clients = folder('clients', 'other', '客户', 'projects')
const all = [inbox, trash, drafts, projects, clients]

function email(id: string, overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    senderGroup: null,
    id, accountId: account.id, folderId: inbox.id, subject: `邮件 ${id}`,
    from: { name: '发件人', address: 'sender@example.com' }, preview: '',
    receivedAt: '2026-10-18T08:00:00.000Z', isRead: true, isStarred: false,
    hasAttachment: false, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', pendingChanges: false, matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false, ...overrides,
  }
}

function page(items: EmailSummary[]): EmailPage {
  return { items, nextCursor: null, coverage: { headersComplete: true, bodiesComplete: false, indexedBodies: 0, syncedAfter: null, syncedBefore: null, windowCapped: false, historyReachedEnd: false } }
}

function detail(summary: EmailSummary): EmailDetail {
  return { summary, to: [], cc: [], replyTo: [], body: null, receivedAs: null, bodyFailure: null, attachments: [] }
}

async function setup(items: EmailSummary[], folderSet?: Folder[]) {
  localStorage.removeItem('mailx.move.recent')
  const client = testClient([account])
  const listed = folderSet ?? all
  client.listFolders.mockResolvedValue(listed)
  client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: listed.map((row) => exampleFolderSyncState(row.id)) })])
  client.listEmails.mockResolvedValue(page(items))
  client.getEmail.mockImplementation(async (id) => detail(items.find((item) => item.id === id)!))
  const user = userEvent.setup()
  render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
  await screen.findByRole('list', { name: '邮件列表' })
  await waitFor(() => expect(client.getSettings).toHaveBeenCalled())
  return { client, user }
}

const rows = () => within(screen.getByRole('list', { name: '邮件列表' })).getAllByRole('listitem')
const reader = () => within(screen.getByRole('toolbar', { name: '邮件操作' }))

async function open(user: ReturnType<typeof userEvent.setup>, index: number, subject: string) {
  const message = within(rows()[index]).getByRole('button', { name: (name) => name.includes(subject) })
  await user.click(message)
  expect(await screen.findByRole('heading', { name: subject })).toBeInTheDocument()
  await waitFor(() => expect(reader().getByRole('button', { name: '移动到…' })).toBeEnabled())
  return message
}

async function waitForFocusedPicker() {
  const picker = await screen.findByRole('dialog', { name: '移动 1 封邮件' })
  const input = within(picker).getByRole('combobox')
  await waitFor(() => expect(input).toHaveFocus())
  return { picker, input }
}

describe('moving mail to a folder', () => {
  it('picks a folder from the reader toolbar, moves the message and offers undo', async () => {
    const { client, user } = await setup([email('a'), email('b')])
    await open(user, 0, '邮件 a')
    await user.click(reader().getByRole('button', { name: '移动到…' }))
    const picker = await screen.findByRole('dialog', { name: '移动 1 封邮件' })
    // Drafts and the folder the message is in are not offered; subfolders are.
    const options = within(picker).getAllByRole('option').map((option) => [option.textContent, option.getAttribute('aria-disabled')])
    expect(options).toEqual([['已删除', 'false'], ['项目', 'false'], ['客户', 'false']])
    await user.click(within(picker).getByRole('option', { name: '客户' }))
    await waitFor(() => expect(client.moveEmails).toHaveBeenCalledWith(['a'], 'clients', false))
    const toast = await screen.findByText('已移到“客户”')
    await user.click(within(toast.closest('[data-slot="toast"]') ?? document.body).getByRole('button', { name: '撤销' }))
    await waitFor(() => expect(client.undoMove).toHaveBeenCalledWith('move-1'))
  })

  it('v opens the picker for the opened message, typing filters and Enter moves; the folder is remembered', async () => {
    const { client, user } = await setup([email('a'), email('b')])
    await open(user, 0, '邮件 a')
    await user.keyboard('v')
    const { picker, input } = await waitForFocusedPicker()
    await user.keyboard('项')
    expect(input).toHaveValue('项')
    expect(within(picker).getAllByRole('option').map((option) => option.textContent)).toEqual(['项目'])
    await user.keyboard('{Enter}')
    await waitFor(() => expect(client.moveEmails).toHaveBeenCalledWith(['a'], 'projects', false))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '移动 1 封邮件' })).not.toBeInTheDocument())

    await open(user, 1, '邮件 b')
    await user.keyboard('v')
    const { picker: again } = await waitForFocusedPicker()
    // The last target comes first, under "Recent"; Enter takes it.
    expect(within(again).getByText('最近')).toBeInTheDocument()
    const recent = within(again).getAllByRole('option')[0]
    expect(recent).toHaveTextContent('项目')
    expect(recent).toHaveAttribute('aria-selected', 'true')
    await user.keyboard('{Enter}')
    await waitFor(() => expect(client.moveEmails).toHaveBeenLastCalledWith(['b'], 'projects', false))
  })

  it('moves mail in Trash back to the inbox in one step', async () => {
    const { client, user } = await setup([email('t', { folderId: trash.id })])
    await user.click(rows()[0])
    expect(await screen.findByRole('heading', { name: '邮件 t' })).toBeInTheDocument()
    await user.click(await screen.findByRole('button', { name: '移回收件箱' }))
    await waitFor(() => expect(client.moveEmails).toHaveBeenCalledWith(['t'], 'inbox', false))
    expect(await screen.findByText('已移回收件箱')).toBeInTheDocument()
  })

  it('shows no move button for an inbox message outside Trash, and none for a local sent copy', async () => {
    const { user } = await setup([email('a'), email('local', { localOnly: true })])
    await open(user, 0, '邮件 a')
    expect(reader().queryByRole('button', { name: '移回收件箱' })).not.toBeInTheDocument()
    await user.click(rows()[1])
    expect(await screen.findByRole('heading', { name: '邮件 local' })).toBeInTheDocument()
    await waitFor(() => expect(reader().queryByRole('button', { name: '移动到…' })).not.toBeInTheDocument())
  })

  it.each(['V', 'toolbar'])('cancelling the picker opened via %s restores focus without moving mail', async (entry) => {
    const { client, user } = await setup([email('a')])
    const message = await open(user, 0, '邮件 a')
    const opener = entry === 'V' ? message : reader().getByRole('button', { name: '移动到…' })
    if (entry === 'V') {
      expect(message).toHaveFocus()
      await user.keyboard('v')
    } else {
      await user.click(opener)
    }
    const { picker } = await waitForFocusedPicker()
    await user.keyboard('{Escape}')
    await waitFor(() => expect(picker).not.toBeInTheDocument())
    await waitFor(() => expect(opener).toHaveFocus())
    expect(client.moveEmails).not.toHaveBeenCalled()
  })
})

describe('moving mail into a local folder', () => {
  const pop3: Account = {
    id: 'pop3-account', revision: 1, displayName: 'POP3 邮箱', color: null, senderName: null,
    useProviderIcon: false, syncWindow: null, syncInterval: null, offlineWindow: null, emailAddress: 'alice@example.com', providerId: null,
    mailboxSourceId: 'source-pop3',
    authentication: { kind: 'pop3', pop3: { id: 'auth-p', generation: 1, credentialConfigured: true, trust: 'trusted' } },
    route: { kind: 'inherit' }, routeRevision: 1, defaultRouteRevision: null, connectionStatus: 'unverified',
    createdAt: '2026-10-16T00:00:00Z', updatedAt: '2026-10-16T00:00:00Z', backend: 'pop3',
    pop3: { host: 'pop3.example.com', port: 995, tls: 'implicit', username: 'alice', leaveOnServer: 'keepForever', deleteOnServerWhenDeletedLocally: false, markHistoryReadOnFirstSync: false },
  }
  const remote = (id: string, role: Folder['role'], name = id): Folder => ({
    ...folder(id, role, name), accountId: pop3.id, origin: 'remote',
  })
  const local = (id: string, role: Folder['role'], name = id): Folder => ({
    ...folder(id, role, name), accountId: pop3.id, origin: 'local',
  })
  const pop3Inbox = remote('p-inbox', 'inbox', '收件箱')
  const pop3Sent = local('p-sent', 'sent', '已发送')
  const pop3Trash = local('p-trash', 'trash', '已删除')
  const pop3Folders = [pop3Inbox, pop3Sent, pop3Trash]

  async function setupPop3(items: EmailSummary[]) {
    localStorage.removeItem('mailx.move.recent')
    const client = testClient([pop3])
    client.listFolders.mockResolvedValue(pop3Folders)
    client.listSyncStates.mockResolvedValue([])
    client.listEmails.mockResolvedValue(page(items))
    client.getEmail.mockImplementation(async (id) => detail(items.find((item) => item.id === id)!))
    const user = userEvent.setup()
    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    await screen.findByRole('list', { name: '邮件列表' })
    await waitFor(() => expect(client.getSettings).toHaveBeenCalled())
    return { client, user }
  }

  it('offers only the account’s own folders to POP3 mail', async () => {
    const { client, user } = await setupPop3([{ ...email('p1'), accountId: pop3.id, folderId: pop3Inbox.id }])
    await open(user, 0, '邮件 p1')
    await user.click(reader().getByRole('button', { name: '移动到…' }))
    const picker = await screen.findByRole('dialog', { name: '移动 1 封邮件' })
    const options = within(picker).getAllByRole('option').map((option) => [option.textContent, option.getAttribute('aria-disabled')])
    // The server Inbox is not a target: POP3 has no server folders to file into.
    expect(options).toEqual([['已发送', 'false'], ['已删除', 'false']])
    await user.click(within(picker).getByRole('option', { name: '已发送' }))
    await waitFor(() => expect(client.moveEmails).toHaveBeenCalledWith(['p1'], 'p-sent', false))
  })

  it('reports a local move without offering an undo, which has nothing to take back', async () => {
    const { client, user } = await setupPop3([{ ...email('p1'), accountId: pop3.id, folderId: pop3Inbox.id }])
    client.moveEmails.mockResolvedValue({ batchId: 'local-1', undoUntil: new Date().toISOString(), undoable: false, serverCopiesGone: 0, skippedIds: [] })
    await open(user, 0, '邮件 p1')
    await user.keyboard('v')
    const picker = await screen.findByRole('dialog', { name: '移动 1 封邮件' })
    await user.click(within(picker).getByRole('option', { name: '已删除' }))
    const toast = await screen.findByText('已移到“已删除”')
    expect(within(toast.closest('[data-slot="toast"]') ?? document.body).queryByRole('button', { name: '撤销' })).not.toBeInTheDocument()
    expect(client.undoMove).not.toHaveBeenCalled()
  })

  it('restores POP3 mail from the local Trash back to the server Inbox', async () => {
    const { client, user } = await setupPop3([{ ...email('p1'), accountId: pop3.id, folderId: pop3Trash.id }])
    client.moveEmails.mockResolvedValue({ batchId: 'local-1', undoUntil: new Date().toISOString(), undoable: false, serverCopiesGone: 0, skippedIds: [] })
    await user.click(rows()[0])
    expect(await screen.findByRole('heading', { name: '邮件 p1' })).toBeInTheDocument()
    await user.click(await screen.findByRole('button', { name: '移回收件箱' }))
    await waitFor(() => expect(client.moveEmails).toHaveBeenCalledWith(['p1'], 'p-inbox', false))
    expect(await screen.findByText('已移回收件箱')).toBeInTheDocument()
  })

  it('says when a restored message is no longer on the server', async () => {
    const { client, user } = await setupPop3([{ ...email('p1'), accountId: pop3.id, folderId: pop3Trash.id }])
    client.moveEmails.mockResolvedValue({ batchId: 'local-1', undoUntil: new Date().toISOString(), undoable: false, serverCopiesGone: 1, skippedIds: [] })
    await user.click(rows()[0])
    await user.click(await screen.findByRole('button', { name: '移回收件箱' }))
    expect(await screen.findByText('1 封在服务器上已没有副本，只保留在本机')).toBeInTheDocument()
  })

  it('restores several POP3 Trash messages at once from the selection bar', async () => {
    const { client, user } = await setupPop3([
      { ...email('p1'), accountId: pop3.id, folderId: pop3Trash.id },
      { ...email('p2'), accountId: pop3.id, folderId: pop3Trash.id },
    ])
    await user.click(screen.getByRole('button', { name: '选择' }))
    await user.click(rows()[0])
    await user.click(rows()[1])
    const bar = within(screen.getByRole('toolbar', { name: '所选邮件的操作' }))
    await user.click(bar.getByRole('button', { name: '移回收件箱' }))
    await waitFor(() => expect(client.moveEmails).toHaveBeenCalledWith(['p1', 'p2'], 'p-inbox', true))
  })

  it('offers no "move back to inbox" for the local container, which has no inbox', async () => {
    const container: Account = {
      id: 'local-account', revision: 1, displayName: '本机', color: null, senderName: null,
      useProviderIcon: false, syncWindow: null, syncInterval: null, offlineWindow: null, emailAddress: '', providerId: null,
      mailboxSourceId: 'local', authentication: { kind: 'local' }, route: { kind: 'inherit' },
      routeRevision: 1, defaultRouteRevision: null, connectionStatus: 'unverified', backend: 'local',
      createdAt: '2026-11-01T00:00:00Z', updatedAt: '2026-11-01T00:00:00Z',
    }
    const containerTrash: Folder = {
      ...folder('local-trash', 'trash', '已删除'), accountId: container.id, origin: 'local',
    }
    const client = testClient([container])
    client.listFolders.mockResolvedValue([containerTrash])
    client.listSyncStates.mockResolvedValue([])
    const items = [{ ...email('l1'), accountId: container.id, folderId: containerTrash.id }]
    client.listEmails.mockResolvedValue(page(items))
    client.getEmail.mockImplementation(async (id) => detail(items.find((item) => item.id === id)!))
    const user = userEvent.setup()
    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    await screen.findByRole('list', { name: '邮件列表' })
    await user.click(rows()[0])
    expect(await screen.findByRole('heading', { name: '邮件 l1' })).toBeInTheDocument()
    expect(reader().queryByRole('button', { name: '移回收件箱' })).not.toBeInTheDocument()
  })

  it('leaves the move action disabled when there is nowhere to file the message', async () => {
    // An IMAP account whose only folder is the inbox the message already sits in.
    const { user } = await setup([email('a')], [inbox])
    await user.click(rows()[0])
    expect(await screen.findByRole('heading', { name: '邮件 a' })).toBeInTheDocument()
    // The entry stays visible but does nothing: the message has nowhere to go.
    await waitFor(() => expect(reader().getByRole('button', { name: '移动到…' })).toBeDisabled())
    act(() => (document.activeElement as HTMLElement | null)?.blur())
  })

  it('optimistically removes moved mail from the folder list before moveEmails resolves and rolls back on failure', async () => {
    let rejectMove!: (error: Error) => void
    const { client, user } = await setup([email('a'), email('b')])
    client.moveEmails.mockImplementation(() => new Promise((_, reject) => { rejectMove = reject }))

    await open(user, 0, '邮件 a')
    await user.click(reader().getByRole('button', { name: '移动到…' }))
    const picker = await screen.findByRole('dialog', { name: '移动 1 封邮件' })
    await user.click(within(picker).getByRole('option', { name: '项目' }))

    // Card vanishes from the inbox list immediately while the backend RPC is still in flight.
    await waitFor(() => expect(rows()).toHaveLength(1))
    expect(rows()[0]).toHaveTextContent('邮件 b')
    expect(client.moveEmails).toHaveBeenCalledWith(['a'], 'projects', false)

    // If the move RPC fails, the optimistic removal rolls back cleanly.
    act(() => rejectMove(new Error('storage busy')))
    await waitFor(() => expect(rows()).toHaveLength(2))
    expect(rows()[0]).toHaveTextContent('邮件 a')
    expect((await screen.findAllByText('移动失败')).length).toBeGreaterThan(0)
  })
})
