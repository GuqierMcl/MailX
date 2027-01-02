import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { Archive03Icon, FileExportIcon, FolderDownloadIcon, Unarchive03Icon } from '@hugeicons/core-free-icons'
import { fireEvent, render, screen, waitFor, within } from '@/test/render'
import type { EmailSummary } from '@/generated/accounts'
import { installBrowserDefaultGuards } from '@/lib/browser-defaults'
import { EmailList } from './email-list'
import { emailMenuActions, type EmailMenuCallbacks } from './email-menu-actions'
import { MailForwardIcon, ReplyAllIcon, ReplyIcon } from './mail-action-icons'

function email(id: string, overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    senderGroup: null,
    id, accountId: 'work', folderId: 'inbox', subject: `主题 ${id}`,
    from: { name: 'GitHub', address: 'notifications@github.com' }, preview: '', receivedAt: '2026-10-20T00:00:00Z',
    isRead: true, isStarred: false, hasAttachment: false, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', pendingChanges: false, matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false, ...overrides,
  }
}

type ContactCallbacks =
  | 'onViewContact'
  | 'onAggregate'
  | 'onRenameAggregation'
  | 'onGroupMode'
  | 'onSubjectAction'
  | 'isAggregated'
  | 'onSetPriority'
  | 'isPriority'
  | 'onBlockSender'
  | 'onUnblockSender'
  | 'isBlocked'
  | 'isOwnSender'
  | 'categories'
  | 'getSenderCategory'
  | 'onSetSenderCategory'
  | 'onCreateCategory'
  | 'onEditCategory'
  | 'onOpenCategory'
  | 'onSwitchCategoryToSplit'
  | 'onMarkCategoryRead'
  | 'onArchiveCategory'
  | 'viewingContact'
  | 'tags'
  | 'onToggleTag'
  | 'onOpenTagPicker'
  | 'onCreateRule'
  | 'onAiCreateRule'
  | 'canAiCreateRule'

function everything(): Required<Omit<EmailMenuCallbacks, ContactCallbacks | 'onPrint' | 'isArchived'>> {
  return {
    onOpen: vi.fn(), onRespond: vi.fn(), onFlag: vi.fn(), onArchive: vi.fn(), onSnooze: vi.fn(), onUnsnooze: vi.fn(), onOpenCustomSnooze: vi.fn(), canSnooze: () => true, onSetAside: vi.fn(), onUnsetAside: vi.fn(), canSetAside: () => true, onWatchReply: vi.fn(), onUnwatchReply: vi.fn(), onOpenCustomWatchReply: vi.fn(), canWatchReply: () => false, onDelete: vi.fn(), onRemoveLocal: vi.fn(), canArchive: () => true,
    // Move items have their own test below; the rest keep their layout.
    onMove: vi.fn(), canMove: () => false, onMoveToInbox: vi.fn(), canMoveToInbox: () => false,
    onSaveToLocal: vi.fn(), canSaveToLocal: () => false,
    onExportLocal: vi.fn(), canExportLocal: () => false,
  }
}

const kinds = (groups: ReturnType<typeof emailMenuActions>) => groups.map((group) => group.map((action) => action.kind))

