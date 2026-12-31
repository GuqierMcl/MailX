import { fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { EmailDetail, EmailPage, EmailSummary, Folder } from '@/generated/accounts'
import { exampleAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { Toaster } from '@/components/ui/toast'
import { expandAccount } from '@/test/sidebar'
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
function listRows(query: { groupSenders: boolean; fromAddress: string | null; correspondentAddresses?: string[] | null }, source = items) {
  const wanted = query.fromAddress ? [query.fromAddress] : (query.correspondentAddresses ?? [])
  const rows = source.filter((row) => wanted.length === 0 || wanted.some((address) => row.from.address === address))
  if (!query.groupSenders) return rows
  const mine = rows.filter((row) => row.from.address === alice.address)
  return rows.filter((row) => row.from.address !== alice.address || row.id === mine[0].id).map((row) =>
    row.from.address === alice.address
      ? { ...row, senderGroup: { address: alice.address, total: mine.length, unread: mine.filter((m) => !m.isRead).length } }
      : row)
}

async function setup(source = items) {
  const client = testClient([account])
  client.listFolders.mockResolvedValue([inbox, sent])
  client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState(inbox.id), exampleFolderSyncState(sent.id)] })])
  client.listEmails.mockImplementation(async (query) => page(listRows(query, source)))
  client.selectEmails.mockResolvedValue({
    items: [items[1]].map((row) => ({ id: row.id, accountId: account.id, folderId: inbox.id, isRead: true, isStarred: false, archived: false, localOnly: false })),
    truncated: false,
  })
  client.getEmail.mockImplementation(async (id): Promise<EmailDetail> =>
    ({ summary: source.find((row) => row.id === id)!, to: [], cc: [], replyTo: [], body: null, receivedAs: null, bodyFailure: null, attachments: [] }))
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
  it.each(['before', 'after'])('clears only the opened dot when the first contact page arrives %s the local read settles', async (order) => {
    const source = [...items]
    const { client } = await setup(source)
    let releasePage!: () => void
    let releaseWrite!: () => void
    const pageGate = new Promise<void>((resolve) => { releasePage = resolve })
    const writeGate = new Promise<void>((resolve) => { releaseWrite = resolve })
    let first = true
    client.listEmails.mockImplementation(async (query) => {
      const snapshot = page(listRows(query, source))
      if (first && query.correspondentAddresses?.length) {
        first = false
        await pageGate
      }
      return snapshot
    })
    client.setFlag.mockImplementation(async (id, flag, wanted) => {
      await writeGate
      const index = source.findIndex((row) => row.id === id)
      if (flag === 'read') source[index] = { ...source[index], isRead: wanted }
      return 'localOnly'
    })

    await userEvent.click(groupRow())
    await waitFor(() => expect(client.setFlag).toHaveBeenCalledWith('a3', 'read', true))
    expect(first).toBe(false)
    if (order === 'before') {
      releasePage()
      await waitFor(() => expect(rows()).toHaveLength(3))
      releaseWrite()
    } else {
      releaseWrite()
      await waitFor(() => expect(source[0].isRead).toBe(true))
      releasePage()
    }
    await waitFor(() => {
      expect(rows()).toHaveLength(3)
      expect(within(rows()[0]).queryByRole('img', { name: '未读' })).toBeNull()
      expect(within(rows()[1]).getByRole('img', { name: '未读' })).toBeInTheDocument()
    })
    expect(client.setFlag).toHaveBeenCalledTimes(1)
  })

  it.each([1, 2])('refreshes the group before server write-back (messages read: %i)', async (count) => {
    const source = items.map((row) => row.from === bob ? { ...row, isRead: false } : row)
    const { client } = await setup(source)
    client.setFlag.mockImplementation(async (id, flag, wanted) => {
      const index = source.findIndex((row) => row.id === id)
      if (flag === 'read') source[index] = { ...source[index], isRead: wanted }
      return 'queued'
    })
    await userEvent.click(groupRow())
    await waitFor(() => expect(client.setFlag).toHaveBeenCalledWith('a3', 'read', true))
    if (count === 2) {
      await userEvent.click(screen.getByText('主题 a2'))
      await waitFor(() => expect(client.setFlag).toHaveBeenCalledWith('a2', 'read', true))
    }
    await userEvent.click(screen.getByRole('button', { name: '返回收件箱' }))
    await waitFor(() => expect(groupRow()?.querySelector('[data-slot="bundle-count-pill"]'))
      .toHaveTextContent(count === 1 ? '1 未读 / 3' : /^3 封$/))
    const unreadDot = (row: HTMLElement) => within(row).queryByRole('img', { name: '未读' })
    expect(Boolean(unreadDot(groupRow()))).toBe(count === 1)
    expect(unreadDot(bobRow())).toBeInTheDocument()
  })

  it('collapses a grouped sender into one row with counts in Inbox but not Sent or Starred', async () => {
    const { client } = await setup()
    expect(lastQuery(client)).toMatchObject({ folderRole: 'inbox', groupSenders: true })
    const row = groupRow()
    expect(row).toBeDefined()
    expect(within(row).getByRole('button', { name: 'Alice，3 封邮件，2 封未读' })).toBeInTheDocument()
    expect(within(row).getByText('Alice')).toBeInTheDocument()
    expect(row.querySelector('[data-slot="bundle-avatar-stack"]')).not.toBeNull()
    expect(row.querySelector('[data-slot="bundle-count-pill"]')).toHaveTextContent('2 未读 / 3')
    expect(row.querySelector('[data-slot="bundle-chevron"]')).not.toBeNull()
    expect(within(row).getByText('主题 a3')).toBeInTheDocument()
    expect(within(row).getByText('预览 a3')).toBeInTheDocument()
    expect(row.className).toBe(bobRow().className)

    const nav = within(screen.getByRole('navigation', { name: '邮箱导航' }))
    await userEvent.click(nav.getByRole('button', { name: '已发送' }))
    await waitFor(() => expect(lastQuery(client)).toMatchObject({ folderRole: 'sent', groupSenders: false }))
    await userEvent.click(nav.getByRole('button', { name: '星标' }))
    await waitFor(() => expect(lastQuery(client)).toMatchObject({ starred: true, groupSenders: false }))
  })

  it('opens the contact view and newest message in the split reader on click and Enter', async () => {
    const { client } = await setup()
    await userEvent.click(groupRow())
    await screen.findByRole('button', { name: '返回收件箱' })
    await waitFor(() => expect(rows()).toHaveLength(3))
    expect(lastQuery(client)).toMatchObject({ correspondentAddresses: ['alice@example.com'], groupSenders: false })
    expect(screen.getByRole('heading', { level: 1, name: 'Alice' })).toBeInTheDocument()
    expect(await screen.findByRole('heading', { level: 2, name: '主题 a3' })).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '返回收件箱' }))
    await waitFor(() => expect(rows()).toHaveLength(2))
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('heading', { level: 2, name: '主题 a3' })).not.toBeInTheDocument())
    within(groupRow()).getByRole('button').focus()
    await userEvent.keyboard('{Enter}')
    await screen.findByRole('button', { name: '返回收件箱' })
    expect(await screen.findByRole('heading', { level: 2, name: '主题 a3' })).toBeInTheDocument()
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
      '改为按主题分别聚合',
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

