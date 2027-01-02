import { fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createMockClient } from '@/lib/mock-client'
import { exampleAccount, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import type { DraftSummary, Folder, OutboxItem } from '@/generated/accounts'
import { Workbench } from './workbench'
import { expandAccount, withEnglishServerFolders } from '@/test/sidebar'
import { withTitleBar } from '@/test/title-bar'

async function renderSidebar(client = createMockClient()) {
  render(withTitleBar(<Workbench client={client} />))
  await screen.findByRole('list', { name: '邮件列表' })
  return within(screen.getByRole('navigation', { name: '邮箱导航' }))
}

/** The top row with this label (the first match: account trees come later). */
const topRow = (nav: ReturnType<typeof within>, name: string) => nav.getAllByRole('button', { name })[0].closest('li')!
const accountRow = (nav: ReturnType<typeof within>, name: string) => nav.getByRole('button', { name }).closest('li')!

afterEach(() => localStorage.clear())

describe('mail sidebar', () => {
  it('shows views across accounts at the top and every folder in each account, collapsed by default', async () => {
    const nav = await renderSidebar()
    for (const name of ['收件箱', '星标', '草稿', '已发送', '更多']) expect(nav.getByRole('button', { name })).toBeInTheDocument()
    expect(nav.getByText('邮箱')).toBeInTheDocument()
    expect(nav.getByRole('button', { name: '工作邮箱' })).toHaveAttribute('aria-expanded', 'false')
    expect(nav.queryByRole('button', { name: 'MailX' })).not.toBeInTheDocument()

    await expandAccount('工作邮箱')
    const work = accountRow(nav, '工作邮箱')
    for (const name of ['收件箱', '已归档', '已发送', '垃圾邮件', '已删除', 'MailX', '华东区']) expect(within(work).getByRole('button', { name })).toBeInTheDocument()
    // The server's own archive and drafts folders, apart from the local 已归档 here and 草稿 at the top.
    expect(within(work).getByRole('button', { name: '归档' })).toBeInTheDocument()
    expect(within(work).getByRole('button', { name: '草稿' })).toBeInTheDocument()
    expect(JSON.parse(localStorage.getItem('mailx.sidebar.expanded') ?? '[]')).toEqual([expect.stringMatching(/^account:/)])
  })

  it('names server drafts and archive folders in the interface language, beside the local archive', async () => {
    const nav = await renderSidebar(withEnglishServerFolders(createMockClient()))
    await expandAccount('工作邮箱')
    const work = within(accountRow(nav, '工作邮箱'))
    for (const name of ['草稿', '归档', '已归档']) expect(work.getByRole('button', { name })).toBeInTheDocument()
    for (const name of ['Drafts', 'Archive']) expect(work.queryByRole('button', { name })).not.toBeInTheDocument()
  })

  it('opens the account of a folder chosen elsewhere, without remembering it', async () => {
    const nav = await renderSidebar()
    await userEvent.click(screen.getByRole('button', { name: '搜索邮件' }))
    await userEvent.click(await screen.findByRole('option', { name: '个人邮箱 · 旅行' }))
    expect(await screen.findByRole('heading', { name: '旅行' })).toBeInTheDocument()
    expect(within(accountRow(nav, '个人邮箱')).getByRole('button', { name: '旅行' })).toHaveAttribute('data-active')
    expect(localStorage.getItem('mailx.sidebar.expanded')).toBeNull()
    // Closing it via its disclosure arrow is the user's choice and keeps the current folder open.
    await userEvent.click(nav.getByRole('button', { name: '收起个人邮箱' }))
    expect(nav.queryByRole('button', { name: '旅行' })).not.toBeInTheDocument()
    expect(screen.getByRole('heading', { name: '旅行' })).toBeInTheDocument()
  })

  it('opens an account inbox when clicking the account row, toggles collapse on a second click, and lets the arrow toggle independently', async () => {
    const nav = await renderSidebar()
    await userEvent.click(nav.getByRole('button', { name: '星标' }))
    expect(screen.getByRole('heading', { name: '星标' })).toBeInTheDocument()

    // Clicking the disclosure arrow expands and collapses without changing the active view.
    await userEvent.click(nav.getByRole('button', { name: '展开工作邮箱' }))
    const work = accountRow(nav, '工作邮箱')
    expect(within(work).getByRole('button', { name: 'MailX' })).toBeInTheDocument()
    expect(screen.getByRole('heading', { name: '星标' })).toBeInTheDocument()
    await userEvent.click(nav.getByRole('button', { name: '收起工作邮箱' }))
    expect(within(work).queryByRole('button', { name: 'MailX' })).not.toBeInTheDocument()
    expect(screen.getByRole('heading', { name: '星标' })).toBeInTheDocument()

    // Clicking a collapsed account name expands it and selects its Inbox.
    await userEvent.click(nav.getByRole('button', { name: '工作邮箱' }))
    expect(screen.getByRole('heading', { name: '收件箱' })).toBeInTheDocument()
    expect(within(screen.getByRole('heading', { name: '收件箱' }).parentElement!.parentElement!).getByText('工作邮箱')).toBeInTheDocument()
    expect(within(work).getByRole('button', { name: '收件箱' })).toHaveAttribute('data-active')

    // When expanded on another folder of the same account, clicking the account name switches back to its Inbox without collapsing.
    await userEvent.click(within(work).getByRole('button', { name: 'MailX' }))
    expect(screen.getByRole('heading', { name: 'MailX' })).toBeInTheDocument()
    await userEvent.click(nav.getByRole('button', { name: '工作邮箱' }))
    expect(screen.getByRole('heading', { name: '收件箱' })).toBeInTheDocument()
    expect(within(work).getByRole('button', { name: '收件箱' })).toHaveAttribute('data-active')
    expect(within(work).getByRole('button', { name: 'MailX' })).toBeInTheDocument()

    // Clicking the account name again while already on its Inbox collapses the tree.
    await userEvent.click(nav.getByRole('button', { name: '工作邮箱' }))
    expect(within(work).queryByRole('button', { name: 'MailX' })).not.toBeInTheDocument()
    expect(screen.getByRole('heading', { name: '收件箱' })).toBeInTheDocument()

    // Right-clicking the disclosure arrow opens the account context menu.
    fireEvent.contextMenu(nav.getByRole('button', { name: '展开工作邮箱' }))
    expect(await screen.findByRole('menu', { name: '工作邮箱 的邮箱菜单' })).toBeInTheDocument()
  })

  it('keeps archive, junk and trash under 更多, opening it on demand and remembering it', async () => {
    const nav = await renderSidebar()
    expect(nav.queryByRole('button', { name: '垃圾邮件' })).not.toBeInTheDocument()
    await userEvent.click(nav.getByRole('button', { name: '更多' }))
    expect(nav.getByRole('button', { name: '垃圾邮件' })).toBeInTheDocument()
    expect(nav.getByRole('button', { name: '已删除' })).toBeInTheDocument()
    expect(JSON.parse(localStorage.getItem('mailx.sidebar.expanded') ?? '[]')).toContain('more')

    await userEvent.click(nav.getByRole('button', { name: '已删除' }))
    expect(screen.getByRole('heading', { name: '已删除' })).toBeInTheDocument()
    await userEvent.click(nav.getByRole('button', { name: '更多' }))
    expect(nav.queryByRole('button', { name: '已删除' })).not.toBeInTheDocument()
    expect(JSON.parse(localStorage.getItem('mailx.sidebar.expanded') ?? '[]')).not.toContain('more')
    // A view under 更多 chosen elsewhere opens it again.
    await userEvent.click(screen.getByRole('button', { name: '搜索邮件' }))
    await userEvent.click(await screen.findByRole('option', { name: '垃圾邮件' }))
    expect(await nav.findByRole('button', { name: '垃圾邮件' })).toBeInTheDocument()
  })

  it('makes a closing sidebar panel inert immediately and restores it on a quick reopen', async () => {
    const nav = await renderSidebar()
    const more = nav.getByRole('button', { name: '更多' })
    fireEvent.click(more)
    const junk = nav.getByRole('button', { name: '垃圾邮件' })
    const panel = junk.closest<HTMLElement>('[data-slot="collapsible-content"]')!
    expect(panel).not.toHaveAttribute('inert')
    expect(panel).not.toHaveAttribute('aria-hidden')

    // jsdom has no layout or sidebar CSS. Give Base UI a measurable exit transition.
    panel.style.transitionDuration = '240ms'
    Object.defineProperty(panel, 'scrollHeight', { value: 120 })
    fireEvent.click(more)
    expect(junk).toBeInTheDocument()
    expect(panel).toHaveAttribute('inert')
    expect(panel).toHaveAttribute('aria-hidden', 'true')
    expect(nav.queryByRole('button', { name: '垃圾邮件' })).not.toBeInTheDocument()

    fireEvent.click(more)
    expect(nav.getByRole('button', { name: '垃圾邮件' })).toBe(junk)
    expect(panel).not.toHaveAttribute('inert')
    expect(panel).not.toHaveAttribute('aria-hidden')
  })

  it('lists each account under a top row and opens that account folder', async () => {
    const nav = await renderSidebar()
    const inbox = topRow(nav, '收件箱')
    expect(within(inbox).queryByRole('button', { name: '工作邮箱' })).not.toBeInTheDocument()
    await userEvent.click(within(inbox).getByRole('button', { name: '展开收件箱的各账号' }))
    await userEvent.click(within(inbox).getByRole('button', { name: '工作邮箱' }))
    expect(screen.getByRole('heading', { name: '收件箱' })).toBeInTheDocument()
    expect(within(inbox).getByRole('button', { name: '收起收件箱的各账号' })).toBeInTheDocument()

    await userEvent.click(within(inbox).getByRole('button', { name: '收件箱' }))
    expect(screen.getByRole('heading', { name: '收件箱' })).toBeInTheDocument()
    expect(within(screen.getByRole('heading', { name: '收件箱' }).parentElement!.parentElement!).getByText('全部账号')).toBeInTheDocument()
  })

  it('shows starred mail across accounts, archived mail included and junk or trash left out', async () => {
    const nav = await renderSidebar()
    await userEvent.click(nav.getByRole('button', { name: '星标' }))
    expect(screen.getByRole('heading', { name: '星标' })).toBeInTheDocument()
    const rows = within(screen.getByRole('list', { name: '邮件列表' })).getAllByRole('listitem')
    expect(rows.length).toBeGreaterThan(0)
    for (const row of rows) expect(within(row).getByLabelText('已加星标')).toBeInTheDocument()
  })

  it('collapses an opened account again and remembers it', async () => {
    const nav = await renderSidebar()
    await expandAccount('工作邮箱')
    await userEvent.click(nav.getByRole('button', { name: '工作邮箱' }))
    expect(nav.queryByRole('button', { name: 'MailX' })).not.toBeInTheDocument()
    expect(JSON.parse(localStorage.getItem('mailx.sidebar.expanded') ?? '[]')).toEqual([])
  })

  it('shows child unread mail on a collapsed parent folder', async () => {
    const nav = await renderSidebar()
    await expandAccount('工作邮箱')
    const projects = nav.getByRole('button', { name: '项目' }).closest('li')!
    expect(within(projects).getAllByText('1')).toHaveLength(1)

    await userEvent.click(nav.getByRole('button', { name: '收起项目' }))
    expect(nav.queryByRole('button', { name: 'MailX' })).not.toBeInTheDocument()
    expect(within(projects).getByText('1')).toBeInTheDocument()
    expect(nav.getByRole('button', { name: '展开项目' })).toBeInTheDocument()
  })

  it('opens a folder from the tree and treats container folders as toggles only', async () => {
    const nav = await renderSidebar()
    await expandAccount('工作邮箱')
    await userEvent.click(nav.getByRole('button', { name: 'MailX' }))
    expect(screen.getByRole('heading', { name: 'MailX' })).toBeInTheDocument()

    await userEvent.click(nav.getByRole('button', { name: '客户' }))
    expect(nav.queryByRole('button', { name: '华东区' })).not.toBeInTheDocument()
    expect(screen.getByRole('heading', { name: 'MailX' })).toBeInTheDocument()
  })
})

describe('sidebar unread numbers follow read changes', () => {
  // A row's own number comes before those of the accounts listed below it.
  const numberIn = (row: HTMLElement) => {
    const text = within(row).queryAllByText(/^\d+$/)[0]?.textContent
    return text === undefined ? null : Number(text)
  }

  it('drops the inbox numbers when a message is read, and restores them when it is unread again', async () => {
    const nav = await renderSidebar()
    const inbox = () => topRow(nav, '收件箱')
    await userEvent.click(within(inbox()).getByRole('button', { name: '展开收件箱的各账号' }))
    const workInbox = () => within(inbox()).getByRole('button', { name: '工作邮箱' }).closest('li')!
    const before = { all: numberIn(inbox()), work: numberIn(workInbox()) }
    expect(before.work).toBeGreaterThan(0)

    await userEvent.click(within(inbox()).getByRole('button', { name: '工作邮箱' }))
    const unreadRows = (await screen.findAllByRole('listitem')).filter((row) => within(row).queryByLabelText('未读'))
    await userEvent.click(unreadRows[0])
    // Opening marks it read; the sidebar must follow without any sync event.
    await waitFor(() => expect(numberIn(workInbox())).toBe((before.work ?? 0) - 1 || null))
    expect(numberIn(inbox())).toBe((before.all ?? 0) - 1 || null)

    await userEvent.click(within(screen.getByRole('toolbar', { name: '邮件操作' })).getByRole('button', { name: '标为未读' }))
    await waitFor(() => expect(numberIn(workInbox())).toBe(before.work))
    expect(numberIn(inbox())).toBe(before.all)
  })

  it('lists locally archived mail under 归档, per account too, and keeps it out of the inbox', async () => {
    const nav = await renderSidebar()
    await userEvent.click(nav.getByRole('button', { name: '更多' }))
    const archive = () => topRow(nav, '归档')
    await userEvent.click(within(archive()).getByRole('button', { name: '展开归档的各账号' }))

    await userEvent.click(nav.getByRole('button', { name: '收件箱' }))
    const rows = () => within(screen.getByRole('list', { name: '邮件列表' })).getAllByRole('listitem')
    const before = rows().length
    // A work inbox message, so the work account's archive gets it.
    await userEvent.click(rows().find((row) => within(row).queryByText('第三季度产品路线图评审'))!)
    const archiveButton = () => within(screen.getByRole('toolbar', { name: '邮件操作' })).getByRole('button', { name: '归档' })
    await waitFor(() => expect(archiveButton()).toBeEnabled())
    await userEvent.click(archiveButton())
    await waitFor(() => expect(rows()).toHaveLength(before - 1))

    await userEvent.click(within(archive()).getByRole('button', { name: '工作邮箱' }))
    expect(screen.getByRole('heading', { name: '已归档' })).toBeInTheDocument()
    await waitFor(() => expect(rows()).toHaveLength(1))
    expect(within(rows()[0]).getByText('已归档')).toBeInTheDocument()
    await userEvent.click(rows()[0])
    expect(within(screen.getByRole('toolbar', { name: '邮件操作' })).getByRole('button', { name: '移回收件箱' })).toBeInTheDocument()

    await userEvent.click(within(archive()).getByRole('button', { name: '归档' }))
    expect(screen.getByRole('heading', { name: '已归档' })).toBeInTheDocument()
    expect(within(screen.getByRole('heading', { name: '已归档' }).parentElement!).getByText('全部账号')).toBeInTheDocument()
  })

  it('excludes trash, drafts, sent and junk from folder badges and account totals, even when their counts are unknown', async () => {
    const client = createMockClient()
    const baseListFolders = client.listFolders.bind(client)
    client.listFolders = async (...args) => (await baseListFolders(...args)).map((folder) => {
      if (folder.role === 'trash') return { ...folder, unreadCount: 9, countsKnown: false }
      if (folder.role === 'drafts') return { ...folder, unreadCount: 5, countsKnown: false }
      if (folder.role === 'sent') return { ...folder, unreadCount: 4, countsKnown: false }
      if (folder.role === 'junk') return { ...folder, unreadCount: 7, countsKnown: false }
      if (folder.role === 'inbox') return { ...folder, unreadCount: 2, countsKnown: true }
      if (folder.role === 'archive') return { ...folder, unreadCount: 3, countsKnown: true }
      if (folder.role === 'other') return { ...folder, unreadCount: folder.name === 'MailX' ? 1 : 0, countsKnown: true }
      return folder
    })

    const nav = await renderSidebar(client)
    const work = accountRow(nav, '工作邮箱')
    expect(numberIn(work)).toBe(6)
    expect(within(work).queryByText('—')).not.toBeInTheDocument()

    await expandAccount('工作邮箱')
    const folderRow = (name: string) => within(work).getByRole('button', { name }).closest('li')!
    expect(numberIn(folderRow('收件箱'))).toBe(2)
    expect(numberIn(folderRow('归档'))).toBe(3)
    expect(numberIn(folderRow('MailX'))).toBe(1)

    for (const name of ['草稿', '已发送', '已删除', '垃圾邮件']) {
      expect(numberIn(folderRow(name))).toBeNull()
      expect(within(folderRow(name)).queryByText('—')).not.toBeInTheDocument()
    }
    expect(within(folderRow('垃圾邮件')).queryByLabelText(/未读/)).not.toBeInTheDocument()
  })

  it('renders unknown dash on inbox, archive and custom folders and rolls it up to collapsed parents and accounts', async () => {
    const client = createMockClient()
    const baseListFolders = client.listFolders.bind(client)
    client.listFolders = async (...args) => (await baseListFolders(...args)).map((folder) => {
      if (folder.name === 'MailX' || folder.role === 'archive') return { ...folder, unreadCount: 0, countsKnown: false }
      return folder
    })

    const nav = await renderSidebar(client)
    const work = accountRow(nav, '工作邮箱')
    expect(within(work).getByText('—')).toBeInTheDocument()

    await expandAccount('工作邮箱')
    const folderRow = (name: string) => within(work).getByRole('button', { name }).closest('li')!
    expect(within(folderRow('归档')).getByText('—')).toBeInTheDocument()
    expect(within(folderRow('MailX')).getByText('—')).toBeInTheDocument()

    await userEvent.click(nav.getByRole('button', { name: '收起项目' }))
    expect(within(folderRow('项目')).getByText('—')).toBeInTheDocument()
  })

  it('marks a folder read immediately when known unread is 50 or fewer, and omits mark-all-read on drafts and sent', async () => {
    const user = userEvent.setup()
    const client = createMockClient()
    const markScopeRead = vi.spyOn(client, 'markScopeRead')
    const [work] = await client.listAccounts()
    const workFolders = await client.listFolders(work.id)
    const projects = workFolders.find((folder) => folder.name === '项目')!

    const nav = await renderSidebar(client)
    await expandAccount('工作邮箱')
    const workNode = accountRow(nav, '工作邮箱')

    // Drafts and Sent have right-click Open, but never Mark all as read.
    for (const name of ['草稿', '已发送']) {
      fireEvent.contextMenu(within(workNode).getByRole('button', { name }))
      const menu = await screen.findByRole('menu', { name: `${name} 的文件夹菜单` })
      expect(within(menu).getByRole('menuitem', { name: '打开' })).toBeInTheDocument()
      expect(within(menu).queryByRole('menuitem', { name: '全部标为已读' })).not.toBeInTheDocument()
      await user.keyboard('{Escape}')
    }

    // Folder with <= 50 unread runs immediately with no confirmation dialog.
    fireEvent.contextMenu(within(workNode).getByRole('button', { name: '项目' }))
    const projectsMenu = await screen.findByRole('menu', { name: '项目 的文件夹菜单' })
    await user.click(within(projectsMenu).getByRole('menuitem', { name: '全部标为已读' }))
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
    await waitFor(() => expect(markScopeRead).toHaveBeenCalledWith({ kind: 'folder', folderId: projects.id }))
  })

  it('asks for confirmation before marking a folder with more than 50 unread messages or a whole account read', async () => {
    const user = userEvent.setup()
    const client = createMockClient()
    const baseListFolders = client.listFolders.bind(client)
    client.listFolders = async (...args) => (await baseListFolders(...args)).map((folder) => (
      folder.name === 'MailX' ? { ...folder, unreadCount: 55, countsKnown: true } : folder
    ))
    const markScopeRead = vi.spyOn(client, 'markScopeRead').mockResolvedValue({ changedCount: 55 })
    const [work] = await client.listAccounts()
    const workFolders = await client.listFolders(work.id)
    const mailxFolder = workFolders.find((folder) => folder.name === 'MailX')!

    const nav = await renderSidebar(client)
    await expandAccount('工作邮箱')
    const workNode = accountRow(nav, '工作邮箱')

    // Folder > 50 unread opens confirmation AlertDialog.
    fireEvent.contextMenu(within(workNode).getByRole('button', { name: 'MailX' }))
    const folderMenu = await screen.findByRole('menu', { name: 'MailX 的文件夹菜单' })
    await user.click(within(folderMenu).getByRole('menuitem', { name: '全部标为已读' }))
    const dialog = await screen.findByRole('alertdialog')
    expect(dialog).toHaveTextContent('55')
    expect(markScopeRead).not.toHaveBeenCalled()
    await user.click(within(dialog).getByRole('button', { name: '全部标为已读' }))
    await waitFor(() => expect(markScopeRead).toHaveBeenCalledWith({ kind: 'folder', folderId: mailxFolder.id }))

    // Whole account always asks for confirmation.
    markScopeRead.mockClear()
    fireEvent.contextMenu(nav.getByRole('button', { name: '工作邮箱' }))
    const accountMenu = await screen.findByRole('menu', { name: '工作邮箱 的邮箱菜单' })
    await user.click(within(accountMenu).getByRole('menuitem', { name: '全部标为已读' }))
    const accountDialog = await screen.findByRole('alertdialog')
    expect(markScopeRead).not.toHaveBeenCalled()
    await user.click(within(accountDialog).getByRole('button', { name: '全部标为已读' }))
    await waitFor(() => expect(markScopeRead).toHaveBeenCalledWith({ kind: 'account', accountId: work.id }))
  })

  it('supports right-click mark-all-read on per-account archived rows and non-selectable parent containers', async () => {
    const user = userEvent.setup()
    const client = createMockClient()
    const baseListFolders = client.listFolders.bind(client)
    client.listFolders = async (...args) => (await baseListFolders(...args)).map((folder) => {
      if (folder.role === 'inbox') return { ...folder, archivedUnreadCount: 2 }
      if (folder.name === '华东区') return { ...folder, unreadCount: 3, countsKnown: true }
      return folder
    })
    const markScopeRead = vi.spyOn(client, 'markScopeRead').mockResolvedValue({ changedCount: 2 })
    const [work] = await client.listAccounts()
    const workFolders = await client.listFolders(work.id)
    const clientsContainer = workFolders.find((folder) => folder.name === '客户')!

    const nav = await renderSidebar(client)
    await expandAccount('工作邮箱')
    const workNode = accountRow(nav, '工作邮箱')

    // Per-account Archived row marks archived unread immediately when <= 50.
    fireEvent.contextMenu(within(workNode).getByRole('button', { name: '已归档' }))
    const archivedMenu = await screen.findByRole('menu', { name: '已归档 的文件夹菜单' })
    await user.click(within(archivedMenu).getByRole('menuitem', { name: '全部标为已读' }))
    await waitFor(() => expect(markScopeRead).toHaveBeenCalledWith({ kind: 'archived', accountId: work.id }))

    // Non-selectable parent container offers Mark all as read (for its subtree) without Open.
    markScopeRead.mockClear()
    fireEvent.contextMenu(within(workNode).getByRole('button', { name: '客户' }))
    const containerMenu = await screen.findByRole('menu', { name: '客户 的文件夹菜单' })
    expect(within(containerMenu).queryByRole('menuitem', { name: '打开' })).not.toBeInTheDocument()
    await user.click(within(containerMenu).getByRole('menuitem', { name: '全部标为已读' }))
    await waitFor(() => expect(markScopeRead).toHaveBeenCalledWith({ kind: 'folder', folderId: clientsContainer.id }))
  })

  it('toggles per-account new-mail notification mute from the sidebar account context menu', async () => {
    const user = userEvent.setup()
    const client = createMockClient()
    const [work] = await client.listAccounts()
    const updateSettings = vi.spyOn(client, 'updateSettings')

    const nav = await renderSidebar(client)
    fireEvent.contextMenu(nav.getByRole('button', { name: '工作邮箱' }))
    const menu = await screen.findByRole('menu', { name: '工作邮箱 的邮箱菜单' })
    await user.click(within(menu).getByRole('menuitem', { name: '静音新邮件通知' }))

    await waitFor(() => expect(updateSettings).toHaveBeenCalledWith(expect.objectContaining({
      notifications: expect.objectContaining({ mutedAccounts: [work.id] }),
    })))

    // Opening the menu again now offers Unmute.
    fireEvent.contextMenu(nav.getByRole('button', { name: '工作邮箱' }))
    const mutedMenu = await screen.findByRole('menu', { name: '工作邮箱 的邮箱菜单' })
    await user.click(within(mutedMenu).getByRole('menuitem', { name: '开启新邮件通知' }))
    await waitFor(() => expect(updateSettings).toHaveBeenLastCalledWith(expect.objectContaining({
      notifications: expect.objectContaining({ mutedAccounts: [] }),
    })))
  })
})

describe('expandable top-level views and scope subtitles', () => {
  it('expands Unread, Starred, Drafts, Outbox and Blocked by account and narrows each list to that account', async () => {
    const user = userEvent.setup()
    const work = exampleAccount({ id: 'work', displayName: '工作邮箱', emailAddress: 'work@example.com', color: '#2563eb' })
    const personal = exampleAccount({ id: 'personal', displayName: '个人邮箱', emailAddress: 'me@example.com', color: '#16a34a' })
    const makeInbox = (accountId: string, unreadCount: number): Folder => ({
      id: `inbox-${accountId}`, accountId, parentId: null, name: 'INBOX', role: 'inbox', selectable: true,
      countsKnown: true, unreadCount, totalCount: unreadCount + 2, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
    })
    const client = testClient([work, personal])
    client.listFolders.mockImplementation(async (accountId) => [makeInbox(accountId, accountId === work.id ? 4 : 2)])
    client.listSenderRules.mockResolvedValue({
      rules: [{
        address: 'spammer@example.com', name: 'Spammer', isPriority: false, isBlocked: true,
        messageCount: 1, latestReceivedAt: '2026-10-18T08:00:00.000Z', updatedAt: '2026-10-18T08:00:00.000Z',
      }],
      ownAddresses: [],
    })
    const drafts: DraftSummary[] = [
      { id: 'd-work', accountId: work.id, senderAddress: null, kind: 'new', sourceEmailId: null, to: [{ name: 'Alice', address: 'alice@example.com' }], subject: '工作草稿', preview: '', updatedAt: '2026-10-18T08:00:00.000Z', origin: 'user', revision: 1 },
      { id: 'd-personal', accountId: personal.id, senderAddress: null, kind: 'new', sourceEmailId: null, to: [{ name: 'Bob', address: 'bob@example.com' }], subject: '个人草稿', preview: '', updatedAt: '2026-10-18T08:01:00.000Z', origin: 'user', revision: 1 },
    ]
    const makeOutbox = (id: string, accountId: string, senderEmailAddress: string, recipient: string, subject: string): OutboxItem => ({
      id, draftId: `draft-${id}`, accountId, senderEmailAddress, messageId: `<${id}@example.com>`, subject,
      recipients: [recipient], recipientCount: 1, state: 'queued', notBefore: '2026-10-18T08:05:00.000Z',
      scheduledAt: null, dataStartedAt: null, attempts: 0, nextAttemptAt: '2026-10-18T08:05:00.000Z',
      firstQueuedAt: '2026-10-18T08:00:00.000Z', error: null, acceptedAt: null, serverReply: null,
      serverCopyMessageId: null, copyStatus: 'pending', copyError: null, resolution: null, supersededBy: null,
      createdAt: '2026-10-18T08:00:00.000Z', updatedAt: '2026-10-18T08:00:00.000Z',
    })
    const outbox: OutboxItem[] = [
      makeOutbox('o-work', work.id, work.emailAddress, 'Alice', '工作待发'),
      makeOutbox('o-personal', personal.id, personal.emailAddress, 'Bob', '个人待发'),
    ]
    client.listDrafts.mockResolvedValue(drafts)
    client.listOutbox.mockResolvedValue(outbox)

    render(withTitleBar(<Workbench client={client} />))
    const nav = within(await screen.findByRole('navigation', { name: '邮箱导航' }))
    await screen.findByRole('heading', { name: '收件箱' })

    // 1. Unread: expands per account with unread badges and narrows query.
    const unreadRow = topRow(nav, '未读')
    await user.click(within(unreadRow).getByRole('button', { name: '展开未读的各账号' }))
    expect(within(unreadRow).getByText('4')).toBeInTheDocument()
    expect(within(unreadRow).getByText('2')).toBeInTheDocument()
    await user.click(within(unreadRow).getByRole('button', { name: '工作邮箱' }))
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ unread: true, accountIds: [work.id] })))
    expect(within(screen.getByRole('heading', { name: '未读' }).parentElement!).getByText('工作邮箱')).toBeInTheDocument()
    await user.click(within(unreadRow).getByRole('button', { name: '未读' }))
    expect(within(screen.getByRole('heading', { name: '未读' }).parentElement!).getByText('全部账号')).toBeInTheDocument()

    // 2. Starred: expands per account and narrows query.
    const starredRow = topRow(nav, '星标')
    await user.click(within(starredRow).getByRole('button', { name: '展开星标的各账号' }))
    await user.click(within(starredRow).getByRole('button', { name: '个人邮箱' }))
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ starred: true, accountIds: [personal.id] })))
    expect(within(screen.getByRole('heading', { name: '星标' }).parentElement!).getByText('个人邮箱')).toBeInTheDocument()

    // 3. Drafts: expands per account and filters DraftList + header subtitle.
    const draftsRow = topRow(nav, '草稿')
    await user.click(within(draftsRow).getByRole('button', { name: '草稿' }))
    expect(await screen.findByText('工作草稿')).toBeInTheDocument()
    expect(screen.getByText('个人草稿')).toBeInTheDocument()
    expect(within(screen.getByRole('heading', { name: '草稿' }).parentElement!).getByText('全部账号')).toBeInTheDocument()
    await user.click(within(draftsRow).getByRole('button', { name: '展开草稿的各账号' }))
    await user.click(within(draftsRow).getByRole('button', { name: '工作邮箱' }))
    expect(screen.getByText('工作草稿')).toBeInTheDocument()
    expect(screen.queryByText('个人草稿')).not.toBeInTheDocument()
    expect(within(screen.getByRole('heading', { name: '草稿' }).parentElement!).getByText('工作邮箱')).toBeInTheDocument()

    // 4. Outbox: expands accounts with pending items and filters OutboxList + header subtitle.
    const outboxRow = topRow(nav, '发件箱')
    await user.click(within(outboxRow).getByRole('button', { name: '展开发件箱的各账号' }))
    await user.click(within(outboxRow).getByRole('button', { name: '个人邮箱' }))
    expect(await screen.findByText('个人待发')).toBeInTheDocument()
    expect(screen.queryByText('工作待发')).not.toBeInTheDocument()
    expect(within(screen.getByRole('heading', { name: '发件箱' }).parentElement!).getByText('个人邮箱')).toBeInTheDocument()

    // 5. More -> Blocked: expands per account and narrows blocked query.
    await user.click(nav.getByRole('button', { name: '更多' }))
    const blockedRow = topRow(nav, '已屏蔽')
    await user.click(within(blockedRow).getByRole('button', { name: '展开已屏蔽的各账号' }))
    await user.click(within(blockedRow).getByRole('button', { name: '工作邮箱' }))
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ blocked: 'only', accountIds: [work.id] })))
    expect(within(screen.getByRole('heading', { name: '已屏蔽' }).parentElement!).getByText('工作邮箱')).toBeInTheDocument()
  })

  it('shows 全部账号 subtitle in unified views even when only a single account is configured', async () => {
    const solo = exampleAccount({ id: 'solo', displayName: '主力邮箱', emailAddress: 'solo@example.com' })
    const client = testClient([solo])
    client.listFolders.mockResolvedValue([{
      id: 'inbox-solo', accountId: solo.id, parentId: null, name: 'INBOX', role: 'inbox', selectable: true,
      countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
    }])
    render(withTitleBar(<Workbench client={client} />))
    const heading = await screen.findByRole('heading', { name: '收件箱' })
    expect(within(heading.parentElement!.parentElement!).getByText('全部账号')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '草稿' }))
    const draftHeading = await screen.findByRole('heading', { name: '草稿' })
    expect(within(draftHeading.parentElement!).getByText('全部账号')).toBeInTheDocument()
  })

  it('resolves inherited app default proxy in sidebar sync failure tooltip', async () => {
    const solo = exampleAccount({
      id: 'solo',
      displayName: '主力邮箱',
      emailAddress: 'solo@icloud.com',
      providerId: 'icloud',
      imap: { host: 'imap.mail.me.com', port: 993, tls: 'implicit', username: 'solo@icloud.com' },
      smtp: { host: 'smtp.mail.me.com', port: 587, tls: 'startTls', username: 'solo@icloud.com' },
      route: { kind: 'inherit' },
    })
    const client = testClient([solo])
    await client.updateSettings({
      network: {
        route: {
          kind: 'custom',
          proxyKind: 'socks5',
          host: '127.0.0.1',
          port: 7897,
          username: '',
          imageProxyDns: false,
        },
      },
    })
    client.listFolders.mockResolvedValue([{
      id: 'inbox-solo', accountId: solo.id, parentId: null, name: 'INBOX', role: 'inbox', selectable: true,
      countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
    }])
    client.listSyncStates.mockResolvedValue([
      exampleSyncState({
        accountId: solo.id,
        phase: 'failed',
        failure: { code: 'tls', message: '', detail: null, willRetry: true },
        failureSince: '2020-01-01T00:00:00Z',
      }),
    ])
    render(withTitleBar(<Workbench client={client} />))
    const trigger = await screen.findByRole('button', { name: /同步失败/ })
    await userEvent.hover(trigger)
    expect(await screen.findByText(/当前通过 SOCKS5 127\.0\.0\.1:7897 连接邮件服务器 imap\.mail\.me\.com:993/)).toBeInTheDocument()
  })
})

