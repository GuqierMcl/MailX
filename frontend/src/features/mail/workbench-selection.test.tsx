import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import type { EmailDetail, EmailPage, EmailSummary, Folder } from '@/generated/accounts'
import { exampleAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { Toaster } from '@/components/ui/toast'
import { withTitleBar } from '@/test/title-bar'
import { Workbench } from './workbench'

const account = exampleAccount({ displayName: '工作邮箱' })
function folder(id: string, role: Folder['role']): Folder {
  return { id, accountId: account.id, parentId: null, name: id, role, selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0 }
}
const inbox = folder('inbox', 'inbox')
const trash = folder('trash', 'trash')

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

async function setup(items: EmailSummary[], folders: Folder[] = [inbox, trash]) {
  const client = testClient([account])
  client.listFolders.mockResolvedValue(folders)
  client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: folders.map((row) => exampleFolderSyncState(row.id)) })])
  client.listEmails.mockResolvedValue(page(items))
  client.getEmail.mockImplementation(async (id) => detail(items.find((item) => item.id === id)!))
  const user = userEvent.setup()
  render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
  await screen.findByRole('list', { name: '邮件列表' })
  return { client, user }
}

const rows = () => within(screen.getByRole('list', { name: '邮件列表' })).getAllByRole('listitem')
const toolbar = () => within(screen.getByRole('toolbar', { name: '所选邮件的操作' }))