describe('subject rows in a sender rule', () => {
  it.each(['Order shipped', undefined])('keeps a subfolder group scoped on open and return (subject: %s)', async (subject) => {
    const client = testClient([account])
    const child = { ...folder('Orders', 'other'), parentId: inbox.id }
    client.listFolders.mockResolvedValue([inbox, child])
    const members = items.filter((item) => item.from === alice).map((item) => ({
      ...item, folderId: child.id, subject: subject ?? item.subject,
    }))
    const crossFolderMail = email('cross', alice, { subject: 'Cross-folder mail' })
    const summary = { ...members[0], senderGroup: { address: alice.address, subject, total: 3, unread: 2 } }
    client.listEmails.mockImplementation(async (query) => {
      if (query.correspondentAddresses?.includes(alice.address)) return page([crossFolderMail, ...members])
      if (query.folderId !== child.id) return page([items[1]])
      return page(query.groupSenders ? [summary] : members)
    })
    client.setFlags.mockResolvedValue({ results: [] })
    render(withTitleBar(<Workbench client={client} />))
    await expandAccount(account.displayName)
    await userEvent.click(await screen.findByRole('button', { name: child.name }))
    await waitFor(() => expect(groupRow()).toBeDefined())
    expect(lastQuery(client)).toMatchObject({ folderId: child.id, groupSenders: true, focusedInbox: false })

    // Right-clicking "查看此联系人的邮件" on a grouped subfolder row keeps cross-folder correspondence.
    fireEvent.contextMenu(groupRow())
    await userEvent.click(await screen.findByRole('menuitem', { name: '查看此联系人的邮件' }))
    await screen.findByText('Cross-folder mail')
    expect(lastQuery(client)).toMatchObject({
      correspondentAddresses: [alice.address], folderId: null, groupSenders: false,
    })
    // First Escape closes the auto-opened reader; second Escape returns from contact view to the subfolder.
    await userEvent.keyboard('{Escape}')
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(groupRow()).toBeDefined())

    // Clicking the grouped row opens only this subfolder's matching messages.
    await userEvent.click(groupRow())
    await waitFor(() => expect(rows()).toHaveLength(3))
    expect(screen.queryByText('Cross-folder mail')).not.toBeInTheDocument()
    expect(lastQuery(client)).toMatchObject({
      folderId: child.id, fromAddress: alice.address, groupSenders: false, focusedInbox: false,
    })
    if (subject) {
      expect(lastQuery(client).exactSubject).toBe(subject)
      client.selectEmails.mockResolvedValue({ items: members, truncated: false })
      fireEvent.contextMenu(rows()[0])
      expect(await screen.findByRole('menuitem', { name: '将此主题全部标为已读' })).toBeInTheDocument()
      expect(screen.queryByRole('menuitem', { name: '归档此主题的邮件' })).not.toBeInTheDocument()
      await userEvent.click(screen.getByRole('menuitem', { name: '将此主题全部标为已读' }))
      await waitFor(() => expect(client.selectEmails).toHaveBeenCalledWith(expect.objectContaining({
        folderId: child.id, fromAddress: alice.address, exactSubject: subject, groupSenders: false,
      })))
      await waitFor(() => expect(client.setFlags).toHaveBeenCalledWith(
        members.filter((item) => !item.isRead).map((item) => item.id), 'read', true,
      ))
    }

    // Inside a narrowed subfolder group, right-clicking a message still offers cross-folder contact view.
    fireEvent.contextMenu(rows()[0])
    await userEvent.click(await screen.findByRole('menuitem', { name: '查看此联系人的邮件' }))
    await screen.findByText('Cross-folder mail')
    await waitFor(() => expect(rows()).toHaveLength(4))

    // First Escape closes the auto-opened reader; second Escape returns from contact view to the subfolder.
    await userEvent.keyboard('{Escape}')
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(groupRow()).toBeDefined())
    expect(groupRow().querySelector('[data-slot="bundle-count-pill"]')).toHaveTextContent('2 未读 / 3')
    await userEvent.click(screen.getByRole('button', { name: '搜索邮件' }))
    await userEvent.type(await screen.findByRole('combobox'), 'report')
    await waitFor(() => expect(lastQuery(client)).toMatchObject({ folderId: child.id, text: 'report', groupSenders: false }))
  })

  it('opens only the matching inbox subject and restores it with navigation history', async () => {
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox, sent])
    const subject = 'Order shipped'
    const members = items.filter((item) => item.from === alice).map((item) => ({ ...item, subject }))
    const summary = { ...members[0], senderGroup: { address: alice.address, subject, total: 3, unread: 2 } }
    client.listEmails.mockImplementation(async (query) => page(query.exactSubject ? members : [summary, items[1]]))
    render(withTitleBar(<Workbench client={client} />))
    await userEvent.click(await screen.findByRole('button', { name: /Alice · Order shipped/ }))
    await screen.findByRole('heading', { level: 1, name: subject })
    expect(lastQuery(client)).toMatchObject({ exactSubject: subject, fromAddress: alice.address, folderRole: 'inbox', groupSenders: false })
    await waitFor(() => expect(rows()).toHaveLength(3))
    client.selectEmails.mockResolvedValue({ items: members, truncated: false })
    fireEvent.contextMenu(rows()[0])
    await userEvent.click(await screen.findByRole('menuitem', { name: '归档此主题的邮件' }))
    await waitFor(() => expect(client.archiveEmails).toHaveBeenCalledWith(members.map((item) => item.id), true))
    expect(client.selectEmails).toHaveBeenCalledWith(expect.objectContaining({
      folderRole: 'inbox', fromAddress: alice.address, exactSubject: subject, groupSenders: false,
    }))
    fireEvent.mouseUp(document.body, { button: 3 })
    await screen.findByRole('button', { name: /Alice · Order shipped/ })
    fireEvent.mouseUp(document.body, { button: 4 })
    await screen.findByRole('heading', { level: 1, name: subject })
    await userEvent.keyboard('{Escape}')
    await screen.findByRole('button', { name: /Alice · Order shipped/ })
  })

  it('selects only this scoped subject for a group read, including batches beyond 500', async () => {
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox])
    const subject = 'Weekly report'
    const members = Array.from({ length: 501 }, (_, i) => email(String(i), alice, { isRead: false, subject }))
    const group = { ...members[0], senderGroup: { address: alice.address, senderName: alice.name, subject, total: 501, unread: 501 } }
    client.listEmails.mockImplementation(async (query) => {
      if (!query.exactSubject) return page([group])
      const start = Number(query.cursor ?? 0)
      return { ...page(members.slice(start, start + 200)), nextCursor: start + 200 < members.length ? String(start + 200) : null }
    })
    client.selectEmails.mockResolvedValue({ items: [], truncated: true })
    client.setFlags.mockResolvedValue({ results: [] })
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('button', { name: /Alice · Weekly report/ })
    fireEvent.contextMenu(groupRow())
    await userEvent.click(await screen.findByRole('menuitem', { name: '将此主题全部标为已读' }))
    await waitFor(() => expect(client.setFlags).toHaveBeenCalledTimes(2))
    expect(client.selectEmails).toHaveBeenCalledWith(expect.objectContaining({
      fromAddress: alice.address, fromSenderName: alice.name, exactSubject: subject, folderRole: 'inbox', groupSenders: false,
    }))
    expect(client.setFlags.mock.calls.flatMap(([ids]) => ids)).toEqual(members.map((item) => item.id))
  })

  it('passes autoGroupSenders when enabled, exempts on ungroup with lossless undo, and enables conversation grouping in contact view', async () => {
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox])
    const baseSettings = await client.getSettings()
    client.getSettings.mockResolvedValue({
      ...baseSettings,
      settings: {
        ...baseSettings.settings,
        mail: { ...baseSettings.settings.mail, autoGroupSenders: true },
        appearance: { ...baseSettings.settings.appearance, conversationMode: 'listAndReader' },
      },
    })
    let exempt = false
    const a1 = email('a1', alice, { receivedAt: '2026-10-18T10:00:00Z', isRead: false })
    const a2 = email('a2', alice, { receivedAt: '2026-10-18T09:00:00Z', isRead: true })
    client.listContactAggregations.mockImplementation(async () => (
      exempt ? [{ address: alice.address, name: alice.name, displayName: alice.name, groupBySubject: false, exempt: true, messageCount: 2, latestReceivedAt: a1.receivedAt, createdAt: a1.receivedAt }] : []
    ))
    client.setContactAggregation.mockImplementation(async (_address, aggregated, options) => {
      if (!aggregated && options?.exempt) {
        exempt = true
        return []
      }
      if (!aggregated) {
        const had = exempt
        exempt = false
        return had ? [{ address: alice.address, groupBySubject: false, exempt: true }] : []
      }
      exempt = false
      return []
    })
    client.listEmails.mockImplementation(async (query) => {
      if (query.correspondentAddresses?.length) return page([a1, a2])
      if (query.autoGroupSenders && !exempt) {
        return page([{ ...a1, senderGroup: { address: alice.address, displayName: alice.name, total: 2, unread: 1 } }])
      }
      return page([a1, a2])
    })

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    await screen.findByRole('button', { name: /Alice/ })
    expect(lastQuery(client)).toMatchObject({ groupSenders: true, autoGroupSenders: true })

    // Entering the auto-grouped contact view forwards groupConversations: true
    // and allows promoting an implicitly auto-grouped contact to subject grouping.
    await userEvent.click(groupRow())
    await waitFor(() => expect(lastQuery(client)).toMatchObject({
      correspondentAddresses: [alice.address],
      groupConversations: true,
    }))
    fireEvent.contextMenu(rows()[0])
    await userEvent.click(await screen.findByRole('menuitem', { name: '改为按主题分别聚合' }))
    await waitFor(() =>
      expect(client.setContactAggregation).toHaveBeenCalledWith(alice.address, true, { groupBySubject: true }),
    )
    // First Escape closes the auto-opened reader; second Escape returns from contact view.
    await userEvent.keyboard('{Escape}')
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(groupRow()).toBeInTheDocument())

    // Right-clicking to stop grouping creates an exemption and clicking Undo removes it cleanly.
    fireEvent.contextMenu(groupRow())
    await userEvent.click(await screen.findByRole('menuitem', { name: '取消聚合此联系人' }))
    await waitFor(() =>
      expect(client.setContactAggregation).toHaveBeenCalledWith(alice.address, false, { exempt: true }),
    )
    await waitFor(() => expect(screen.getAllByRole('button', { name: /Alice/ })).toHaveLength(2))
    await userEvent.click(await screen.findByRole('button', { name: '撤销' }))
    await waitFor(() =>
      expect(client.setContactAggregation).toHaveBeenLastCalledWith(alice.address, false),
    )
    await waitFor(() => expect(groupRow()).toBeInTheDocument())
  })
})
