import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { exampleAccount, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import type { Account, Folder, FolderOfflineStatus, SidebarFolderStyle } from '@/generated/accounts'
import { TooltipProvider } from '@/components/ui/tooltip'
import { MailRail } from './mail-rail'
import { MailSidebar } from './mail-sidebar'
import type { Mailbox } from './mailbox'

const remote: Account = { ...exampleAccount(), id: 'work', displayName: 'Work' }
const local: Account = {
  id: 'local', revision: 1, displayName: 'Local Folders', color: null, senderName: null, useProviderIcon: false,
  syncWindow: null, syncInterval: null, offlineWindow: null, emailAddress: '', providerId: null, mailboxSourceId: 'local',
  authentication: { kind: 'local' }, route: { kind: 'inherit' }, routeRevision: 1, defaultRouteRevision: null,
  connectionStatus: 'unverified', createdAt: '2026-10-16T00:00:00Z', updatedAt: '2026-10-16T00:00:00Z', backend: 'local',
}

const folder = (id: string, parentId: string | null = null, overrides: Partial<Folder> = {}): Folder => ({
  id, accountId: 'work', parentId, name: id, role: 'other', origin: 'remote', selectable: true, countsKnown: true,
  unreadCount: 0, totalCount: 0, archivedCount: 0, archivedUnreadCount: 0, ...overrides,
})

/** L1 / L2 / L3 / L4 / L5, one inside the other. */
const nested = () => ['L1', 'L2', 'L3', 'L4', 'L5'].map((id, index) => folder(id, index ? `L${index}` : null))
const STYLES: SidebarFolderStyle[] = ['standard', 'compact']

function sidebar(folders: Folder[], style?: SidebarFolderStyle, options: { mailbox?: Mailbox; accounts?: Account[]; syncStates?: React.ComponentProps<typeof MailSidebar>['syncStates']; offlineStatuses?: Record<string, FolderOfflineStatus> } = {}) {
  const onSelect = vi.fn()
  const accounts = options.accounts ?? [remote]
  const node = (sidebarFolderStyle?: SidebarFolderStyle, mailbox: Mailbox = options.mailbox ?? { kind: 'unified', role: 'inbox' }) => (
    <TooltipProvider>
      <MailSidebar
        accounts={accounts} folders={folders} loading={false} syncStates={options.syncStates ?? {}}
        mailbox={mailbox} offlineStatuses={options.offlineStatuses}
        onSelect={onSelect} onOpenAccounts={vi.fn()} onOpenSettings={vi.fn()} onCompose={vi.fn()}
        draftCount={0} outboxCount={0} onRefresh={vi.fn().mockResolvedValue(undefined)}
        client={testClient(accounts)} sidebarFolderStyle={sidebarFolderStyle}
      />
    </TooltipProvider>
  )
  const view = render(node(style))
  return {
    onSelect,
    setStyle: (next: SidebarFolderStyle) => view.rerender(node(next)),
    setMailbox: (next: Mailbox) => view.rerender(node(style, next)),
  }
}

const openAccount = (name = 'Work') => userEvent.click(screen.getByRole('button', { name }))
const row = (name: string) => screen.getByRole('button', { name })
const item = (name: string) => row(name).closest('li') as HTMLElement
const arrow = (name: string) => item(name).querySelector<HTMLElement>(':scope > [data-sidebar="menu-action"]')
const badge = (name: string) => item(name).querySelector<HTMLElement>(':scope > [data-sidebar="menu-badge"]')
const list = (name: string) => item(name).parentElement as HTMLElement

describe('folder tree layout', () => {
  it.each(STYLES)('keeps every level of a deep %s tree flush with the right edge', async (style) => {
    sidebar(nested(), style)
    await openAccount()
    for (const name of ['L1', 'L2', 'L3', 'L4', 'L5']) {
      expect(list(name)).toHaveAttribute('data-sidebar', 'menu-sub')
      expect(list(name)).toHaveClass('mr-0', 'pr-0', 'translate-x-0')
      expect(list(name)).not.toHaveClass('translate-x-px')
    }
    // The folding animation needs panel > list > item, never a flat list.
    expect(list('L5').parentElement).toHaveAttribute('data-slot', 'collapsible-content')
    expect(item('L4')).toContainElement(list('L5'))
  })

  it('indents standard lists with a guide line and leaves rows unpadded', async () => {
    sidebar(nested())
    await openAccount()
    expect(list('L3')).toHaveClass('border-l')
    expect(list('L3')).not.toHaveClass('border-l-0')
    expect(row('L3').style.paddingLeft).toBe('')
    // Deep levels step in less, so five of them fit the narrowest sidebar.
    expect(list('L2')).toHaveClass('ml-2', 'pl-1', 'border-l')
    for (const name of ['L3', 'L4', 'L5']) expect(list(name)).toHaveClass('ml-1.5', 'pl-0.5', 'border-l')
    expect(arrow('L3')).toHaveClass('right-1')
    expect(arrow('L3')?.style.left).toBe('')
  })

  it('indents compact rows inside their full-width fill and puts the arrow before the icon', async () => {
    sidebar([...nested(), folder('Leaf', 'L1')], 'compact')
    await openAccount()
    expect(list('L3')).toHaveClass('ml-0', 'pl-0', 'border-l-0')
    const padding = (name: string) => Number.parseFloat(row(name).style.paddingLeft)
    expect(padding('L2') - padding('L1')).toBe(0.75)
    expect(padding('L5') - padding('L1')).toBe(3)
    // A row without an arrow keeps the same space for one.
    expect(arrow('Leaf')).toBeNull()
    expect(padding('Leaf')).toBe(padding('L2'))
    expect(arrow('L2')).toHaveClass('right-auto')
    // 20px of arrow end before the icon starts.
    expect(Number.parseFloat(arrow('L2')!.style.left) + 1.25).toBeLessThanOrEqual(padding('L2'))
  })

  it.each(STYLES)('keeps the %s arrow a sibling of the row and the icon next to its label', async (style) => {
    const { onSelect } = sidebar(nested(), style)
    await openAccount()
    expect(row('L1').querySelector('button')).toBeNull()
    expect(row('L1').querySelector('[data-nav-icon] + span')).toHaveTextContent('L1')
    expect(row('L1').compareDocumentPosition(arrow('L1')!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    await userEvent.click(arrow('L1')!)
    expect(arrow('L1')).toHaveAttribute('aria-expanded', 'false')
    expect(onSelect).not.toHaveBeenCalled()
    await userEvent.click(row('L1'))
    expect(onSelect).toHaveBeenCalledWith({ kind: 'folder', folder: expect.objectContaining({ id: 'L1' }) })
  })

  it.each(STYLES)('marks the selected folder in a %s tree', async (style) => {
    const folders = nested()
    sidebar(folders, style, { mailbox: { kind: 'folder', folder: folders[2] } })
    if (!screen.queryByRole('button', { name: 'L3' })) await openAccount()
    expect(row('L3')).toHaveAttribute('data-active')
    expect(row('L3')).toHaveAttribute('data-nav-target')
    expect(row('L2')).not.toHaveAttribute('data-active')
  })

  it('switches style in place', async () => {
    const view = sidebar(nested())
    await openAccount()
    view.setStyle('compact')
    expect(list('L2')).toHaveClass('border-l-0')
    view.setStyle('standard')
    expect(list('L2')).not.toHaveClass('border-l-0')
    expect(row('L2').style.paddingLeft).toBe('')
  })

  it('applies to local folders and hidden folders', async () => {
    sidebar([
      folder('Docs', null, { accountId: 'local', origin: 'local' }),
      folder('Shown'), folder('Secret', null, { hidden: true }),
    ], 'compact', { accounts: [remote, local] })
    await openAccount('本地文件夹')
    expect(list('Docs')).toHaveClass('mr-0', 'border-l-0')
    await openAccount()
    await userEvent.click(screen.getByRole('button', { name: /隐藏的文件夹|已隐藏/ }))
    expect(list('Secret')).toHaveAttribute('data-slot', 'hidden-folders-list')
    expect(list('Secret')).toHaveClass('mr-0', 'pr-0', 'border-l-0')
    expect(row('Secret').style.paddingLeft).toBe('2.625rem')
  })
})

describe('room at the end of a folder row', () => {
  const folders = [
    folder('Plain'),
    folder('Unread', null, { unreadCount: 3 }),
    folder('Unknown', null, { countsKnown: false }),
    folder('Spam', null, { role: 'junk', unreadCount: 2 }),
    folder('Parent'), folder('Child', 'Parent'),
    folder('Busy', null, { unreadCount: 5 }), folder('Quiet', 'Busy'),
    folder('Group', null, { selectable: false }), folder('Inner', 'Group', { unreadCount: 4 }),
  ]
  const spam = '垃圾邮件'
  const failedSync = exampleSyncState({
    accountId: 'work', phase: 'failed',
    failure: { code: 'authentication', message: '登录失败', detail: null, willRetry: false },
  })

  it.each([
    ['standard', { plain: '0.5rem', badge: 'max(2rem, 1ch + 1rem)', arrow: '2rem', both: 'max(3.5rem, 1ch + 2.5rem)' }],
    ['compact', { plain: '0.5rem', badge: 'max(2rem, 1ch + 1rem)', arrow: '0.5rem', both: 'max(2rem, 1ch + 1rem)' }],
  ] as const)('matches what a %s row draws', async (style, room) => {
    // A failed account shows its own action, which must not pad the folders below it.
    sidebar(folders, style, { syncStates: { work: failedSync } })
    await openAccount()
    expect(screen.getByRole('button', { name: /^同步失败：/ })).toHaveAttribute('data-sidebar', 'menu-action')
    const scope = within(item('Plain').parentElement as HTMLElement)
    expect(row('Plain').style.paddingRight).toBe(room.plain)
    expect(row('Unread').style.paddingRight).toBe(room.badge)
    expect(badge('Unread')).toHaveTextContent('3')
    expect(row('Unknown').style.paddingRight).toBe(room.badge)
    expect(badge('Unknown')).toHaveTextContent('—')
    const junk = scope.getByRole('button', { name: spam })
    expect(junk.style.paddingRight).toBe(room.badge)
    expect(junk.parentElement?.querySelector('[data-sidebar="menu-badge"]')).toHaveAttribute('aria-label', '有未读邮件')
    expect(row('Parent').style.paddingRight).toBe(room.arrow)
    expect(row('Busy').style.paddingRight).toBe(room.both)

    // An open container has no count of its own; folded, it carries its children's.
    expect(row('Group').style.paddingRight).toBe(room.arrow)
    expect(badge('Group')).toBeNull()
    await userEvent.click(row('Group'))
    expect(arrow('Group')).toHaveAttribute('aria-expanded', 'false')
    expect(row('Group').style.paddingRight).toBe(room.both)
    expect(badge('Group')).toHaveTextContent('4')
    expect(badge('Group')!.classList.contains('right-7')).toBe(style === 'standard')
  })

  it.each(STYLES.flatMap((style) => [999, 1000, 10000, 100000].map((count) => [style, count] as const)))('widens a %s row for %i unread', async (style, count) => {
    sidebar([
      folder('INBOX', null, { role: 'inbox', archivedUnreadCount: count, snoozedCount: count, setAsideCount: count }),
      folder('Leaf', null, { unreadCount: count }),
      folder('Open', null, { unreadCount: count }), folder('Below', 'Open'),
      folder('Group', null, { selectable: false }), folder('A', 'Group', { unreadCount: count - 1 }), folder('B', 'Group', { unreadCount: 1 }),
    ], style)
    await openAccount()
    const digits = String(count).length
    const badgeOnly = `max(2rem, ${digits}ch + 1rem)`
    const both = style === 'standard' ? `max(3.5rem, ${digits}ch + 2.5rem)` : badgeOnly
    expect(row('Leaf').style.paddingRight).toBe(badgeOnly)
    expect(row('Open').style.paddingRight).toBe(both)
    // Folded, the container shows the sum of its children and makes room for that.
    await userEvent.click(row('Group'))
    expect(badge('Group')).toHaveTextContent(String(count))
    expect(row('Group').style.paddingRight).toBe(both)
    const tree = within(list('Leaf'))
    expect(tree.getByRole('button', { name: '已归档' }).style.paddingRight).toBe(badgeOnly)
    expect(tree.getByRole('button', { name: '提醒与跟进' }).style.paddingRight).toBe(badgeOnly)
    const setAside = tree.getByRole('button', { name: '暂放' })
    expect(setAside.style.paddingRight).toBe(badgeOnly)
    expect(setAside.style.paddingLeft).toBe(style === 'compact' ? '1.875rem' : '')
  })

  it('no longer pads a row for an action elsewhere in its item', async () => {
    sidebar([folder('INBOX', null, { role: 'inbox' }), ...nested()])
    await openAccount()
    const archived = within(list('L1')).getByRole('button', { name: '已归档' })
    expect(archived.className).not.toContain('group-has-data-[sidebar=menu-action]')
    expect(archived.style.paddingRight).toBe('0.5rem')
  })
})

describe('full folder path', () => {
  it.each(STYLES)('names the whole path on every %s row, before its state', async (style) => {
    sidebar([...nested(), folder('Paused', 'L2', { syncPaused: true })], style)
    await openAccount()
    expect(row('L1')).toHaveAttribute('title', 'L1')
    expect(row('L5')).toHaveAttribute('title', 'L1 / L2 / L3 / L4 / L5')
    expect(screen.getByText('Paused').closest('button')).toHaveAttribute('title', 'L1 / L2 / Paused · 已暂停后台同步，点开时按需同步')
  })

  it.each(STYLES)('adds the offline state to a %s row, except for the global window', async (style) => {
    const offline = (folderId: string, overrides: Partial<FolderOfflineStatus>): FolderOfflineStatus => ({
      folderId, accountId: 'work', keepOffline: true, phase: 'downloading', done: 5, total: 10, failed: 0, bytes: 0, estimatedBytes: 0, ...overrides,
    })
    sidebar([folder('Top'), ...['Loading', 'Failed', 'Both', 'Window'].map((id) => folder(id, 'Top', { syncPaused: id === 'Both' }))], style, {
      offlineStatuses: {
        Loading: offline('Loading', {}),
        Failed: offline('Failed', { phase: 'complete', done: 8, failed: 2, failureReasons: [{ code: 'corrupt', count: 2 }] }),
        Both: offline('Both', { phase: 'paused', pauseReason: 'network' }),
        Window: offline('Window', { windowOnly: true, failed: 1 }),
      },
    })
    await openAccount()
    const title = (name: string) => screen.getByText(name).closest('button')?.title
    expect(title('Loading')).toBe('Top / Loading · 下载中 50%')
    expect(title('Failed')).toBe('Top / Failed · 已离线 8 / 10 封 · 2 封失败：内容损坏 2 封')
    expect(title('Both')).toBe('Top / Both · 已暂停后台同步，点开时按需同步 · 已暂停：网络不可用，稍后会自动重试')
    expect(title('Window')).toBe('Top / Window')
    expect(row('Window')).toHaveTextContent(/^Window$/)
  })

  const openRailMenu = (folders: Folder[]) => {
    const onSelect = vi.fn()
    render(
      <TooltipProvider>
        <MailRail
          accounts={[remote]} folders={folders} syncStates={{}} mailbox={{ kind: 'unified', role: 'inbox' }}
          onSelect={onSelect} onOpenAccounts={vi.fn()} onOpenSettings={vi.fn()} onCompose={vi.fn()}
          draftCount={0} outboxCount={0} onRefresh={vi.fn().mockResolvedValue(undefined)}
        />
      </TooltipProvider>,
    )
    fireEvent.click(screen.getByRole('button', { name: 'Work' }))
    return onSelect
  }

  it('names the whole path in the folded rail menu', async () => {
    openRailMenu(nested())
    expect(await screen.findByRole('menuitem', { name: 'L4' })).toHaveAttribute('title', 'L1 / L2 / L3 / L4')
  })

  it('shows the path of a container that cannot be opened from the rail menu', async () => {
    const onSelect = openRailMenu([folder('Top'), folder('Group', 'Top', { selectable: false }), folder('Inner', 'Group')])
    const group = await screen.findByRole('menuitem', { name: 'Group' })
    // The item lets the pointer through, so what is hovered is the element around it.
    expect(group).toHaveClass('data-disabled:pointer-events-none')
    expect(group).toHaveAttribute('data-disabled')
    const target = group.parentElement!
    expect(target).toHaveAttribute('title', 'Top / Group')
    expect(target).toHaveAttribute('role', 'presentation')
    expect(target.className).not.toContain('pointer-events-none')

    await userEvent.click(target)
    fireEvent.click(group)
    act(() => group.focus())
    await userEvent.keyboard('{Enter}')
    await userEvent.keyboard(' ')
    expect(onSelect).not.toHaveBeenCalled()
    expect(group).toBeInTheDocument()
    fireEvent.click(screen.getByRole('menuitem', { name: 'Inner' }))
    expect(onSelect).toHaveBeenCalledWith({ kind: 'folder', folder: expect.objectContaining({ id: 'Inner' }) })
  })
})

describe('compact tree interactions', () => {
  // jsdom has neither layout nor Web Animations: give rows a box and record who is animated.
  const animated: Element[] = []
  beforeEach(() => {
    animated.length = 0
    vi.spyOn(window, 'matchMedia').mockImplementation((query) => ({ matches: !query.includes('reduce'), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() }) as unknown as MediaQueryList)
    Object.defineProperty(Element.prototype, 'animate', {
      configurable: true,
      value(this: Element) {
        animated.push(this)
        return { currentTime: 0, cancel: vi.fn(), finished: Promise.resolve() }
      },
    })
    vi.spyOn(HTMLElement.prototype, 'offsetHeight', 'get').mockReturnValue(32)
    vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockReturnValue(200)
    vi.spyOn(Element.prototype, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 200, 32))
  })
  afterEach(() => {
    vi.restoreAllMocks()
    Reflect.deleteProperty(Element.prototype, 'animate')
  })

  it('slides the selection to a nested row and recolours its arrow and count', async () => {
    const folders = nested().map((entry) => ({ ...entry, unreadCount: 7 }))
    const view = sidebar(folders, 'compact', { mailbox: { kind: 'folder', folder: folders[0] } })
    if (!screen.queryByRole('button', { name: 'L3' })) await openAccount()
    animated.length = 0
    view.setMailbox({ kind: 'folder', folder: folders[2] })
    await waitFor(() => expect(document.querySelectorAll('.sidebar-glide')).toHaveLength(1))
    expect(row('L3')).toHaveAttribute('data-glide-endpoint')
    expect(row('L1')).toHaveAttribute('data-glide-endpoint')
    expect(animated).toEqual(expect.arrayContaining([row('L3'), arrow('L3'), badge('L3'), row('L1'), arrow('L1')]))
  })

  it('keeps siblings sortable, each in its own list', async () => {
    sidebar([folder('One'), folder('Two'), folder('One.a', 'One'), folder('One.b', 'One'), folder('Only', 'Two')], 'compact')
    await openAccount()
    for (const name of ['One', 'Two', 'One.a', 'One.b']) expect(row(name)).toHaveAttribute('data-nav-sortable')
    expect(row('Only')).not.toHaveAttribute('data-nav-sortable')
    expect(list('One.a')).toBe(list('One.b'))
    expect(item('One')).toContainElement(list('One.a'))
    expect(list('One')).toBe(list('Two'))
    expect([...list('One').children].filter((el) => el === item('One') || el === item('Two'))).toEqual([item('One'), item('Two')])
  })
})