describe('emailMenuActions', () => {
  it('offers every action for inbox mail, in groups', () => {
    expect(kinds(emailMenuActions(email('a'), everything()))).toEqual([
      ['open'], ['reply', 'replyAll', 'forward', 'editAsNew'], ['unread', 'star'], ['archive'], ['delete'],
    ])
  })

  it('offers print in the file group when enabled', () => {
    const onPrint = vi.fn()
    const target = email('p1')
    const groups = emailMenuActions(target, { ...everything(), onPrint })
    const printAction = groups.flat().find((action) => action.kind === 'print')
    expect(printAction?.label).toBe('mail:printMessage')
    printAction?.run()
    expect(onPrint).toHaveBeenCalledWith(target)
  })

  it('uses unified curved reply/forward, archive/unarchive, and local save/export icons', () => {
    const all = emailMenuActions(email('a'), {
      ...everything(),
      canSaveToLocal: () => true,
      canExportLocal: () => true,
    }).flat()
    const iconOf = (kind: string) => all.find((action) => action.kind === kind)?.icon
    expect(iconOf('reply')).toBe(ReplyIcon)
    expect(iconOf('replyAll')).toBe(ReplyAllIcon)
    expect(iconOf('forward')).toBe(MailForwardIcon)
    expect(iconOf('archive')).toBe(Archive03Icon)
    expect(iconOf('saveToLocal')).toBe(FolderDownloadIcon)
    expect(iconOf('exportLocal')).toBe(FileExportIcon)

    const archived = emailMenuActions(email('b', { archived: true }), everything()).flat()
    expect(archived.find((action) => action.kind === 'unarchive')?.icon).toBe(Unarchive03Icon)
  })

  it('offers create mail rule in the contact group when sender is present and not localOnly', () => {
    const onCreateRule = vi.fn()
    const target = email('rule-msg')
    const groups = emailMenuActions(target, { ...everything(), onCreateRule })
    const action = groups.flat().find((item) => item.kind === 'createRule')
    expect(action).toMatchObject({ kind: 'createRule', label: 'mail:createMailRule' })
    action?.run()
    expect(onCreateRule).toHaveBeenCalledWith(target)
    expect(kinds(emailMenuActions(email('local', { localOnly: true }), { ...everything(), onCreateRule })).flat()).not.toContain('createRule')
  })

  it('offers AI rule creation right after createRule and hides it for localOnly or excluded accounts', () => {
    const onCreateRule = vi.fn()
    const onAiCreateRule = vi.fn()
    const target = email('ai-rule-msg')
    const groups = emailMenuActions(target, {
      ...everything(),
      onCreateRule,
      onAiCreateRule,
      canAiCreateRule: (item) => item.accountId !== 'excluded',
    })
    const flat = groups.flat()
    const createIdx = flat.findIndex((item) => item.kind === 'createRule')
    const aiIdx = flat.findIndex((item) => item.kind === 'aiCreateRule')
    expect(aiIdx).toBe(createIdx + 1)
    expect(flat[aiIdx]).toMatchObject({ kind: 'aiCreateRule', label: 'mail:aiCreateMailRule' })
    flat[aiIdx]?.run()
    expect(onAiCreateRule).toHaveBeenCalledWith(target)

    // Hidden for localOnly or when canAiCreateRule returns false.
    expect(kinds(emailMenuActions(email('local', { localOnly: true }), { ...everything(), onAiCreateRule })).flat()).not.toContain('aiCreateRule')
    expect(kinds(emailMenuActions(email('secret', { accountId: 'excluded' }), {
      ...everything(),
      onAiCreateRule,
      canAiCreateRule: (item) => item.accountId !== 'excluded',
    })).flat()).not.toContain('aiCreateRule')
  })

  it('offers moving next to archive, and moving back to the inbox only where it applies', () => {
    const callbacks = { ...everything(), canMove: () => true }
    expect(kinds(emailMenuActions(email('a'), callbacks))).toEqual([
      ['open'], ['reply', 'replyAll', 'forward', 'editAsNew'], ['unread', 'star'], ['archive', 'move'], ['delete'],
    ])
    const inTrash = { ...callbacks, canArchive: () => false, canMoveToInbox: () => true }
    const groups = emailMenuActions(email('a', { folderId: 'trash' }), inTrash)
    expect(kinds(groups)).toEqual([['open'], ['reply', 'replyAll', 'forward', 'editAsNew'], ['unread', 'star'], ['moveToInbox', 'move'], ['delete']])
    groups[3][0].run()
    expect(inTrash.onMoveToInbox).toHaveBeenCalledWith(expect.objectContaining({ id: 'a' }))
    // A local sent copy has no server message to move.
    expect(kinds(emailMenuActions(email('a', { localOnly: true }), callbacks)).flat()).not.toContain('move')
  })

  it('offers saving a copy to a local folder next to moving', () => {
    const callbacks = { ...everything(), canSaveToLocal: () => true }
    const groups = emailMenuActions(email('a'), callbacks)
    expect(kinds(groups)[3]).toEqual(['archive', 'saveToLocal'])
    groups[3].find((action) => action.kind === 'saveToLocal')!.run()
    expect(callbacks.onSaveToLocal).toHaveBeenCalledWith(expect.objectContaining({ id: 'a' }))
    // Mail already in the local container moves between folders instead.
    expect(kinds(emailMenuActions(email('a'), { ...callbacks, canSaveToLocal: () => false })).flat()).not.toContain('saveToLocal')
  })

  it('offers exporting a complete message as .eml', () => {
    const callbacks = { ...everything(), canExportLocal: () => true }
    const groups = emailMenuActions(email('a'), callbacks)
    expect(kinds(groups)[3]).toEqual(['archive', 'exportLocal'])
    groups[3].find((action) => action.kind === 'exportLocal')!.run()
    expect(callbacks.onExportLocal).toHaveBeenCalledWith(expect.objectContaining({ id: 'a' }))
  })

  it('follows the read, star and archive state', () => {
    const groups = emailMenuActions(email('a', { isRead: false, isStarred: true, archived: true }), everything())
    expect(kinds(groups)).toEqual([['open'], ['reply', 'replyAll', 'forward', 'editAsNew'], ['read', 'unstar'], ['unarchive'], ['delete']])
    expect(groups.at(-1)![0].destructive).toBe(true)
  })

  it('drops archive where the folder cannot archive locally', () => {
    const groups = emailMenuActions(email('a'), { ...everything(), canArchive: () => false })
    expect(kinds(groups)).toEqual([['open'], ['reply', 'replyAll', 'forward', 'editAsNew'], ['unread', 'star'], ['delete']])
  })

  it('offers only open, respond and removal for a local-only copy', () => {
    const groups = emailMenuActions(email('a', { localOnly: true }), everything())
    expect(kinds(groups)).toEqual([['open'], ['reply', 'replyAll', 'forward', 'editAsNew'], ['removeLocal']])
    expect(groups.at(-1)![0]).toMatchObject({ label: 'mail:removeLocalCopy', destructive: true })
  })

  it('hides the actions whose callbacks are missing and never leaves an empty group', () => {
    expect(kinds(emailMenuActions(email('a'), { onOpen: vi.fn() }))).toEqual([['open']])
    expect(kinds(emailMenuActions(email('a'), { onArchive: vi.fn() }))).toEqual([])
    expect(kinds(emailMenuActions(email('a', { localOnly: true }), { onDelete: vi.fn(), onFlag: vi.fn() }))).toEqual([])
  })

  it('calls each callback with the message', () => {
    const callbacks = everything()
    const target = email('a', { isRead: false })
    for (const action of emailMenuActions(target, callbacks).flat()) action.run()
    expect(callbacks.onOpen).toHaveBeenCalledWith(target)
    expect(callbacks.onRespond).toHaveBeenCalledWith(target, 'reply', undefined)
    expect(callbacks.onRespond).toHaveBeenCalledWith(target, 'replyAll', undefined)
    expect(callbacks.onRespond).toHaveBeenCalledWith(target, 'forward', undefined)
    expect(callbacks.onRespond).toHaveBeenCalledWith(target, 'editAsNew', undefined)
    expect(callbacks.onFlag).toHaveBeenCalledWith(target, 'read', true)
    expect(callbacks.onFlag).toHaveBeenCalledWith(target, 'starred', true)
    expect(callbacks.onArchive).toHaveBeenCalledWith(target, true)
    expect(callbacks.onDelete).toHaveBeenCalledWith(target)
  })
})

