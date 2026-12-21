import { fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { EmailDetail, EmailPage, EmailSummary, Folder } from '@/generated/accounts'
import { exampleAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { Toaster } from '@/components/ui/toast'
import { withTitleBar } from '@/test/title-bar'
import { Workbench } from './workbench'

const account = exampleAccount({ displayName: '工作邮箱' })
const folder = (id: string, role: Folder['role']): Folder => ({ id, accountId: account.id, parentId: null, name: id, role, selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0 })
const inbox = folder('inbox', 'inbox')
const sent = folder('sent', 'sent')

function email(id: string, from: { name: string | null; address: string }, overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    senderGroup: null,
    id, accountId: account.id, folderId: inbox.id, subject: `主题 ${id}`, from, preview: `预览 ${id}`,
    receivedAt: '2026-10-18T08:00:00.000Z', isRead: true, isStarred: false,
    hasAttachment: false, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', pendingChanges: false, matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false, ...overrides,
  }
}

const alice = { name: 'Alice', address: 'alice@example.com' }
const bob = { name: 'Bob', address: 'bob@example.com' }
// Newest first, as the host lists them.
const items = [
  email('a3', alice, { isRead: false }),
  email('b1', bob),
  email('a2', alice, { isRead: false }),
  email('a1', alice),
]

function page(rows: EmailSummary[]): EmailPage {
  return { items: rows, nextCursor: null, coverage: { headersComplete: true, bodiesComplete: false, indexedBodies: 0, syncedAfter: null, syncedBefore: null, windowCapped: false, historyReachedEnd: false } }
}

/** What the host does for `groupSenders`: Alice's mail collapses into her newest message. */
function listRows(query: { groupSenders: boolean; fromAddress: string | null; correspondentAddresses?: string[] | null }) {
  const wanted = query.fromAddress ? [query.fromAddress] : (query.correspondentAddresses ?? [])
  const rows = items.filter((row) => wanted.length === 0 || wanted.some((address) => row.from.address === address))
  if (!query.groupSenders) return rows
  const mine = rows.filter((row) => row.from.address === alice.address)
  return rows.filter((row) => row.from.address !== alice.address || row.id === mine[0].id).map((row) =>
    row.from.address === alice.address
      ? { ...row, senderGroup: { address: alice.address, total: mine.length, unread: mine.filter((m) => !m.isRead).length } }
      : row)
}

async function setup() {
  const client = testClient([account])
  client.listFolders.mockResolvedValue([inbox, sent])
  client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState(inbox.id), exampleFolderSyncState(sent.id)] })])
  client.listEmails.mockImplementation(async (query) => page(listRows(query)))
  client.selectEmails.mockResolvedValue({
    items: [items[1]].map((row) => ({ id: row.id, accountId: account.id, folderId: inbox.id, isRead: true, isStarred: false, archived: false, localOnly: false })),
    truncated: false,
  })
  client.getEmail.mockImplementation(async (id): Promise<EmailDetail> =>
    ({ summary: items.find((row) => row.id === id)!, to: [], cc: [], replyTo: [], body: null, receivedAs: null, bodyFailure: null, attachments: [] }))
  render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
  await screen.findByRole('list', { name: '邮件列表' })
  await waitFor(() => expect(rows()).toHaveLength(2))
  return { client }
}

const rows = () => within(screen.getByRole('list', { name: '邮件列表' })).getAllByRole('listitem')
const groupRow = () => rows().find((row) => row.hasAttribute('data-sender-group'))!
const bobRow = () => rows().find((row) => within(row).queryByText('主题 b1'))!
const lastQuery = (client: Awaited<ReturnType<typeof setup>>['client']) => client.listEmails.mock.calls.at(-1)![0]

afterEach(() => vi.restoreAllMocks())