describe('customizable sidebar layout', () => {
  it('places Compose, Now, and Inbox in the fixed header and Contacts at the bottom of the main list by default', async () => {
    const nav = await renderSidebar()
    const navEl = screen.getByRole('navigation', { name: '邮箱导航' })
    const header = navEl.querySelector('[data-sidebar="header"]') as HTMLElement
    const content = navEl.querySelector('[data-sidebar="content"]') as HTMLElement

    expect(within(header).getByRole('button', { name: '写邮件' })).toBeInTheDocument()
    expect(within(header).getByRole('button', { name: '此刻' })).toBeInTheDocument()
    expect(within(header).getByRole('button', { name: '收件箱' })).toBeInTheDocument()
    expect(within(header).queryByRole('button', { name: '联系人' })).not.toBeInTheDocument()

    expect(within(content).getByRole('button', { name: '联系人' })).toBeInTheDocument()
    const contentButtons = within(content).getAllByRole('button').map((el) => el.textContent?.trim() ?? '')
    expect(contentButtons.indexOf('联系人')).toBeGreaterThan(contentButtons.indexOf('已发送'))
    expect(contentButtons.indexOf('联系人')).toBeLessThan(contentButtons.indexOf('更多'))
    // Quick smoke assertion on nav helper.
    expect(nav.getByRole('button', { name: '收件箱' })).toBeInTheDocument()
  })

  it('applies custom header, main, more, and hidden zones and hides More when empty', async () => {
    const client = createMockClient()
    await client.updateSettings({
      layout: {
        sidebar: {
          header: ['inbox', 'junk'],
          main: ['unread', 'starred', 'sent', 'archived', 'trash'],
          more: [],
          hidden: ['now', 'contacts', 'drafts'],
        },
      },
    })
    const nav = await renderSidebar(client)
    const navEl = screen.getByRole('navigation', { name: '邮箱导航' })
    const header = navEl.querySelector('[data-sidebar="header"]') as HTMLElement

    expect(within(header).getByRole('button', { name: '收件箱' })).toBeInTheDocument()
    expect(within(header).getByRole('button', { name: '垃圾邮件' })).toBeInTheDocument()
    expect(nav.queryByRole('button', { name: '此刻' })).not.toBeInTheDocument()
    expect(nav.queryByRole('button', { name: '联系人' })).not.toBeInTheDocument()
    expect(nav.queryByRole('button', { name: '草稿' })).not.toBeInTheDocument()
    // More collapses away completely when no items remain under it.
    expect(nav.queryByRole('button', { name: '更多' })).not.toBeInTheDocument()
  })

  it('dynamically reveals More when selecting a view tucked into More via command palette', async () => {
    const client = createMockClient()
    await client.updateSettings({
      layout: {
        sidebar: {
          header: ['now', 'inbox'],
          main: ['unread', 'starred', 'sent'],
          more: ['drafts', 'contacts', 'archived', 'junk', 'trash'],
          hidden: [],
        },
      },
    })
    const nav = await renderSidebar(client)
    expect(nav.queryByRole('button', { name: '草稿' })).not.toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '搜索邮件' }))
    await userEvent.click(await screen.findByRole('option', { name: '草稿' }))
    expect(await nav.findByRole('button', { name: '草稿' })).toBeInTheDocument()
  })

  it('falls back to Inbox at startup when startupView is Now but Now is hidden', async () => {
    const client = createMockClient()
    const current = (await client.getSettings()).settings
    await client.updateSettings({
      general: { ...current.general, startupView: 'now' },
      layout: {
        sidebar: {
          header: ['inbox'],
          main: ['unread', 'starred', 'drafts', 'sent', 'contacts'],
          more: ['archived', 'junk', 'trash'],
          hidden: ['now'],
        },
      },
    })
    const nav = await renderSidebar(client)
    expect(nav.queryByRole('button', { name: '此刻' })).not.toBeInTheDocument()
    expect(screen.getByRole('heading', { name: '收件箱' })).toBeInTheDocument()
  })

  it('lets the user move items and jump to Appearance customization from the sidebar context menu', async () => {
    const client = createMockClient()
    const nav = await renderSidebar(client)

    fireEvent.contextMenu(nav.getByRole('button', { name: '草稿' }))
    const positionTrigger = await screen.findByRole('menuitem', { name: '显示位置' })
    await userEvent.hover(positionTrigger)
    await userEvent.click(await screen.findByRole('menuitem', { name: '更多' }))

    await waitFor(() => expect(nav.queryByRole('button', { name: '草稿' })).not.toBeInTheDocument())
    await userEvent.click(nav.getByRole('button', { name: '更多' }))
    expect(nav.getByRole('button', { name: '草稿' })).toBeInTheDocument()

    fireEvent.contextMenu(nav.getByRole('button', { name: '收件箱' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '自定义侧边栏…' }))
    expect(await screen.findByRole('dialog')).toBeInTheDocument()
    expect(await screen.findByText('导航项布局')).toBeInTheDocument()
  })
})