describe('the contact items of the menu', () => {
  const contactCallbacks = () => ({ onViewContact: vi.fn(), onAggregate: vi.fn(), isAggregated: vi.fn(() => false) })

  it('offers viewing and grouping a sender, between respond and flags', () => {
    expect(kinds(emailMenuActions(email('a'), { ...everything(), ...contactCallbacks() }))).toEqual([
      ['open'], ['reply', 'replyAll', 'forward', 'editAsNew'], ['viewContact', 'aggregate'], ['unread', 'star'], ['archive'], ['delete'],
    ])
  })

  it('offers to stop grouping once the sender has a rule', () => {
    const callbacks = { ...contactCallbacks(), isAggregated: vi.fn(() => true) }
    const target = email('a')
    const group = emailMenuActions(target, callbacks)[0]
    expect(group.map((action) => action.kind)).toEqual(['viewContact', 'unaggregate'])
    group[1].run()
    expect(callbacks.onAggregate).toHaveBeenCalledWith(target, false)
    group[0].run()
    expect(callbacks.onViewContact).toHaveBeenCalledWith(target)
  })

  it('asks to group when there is no rule', () => {
    const callbacks = contactCallbacks()
    const target = email('a')
    emailMenuActions(target, callbacks)[0][1].run()
    expect(callbacks.onAggregate).toHaveBeenCalledWith(target, true)
  })

  it('does not offer viewing the contact that is already on screen, compared without case', () => {
    const groups = emailMenuActions(email('a'), { ...contactCallbacks(), viewingContact: 'Notifications@GitHub.com' })
    expect(kinds(groups)).toEqual([['aggregate']])
  })

  it('still offers viewing the contact when the active view is narrowed to a folder group or subject', () => {
    const target = email('a')
    expect(kinds(emailMenuActions(target, {
      ...contactCallbacks(),
      viewingContact: { address: 'notifications@github.com', folderGroup: true },
    }))).toEqual([['viewContact', 'aggregate']])
    expect(kinds(emailMenuActions(target, {
      ...contactCallbacks(),
      viewingContact: { address: 'notifications@github.com', subject: 'Order shipped' },
    }))).toEqual([['viewContact', 'aggregate']])
  })

  it('only offers subject-group archive when the row can be archived locally', () => {
    const subjectRow = email('a', { senderGroup: { address: 'notifications@github.com', subject: 'Order shipped', total: 2, unread: 1 } })
    expect(kinds(emailMenuActions(subjectRow, {
      onSubjectAction: vi.fn(),
      canArchive: () => true,
    }))).toEqual([['subjectRead', 'subjectArchive']])
    expect(kinds(emailMenuActions(subjectRow, {
      onSubjectAction: vi.fn(),
      canArchive: () => false,
    }))).toEqual([['subjectRead']])
  })

  it('hides the whole group for a local-only copy and for a row without a sender address', () => {
    expect(kinds(emailMenuActions(email('a', { localOnly: true }), contactCallbacks()))).toEqual([])
    expect(kinds(emailMenuActions(email('a', { from: { name: null, address: '' } }), contactCallbacks()))).toEqual([])
  })

  it('hides the items whose callbacks are missing', () => {
    expect(kinds(emailMenuActions(email('a'), { onViewContact: vi.fn() }))).toEqual([['viewContact']])
    expect(kinds(emailMenuActions(email('a'), { onAggregate: vi.fn() }))).toEqual([['aggregate']])
  })
})