describe('grouped sender rows', () => {
  it('collapses a grouped sender into one row with counts, only in inbox views', async () => {
    const { client } = await setup()
    expect(lastQuery(client)).toMatchObject({ folderRole: 'inbox', groupSenders: true })
    const row = groupRow()
    expect(row).toBeDefined()
    expect(within(row).getByRole('button', { name: 'Alice，3 封邮件，2 封未读' })).toBeInTheDocument()
    expect(within(row).getByText('Alice')).toBeInTheDocument()
    expect(within(row).getByText('3 封')).toBeInTheDocument()
    expect(within(row).getByText('2 封未读')).toBeInTheDocument()
    expect(within(row).getByText('主题 a3')).toBeInTheDocument()
    expect(within(row).getByText('预览 a3')).toBeInTheDocument()
    expect(row.className).toBe(bobRow().className)

    const nav = within(screen.getByRole('navigation', { name: '邮箱导航' }))
    await userEvent.click(nav.getByRole('button', { name: '已发送' }))
    await waitFor(() => expect(lastQuery(client)).toMatchObject({ folderRole: 'sent', groupSenders: false }))
    await userEvent.click(nav.getByRole('button', { name: '星标' }))
    await waitFor(() => expect(lastQuery(client)).toMatchObject({ starred: true, groupSenders: false }))
  })

  it('opens the contact view on click and Enter, never the reader', async () => {
    const { client } = await setup()
    await userEvent.click(groupRow())
    await screen.findByRole('button', { name: '返回收件箱' })
    await waitFor(() => expect(rows()).toHaveLength(3))
    expect(lastQuery(client)).toMatchObject({ correspondentAddresses: ['alice@example.com'], groupSenders: false })
    expect(screen.getByRole('heading', { level: 1, name: 'Alice' })).toBeInTheDocument()
    expect(screen.queryByRole('heading', { level: 2, name: '主题 a3' })).not.toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '返回收件箱' }))
    await waitFor(() => expect(rows()).toHaveLength(2))
    within(groupRow()).getByRole('button').focus()
    await userEvent.keyboard('{Enter}')
    await screen.findByRole('button', { name: '返回收件箱' })
    expect(screen.queryByRole('heading', { level: 2, name: '主题 a3' })).not.toBeInTheDocument()
  })

  it('is never shown as the opened message and has no quick actions', async () => {
    await setup()
    await userEvent.click(bobRow())
    await screen.findByRole('heading', { level: 2, name: '主题 b1' })
    await userEvent.hover(groupRow())
    expect(groupRow().querySelector('[data-row-action]')).toBeNull()
    expect(within(groupRow()).getAllByRole('button')).toHaveLength(1)
    expect(groupRow()).not.toHaveAttribute('aria-current')
    expect(bobRow()).toHaveAttribute('aria-current', 'true')
  })

  it('offers only the contact items in its right-click menu', async () => {
    await setup()
    fireEvent.contextMenu(groupRow())
    const menu = await screen.findByRole('menu', { name: '邮件菜单' })
    expect(within(menu).getAllByRole('menuitem').map((item) => item.textContent)).toEqual([
      '查看此联系人的邮件',
      '编辑聚合名称…',
      '取消聚合此联系人',
      '标记为优先',
      '屏蔽发件人',
      '分类为',
    ])
  })

  it('stops grouping from the menu', async () => {
    const { client } = await setup()
    fireEvent.contextMenu(groupRow())
    const menu = await screen.findByRole('menu', { name: '邮件菜单' })
    await userEvent.click(within(menu).getByRole('menuitem', { name: '取消聚合此联系人' }))
    expect(client.setContactAggregation).toHaveBeenCalledWith('alice@example.com', false)
  })

  it('cannot be picked, and select all and ranges leave it out', async () => {
    const { client } = await setup()
    await userEvent.click(screen.getByRole('button', { name: '选择' }))
    expect(within(groupRow()).queryByRole('checkbox')).not.toBeInTheDocument()
    expect(groupRow()).not.toHaveAttribute('data-picked')
    // A click on it neither picks nor opens the contact view.
    await userEvent.click(groupRow())
    expect(screen.queryByRole('button', { name: '返回收件箱' })).not.toBeInTheDocument()
    expect(screen.getByText('点选邮件')).toBeInTheDocument()

    // Shift-range from Bob across the group row picks only Bob.
    await userEvent.click(bobRow())
    await userEvent.keyboard('{Shift>}')
    await userEvent.click(groupRow())
    await userEvent.keyboard('{/Shift}')
    const toolbar = within(screen.getByRole('toolbar', { name: '所选邮件的操作' }))
    expect(toolbar.getByText('已选 1 封')).toBeInTheDocument()

    await userEvent.click(toolbar.getByRole('button', { name: '全选' }))
    await waitFor(() => expect(client.selectEmails).toHaveBeenCalled())
    await waitFor(() => expect(toolbar.getByRole('button', { name: '取消全选' })).toBeInTheDocument())
    expect(toolbar.getByText('已选 1 封')).toBeInTheDocument()
  })

  it('does not start picking on Cmd+click', async () => {
    await setup()
    await userEvent.keyboard('{Meta>}')
    await userEvent.click(groupRow())
    await userEvent.keyboard('{/Meta}')
    expect(screen.queryByRole('toolbar', { name: '所选邮件的操作' })).not.toBeInTheDocument()
  })

  it('renames an aggregated row from its right-click menu and preserves error input on failure', async () => {
    const { client } = await setup()
    fireEvent.contextMenu(groupRow())
    const menu = await screen.findByRole('menu', { name: '邮件菜单' })
    await userEvent.click(within(menu).getByRole('menuitem', { name: '编辑聚合名称…' }))
    const dialog = await screen.findByRole('dialog', { name: '编辑聚合显示名称' })
    expect(within(dialog).getByText(/alice@example\.com/)).toBeInTheDocument()
    const input = within(dialog).getByLabelText('显示名称')

    client.renameContactAggregation.mockRejectedValueOnce(new Error('disk full'))
    await userEvent.type(input, '产品经理 Alice')
    await userEvent.click(within(dialog).getByRole('button', { name: '保存' }))
    expect(await within(dialog).findByText('无法更新聚合显示名称')).toBeInTheDocument()
    expect(input).toHaveValue('产品经理 Alice')

    await userEvent.click(within(dialog).getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.renameContactAggregation).toHaveBeenLastCalledWith('alice@example.com', '产品经理 Alice', null))
    await screen.findByText('已更新聚合显示名称')
  })

  it('opens a sub-sender grouped row with fromSenderName filter and custom display title', async () => {
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox, sent])
    client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState(inbox.id), exampleFolderSyncState(sent.id)] })])
    const dep = { name: 'dependabot[bot]', address: 'notifications@github.com' }
    const depMail = email('d1', dep, { isRead: false })
    client.listEmails.mockImplementation(async (query) => {
      if (query.fromAddress) return page([depMail])
      return page([{
        ...depMail,
        senderGroup: {
          address: 'notifications@github.com',
          senderName: 'dependabot[bot]',
          displayName: 'Dependabot',
          customName: 'Dependabot',
          total: 3,
          unread: 1,
        },
      }])
    })
    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    await screen.findByRole('list', { name: '邮件列表' })
    const row = await waitFor(() => groupRow())
    expect(within(row).getByText('Dependabot')).toBeInTheDocument()
    await userEvent.click(row)
    await screen.findByRole('button', { name: '返回收件箱' })
    expect(lastQuery(client)).toMatchObject({
      fromAddress: 'notifications@github.com',
      fromSenderName: 'dependabot[bot]',
      groupSenders: false,
    })
    expect(screen.getByRole('heading', { level: 1, name: 'Dependabot' })).toBeInTheDocument()
  })
})