describe('selecting messages in the list', () => {
  it('turns the header into the selection bar and back, with actions disabled until something is picked', async () => {
    const { user } = await setup([email('a'), email('b')])
    expect(screen.getByRole('button', { name: '筛选邮件' })).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: '选择' }))
    expect(screen.queryByRole('button', { name: '筛选邮件' })).not.toBeInTheDocument()
    expect(toolbar().getByText('点选邮件')).toBeInTheDocument()
    for (const name of ['标为已读', '加星标', '归档', '删除']) {
      expect(toolbar().getByRole('button', { name })).toBeDisabled()
    }
    // A plain click now picks instead of opening.
    await user.click(rows()[0])
    expect(toolbar().getByText('已选 1 封')).toBeInTheDocument()
    expect(within(rows()[0]).getByRole('checkbox')).toHaveAttribute('aria-checked', 'true')
    expect(rows()[0]).toHaveAttribute('data-picked')
    expect(toolbar().getByRole('button', { name: '删除' })).toBeEnabled()
    expect(screen.getByText('已选择 1 封邮件')).toBeInTheDocument()
    await user.click(toolbar().getByRole('button', { name: '完成' }))
    expect(screen.getByRole('button', { name: '筛选邮件' })).toBeInTheDocument()
    expect(screen.queryByRole('checkbox')).not.toBeInTheDocument()
  })

  it('offers the right-click menu outside selection mode only', async () => {
    const { user } = await setup([email('a'), email('b')])
    fireEvent.contextMenu(rows()[0])
    expect(await screen.findByRole('menu', { name: '邮件菜单' })).toBeInTheDocument()
    await user.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('menu')).not.toBeInTheDocument())
    await user.click(screen.getByRole('button', { name: '选择' }))
    // The selection bar holds the batch actions; a per-message menu would blur what is acted on.
    fireEvent.contextMenu(rows()[0])
    expect(screen.queryByRole('menu')).not.toBeInTheDocument()
    expect(toolbar().getByText('点选邮件')).toBeInTheDocument()
  })

  it('starts with only the clicked row on Cmd+click, leaves on Esc and shows the opened message again', async () => {
    const { user } = await setup([email('a'), email('b'), email('c')])
    await user.click(rows()[0])
    expect(await screen.findByRole('heading', { name: '邮件 a' })).toBeInTheDocument()
    await user.keyboard('{Meta>}')
    await user.click(rows()[2])
    await user.keyboard('{/Meta}')
    expect(toolbar().getByText('已选 1 封')).toBeInTheDocument()
    expect(within(rows()[0]).getByRole('checkbox')).toHaveAttribute('aria-checked', 'false')
    expect(screen.queryByRole('heading', { name: '邮件 a' })).not.toBeInTheDocument()
    // Shift picks the range from the last clicked row.
    await user.keyboard('{Shift>}')
    await user.click(rows()[0])
    await user.keyboard('{/Shift}')
    expect(toolbar().getByText('已选 3 封')).toBeInTheDocument()
    await user.keyboard('{Escape}')
    expect(screen.queryByRole('toolbar', { name: '所选邮件的操作' })).not.toBeInTheDocument()
    expect(await screen.findByRole('heading', { name: '邮件 a' })).toBeInTheDocument()
  })

  it('starts and toggles multi-select directly by clicking sender avatars, and exits when the last one is unchecked', async () => {
    const { user } = await setup([email('a'), email('b'), email('c')])
    await user.click(rows()[0])
    expect(await screen.findByRole('heading', { name: '邮件 a' })).toBeInTheDocument()

    // Clicking the sender avatar enters selection mode with that message, without opening it.
    await user.click(within(rows()[1]).getByRole('button', { name: '选择此邮件' }))
    expect(toolbar().getByText('已选 1 封')).toBeInTheDocument()
    expect(rows()[1]).toHaveAttribute('data-picked')
    expect(screen.queryByRole('heading', { name: '邮件 b' })).not.toBeInTheDocument()
    // Once in selection mode, each row exposes only a single checkbox control (no duplicate toggle button).
    expect(within(rows()[1]).getByRole('checkbox')).toHaveAttribute('aria-checked', 'true')
    expect(within(rows()[1]).queryByRole('button', { name: /选择此邮件/ })).not.toBeInTheDocument()

    // Clicking another avatar adds it to the selection.
    await user.click(rows()[2].querySelector('[data-slot="email-avatar-select"]')!)
    expect(toolbar().getByText('已选 2 封')).toBeInTheDocument()
    expect(rows()[2]).toHaveAttribute('data-picked')

    // Unchecking both avatars automatically leaves selection mode and restores the opened message.
    await user.click(rows()[1].querySelector('[data-slot="email-avatar-select"]')!)
    expect(toolbar().getByText('已选 1 封')).toBeInTheDocument()
    await user.click(rows()[2].querySelector('[data-slot="email-avatar-select"]')!)
    expect(screen.queryByRole('toolbar', { name: '所选邮件的操作' })).not.toBeInTheDocument()
    expect(await screen.findByRole('heading', { name: '邮件 a' })).toBeInTheDocument()
  })

  it('selects everything in scope through the host, including messages not loaded, and says when it stopped at 500', async () => {
    const { client, user } = await setup([email('a'), email('b')])
    client.selectEmails.mockResolvedValue({
      items: ['a', 'b', 'c'].map((id) => ({ id, accountId: account.id, folderId: inbox.id, isRead: true, isStarred: false, archived: false, localOnly: false })),
      truncated: true,
    })
    await user.click(screen.getByRole('button', { name: '选择' }))
    await user.click(toolbar().getByRole('button', { name: '全选' }))
    expect(await toolbar().findByText('已选 3 封')).toBeInTheDocument()
    expect(client.selectEmails).toHaveBeenCalledWith(expect.objectContaining({ folderRole: 'inbox', limit: null, cursor: null }))
    expect(screen.getByText('一次最多处理 500 封')).toBeInTheDocument()
    await user.click(toolbar().getByRole('button', { name: '取消全选' }))
    expect(toolbar().getByText('点选邮件')).toBeInTheDocument()
    expect(screen.queryByText('一次最多处理 500 封')).not.toBeInTheDocument()
  })

  it('limits All Unread to the matching selection and restores failed read changes', async () => {
    const items = Array.from({ length: 500 }, (_, i) => email(String(i), { isRead: false }))
    const { client, user } = await setup(items.slice(0, 2))
    client.selectEmails.mockResolvedValue({ items, truncated: true })
    client.setFlags.mockRejectedValueOnce(new Error('offline'))
    await user.click(screen.getByRole('button', { name: '未读' }))
    await user.click(screen.getByRole('button', { name: '筛选邮件' }))
    expect(screen.queryByRole('menuitemcheckbox', { name: '仅看未读' })).not.toBeInTheDocument()
    await user.keyboard('{Escape}')
    await user.click(screen.getByRole('button', { name: '搜索邮件' }))
    const input = await screen.findByRole('combobox')
    await user.type(input, 'report')
    const scope = {
      folderId: null, folderRole: null, accountIds: null, unread: true, text: 'report',
      excludeFolderRoles: ['junk', 'trash', 'drafts', 'sent'], archive: 'exclude', snooze: 'exclude', blocked: 'exclude',
      focusedInbox: false, groupSenders: false,
    }
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining(scope)))
    await user.keyboard('{Enter}')
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ ...scope, limit: 100 })))
    await user.click(screen.getByRole('button', { name: '选择' }))
    await user.click(toolbar().getByRole('button', { name: '全选' }))
    expect(await toolbar().findByText('已选 500 封')).toBeInTheDocument()
    expect(client.selectEmails).toHaveBeenCalledWith(expect.objectContaining({ ...scope, limit: null, cursor: null }))
    expect(screen.getByText('一次最多处理 500 封')).toBeInTheDocument()
    await user.click(toolbar().getByRole('button', { name: '标为已读' }))
    expect(await screen.findByText('无法更改已读状态', { selector: 'h2' })).toBeInTheDocument()
    expect(client.setFlags).toHaveBeenCalledWith(items.map(({ id }) => id), 'read', true)
    expect(client.markScopeRead).not.toHaveBeenCalled()
    expect(toolbar().getByRole('button', { name: '标为已读' })).toBeEnabled()
  })

  it('offers "mark as read" while any picked message is unread, and changes them in one call', async () => {
    const { client, user } = await setup([email('a', { isRead: false }), email('b')])
    await user.click(screen.getByRole('button', { name: '选择' }))
    await user.click(rows()[1])
    expect(toolbar().getByRole('button', { name: '标为未读' })).toBeEnabled()
    await user.click(rows()[0])
    await user.click(toolbar().getByRole('button', { name: '标为已读' }))
    await waitFor(() => expect(client.setFlags).toHaveBeenCalledWith(expect.arrayContaining(['a', 'b']), 'read', true))
    expect(await screen.findByText('已将 2 封标为已读')).toBeInTheDocument()
    // Now all are read, so the button turns the other way; the selection stays.
    expect(toolbar().getByRole('button', { name: '标为未读' })).toBeInTheDocument()
    expect(toolbar().getByText('已选 2 封')).toBeInTheDocument()
  })

  it('deletes with one toast and undo, keeping what could not be deleted selected', async () => {
    const { client, user } = await setup([email('a'), email('b'), email('c')])
    client.deleteEmails.mockResolvedValue({ batchId: 'batch-9', undoUntil: '2099-01-01T00:00:00.000Z', permanent: false, skippedIds: ['c'] })
    await user.click(screen.getByRole('button', { name: '选择' }))
    for (const row of rows()) await user.click(row)
    client.listEmails.mockResolvedValue(page([email('c')]))
    await user.click(toolbar().getByRole('button', { name: '删除' }))
    await waitFor(() => expect(client.deleteEmails).toHaveBeenCalledWith(['a', 'b', 'c'], false, true))
    expect(await screen.findByText('2 封已删除，1 封未能删除')).toBeInTheDocument()
    expect(screen.getAllByRole('button', { name: '撤销' })).toHaveLength(1)
    expect(await toolbar().findByText('已选 1 封')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: '撤销' }))
    await waitFor(() => expect(client.undoDelete).toHaveBeenCalledWith('batch-9'))
  })

  it('asks once, with a count, when some picked messages would be deleted for good', async () => {
    const { client, user } = await setup([email('a'), email('b', { folderId: trash.id }), email('c', { folderId: trash.id })])
    await user.click(screen.getByRole('button', { name: '选择' }))
    for (const row of rows()) await user.click(row)
    await user.click(toolbar().getByRole('button', { name: '删除' }))
    const dialog = within(await screen.findByRole('alertdialog'))
    expect(dialog.getByText('删除 3 封邮件？')).toBeInTheDocument()
    expect(dialog.getByText(/其中 2 封将被永久删除/)).toBeInTheDocument()
    expect(client.deleteEmails).not.toHaveBeenCalled()
    await user.click(dialog.getByRole('button', { name: '删除' }))
    await waitFor(() => expect(client.deleteEmails).toHaveBeenCalledWith(['a', 'b', 'c'], true, true))
  })

  it('never sends local copies to deleteEmails and removes them via removeLocalCopy after confirmation', async () => {
    const { client, user } = await setup([email('a'), email('local', { localOnly: true })])
    await user.click(screen.getByRole('button', { name: '选择' }))
    // Ordinary inbox view never renders a permanently disabled "Move to inbox" button.
    expect(toolbar().queryByRole('button', { name: '移回收件箱' })).not.toBeInTheDocument()
    for (const row of rows()) await user.click(row)
    await user.click(toolbar().getByRole('button', { name: '删除' }))
    const dialog = within(await screen.findByRole('alertdialog'))
    expect(dialog.getByText('删除 2 封邮件？')).toBeInTheDocument()
    expect(dialog.getByText(/其中 1 封将被永久删除/)).toBeInTheDocument()
    await user.click(dialog.getByRole('button', { name: '删除' }))
    await waitFor(() => expect(client.deleteEmails).toHaveBeenCalledWith(['a'], true, true))
    await waitFor(() => expect(client.removeLocalCopy).toHaveBeenCalledExactlyOnceWith('local'))
    expect((await screen.findAllByText('其中 1 封仅在本机的副本已永久移除，撤销仅恢复服务器邮件')).length).toBeGreaterThan(0)
  })

  it('batch-removes local-only sent copies without calling deleteEmails', async () => {
    const { client, user } = await setup([
      email('local-1', { localOnly: true }),
      email('local-2', { localOnly: true }),
    ])
    await user.click(screen.getByRole('button', { name: '选择' }))
    for (const row of rows()) await user.click(row)
    await user.click(toolbar().getByRole('button', { name: '删除' }))
    const dialog = within(await screen.findByRole('alertdialog'))
    await user.click(dialog.getByRole('button', { name: '永久删除' }))
    await waitFor(() => expect(client.removeLocalCopy).toHaveBeenCalledTimes(2))
    expect(client.deleteEmails).not.toHaveBeenCalled()
    expect(await screen.findByText('已从本机移除 2 封邮件')).toBeInTheDocument()
  })

  it('cannot archive outside the inbox and says why', async () => {
    const sent = folder('sent', 'sent')
    const { client, user } = await setup([email('a', { folderId: sent.id })], [inbox, sent, trash])
    client.listEmails.mockResolvedValue(page([email('a', { folderId: sent.id })]))
    await user.click(screen.getByRole('button', { name: '选择' }))
    await user.click(rows()[0])
    expect(toolbar().getByRole('button', { name: '归档' })).toBeDisabled()
    expect(toolbar().getByText('已选 1 封')).toBeInTheDocument()
  })

  it('archives the picked inbox messages in one partial call with undo', async () => {
    const { client, user } = await setup([email('a'), email('b')])
    client.archiveEmails.mockResolvedValue({ processedCount: 2, changedCount: 2, undoToken: 'archive-9', skippedIds: [] })
    await user.click(screen.getByRole('button', { name: '选择' }))
    for (const row of rows()) await user.click(row)
    await user.click(toolbar().getByRole('button', { name: '归档' }))
    await waitFor(() => expect(client.archiveEmails).toHaveBeenCalledWith(['a', 'b'], true))
    expect(await screen.findByText('已归档 2 封')).toBeInTheDocument()
    await act(async () => { await user.click(screen.getByRole('button', { name: '撤销' })) })
    await waitFor(() => expect(client.undoArchive).toHaveBeenCalledWith('archive-9'))
  })

  async function selectAllFromMenu(shortcut: string) {
    const items = [email('a'), email('b')]
    const { client, user } = await setup(items)
    client.selectEmails.mockResolvedValue({ items, truncated: false })

    fireEvent.contextMenu(rows()[0])
    const menu = await screen.findByRole('menu', { name: '邮件菜单' })
    await waitFor(() => expect(menu.contains(document.activeElement)).toBe(true))
    await user.keyboard(shortcut)
    expect(await toolbar().findByText('已选 2 封')).toBeInTheDocument()
    await waitFor(() => expect(menu).not.toBeInTheDocument())
    return { client, user }
  }

  it('keeps the message menu closed after Cmd+A followed by Done', async () => {
    const { user } = await selectAllFromMenu('{Meta>}a{/Meta}')
    await user.click(toolbar().getByRole('button', { name: '完成' }))
    expect(screen.queryByRole('toolbar', { name: '所选邮件的操作' })).not.toBeInTheDocument()
    expect(screen.queryByRole('menu', { name: '邮件菜单' })).not.toBeInTheDocument()
  })

  it('enters selection mode and selects all messages on Ctrl+A directly or while the list right-click menu is open', async () => {
    const { client, user } = await selectAllFromMenu('{Control>}a{/Control}')
    await user.keyboard('{Escape}')
    expect(screen.queryByRole('toolbar', { name: '所选邮件的操作' })).not.toBeInTheDocument()
    expect(screen.queryByRole('menu', { name: '邮件菜单' })).not.toBeInTheDocument()

    await user.keyboard('{Control>}a{/Control}')
    expect(await toolbar().findByText('已选 2 封')).toBeInTheDocument()
    await user.keyboard('{Escape}')
    expect(screen.queryByRole('toolbar', { name: '所选邮件的操作' })).not.toBeInTheDocument()
    expect(screen.queryByRole('menu', { name: '邮件菜单' })).not.toBeInTheDocument()

    // Ctrl+A inside a text input never steals list selection.
    client.selectEmails.mockClear()
    const input = document.createElement('input')
    document.body.appendChild(input)
    try {
      input.focus()
      expect(input).toHaveFocus()
      await user.keyboard('{Control>}a{/Control}')
      expect(input).toHaveFocus()
      expect(client.selectEmails).not.toHaveBeenCalled()
      expect(screen.queryByRole('toolbar', { name: '所选邮件的操作' })).not.toBeInTheDocument()
    } finally {
      input.remove()
    }
  })

  it('selects unread messages in one click, deselects individual items by avatar, and marks read or deletes', async () => {
    const { client, user } = await setup([
      email('u1', { isRead: false }),
      email('r1', { isRead: true }),
      email('u2', { isRead: false }),
    ])
    client.selectEmails.mockResolvedValue({
      items: ['u1', 'u2'].map((id) => ({ id, accountId: account.id, folderId: inbox.id, isRead: false, isStarred: false, archived: false, localOnly: false })),
      truncated: false,
    })

    await user.click(screen.getByRole('button', { name: '选择' }))
    await user.click(toolbar().getByRole('button', { name: '选未读' }))
    expect(await toolbar().findByText('已选 2 封')).toBeInTheDocument()
    expect(client.selectEmails).toHaveBeenCalledWith(expect.objectContaining({
      folderRole: 'inbox',
      unread: true,
      selectUnreadOnly: true,
      keepIds: [],
      limit: null,
      cursor: null,
    }))
    expect(toolbar().getByRole('button', { name: '选未读' })).toHaveAttribute('aria-pressed', 'true')
    expect(toolbar().getByRole('button', { name: '全选' })).toBeInTheDocument()

    // Hover/picked avatar advertises deselecting and toggles off the single row on click.
    const firstAvatar = rows()[0].querySelector('[data-slot="email-avatar-select"]')!
    expect(firstAvatar).toHaveAttribute('title', '取消选择此邮件')
    await user.click(firstAvatar)
    expect(toolbar().getByText('已选 1 封')).toBeInTheDocument()
    expect(toolbar().getByRole('button', { name: '选未读' })).toHaveAttribute('aria-pressed', 'false')

    // Mark remaining selected unread message as read in one click.
    await user.click(toolbar().getByRole('button', { name: '标为已读' }))
    await waitFor(() => expect(client.setFlags).toHaveBeenCalledWith(['u2'], 'read', true))
    expect(await screen.findByText('已将 1 封标为已读')).toBeInTheDocument()

    // Remaining item stays selected and can be deleted right away.
    await user.click(toolbar().getByRole('button', { name: '删除' }))
    await waitFor(() => expect(client.deleteEmails).toHaveBeenCalledWith(['u2'], false, true))
  })

  it('notifies without clearing existing selection when no unread messages match Select unread', async () => {
    const { client, user } = await setup([email('a', { isRead: true }), email('b', { isRead: true })])
    client.selectEmails.mockResolvedValue({ items: [], truncated: false })

    await user.click(screen.getByRole('button', { name: '选择' }))
    await user.click(rows()[0])
    expect(toolbar().getByText('已选 1 封')).toBeInTheDocument()

    await user.click(toolbar().getByRole('button', { name: '选未读' }))
    expect(await screen.findByText('当前列表没有未读邮件')).toBeInTheDocument()
    expect(toolbar().getByText('已选 1 封')).toBeInTheDocument()
    expect(within(rows()[0]).getByRole('checkbox')).toHaveAttribute('aria-checked', 'true')
  })

  it('hides Select unread when the view already filters to unread messages', async () => {
    const { user } = await setup([email('u1', { isRead: false })])
    // Unread filter
    await user.click(screen.getByRole('button', { name: '筛选邮件' }))
    await user.click(await screen.findByRole('menuitemcheckbox', { name: '仅看未读' }))
    await user.click(screen.getByRole('button', { name: '选择' }))
    expect(toolbar().queryByRole('button', { name: '选未读' })).not.toBeInTheDocument()
    await user.click(toolbar().getByRole('button', { name: '完成' }))

    // All Unread sidebar view
    await user.click(screen.getByRole('button', { name: '未读' }))
    await user.click(screen.getByRole('button', { name: '选择' }))
    expect(toolbar().queryByRole('button', { name: '选未读' })).not.toBeInTheDocument()
  })

  it('keeps Mark as read and Delete visible at tight widths while folding Select unread and secondary actions into More', async () => {
    const observers: { instance: FakeResizeObserver; cb: ResizeObserverCallback; target: Element }[] = []
    class FakeResizeObserver {
      private cb: ResizeObserverCallback
      constructor(cb: ResizeObserverCallback) { this.cb = cb }
      observe(target: Element) { observers.push({ instance: this, cb: this.cb, target }) }
      unobserve(target: Element) {
        for (let i = observers.length - 1; i >= 0; i--) {
          if (observers[i].instance === this && observers[i].target === target) observers.splice(i, 1)
        }
      }
      disconnect() {
        for (let i = observers.length - 1; i >= 0; i--) {
          if (observers[i].instance === this) observers.splice(i, 1)
        }
      }
    }
    const originalRO = globalThis.ResizeObserver
    globalThis.ResizeObserver = FakeResizeObserver as unknown as typeof ResizeObserver
    const emitToolbarWidth = (width: number) => {
      const bar = screen.getByRole('toolbar', { name: '所选邮件的操作' })
      let matched = 0
      act(() => {
        for (const { cb, target } of observers) {
          if (target !== bar) continue
          matched += 1
          cb([{
            target,
            contentRect: { width },
            borderBoxSize: [{ inlineSize: width, blockSize: 48 }],
            contentBoxSize: [{ inlineSize: width, blockSize: 48 }],
          } as unknown as ResizeObserverEntry], {} as ResizeObserver)
        }
      })
      expect(matched).toBeGreaterThan(0)
    }

    try {
      const { client, user } = await setup([email('u1', { isRead: false }), email('r1', { isRead: true })])
      client.selectEmails.mockResolvedValue({
        items: [{ id: 'u1', accountId: account.id, folderId: inbox.id, isRead: false, isStarred: false, archived: false, localOnly: false }],
        truncated: false,
      })

      await user.click(screen.getByRole('button', { name: '选择' }))
      emitToolbarWidth(400)
      expect(toolbar().getByRole('button', { name: '归档' })).toBeInTheDocument()
      expect(toolbar().queryByRole('button', { name: '选未读' })).not.toBeInTheDocument()
      expect(toolbar().queryByRole('button', { name: '加星标' })).not.toBeInTheDocument()

      emitToolbarWidth(320)

      expect(toolbar().getByRole('button', { name: '标为已读' })).toBeInTheDocument()
      expect(toolbar().getByRole('button', { name: '删除' })).toBeInTheDocument()
      expect(toolbar().queryByRole('button', { name: '选未读' })).not.toBeInTheDocument()
      expect(toolbar().queryByRole('button', { name: '加星标' })).not.toBeInTheDocument()
      expect(toolbar().queryByRole('button', { name: '归档' })).not.toBeInTheDocument()

      // jsdom has no layout, so pointerdown at (0, 0) is claimed by the panel resize handle;
      // fireEvent.click opens Base UI menus just as in mail-rail.test.tsx.
      fireEvent.click(toolbar().getByRole('button', { name: '更多操作' }))
      const menu = await screen.findByRole('menu')
      expect(within(menu).getByRole('menuitem', { name: '加星标' })).toBeInTheDocument()
      expect(within(menu).getByRole('menuitem', { name: '归档' })).toBeInTheDocument()
      await user.click(within(menu).getByRole('menuitem', { name: '选未读' }))
      expect(await toolbar().findByText('已选 1 封')).toBeInTheDocument()
    } finally {
      globalThis.ResizeObserver = originalRO
    }
  })

  it('restores Junk and cross-account Trash messages to their own account inboxes with combined undo', async () => {
    const acc1 = exampleAccount({ id: 'acc-1', displayName: '工作', emailAddress: 'work@example.com' })
    const acc2 = exampleAccount({ id: 'acc-2', displayName: '个人', emailAddress: 'me@example.com' })
    const f1Inbox: Folder = { ...folder('i1', 'inbox'), accountId: acc1.id }
    const f1Junk: Folder = { ...folder('j1', 'junk'), accountId: acc1.id }
    const f2Inbox: Folder = { ...folder('i2', 'inbox'), accountId: acc2.id }
    const f2Trash: Folder = { ...folder('t2', 'trash'), accountId: acc2.id }
    const client = testClient([acc1, acc2])
    client.listFolders.mockResolvedValue([f1Inbox, f1Junk, f2Inbox, f2Trash])
    client.listSyncStates.mockResolvedValue([])
    const items = [
      email('m1', { accountId: acc1.id, folderId: f1Junk.id }),
      email('m2', { accountId: acc2.id, folderId: f2Trash.id }),
    ]
    client.listEmails.mockResolvedValue(page(items))
    client.moveEmails
      .mockResolvedValueOnce({ batchId: 'b1', undoUntil: '2099-01-01T00:00:00Z', undoable: true, serverCopiesGone: 0, skippedIds: [] })
      .mockResolvedValueOnce({ batchId: 'b2', undoUntil: '2099-01-01T00:00:00Z', undoable: true, serverCopiesGone: 0, skippedIds: [] })
    const user = userEvent.setup()
    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    await screen.findByRole('list', { name: '邮件列表' })

    await user.click(screen.getByRole('button', { name: '选择' }))
    for (const row of rows()) await user.click(row)
    await user.click(toolbar().getByRole('button', { name: '移回收件箱' }))

    await waitFor(() => expect(client.moveEmails).toHaveBeenCalledTimes(2))
    expect(client.moveEmails).toHaveBeenNthCalledWith(1, ['m1'], f1Inbox.id, true)
    expect(client.moveEmails).toHaveBeenNthCalledWith(2, ['m2'], f2Inbox.id, true)
    expect(await screen.findByText('已移回收件箱')).toBeInTheDocument()
    await act(async () => { await user.click(screen.getByRole('button', { name: '撤销' })) })
    await waitFor(() => expect(client.undoMove).toHaveBeenCalledTimes(2))
    expect(client.undoMove).toHaveBeenCalledWith('b1')
    expect(client.undoMove).toHaveBeenCalledWith('b2')
  })

  it('hides archive/snooze and batch-unblocks distinct senders in the Blocked view', async () => {
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox, trash])
    client.listSyncStates.mockResolvedValue([])
    client.listSenderRules.mockResolvedValue({
      ownAddresses: [account.emailAddress],
      rules: [
        { address: 'spam1@example.com', name: null, messageCount: 2, latestReceivedAt: '2026-10-18T08:00:00Z', isPriority: false, isBlocked: true, showInMainList: false, detectedCategory: 'personal', updatedAt: '2026-10-18T08:00:00Z' },
        { address: 'spam2@example.com', name: null, messageCount: 1, latestReceivedAt: '2026-10-18T08:00:00Z', isPriority: false, isBlocked: true, showInMainList: false, detectedCategory: 'personal', updatedAt: '2026-10-18T08:00:00Z' },
      ],
    })
    const blockedItems = [
      email('b1', { from: { name: 'Spam 1', address: 'spam1@example.com' }, isBlocked: true }),
      email('b2', { from: { name: 'Spam 1', address: 'spam1@example.com' }, isBlocked: true }),
      email('b3', { from: { name: 'Spam 2', address: 'spam2@example.com' }, isBlocked: true }),
    ]
    client.listEmails.mockImplementation(async (q) => page(q.blocked === 'only' ? blockedItems : []))
    const user = userEvent.setup()
    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)

    // Open "更多" then "已屏蔽" in sidebar.
    await user.click(await screen.findByRole('button', { name: '更多' }))
    await user.click(await screen.findByRole('button', { name: /已屏蔽/ }))
    await screen.findByText('邮件 b1')

    await user.click(screen.getByRole('button', { name: '选择' }))
    expect(toolbar().queryByRole('button', { name: '归档' })).not.toBeInTheDocument()
    expect(toolbar().queryByRole('button', { name: '延后' })).not.toBeInTheDocument()
    for (const row of rows()) await user.click(row)
    await user.click(toolbar().getByRole('button', { name: '取消屏蔽发件人' }))

    await waitFor(() => expect(client.setSenderRule).toHaveBeenCalledTimes(2))
    expect(client.setSenderRule).toHaveBeenCalledWith('spam1@example.com', false, false)
    expect(client.setSenderRule).toHaveBeenCalledWith('spam2@example.com', false, false)
    expect(await screen.findByText('已取消屏蔽 2 位发件人')).toBeInTheDocument()
  })

  it('offers one-click removal from the active tag in a Tag view', async () => {
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox, trash])
    client.listSyncStates.mockResolvedValue([])
    client.listMailTags.mockResolvedValue([
      { id: 'tag-1', name: '待处理', color: '#2563eb', sortOrder: 0, totalCount: 2, unreadCount: 0, createdAt: '2026-10-18T08:00:00Z', updatedAt: '2026-10-18T08:00:00Z' },
    ])
    const tagged = [
      email('t1', { tagIds: ['tag-1'] }),
      email('t2', { tagIds: ['tag-1'] }),
    ]
    client.listEmails.mockImplementation(async (q) => page(q.tagId === 'tag-1' ? tagged : []))
    const user = userEvent.setup()
    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)

    await user.click(await screen.findByRole('button', { name: /待处理/ }))
    await screen.findByText('邮件 t1')
    await user.click(screen.getByRole('button', { name: '选择' }))
    for (const row of rows()) await user.click(row)
    await user.click(toolbar().getByRole('button', { name: '从标签「待处理」移除' }))

    await waitFor(() => expect(client.setEmailTags).toHaveBeenCalledWith({
      emailIds: ['t1', 't2'],
      addTagIds: [],
      removeTagIds: ['tag-1'],
    }, true))
  })
})