describe('the message list right-click menu', () => {
  let removeGuards: () => void
  beforeEach(() => { removeGuards = installBrowserDefaultGuards() })
  afterEach(() => removeGuards())

  function renderList(emails: EmailSummary[], options: { stale?: boolean } = {}) {
    const callbacks = { ...everything(), onSelect: vi.fn() }
    const view = (items: EmailSummary[], { stale = false } = {}) => (
      <EmailList
        title="全部收件箱" emails={items} accounts={null} loading={false}
        syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
        hasMore={false} loadingMore={false} refreshing={false} stale={stale} loadMoreError={null} error={null}
        filter="all" search="" selectedId={null} previewLines="one"
        onFilterChange={vi.fn()} onSelect={callbacks.onSelect} onLoadMore={vi.fn()}
        onFlag={callbacks.onFlag} onArchive={callbacks.onArchive} onDelete={callbacks.onDelete}
        onRemoveLocal={callbacks.onRemoveLocal} canArchive={callbacks.canArchive} onRespond={callbacks.onRespond}
      />
    )
    const { rerender } = render(view(emails, options))
    const list = screen.getByRole('list', { name: '邮件列表' })
    const rerenderList = (items: EmailSummary[], next: { stale?: boolean } = {}) => rerender(view(items, next))
    return { list, rows: within(list).getAllByRole('listitem'), callbacks, rerenderList }
  }

  /** Fires a right-click and reports whether the native page menu was still blocked. */
  function rightClick(target: Element, init: MouseEventInit = {}) {
    return !fireEvent.contextMenu(target, init)
  }

  it('opens on a row while the native page menu stays blocked', async () => {
    const { rows } = renderList([email('a')])
    expect(rightClick(rows[0])).toBe(true)
    const menu = await screen.findByRole('menu', { name: '邮件菜单' })
    expect(within(menu).getAllByRole('menuitem').map((item) => item.textContent)).toEqual([
      '打开', '回复', '全部回复', '转发', '再次编辑', '标为未读', '加星标', '归档', '删除',
    ])
  })

  it('runs each item for the right-clicked message, not another row', async () => {
    const { default: userEvent } = await import('@testing-library/user-event')
    const target = email('b', { isRead: false })
    const { rows, callbacks } = renderList([email('a'), target])
    const choose = async (name: string) => {
      rightClick(rows[1])
      await userEvent.click(await screen.findByRole('menuitem', { name }))
      await waitFor(() => expect(screen.queryByRole('menu')).not.toBeInTheDocument())
    }
    await choose('打开')
    expect(callbacks.onSelect).toHaveBeenCalledWith(target)
    await choose('回复')
    expect(callbacks.onRespond).toHaveBeenCalledWith(target, 'reply', undefined)
    await choose('全部回复')
    expect(callbacks.onRespond).toHaveBeenCalledWith(target, 'replyAll', undefined)
    await choose('转发')
    expect(callbacks.onRespond).toHaveBeenCalledWith(target, 'forward', undefined)
    await choose('再次编辑')
    expect(callbacks.onRespond).toHaveBeenCalledWith(target, 'editAsNew', undefined)
    // A Shift-click opens it the other way this once (sending.md section 17.7).
    rightClick(rows[1])
    fireEvent.click(await screen.findByRole('menuitem', { name: '回复' }), { shiftKey: true, detail: 1 })
    expect(callbacks.onRespond).toHaveBeenLastCalledWith(target, 'reply', { flip: true })
    await waitFor(() => expect(screen.queryByRole('menu')).not.toBeInTheDocument())
    await choose('标为已读')
    expect(callbacks.onFlag).toHaveBeenCalledWith(target, 'read', true)
    await choose('加星标')
    expect(callbacks.onFlag).toHaveBeenCalledWith(target, 'starred', true)
    await choose('归档')
    expect(callbacks.onArchive).toHaveBeenCalledWith(target, true)
    await choose('删除')
    expect(callbacks.onDelete).toHaveBeenCalledWith(target)
    expect(callbacks.onSelect).toHaveBeenCalledTimes(1)
  })

  it('offers removal from this device for a local-only copy', async () => {
    const { default: userEvent } = await import('@testing-library/user-event')
    const target = email('a', { localOnly: true })
    const { rows, callbacks } = renderList([target])
    rightClick(rows[0])
    const menu = await screen.findByRole('menu')
    expect(within(menu).queryByRole('menuitem', { name: '删除' })).not.toBeInTheDocument()
    expect(within(menu).queryByRole('menuitem', { name: '归档' })).not.toBeInTheDocument()
    await userEvent.click(within(menu).getByRole('menuitem', { name: '从本机移除' }))
    expect(callbacks.onRemoveLocal).toHaveBeenCalledWith(target)
  })

  it('does not open or select the message by itself', async () => {
    const { rows, callbacks } = renderList([email('a')])
    rightClick(within(rows[0]).getByText('主题 a'))
    await screen.findByRole('menu')
    expect(callbacks.onSelect).not.toHaveBeenCalled()
  })

  it('does not open on the empty part of the list', () => {
    const { list } = renderList([email('a')])
    expect(rightClick(list)).toBe(true)
    expect(screen.queryByRole('menu')).not.toBeInTheDocument()
  })

  it('targets the whole row from a quick action button', async () => {
    const { default: userEvent } = await import('@testing-library/user-event')
    const { rows, callbacks } = renderList([email('a', { isRead: false }), email('b')])
    await userEvent.hover(rows[0])
    rightClick(await within(rows[0]).findByRole('button', { name: '删除' }))
    const menu = await screen.findByRole('menu')
    expect(within(menu).getByRole('menuitem', { name: '标为已读' })).toBeInTheDocument()
    expect(rows[0]).toHaveClass('bg-foreground/5')
    expect(callbacks.onDelete).not.toHaveBeenCalled()
  })

  it('keeps the row lit while the menu is open', async () => {
    const { default: userEvent } = await import('@testing-library/user-event')
    const { rows } = renderList([email('a'), email('b')])
    rightClick(rows[0])
    await screen.findByRole('menu')
    expect(rows[0]).toHaveClass('bg-foreground/5')
    expect(rows[1]).not.toHaveClass('bg-foreground/5')
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('menu')).not.toBeInTheDocument())
    expect(rows[0]).not.toHaveClass('bg-foreground/5')
  })

  it('closes on Escape and gives focus back to the row it was opened from', async () => {
    const { default: userEvent } = await import('@testing-library/user-event')
    const { rows } = renderList([email('a')])
    const rowButton = within(rows[0]).getAllByRole('button').find((button) => !button.hasAttribute('data-row-action'))!
    rowButton.focus()
    rightClick(rowButton)
    const menu = await screen.findByRole('menu')
    await waitFor(() => expect(menu.contains(document.activeElement)).toBe(true))
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('menu')).not.toBeInTheDocument())
    expect(rowButton).toHaveFocus()
  })

  it('opens at the row when the keyboard sends a point outside it', async () => {
    const { rows } = renderList([email('a')])
    vi.spyOn(rows[0], 'getBoundingClientRect').mockReturnValue(DOMRect.fromRect({ x: 10, y: 100, width: 300, height: 80 }))
    const seen: [number, number][] = []
    const record = (event: MouseEvent) => seen.push([event.clientX, event.clientY])
    window.addEventListener('contextmenu', record, true)
    try {
      expect(rightClick(rows[0], { clientX: 0, clientY: 0 })).toBe(true)
    } finally {
      window.removeEventListener('contextmenu', record, true)
    }
    expect(await screen.findByRole('menu')).toBeInTheDocument()
    // The keyboard event, then one replayed 16px in from the row's left edge, vertically centred.
    expect(seen).toEqual([[0, 0], [26, 140]])
  })

  it('shows the contact items in a normal list but not in a Sent view', async () => {
    const { default: userEvent } = await import('@testing-library/user-event')
    const contacts = { onViewContact: vi.fn(), onAggregate: vi.fn(), isAggregated: () => false }
    const props = {
      title: '收件箱', emails: [email('a')], accounts: null, loading: false,
      syncStatus: { phase: 'idle' as const, failure: null, windowCapped: false },
      hasMore: false, loadingMore: false, refreshing: false, stale: false, loadMoreError: null, error: null,
      filter: 'all' as const, search: '', selectedId: null, previewLines: 'one' as const,
      onFilterChange: vi.fn(), onSelect: vi.fn(), onLoadMore: vi.fn(), ...contacts,
    }
    const view = render(<EmailList {...props} />)
    rightClick(within(screen.getByRole('list', { name: '邮件列表' })).getAllByRole('listitem')[0])
    const menu = await screen.findByRole('menu')
    await userEvent.click(within(menu).getByRole('menuitem', { name: '查看此联系人的邮件' }))
    expect(contacts.onViewContact).toHaveBeenCalledOnce()
    expect(contacts.onViewContact.mock.calls[0][0].id).toBe('a')
    await waitFor(() => expect(screen.queryByRole('menu')).not.toBeInTheDocument())
    view.unmount()

    render(<EmailList {...props} sentView />)
    rightClick(within(screen.getByRole('list', { name: '邮件列表' })).getAllByRole('listitem')[0])
    const sentMenu = await screen.findByRole('menu')
    expect(within(sentMenu).queryByRole('menuitem', { name: /联系人/ })).not.toBeInTheDocument()
  })

  it('stays closed while the rows belong to the previous mailbox', () => {
    const { rows } = renderList([email('a')], { stale: true })
    expect(rightClick(rows[0])).toBe(true)
    expect(screen.queryByRole('menu')).not.toBeInTheDocument()
  })

  it('keeps the previous message menu closed when a new mailbox finishes loading', async () => {
    const previous = [email('a')]
    const next = email('b', { folderId: 'other' })
    const { rows, callbacks, rerenderList } = renderList(previous)
    rightClick(rows[0])
    const menu = await screen.findByRole('menu', { name: '邮件菜单' })
    rerenderList(previous, { stale: true })
    await waitFor(() => expect(menu).not.toBeInTheDocument())

    rerenderList([next])
    expect(screen.queryByRole('menu', { name: '邮件菜单' })).not.toBeInTheDocument()
    rightClick(screen.getByText('主题 b'))
    fireEvent.click(await screen.findByRole('menuitem', { name: '打开' }))
    expect(callbacks.onSelect).toHaveBeenCalledExactlyOnceWith(next)
  })

  it('offers the Categorize-As submenu on aggregated senderGroup rows', async () => {
    const onSetSenderCategory = vi.fn()
    render(
      <EmailList
        title="通知"
        emails={[email('g1', {
          category: 'notifications',
          senderGroup: { address: 'notifications@github.com', total: 4, unread: 1 },
        })]}
        accounts={null}
        loading={false}
        syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
        hasMore={false}
        loadingMore={false}
        refreshing={false}
        stale={false}
        loadMoreError={null}
        error={null}
        filter="all"
        search=""
        selectedId={null}
        previewLines="one"
        onFilterChange={vi.fn()}
        onSelect={vi.fn()}
        onLoadMore={vi.fn()}
        onSetSenderCategory={onSetSenderCategory}
        getSenderCategory={() => ({ effective: 'notifications', override: null })}
      />,
    )
    const row = within(screen.getByRole('list', { name: '邮件列表' })).getAllByRole('listitem')[0]
    rightClick(row)
    const menu = await screen.findByRole('menu')
    expect(within(menu).getByRole('menuitem', { name: '分类为' })).toBeInTheDocument()
  })
})