describe('subject grouping', () => {
  it('drills into the exact subject across senders, then restores the list', async () => {
    const client = testClient([account])
    const initial = await client.getSettings()
    client.getSettings.mockResolvedValue({
      ...initial,
      settings: { ...initial.settings, appearance: { ...initial.settings.appearance, groupBySubject: true } },
    })
    client.listFolders.mockResolvedValue([inbox])
    client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState(inbox.id)] })])
    const subject = 'Weekly report'
    const newest = email('a3', alice, { subject })
    client.listEmails.mockImplementation(async (query) => {
      if (query.exactSubject === subject) return page([newest, email('b1', bob, { subject })])
      if (!query.groupSubjects) return page([])
      return page([{ ...newest, senderGroup: { bySubject: true, address: alice.address, total: 2, unread: 1 } }])
    })
    render(withTitleBar(<Workbench client={client} />))
    const name = 'Weekly report，2 封邮件，1 封未读'
    await userEvent.click(await screen.findByRole('button', { name }))
    await waitFor(() => expect(rows()).toHaveLength(2))
    expect(lastQuery(client)).toMatchObject({ exactSubject: subject, folderRole: 'inbox', groupSenders: false })
    expect(client.getEmail).not.toHaveBeenCalled()
    await userEvent.click(screen.getByRole('button', { name: '返回收件箱' }))
    expect(await screen.findByRole('button', { name })).toBeInTheDocument()
    expect(rows()).toHaveLength(1)
    expect(screen.queryByRole('button', { name: '返回收件箱' })).not.toBeInTheDocument()
    expect(client.listEmails.mock.calls[0][0]).toMatchObject({ groupSubjects: true })
  })
})
