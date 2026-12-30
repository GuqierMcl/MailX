import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@/test/render'
import { describe, expect, it, vi } from 'vitest'
import { exampleAccount } from '@/features/accounts/test-fixtures'
import type { Account, EmailSummary, PreviewLines } from '@/generated/accounts'
import { SHIFT_ACTION_ARM_MS } from './email-card'
import { EmailList } from './email-list'
import { formatListTime } from './format'
import { MailForwardIcon, ReplyIcon } from './mail-action-icons'

const work = exampleAccount({ id: 'work', displayName: '工作邮箱', emailAddress: 'lin.wei@example.com' })
const home = exampleAccount({ id: 'home', displayName: '个人邮箱', emailAddress: 'linwei.home@example.org' })

function email(id: string, overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    senderGroup: null,
    id, accountId: work.id, folderId: 'inbox', subject: `主题 ${id}`,
    from: { name: 'GitHub', address: 'notifications@github.com' }, preview: '', receivedAt: '2026-10-20T00:00:00Z',
    isRead: true, isStarred: false, hasAttachment: false, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', pendingChanges: false, matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false, ...overrides,
  }
}

function renderList(emails: EmailSummary[], accounts: Account[] | null, previewLines: PreviewLines = 'one', sentView = false, actions: Partial<React.ComponentProps<typeof EmailList>> = {}) {
  render(
    <EmailList
      title="全部收件箱" sentView={sentView} emails={emails} accounts={accounts} loading={false}
      syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
      hasMore={false} loadingMore={false} refreshing={false} stale={false} loadMoreError={null} error={null}
      filter="all" search="" selectedId={null} previewLines={previewLines}
      onFilterChange={vi.fn()} onSelect={vi.fn()} onLoadMore={vi.fn()} {...actions}
    />,
  )
  return within(screen.getByRole('list', { name: '邮件列表' })).getAllByRole('listitem')
}

function phase(phase: 'begin' | 'hold' | 'resume' | 'end' | 'cancel', dx?: number) {
  fireEvent(window, new CustomEvent('mailx:trackpad-phase', { detail: { phase, dx } }))
}

function transitionEnd(target: Element, propertyName: string) {
  // jsdom has no TransitionEvent.
  const event = new Event('transitionend', { bubbles: true })
  Object.defineProperty(event, 'propertyName', { value: propertyName })
  fireEvent(target, event)
}

describe('inbox trackpad actions', () => {
  it('requires a click on the initial row for wheel-only input, and ignores vertical scroll, pinch and canceled swipes', () => {
    vi.useFakeTimers()
    try {
      const onArchive = vi.fn()
      const onFlag = vi.fn()
      const onSelect = vi.fn()
      const items = [email('a'), email('b')]
      const [first, second] = renderList(items, null, 'one', false, {
        swipe: { swipeLeft: 'archive', swipeRight: 'read', onReaderAction: vi.fn() },
        onArchive, onFlag, onSelect, canArchive: () => true,
      })
      const wheel = (row: HTMLElement, deltaX: number, deltaY = 0, extra?: WheelEventInit) =>
        fireEvent.wheel(row, { deltaX, deltaY, cancelable: true, ...extra })
      const pause = () => act(() => { vi.advanceTimersByTime(1000) })

      expect(wheel(first, 8, 60)).toBe(true)
      expect(wheel(second, 120)).toBe(true)
      pause()
      expect(wheel(first, 100, 0, { ctrlKey: true })).toBe(true)
      pause()
      wheel(first, 100)
      expect(first.querySelector('[data-swipe-hint="left"]')).toHaveTextContent('归档')
      wheel(first, -80)
      pause()
      expect(onArchive).not.toHaveBeenCalled()

      expect(wheel(first, 58)).toBe(false)
      wheel(second, 80)
      expect(onArchive).not.toHaveBeenCalled()
      pause()
      const archive = within(first).getByRole('button', { name: '归档' })
      expect(archive).not.toHaveAttribute('inert')
      expect(onArchive).not.toHaveBeenCalled()
      fireEvent.pointerDown(archive)
      fireEvent.click(archive)
      fireEvent.click(archive)
      expect(onArchive).toHaveBeenCalledExactlyOnceWith(items[0], true)
      wheel(second, -10, 0, { deltaMode: 1 })
      expect(second.querySelector('[data-swipe-hint="right"]')).toHaveTextContent('标为未读')
      pause()
      expect(onFlag).not.toHaveBeenCalled()
      const read = within(second).getByRole('button', { name: '标为未读' })
      fireEvent.keyDown(read, { key: 'Enter' })
      fireEvent.click(read, { detail: 0 })
      expect(onFlag).toHaveBeenCalledExactlyOnceWith(items[1], 'read', false)
      expect(onSelect).not.toHaveBeenCalled()
    } finally { vi.useRealTimers() }
  })

  it('waits for horizontal intent, holds while fingers rest, and commits once on native lift', () => {
    vi.useFakeTimers()
    try {
      const onArchive = vi.fn()
      const onFlag = vi.fn()
      const items = [email('a'), email('b')]
      const [row, other] = renderList(items, null, 'one', false, {
        swipe: { swipeLeft: 'archive', swipeRight: 'read', onReaderAction: vi.fn() },
        onArchive, onFlag, canArchive: () => true,
      })
      const wheel = (el: HTMLElement, deltaX: number) => fireEvent.wheel(el, { deltaX, cancelable: true })
      const pause = () => act(() => { vi.advanceTimersByTime(1000) })

      // A little sideways noise does not move the row.
      phase('begin')
      wheel(row, 3)
      expect(row).not.toHaveAttribute('data-swiping')
      expect(row.style.getPropertyValue('--swipe-offset')).toBe('')
      // Once horizontal intent is clear, the row follows the finger.
      wheel(row, 11)
      expect(row).toHaveAttribute('data-swiping')
      expect(row.style.getPropertyValue('--swipe-offset')).toBe('-6px')
      expect(row.querySelector('.mail-row-surface')).toContainElement(row.querySelector('[data-email-id]'))
      expect(row).not.toHaveAttribute('data-swipe-armed')
      // The gesture stays on the row it started on.
      wheel(other, 120)
      expect(row).toHaveAttribute('data-swipe-armed')
      expect(onArchive).not.toHaveBeenCalled()
      // Windows freezes the row if one fingertip remains. Inertia while
      // holding must not move it back across the threshold or fire an action.
      phase('hold')
      wheel(row, -180)
      pause()
      expect(onArchive).not.toHaveBeenCalled()
      expect(row).toHaveAttribute('data-swipe-armed')
      phase('end')
      expect(onArchive).toHaveBeenCalledExactlyOnceWith(items[0], true)
      expect(row).not.toHaveAttribute('data-swiping')

      // A new gesture after the drain window is tracked again.
      pause()
      phase('begin')
      wheel(other, -140)
      phase('end', -140)
      expect(onFlag).toHaveBeenCalledExactlyOnceWith(items[1], 'read', false)

      // Pulling back below the disarm distance cancels the preview, while the
      // band between disarm and commit keeps it armed.
      pause()
      phase('begin')
      wheel(row, 140)
      wheel(row, -30)
      expect(row).toHaveAttribute('data-swipe-armed')
      wheel(row, -70)
      expect(row).not.toHaveAttribute('data-swipe-armed')
      phase('end')
      expect(onArchive).toHaveBeenCalledTimes(1)
    } finally {
      vi.useRealTimers()
    }
  })

  it('recovers from a missing native stop without acting on the canceled preview', () => {
    vi.useFakeTimers()
    try {
      const onDelete = vi.fn()
      const message = email('a')
      const [row] = renderList([message], null, 'one', false, {
        swipe: { swipeLeft: 'delete', swipeRight: 'none', onReaderAction: vi.fn() }, onDelete,
      })
      phase('begin')
      fireEvent.wheel(row, { deltaX: 130 })
      phase('cancel')
      phase('end')
      expect(row).not.toHaveAttribute('data-swipe-armed')
      act(() => { vi.advanceTimersByTime(300) })
      fireEvent.wheel(row, { deltaX: 120 })
      act(() => { vi.advanceTimersByTime(300) })
      const button = within(row).getByRole('button', { name: '删除' })
      fireEvent.keyDown(button, { key: 'Escape' })
      expect(button).toHaveAttribute('inert')
      expect(onDelete).not.toHaveBeenCalled()
      phase('begin')
      fireEvent.wheel(row, { deltaX: 130 })
      phase('end')
      expect(onDelete).toHaveBeenCalledExactlyOnceWith(message)
    } finally { vi.useRealTimers() }
  })

  it('toggles stars on individual server messages and ignores local copies and sender groups', () => {
    const onFlag = vi.fn()
    const messages = [email('a'), email('b', { isStarred: true }), email('local', { localOnly: true }),
      email('group', { senderGroup: { address: 'group@example.com', total: 3, unread: 1 } })]
    const rows = renderList(messages, null, 'one', false, {
      swipe: { swipeLeft: 'star', swipeRight: 'summary', onReaderAction: vi.fn() }, onFlag,
    })
    for (const row of rows) {
      phase('begin')
      fireEvent.wheel(row, { deltaX: 130 })
      phase('end')
    }
    expect(onFlag.mock.calls).toEqual([[messages[0], 'starred', true], [messages[1], 'starred', false]])
    for (const row of rows.slice(2)) expect(row).not.toHaveAttribute('data-swipe-id')
  })

  it('cancels an armed gesture when its virtual row is removed or the list becomes stale', () => {
    vi.useFakeTimers()
    try {
      const onDelete = vi.fn()
      const items = [email('a'), email('b')]
      const props: React.ComponentProps<typeof EmailList> = {
        title: 'Inbox', emails: items, accounts: null, loading: false,
        syncStatus: { phase: 'idle', failure: null, windowCapped: false },
        hasMore: false, loadingMore: false, refreshing: false, stale: false, loadMoreError: null, error: null,
        filter: 'all', search: '', selectedId: null, previewLines: 'one',
        onFilterChange: vi.fn(), onSelect: vi.fn(), onLoadMore: vi.fn(), onDelete,
        swipe: { swipeLeft: 'delete', swipeRight: 'none', onReaderAction: vi.fn() },
      }
      const { rerender } = render(<EmailList {...props} />)
      phase('begin')
      fireEvent.wheel(screen.getAllByRole('listitem')[0], { deltaX: 130 })
      rerender(<EmailList {...props} emails={[items[1]]} />)
      phase('end')
      expect(onDelete).not.toHaveBeenCalled()
      act(() => { vi.advanceTimersByTime(200) })
      phase('begin')
      const row = screen.getByRole('listitem')
      fireEvent.wheel(row, { deltaX: -130 })
      expect(row.querySelector('[data-swipe-hint="right"]')).toBeNull()
      expect(row).not.toHaveAttribute('data-swiping')
      phase('end')
      act(() => { vi.advanceTimersByTime(200) })
      phase('begin')
      fireEvent.wheel(row, { deltaX: 130 })
      rerender(<EmailList {...props} stale />)
      phase('end')
      expect(onDelete).not.toHaveBeenCalled()
    } finally { vi.useRealTimers() }
  })

  it('keeps rows still when a vertical scroll carries lateral noise', () => {
    const onArchive = vi.fn()
    const [row] = renderList([email('a')], null, 'one', false, {
      swipe: { swipeLeft: 'archive', swipeRight: 'read', onReaderAction: vi.fn() }, onArchive,
      canArchive: () => true,
    })
    const wheel = (deltaX: number, deltaY: number) =>
      fireEvent.wheel(row, { deltaX, deltaY, cancelable: true })
    wheel(6, 4)
    wheel(0, 30)
    wheel(60, 0)
    expect(row).not.toHaveAttribute('data-swiping')
    expect(row.style.getPropertyValue('--swipe-offset')).toBe('')
    expect(onArchive).not.toHaveBeenCalled()
  })

  it('damps travel after the first stretch and keeps the preview armed between thresholds', () => {
    const [row] = renderList([email('a')], null, 'one', false, {
      swipe: { swipeLeft: 'archive', swipeRight: 'read', onReaderAction: vi.fn() },
      onArchive: vi.fn(), canArchive: () => true,
    })
    const wheel = (deltaX: number) => fireEvent.wheel(row, { deltaX, cancelable: true })
    const offset = () => Number.parseFloat(row.style.getPropertyValue('--swipe-offset'))
    wheel(24)
    expect(offset()).toBe(-16)
    expect(row).not.toHaveAttribute('data-swipe-armed')
    // 126px of raw travel is still below the commit distance.
    wheel(102)
    expect(offset()).toBeCloseTo(-87.4, 1)
    expect(row).not.toHaveAttribute('data-swipe-armed')
    wheel(1)
    expect(row).toHaveAttribute('data-swipe-armed')
    // Coming back within the disarm band keeps it armed.
    wheel(-6)
    expect(row).toHaveAttribute('data-swipe-armed')
    wheel(-41)
    expect(row).not.toHaveAttribute('data-swipe-armed')
  })

  it('drops a horizontal preview that turns into a vertical scroll before it arms', () => {
    const [row] = renderList([email('a')], null, 'one', false, {
      swipe: { swipeLeft: 'archive', swipeRight: 'read', onReaderAction: vi.fn() },
      onArchive: vi.fn(), canArchive: () => true,
    })
    fireEvent.wheel(row, { deltaX: 30, deltaY: 0, cancelable: true })
    expect(row).toHaveAttribute('data-swiping')
    fireEvent.wheel(row, { deltaX: 0, deltaY: 80, cancelable: true })
    expect(row).not.toHaveAttribute('data-swiping')
    expect(row.style.getPropertyValue('--swipe-offset')).toBe('')
    // It slides home over its hint, then lets go of the side.
    expect(row).toHaveAttribute('data-swipe-side', 'left')
    transitionEnd(row.querySelector('.mail-row-surface')!, 'transform')
    expect(row).not.toHaveAttribute('data-swipe-side')
  })

  it('lets go of the swipe side once a released row is home, so it keeps no layer or hidden dividers', () => {
    vi.useFakeTimers()
    try {
      const [row] = renderList([email('a')], null, 'one', false, {
        swipe: { swipeLeft: 'archive', swipeRight: 'read', onReaderAction: vi.fn() },
        onArchive: vi.fn(), onFlag: vi.fn(), canArchive: () => true,
      })
      const surface = row.querySelector('.mail-row-surface')!
      phase('begin')
      fireEvent.wheel(row, { deltaX: 60, cancelable: true })
      phase('end', 60)
      // It slides home over its hint first.
      expect(row).not.toHaveAttribute('data-swiping')
      expect(row).toHaveAttribute('data-swipe-side', 'left')
      expect(row).toHaveAttribute('data-swipe-label')
      // Other transitions, and transitions inside the row, are not the slide.
      transitionEnd(surface, 'background-color')
      transitionEnd(row.querySelector('[data-email-id]')!, 'transform')
      expect(row).toHaveAttribute('data-swipe-side', 'left')
      transitionEnd(surface, 'transform')
      expect(row).not.toHaveAttribute('data-swipe-side')
      expect(row).not.toHaveAttribute('data-swipe-label')

      // With reduced motion there is no slide and no transitionend.
      phase('begin')
      fireEvent.wheel(row, { deltaX: -60, cancelable: true })
      phase('end', -60)
      expect(row).toHaveAttribute('data-swipe-side', 'right')
      act(() => { vi.advanceTimersByTime(250) })
      expect(row).not.toHaveAttribute('data-swipe-side')
      expect(row).not.toHaveAttribute('data-swipe-label')
    } finally { vi.useRealTimers() }
  })

  it('keeps the side of a row swiped again before it is home', () => {
    vi.useFakeTimers()
    try {
      const [row] = renderList([email('a')], null, 'one', false, {
        swipe: { swipeLeft: 'archive', swipeRight: 'read', onReaderAction: vi.fn() },
        onArchive: vi.fn(), canArchive: () => true,
      })
      const surface = row.querySelector('.mail-row-surface')!
      phase('begin')
      fireEvent.wheel(row, { deltaX: 60, cancelable: true })
      phase('end', 60)
      act(() => { vi.advanceTimersByTime(100) })
      phase('begin')
      fireEvent.wheel(row, { deltaX: 60, cancelable: true })
      // Neither the earlier fallback nor the end of the interrupted slide
      // takes the side from the row under the finger.
      act(() => { vi.advanceTimersByTime(1000) })
      transitionEnd(surface, 'transform')
      expect(row).toHaveAttribute('data-swiping')
      expect(row).toHaveAttribute('data-swipe-side', 'left')
      expect(row).toHaveAttribute('data-swipe-label')
      phase('end', 60)
      transitionEnd(surface, 'transform')
      expect(row).not.toHaveAttribute('data-swipe-side')
    } finally { vi.useRealTimers() }
  })
})

describe('which mailbox a message belongs to', () => {
  it('sits after the sender with a vertical bar tag, not under the card', () => {
    const coloredWork = { ...work, color: '#2563eb' }
    const [row] = renderList([email('a')], [coloredWork, home])
    const senderLine = within(row).getByText('GitHub').parentElement!
    const tag = senderLine.querySelector('[data-slot="account-tag"]')!
    expect(tag).toHaveStyle({ '--account-color': '#2563eb' })
    expect(tag.querySelector('[data-slot="account-bar"]')).toHaveClass('account-bar')
    const owner = within(senderLine).getByText('工作邮箱')
    expect(owner).toHaveClass('account-tag-text')
    expect(tag).toHaveClass('text-xs')
    expect(senderLine.textContent).toMatch(/GitHub\s*工作邮箱/)
    // The mailbox is named, not addressed, and no badge sits below the preview any more.
    expect(within(row).queryByText('lin.wei@example.com')).not.toBeInTheDocument()
    expect(row.querySelector('[data-slot="badge"]')).toBeNull()
  })

  it('shows a leading vertical bar and accessible mailbox label when set to bar', () => {
    const coloredWork = { ...work, color: '#2563eb' }
    const [first, second] = renderList(
      [email('a'), email('b', { accountId: home.id })],
      [coloredWork, home],
      'one',
      false,
      { mailboxLabel: 'bar' },
    )
    const bar = first.querySelector('[data-slot="mailbox-bar"]')!
    expect(bar).toHaveClass('account-bar')
    expect(bar).toHaveStyle({ '--account-color': '#2563eb' })
    expect(within(first).getByText('所属邮箱：工作邮箱 <lin.wei@example.com>')).toHaveClass('sr-only')
    // Uncolored account hides the visual bar while retaining the sr-only label.
    expect(second.querySelector('[data-slot="mailbox-bar"]')).toBeNull()
    expect(within(second).getByText('所属邮箱：个人邮箱 <linwei.home@example.org>')).toHaveClass('sr-only')
  })

  it('shows no leading bar in a single-account view even when set to bar', () => {
    const coloredWork = { ...work, color: '#2563eb' }
    const [row] = renderList([email('a')], null, 'one', false, { account: coloredWork, mailboxLabel: 'bar' })
    expect(row.querySelector('[data-slot="mailbox-bar"]')).toBeNull()
    const header = screen.getByRole('heading', { name: '全部收件箱' }).parentElement!
    const tag = header.querySelector('[data-slot="account-tag"]')!
    expect(tag).toHaveStyle({ '--account-color': '#2563eb' })
    expect(within(header).getByText('工作邮箱')).toBeInTheDocument()
  })

  it('stacks the folder title above a muted account subtitle in single-account folder and category views', () => {
    const outlook = {
      displayName: 'very.long.account.address@outlook.com',
      emailAddress: 'very.long.account.address@outlook.com',
      color: null,
    }
    const { rerender } = render(
      <EmailList
        title="收件箱"
        account={outlook}
        inboxViewControl={{ value: 'focused', onChange: vi.fn() }}
        emails={[email('a')]}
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
      />,
    )
    const heading = screen.getByRole('heading', { level: 1, name: '收件箱' })
    const titleRow = heading.parentElement!
    const stack = titleRow.parentElement!
    expect(stack).toHaveClass('flex-col')
    expect(within(heading).getByText('收件箱')).toBeInTheDocument()
    const subtitle = stack.querySelector('[data-slot="account-tag"]')!
    expect(subtitle).toHaveTextContent('very.long.account.address@outlook.com')
    expect(subtitle).not.toHaveClass('bg-muted/70')
    expect(subtitle.querySelector('[data-slot="account-bar"]')).toBeNull()

    rerender(
      <EmailList
        title="通知"
        account={outlook}
        categoryHeading={{
          category: 'notifications',
          title: '通知',
          backTitle: '收件箱',
          unreadCount: 1,
          onBack: vi.fn(),
        }}
        emails={[email('a')]}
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
      />,
    )
    const categoryHeading = screen.getByRole('heading', { level: 1, name: '通知' })
    const categoryStack = categoryHeading.parentElement!.parentElement!
    expect(categoryStack).toHaveClass('flex-col')
    expect(categoryStack.querySelector('[data-slot="account-tag"]')).toHaveTextContent('very.long.account.address@outlook.com')
  })

  it('names the right account for each message', () => {
    const rows = renderList([email('a'), email('b', { accountId: home.id })], [work, home])
    expect(within(rows[0]).getByText('工作邮箱')).toBeInTheDocument()
    expect(within(rows[1]).getByText('个人邮箱')).toBeInTheDocument()
  })

  it('shows a badge with the mailbox name instead of the text when set to icon', () => {
    render(
      <EmailList
        title="全部收件箱" emails={[email('a')]} accounts={[work, home]} loading={false}
        syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
        hasMore={false} loadingMore={false} refreshing={false} stale={false} loadMoreError={null} error={null}
        filter="all" search="" selectedId={null} previewLines="one" mailboxLabel="icon"
        onFilterChange={vi.fn()} onSelect={vi.fn()} onLoadMore={vi.fn()}
      />,
    )
    const row = screen.getByRole('listitem')
    const badge = within(row).getByRole('img', { name: /工作邮箱/ })
    expect(badge).toHaveAttribute('title', '工作邮箱 <lin.wei@example.com>')
    expect(badge.querySelector('[data-slot="account-avatar"]')).toHaveClass('size-[18px]')
    expect(within(row).queryByText('工作邮箱')).not.toBeInTheDocument()
    expect(row.textContent).not.toContain('|')
  })

  it('sizes the icon badge to fixed 16px integer dimensions in compact density', () => {
    render(
      <EmailList
        title="全部收件箱" emails={[email('a')]} accounts={[work, home]} loading={false}
        syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
        hasMore={false} loadingMore={false} refreshing={false} stale={false} loadMoreError={null} error={null}
        filter="all" search="" selectedId={null} listDensity="compact" previewLines="one" mailboxLabel="icon"
        onFilterChange={vi.fn()} onSelect={vi.fn()} onLoadMore={vi.fn()}
      />,
    )
    const badge = within(screen.getByRole('listitem')).getByRole('img', { name: /工作邮箱/ })
    expect(badge.querySelector('[data-slot="account-avatar"]')).toHaveClass('size-[16px]')
  })

  it('shows no badge in a single-account view even when set to icon', () => {
    render(
      <EmailList
        title="收件箱" emails={[email('a')]} accounts={null} loading={false}
        syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
        hasMore={false} loadingMore={false} refreshing={false} stale={false} loadMoreError={null} error={null}
        filter="all" search="" selectedId={null} previewLines="one" mailboxLabel="icon"
        onFilterChange={vi.fn()} onSelect={vi.fn()} onLoadMore={vi.fn()}
      />,
    )
    expect(within(screen.getByRole('listitem')).queryByRole('img', { name: /所属邮箱/ })).not.toBeInTheDocument()
  })

  it('marks an unread message with a dot in a narrow strip and leaves read ones empty', () => {
    const rows = renderList([email('a', { isRead: false }), email('b')], null)
    const strip = rows[0].querySelector('[data-slot="email-state"]')!
    expect(strip).toHaveClass('w-3')
    expect(within(strip as HTMLElement).getByLabelText('未读')).toBeInTheDocument()
    expect(within(rows[1]).queryByLabelText('未读')).not.toBeInTheDocument()
    expect(rows[1].querySelector('[data-slot="email-state"]')).toHaveClass('w-3')
  })

  it('shows replied and forwarded markers at the start of the subject row while keeping the left unread gutter pure', () => {
    const rows = renderList([
      email('replied-read', { isRead: true, isReplied: true, isStarred: true }),
      email('replied-unread', { isRead: false, isReplied: true }),
      email('forwarded', { isRead: true, isForwarded: true }),
      email('both', { isRead: true, isReplied: true, isForwarded: true }),
      email('local-sent', { isRead: true, isReplied: true, localOnly: true }),
      email('grouped', { isRead: true, isReplied: true, senderGroup: { address: 'notifications@github.com', total: 2, unread: 0 } }),
    ], null)

    const readStrip = rows[0].querySelector('[data-slot="email-state"]') as HTMLElement
    expect(readStrip).toHaveClass('w-3')
    expect(readStrip.querySelector('[data-response-state]')).toBeNull()
    const readSubjectRow = rows[0].querySelector('[data-slot="email-subject-row"]') as HTMLElement
    const readMarker = within(readSubjectRow).getByRole('img', { name: '已回复' })
    expect(readMarker).toHaveAttribute('data-response-state', 'replied')
    expect(readMarker).toHaveClass('text-violet-600/75')
    expect(readSubjectRow.firstElementChild).toBe(readMarker)

    const unreadStrip = rows[1].querySelector('[data-slot="email-state"]') as HTMLElement
    expect(unreadStrip).toHaveClass('w-3')
    expect(within(unreadStrip).getByLabelText('未读')).toBeInTheDocument()
    expect(unreadStrip.querySelector('[data-response-state]')).toBeNull()
    const unreadSubjectRow = rows[1].querySelector('[data-slot="email-subject-row"]') as HTMLElement
    const unreadMarker = within(unreadSubjectRow).getByRole('img', { name: '已回复' })
    expect(unreadMarker).toHaveClass('text-violet-600/75')
    expect(unreadSubjectRow.firstElementChild).toBe(unreadMarker)

    const forwardedRow = rows[2].querySelector('[data-slot="email-subject-row"]') as HTMLElement
    const forwardedMarker = within(forwardedRow).getByRole('img', { name: '已转发' })
    expect(forwardedMarker).toHaveAttribute('data-response-state', 'forwarded')
    expect(forwardedMarker).toHaveClass('text-orange-600/75')

    const bothRow = rows[3].querySelector('[data-slot="email-subject-row"]') as HTMLElement
    const bothMarker = within(bothRow).getByRole('img', { name: '已回复并转发' })
    expect(bothMarker).toHaveAttribute('data-response-state', 'replied-forwarded')
    expect(bothMarker).toHaveClass('text-violet-600/75')

    expect(rows[4].querySelector('[data-response-state]')).toBeNull()
    expect(rows[5].querySelector('[data-response-state]')).toBeNull()
  })

  it('mirrors ReplyIcon horizontally across the 24px viewBox for MailForwardIcon', () => {
    const mirrorPath = (d: string) => {
      const tokens = d.match(/[A-Za-z]|-?\d+(?:\.\d+)?/g) ?? []
      let command = ''
      let argIndex = 0
      return tokens.map((token) => {
        if (/^[A-Za-z]$/.test(token)) {
          command = token
          argIndex = 0
          return token
        }
        const value = Number(token)
        const isX = command === 'H' || (command !== 'V' && argIndex % 2 === 0)
        argIndex += 1
        return Number((isX ? 24 - value : value).toFixed(5))
      })
    }
    expect(MailForwardIcon).toHaveLength(ReplyIcon.length)
    ReplyIcon.forEach(([replyTag, replyAttrs], index) => {
      const [forwardTag, forwardAttrs] = MailForwardIcon[index]
      expect(forwardTag).toBe(replyTag)
      const { d: replyD, ...replyRest } = replyAttrs
      const { d: forwardD, ...forwardRest } = forwardAttrs
      expect(forwardRest).toEqual(replyRest)
      const expected = mirrorPath(String(replyD))
      const actual = (String(forwardD).match(/[A-Za-z]|-?\d+(?:\.\d+)?/g) ?? []).map((token) =>
        /^[A-Za-z]$/.test(token) ? token : Number(Number(token).toFixed(5)),
      )
      expect(actual).toEqual(expected)
    })
  })

  it('is not shown in a single-account view', () => {
    const [row] = renderList([email('a')], null)
    expect(within(row).queryByText('工作邮箱')).not.toBeInTheDocument()
    expect(row.textContent).not.toContain('|')
  })

  it('keeps the time layered over a continuous sender + mailbox stream without double truncation', () => {
    const [row] = renderList(
      [email('a', { from: { name: 'A very long sender name that cannot fit', address: 'x@y.z' } })],
      [work],
      'one',
      false,
      { onFlag: vi.fn(), onArchive: vi.fn(), onDelete: vi.fn(), canArchive: () => true },
    )
    // The time stays on top with a backing fade; sender + mailbox flow as one clipped stream underneath.
    const time = within(row).getByText(formatListTime('2026-10-20T00:00:00Z'))
    expect(time).toHaveClass('shrink-0', 'row-backing', 'row-time')
    const topRight = row.querySelector('[data-slot="email-top-right"]') as HTMLElement
    expect(topRight).toBeInTheDocument()
    expect(topRight.contains(time)).toBe(true)
    // Blink ignores flex `order` on `position: absolute` children (CSS Flexbox §4.1), so
    // explicit `z-10` is required to keep time and hover actions above the `order-3 relative` column.
    expect(topRight).toHaveClass('absolute', 'z-10', 'h-6')
    expect(topRight).not.toHaveClass('order-4')
    const contentColumn = row.querySelector('[data-email-id]')!.parentElement as HTMLElement
    expect(contentColumn).toHaveClass('order-3', 'relative')
    expect(contentColumn.className).not.toMatch(/\bz-\d+\b/)
    const sender = within(row).getByText(/A very long sender/)
    const tag = row.querySelector('[data-slot="account-tag"]')!
    expect(sender.parentElement).toHaveClass('flex-1', 'overflow-hidden', 'whitespace-nowrap')
    expect(sender).toHaveClass('shrink-0')
    expect(tag).toHaveClass('shrink-0')

    act(() => { fireEvent.mouseEnter(row) })
    const actions = row.querySelector('[data-slot="email-quick-actions"]') as HTMLElement
    expect(actions).toBeInTheDocument()
    expect(topRight.contains(actions)).toBe(true)
    expect(actions).toHaveClass('row-backing', 'row-actions', 'h-6')
  })
})

describe('starred messages', () => {
  it.each(['one', 'none'] as const)('show one persistent yellow star with preview setting %s', (previewLines) => {
    const [row] = renderList([email('a', { isStarred: true, hasAttachment: true })], null, previewLines)
    const star = within(row).getByLabelText('已加星标')
    const subject = within(row).getByText('主题 a')
    expect(star).toHaveClass('text-amber-500')
    expect(star.getAttribute('fill')).toBe('currentColor')
    // The marker sits beside the subject in every mode.
    expect(subject.parentElement!.contains(star)).toBe(true)
    const attachment = within(row).getByLabelText('有附件')
    expect(subject.compareDocumentPosition(attachment) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
  })

  it('leave unstarred messages without any star', () => {
    const [row] = renderList([email('a')], null)
    expect(within(row).queryByLabelText('已加星标')).not.toBeInTheDocument()
  })
})

describe('row actions', () => {
  it.each([
    ['one', false], ['one', true], ['none', false], ['none', true],
  ] as const)('hides actions after a pointer read toggle and leaving the row (%s, read=%s)', async (previewLines, isRead) => {
    const { default: userEvent } = await import('@testing-library/user-event')
    const user = userEvent.setup()
    const target = email('a', { isRead, isStarred: true })
    const onFlag = vi.fn()
    render(
      <EmailList
        title="全部收件箱" emails={[target]} accounts={null} loading={false}
        syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
        hasMore={false} loadingMore={false} refreshing={false} stale={false} loadMoreError={null} error={null}
        filter="all" search="" selectedId={null} previewLines={previewLines}
        onFilterChange={vi.fn()} onSelect={vi.fn()} onLoadMore={vi.fn()}
        onFlag={onFlag} onArchive={vi.fn()} onDelete={vi.fn()} canArchive={() => true}
      />,
    )
    const row = screen.getByRole('listitem')
    await user.hover(row)
    const readToggle = within(row).getByRole('button', { name: isRead ? '标为未读' : '标为已读' })
    await user.click(readToggle)
    expect(onFlag).toHaveBeenCalledWith(target, 'read', !isRead)
    expect(readToggle).toHaveFocus()
    await user.unhover(readToggle)
    await waitFor(() => expect(within(row).queryByRole('button', { name: '归档' })).not.toBeInTheDocument())
    expect(within(row).queryByRole('button', { name: '删除' })).not.toBeInTheDocument()
    expect(within(row).getByLabelText('已加星标')).toBeInTheDocument()

    // Returning with the keyboard must reveal the controls again.
    act(() => within(row).getByRole('button', { name: /GitHub/ }).focus())
    await user.tab()
    const keyboardAction = within(row).getByRole('button', { name: '取消星标' })
    expect(keyboardAction).toHaveFocus()
    await user.hover(row)
    await user.unhover(row)
    await act(() => new Promise((resolve) => window.setTimeout(resolve, 200)))
    expect(within(row).getByRole('button', { name: '归档' })).toBeInTheDocument()
    expect(keyboardAction).toHaveFocus()
  })

  it.each(['one', 'none'] as const)('exposes all actions without opening the message with preview setting %s', async (previewLines) => {
    const { default: userEvent } = await import('@testing-library/user-event')
    const target = email('a', { isRead: false })
    const onSelect = vi.fn()
    const onFlag = vi.fn()
    const onArchive = vi.fn()
    const onDelete = vi.fn()
    render(
      <EmailList
        title="全部收件箱" emails={[target]} accounts={null} loading={false}
        syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
        hasMore={false} loadingMore={false} refreshing={false} stale={false} loadMoreError={null} error={null}
        filter="all" search="" selectedId={null} previewLines={previewLines}
        onFilterChange={vi.fn()} onSelect={onSelect} onLoadMore={vi.fn()}
        onFlag={onFlag} onArchive={onArchive} onDelete={onDelete} canArchive={() => true}
      />,
    )
    const row = screen.getByRole('listitem')

    expect(within(row).getByLabelText('未读')).toBeInTheDocument()
    await userEvent.hover(row)
    await userEvent.click(within(row).getByRole('button', { name: '标为已读' }))
    expect(onFlag).toHaveBeenCalledWith(target, 'read', true)
    expect(onSelect).not.toHaveBeenCalled()

    await userEvent.click(within(row).getByRole('button', { name: '加星标' }))
    await userEvent.click(within(row).getByRole('button', { name: '归档' }))
    await userEvent.click(within(row).getByRole('button', { name: '删除' }))
    expect(onFlag).toHaveBeenCalledWith(target, 'starred', true)
    expect(onArchive).toHaveBeenCalledWith(target, true)
    expect(onDelete).toHaveBeenCalledWith(target)
    expect(onSelect).not.toHaveBeenCalled()
  })

  it('keeps only the small star at rest and follows the toolbar order with the keyboard', async () => {
    const { default: userEvent } = await import('@testing-library/user-event')
    const target = email('a', { isRead: false, isStarred: true })
    const onSelect = vi.fn()
    const onFlag = vi.fn()
    const onArchive = vi.fn()
    render(
      <EmailList
        title="全部收件箱" emails={[target]} accounts={null} loading={false}
        syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
        hasMore={false} loadingMore={false} refreshing={false} stale={false} loadMoreError={null} error={null}
        filter="all" search="" selectedId={target.id} previewLines="one"
        onFilterChange={vi.fn()} onSelect={onSelect} onLoadMore={vi.fn()}
        onFlag={onFlag} onArchive={onArchive} onDelete={vi.fn()} canArchive={() => true}
      />,
    )
    const row = screen.getByRole('listitem')
    // At rest only the small star beside the subject shows; the toolbar waits for hover or focus.
    expect(within(row).getAllByLabelText('已加星标')).toHaveLength(1)
    expect(within(row).queryByRole('button', { name: '取消星标' })).not.toBeInTheDocument()
    expect(within(row).queryByRole('button', { name: '归档' })).not.toBeInTheDocument()

    // Start on the message, then Tab through the visible top-to-bottom actions.
    act(() => within(row).getByRole('button', { name: /GitHub/ }).focus())
    await waitFor(() => expect(within(row).getByRole('button', { name: '标为已读' })).toBeInTheDocument())
    await userEvent.tab()
    const star = within(row).getByRole('button', { name: '取消星标', pressed: true })
    expect(star).toHaveFocus()
    await userEvent.keyboard(' ')
    expect(onFlag).toHaveBeenCalledWith(target, 'starred', false)
    await userEvent.tab()
    expect(within(row).getByRole('button', { name: '标为已读' })).toHaveFocus()
    await userEvent.tab()
    expect(within(row).getByRole('button', { name: '归档' })).toHaveFocus()
    await userEvent.keyboard('{Enter}')
    expect(onArchive).toHaveBeenCalledWith(target, true)
    expect(onSelect).not.toHaveBeenCalled()
    expect(row).toHaveAttribute('aria-current', 'true')
  })

  it.each(['one', 'none'] as const)('lays the toolbar out as star, read, archive, delete with preview setting %s', async (previewLines) => {
    const { default: userEvent } = await import('@testing-library/user-event')
    render(
      <EmailList
        title="全部收件箱" emails={[email('a')]} accounts={null} loading={false}
        syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
        hasMore={false} loadingMore={false} refreshing={false} stale={false} loadMoreError={null} error={null}
        filter="all" search="" selectedId={null} previewLines={previewLines}
        onFilterChange={vi.fn()} onSelect={vi.fn()} onLoadMore={vi.fn()}
        onFlag={vi.fn()} onArchive={vi.fn()} onSnooze={vi.fn()} canSnooze={() => true} onDelete={vi.fn()} canArchive={() => true}
      />,
    )
    const row = screen.getByRole('listitem')
    await userEvent.hover(row)
    const toolbar = row.querySelector('[data-slot="email-quick-actions"]')!
    expect(within(toolbar as HTMLElement).getAllByRole('button').map((button) => button.getAttribute('aria-label')))
      .toEqual(['加星标', '标为未读', '归档', '删除'])
  })

  it('ignores clicks on a toolbar that has only just appeared', async () => {
    vi.useFakeTimers()
    try {
      const target = email('a')
      const onFlag = vi.fn()
      render(
        <EmailList
          title="全部收件箱" emails={[target]} accounts={null} loading={false}
          syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
          hasMore={false} loadingMore={false} refreshing={false} stale={false} loadMoreError={null} error={null}
          filter="all" search="" selectedId={null} previewLines="one"
          onFilterChange={vi.fn()} onSelect={vi.fn()} onLoadMore={vi.fn()}
          onFlag={onFlag} onArchive={vi.fn()} onDelete={vi.fn()} canArchive={() => true}
        />,
      )
      const row = screen.getByRole('listitem')
      act(() => { fireEvent.mouseEnter(row) })
      const toolbar = row.querySelector('[data-slot="email-quick-actions"]') as HTMLElement
      // Still disarmed: the pointer passes through to the row.
      expect(toolbar).toHaveClass('pointer-events-none')
      expect(toolbar).not.toHaveAttribute('data-armed')
      act(() => { vi.advanceTimersByTime(250) })
      expect(toolbar).toHaveAttribute('data-armed')
      expect(toolbar).not.toHaveClass('pointer-events-none')
      fireEvent.click(within(row).getByRole('button', { name: '标为未读' }))
      expect(onFlag).toHaveBeenCalledWith(target, 'read', false)
    } finally {
      vi.useRealTimers()
    }
  })

  it('hands the toolbar to the row that shifts under a stationary pointer with a double-click guard', () => {
    vi.useFakeTimers()
    const originalElementFromPoint = document.elementFromPoint
    let hitTarget: Element | null = null
    document.elementFromPoint = vi.fn(() => hitTarget)
    try {
      const first = email('a')
      const second = email('b')
      const third = email('c')
      const onDelete = vi.fn()
      const onSelect = vi.fn()
      const props = {
        title: '全部收件箱', accounts: null, loading: false,
        syncStatus: { phase: 'idle' as const, failure: null, windowCapped: false },
        hasMore: false, loadingMore: false, refreshing: false, stale: false, loadMoreError: null, error: null,
        filter: 'all' as const, search: '', selectedId: null, previewLines: 'one' as const,
        onFilterChange: vi.fn(), onSelect, onLoadMore: vi.fn(),
        onFlag: vi.fn(), onArchive: vi.fn(), onDelete, canArchive: () => true,
      }
      const { rerender } = render(<EmailList {...props} emails={[first, second, third]} />)
      const list = screen.getByRole('list', { name: '邮件列表' })
      const rowA = within(list).getAllByRole('listitem')[0]
      hitTarget = rowA
      act(() => { fireEvent.mouseEnter(rowA, { clientX: 320, clientY: 40 }) })
      act(() => { vi.advanceTimersByTime(250) })
      fireEvent.click(within(rowA).getByRole('button', { name: '删除' }), { detail: 1 })
      expect(onDelete).toHaveBeenCalledWith(first)

      // Row A leaves the list and row B shifts into the same slot under the stationary pointer.
      const rowB = within(list).getAllByRole('listitem')[1]
      hitTarget = rowB
      rerender(<EmailList {...props} emails={[second, third]} />)

      const toolbarB = rowB.querySelector('[data-slot="email-quick-actions"]') as HTMLElement
      expect(toolbarB).toBeInTheDocument()
      expect(toolbarB).not.toHaveAttribute('data-armed')
      expect(toolbarB).toHaveAttribute('data-row-action')
      expect(toolbarB).toHaveClass('[&>*]:pointer-events-none')

      // Still inside the 300ms shift cooldown: a double click neither deletes nor opens row B.
      act(() => { vi.advanceTimersByTime(SHIFT_ACTION_ARM_MS - 50) })
      expect(toolbarB).not.toHaveAttribute('data-armed')
      fireEvent.click(within(rowB).getByRole('button', { name: '删除' }), { detail: 1 })
      expect(onDelete).toHaveBeenCalledTimes(1)
      expect(onSelect).not.toHaveBeenCalled()

      // Once armed, the user can delete row B directly and row C takes over next.
      act(() => { vi.advanceTimersByTime(60) })
      expect(toolbarB).toHaveAttribute('data-armed')
      expect(toolbarB).not.toHaveAttribute('data-row-action')
      fireEvent.click(within(rowB).getByRole('button', { name: '删除' }), { detail: 1 })
      expect(onDelete).toHaveBeenCalledWith(second)

      const rowC = within(list).getAllByRole('listitem')[1]
      hitTarget = rowC
      rerender(<EmailList {...props} emails={[third]} />)
      expect(rowC.querySelector('[data-slot="email-quick-actions"]')).toBeInTheDocument()
      expect(rowC.querySelector('[data-slot="email-quick-actions"]')).not.toHaveAttribute('data-armed')
    } finally {
      document.elementFromPoint = originalElementFromPoint
      vi.useRealTimers()
    }
  })

  it('does not wake a replacement toolbar when a heading, empty space, or dialog covers the pointer', () => {
    const originalElementFromPoint = document.elementFromPoint
    let hitTarget: Element | null = null
    document.elementFromPoint = vi.fn(() => hitTarget)
    try {
      const first = email('a')
      const second = email('b')
      const props = {
        title: '全部收件箱', accounts: null, loading: false,
        syncStatus: { phase: 'idle' as const, failure: null, windowCapped: false },
        hasMore: false, loadingMore: false, refreshing: false, stale: false, loadMoreError: null, error: null,
        filter: 'all' as const, search: '', selectedId: null, previewLines: 'one' as const,
        onFilterChange: vi.fn(), onSelect: vi.fn(), onLoadMore: vi.fn(),
        onFlag: vi.fn(), onArchive: vi.fn(), onDelete: vi.fn(), canArchive: () => true,
      }
      const { rerender } = render(<EmailList {...props} emails={[first, second]} />)
      const list = screen.getByRole('list', { name: '邮件列表' })
      const rowA = within(list).getAllByRole('listitem')[0]
      act(() => { fireEvent.mouseEnter(rowA, { clientX: 320, clientY: 40 }) })

      // Pointer now lands on the empty list container instead of an email row.
      hitTarget = list
      rerender(<EmailList {...props} emails={[second]} />)
      const rowB = within(list).getAllByRole('listitem')[0]
      expect(rowB.querySelector('[data-slot="email-quick-actions"]')).not.toBeInTheDocument()

      // Moving the pointer inside row B wakes its toolbar without requiring leaving and re-entering.
      act(() => { fireEvent.mouseMove(rowB, { clientX: 322, clientY: 40 }) })
      expect(rowB.querySelector('[data-slot="email-quick-actions"]')).toBeInTheDocument()
    } finally {
      document.elementFromPoint = originalElementFromPoint
    }
  })

  it('does not offer server flag or delete actions for a local-only copy', () => {
    const [row] = renderList([email('local', { localOnly: true })], null)
    expect(within(row).queryByRole('button', { name: '标为已读' })).not.toBeInTheDocument()
    expect(within(row).queryByRole('button', { name: '标为未读' })).not.toBeInTheDocument()
    expect(within(row).queryByRole('button', { name: '加星标' })).not.toBeInTheDocument()
    expect(within(row).queryByRole('button', { name: '删除' })).not.toBeInTheDocument()
  })

  it('offers local removal through its own confirmation request', async () => {
    const { default: userEvent } = await import('@testing-library/user-event')
    const target = email('local', { localOnly: true })
    const onRemoveLocal = vi.fn()
    render(
      <EmailList
        title="已发送" sentView emails={[target]} accounts={null} loading={false}
        syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
        hasMore={false} loadingMore={false} refreshing={false} stale={false} loadMoreError={null} error={null}
        filter="all" search="" selectedId={null} previewLines="one"
        onFilterChange={vi.fn()} onSelect={vi.fn()} onLoadMore={vi.fn()}
        onRemoveLocal={onRemoveLocal}
      />,
    )
    const row = screen.getByRole('listitem')
    await userEvent.hover(row)
    await userEvent.click(within(row).getByRole('button', { name: '从本机移除' }))
    expect(onRemoveLocal).toHaveBeenCalledWith(target)
  })
})

describe('body preview lines', () => {
  const long = email('a', { preview: '第一行内容。'.repeat(40) })

  it('shows one line by default and follows the setting', () => {
    for (const [lines, clamp] of [['one', 'line-clamp-1'], ['two', 'line-clamp-2'], ['three', 'line-clamp-3']] as const) {
      const [row] = renderList([long], null, lines)
      expect(within(row).getByText(long.preview)).toHaveClass(clamp)
      cleanup()
    }
  })

  it('hides the preview entirely when set to none', () => {
    const [row] = renderList([long], null, 'none')
    expect(within(row).queryByText(long.preview)).not.toBeInTheDocument()
    expect(within(row).getByText(long.subject)).toBeInTheDocument()
  })
})

describe('rows in a sent view', () => {
  const addr = (name: string | null, address: string) => ({ name, address })

  it('name the first recipient and the total instead of the sender', () => {
    const [row] = renderList([email('a', { to: { addresses: [addr('陈宇', 'chen@example.com'), addr(null, 'zhao@example.com')], total: 5 } })], null, 'one', true)
    expect(within(row).getByText('致：陈宇 等 5 人')).toBeInTheDocument()
    expect(within(row).queryByText('GitHub')).not.toBeInTheDocument()
  })

  it('name a single recipient without a count', () => {
    const [row] = renderList([email('a', { to: { addresses: [addr(null, 'chen@example.com')], total: 1 } })], null, 'one', true)
    expect(within(row).getByText('致：chen@example.com')).toBeInTheDocument()
  })

  it('leave other mailboxes showing the sender', () => {
    const [row] = renderList([email('a', { to: { addresses: [addr('陈宇', 'chen@example.com')], total: 1 } })], null)
    expect(within(row).getByText('GitHub')).toBeInTheDocument()
    expect(within(row).queryByText(/致：/)).not.toBeInTheDocument()
  })

  it('mark a local-only copy with a tooltip, and nothing else', async () => {
    const rows = renderList([email('local-sent:1', { localOnly: true, to: { addresses: [addr(null, 'a@b.c')], total: 1 } }), email('b')], null, 'one', true)
    const marker = within(rows[0]).getByRole('img', { name: '仅在本机' })
    expect(within(rows[1]).queryByRole('img', { name: '仅在本机' })).not.toBeInTheDocument()
    const { default: userEvent } = await import('@testing-library/user-event')
    await userEvent.hover(marker)
    expect(await screen.findByText('仅在本机，服务器上暂未找到副本', { selector: '[data-slot="tooltip-content"]' })).toBeInTheDocument()
  })
})

describe('history sync range footer', () => {
  it('shows synced date with load-older and adjust buttons in a single-account folder view', async () => {
    const { default: userEvent } = await import('@testing-library/user-event')
    const onLoadOlder = vi.fn()
    const onAdjustSyncRange = vi.fn()
    render(
      <EmailList
        title="收件箱" emails={[email('one')]} accounts={null} loading={false}
        syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
        hasMore={false} loadingMore={false} refreshing={false} stale={false} loadMoreError={null} error={null}
        filter="all" search="" selectedId={null} previewLines="one"
        onFilterChange={vi.fn()} onSelect={vi.fn()} onLoadMore={vi.fn()}
        historyCoverage={{
          syncedAfter: '2026-10-01',
          historyReachedEnd: false,
          canLoadOlder: true,
          onLoadOlder,
          onAdjustSyncRange,
        }}
      />,
    )
    expect(screen.getByText('仅同步了 2026-10-01 之后的邮件')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '加载更早' }))
    expect(onLoadOlder).toHaveBeenCalledOnce()
    await userEvent.click(screen.getByRole('button', { name: '调整同步范围' }))
    expect(onAdjustSyncRange).toHaveBeenCalledOnce()
  })

  it('omits load-older in multi-account views and hides footer once history reaches the end', () => {
    const { rerender } = render(
      <EmailList
        title="全部收件箱" emails={[email('one')]} accounts={null} loading={false}
        syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
        hasMore={false} loadingMore={false} refreshing={false} stale={false} loadMoreError={null} error={null}
        filter="all" search="" selectedId={null} previewLines="one"
        onFilterChange={vi.fn()} onSelect={vi.fn()} onLoadMore={vi.fn()}
        historyCoverage={{
          syncedAfter: '2026-10-01',
          historyReachedEnd: false,
          canLoadOlder: false,
          onAdjustSyncRange: vi.fn(),
        }}
      />,
    )
    expect(screen.getByText('仅同步了 2026-10-01 之后的邮件')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '加载更早' })).not.toBeInTheDocument()
    expect(screen.getByRole('button', { name: '调整同步范围' })).toBeInTheDocument()

    rerender(
      <EmailList
        title="全部收件箱" emails={[email('one')]} accounts={null} loading={false}
        syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
        hasMore={false} loadingMore={false} refreshing={false} stale={false} loadMoreError={null} error={null}
        filter="all" search="" selectedId={null} previewLines="one"
        onFilterChange={vi.fn()} onSelect={vi.fn()} onLoadMore={vi.fn()}
        historyCoverage={{
          syncedAfter: null,
          historyReachedEnd: true,
          canLoadOlder: false,
          onAdjustSyncRange: vi.fn(),
        }}
      />,
    )
    expect(screen.queryByText(/仅同步了/)).not.toBeInTheDocument()
  })
})

describe('offline ready marker', () => {
  it('marks only messages whose complete original is on this device', () => {
    const rows = renderList([
      email('ready', { offlineState: 'offlineReady' }),
      email('headers', { offlineState: 'headersOnly' }),
      email('missing', { offlineState: 'bodyUnavailable' }),
    ], null)
    expect(within(rows[0]).getByRole('img', { name: '已完整保存在本机' })).toBeInTheDocument()
    expect(within(rows[1]).queryByRole('img', { name: '已完整保存在本机' })).toBeNull()
    expect(within(rows[2]).queryByRole('img', { name: '已完整保存在本机' })).toBeNull()
  })

  it('keeps the check on local-only rows next to the on-device marker', () => {
    const [row] = renderList([email('local', { localOnly: true })], null)
    expect(within(row).getByRole('img', { name: '已完整保存在本机' })).toBeInTheDocument()
    expect(within(row).getByRole('img', { name: '仅在本机' })).toBeInTheDocument()
  })

  it('hides the check when the setting is off but keeps the local-only marker', () => {
    const [row] = renderList([email('quiet', { offlineState: 'offlineReady', localOnly: true })], null, 'one', false, { showOfflineMarker: false })
    expect(within(row).queryByRole('img', { name: '已完整保存在本机' })).toBeNull()
    expect(within(row).getByRole('img', { name: '仅在本机' })).toBeInTheDocument()
  })

  it('does not mark sender group rows', () => {
    const [row] = renderList([
      email('group', { senderGroup: { address: 'notifications@github.com', total: 3, unread: 1 } }),
    ], null)
    expect(within(row).queryByRole('img', { name: '已完整保存在本机' })).toBeNull()
  })

  it('pins the offline-ready check to the right end of the subject line while keeping attachments beside the subject', () => {
    const [row] = renderList([
      email('attached', { subject: '短主题', hasAttachment: true, offlineState: 'offlineReady' }),
    ], null)
    const attachment = within(row).getByLabelText('有附件')
    const offline = within(row).getByRole('img', { name: '已完整保存在本机' })
    expect(attachment).not.toHaveClass('ml-auto')
    expect(offline).toHaveClass('ml-auto')
    expect(attachment.compareDocumentPosition(offline) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
  })
})

describe('local folder empty states', () => {
  function renderEmpty(localFolderRole: 'trash' | 'other') {
    render(
      <EmailList
        title="资料" emails={[]} accounts={null} loading={false}
        syncStatus={{ phase: 'waiting', failure: null, windowCapped: false }}
        localFolderRole={localFolderRole}
        hasMore={false} loadingMore={false} refreshing={false} stale={false} loadMoreError={null} error={null}
        filter="all" search="" selectedId={null} previewLines="one"
        onFilterChange={vi.fn()} onSelect={vi.fn()} onLoadMore={vi.fn()}
      />,
    )
  }

  it('says what a local folder is for instead of promising a sync', () => {
    renderEmpty('other')
    expect(screen.getByText('这个文件夹里还没有邮件')).toBeInTheDocument()
    expect(screen.getByText('可以把邮件保存到这里，或在设置里导入 .eml / mbox 文件。')).toBeInTheDocument()
    expect(screen.queryByText('等待同步邮件…')).not.toBeInTheDocument()
  })

  it('explains an empty local Trash without sync wording', () => {
    renderEmpty('trash')
    expect(screen.getByText('回收站是空的')).toBeInTheDocument()
    expect(screen.getByText('删除的本地邮件会先放在这里，清空回收站后才会永久删除。')).toBeInTheDocument()
    expect(screen.queryByText(/同步/)).not.toBeInTheDocument()
  })
})

describe('focused inbox category rows, mode switcher, and category sub-view', () => {
  it('renders a category group row with icon, senders, unread dot, counts, zero hover actions, and opens on click', async () => {
    const { default: userEvent } = await import('@testing-library/user-event')
    const user = userEvent.setup()
    const onOpenCategory = vi.fn()
    const onSelect = vi.fn()
    const groupRow = email('notif-latest', {
      subject: 'PR #101 merged',
      preview: 'Checks passed',
      isRead: false,
      category: 'notifications',
      categoryGroup: {
        category: 'notifications',
        total: 4,
        unread: 2,
        senders: ['GitHub', 'Linear', 'Stripe'],
      },
    })
    render(
      <EmailList
        title="收件箱"
        emails={[groupRow]}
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
        onSelect={onSelect}
        onLoadMore={vi.fn()}
        onFlag={vi.fn()}
        onArchive={vi.fn()}
        onDelete={vi.fn()}
        canArchive={() => true}
        onOpenCategory={onOpenCategory}
      />,
    )
    const row = screen.getByRole('listitem')
    expect(row).toHaveAttribute('data-category-group', 'notifications')
    expect(row.querySelector('[data-slot="category-group-icon"]')).toBeInTheDocument()
    expect(within(row).getByText('通知')).toBeInTheDocument()
    expect(row.querySelector('[data-slot="bundle-count-pill"]')).toHaveTextContent('2 未读 / 4')
    expect(row.querySelector('[data-slot="bundle-chevron"]')).toBeInTheDocument()
    expect(within(row).getByText('GitHub、Linear、Stripe')).toBeInTheDocument()
    expect(within(row).getByLabelText('未读')).toBeInTheDocument()

    // Hovering a category group row never shows quick-action buttons.
    await user.hover(row)
    expect(within(row).queryByRole('button', { name: '归档' })).not.toBeInTheDocument()
    expect(within(row).queryByRole('button', { name: '删除' })).not.toBeInTheDocument()
    expect(within(row).queryByRole('button', { name: '标为已读' })).not.toBeInTheDocument()

    // Clicking opens the category sub-view with the representative newest email for split-reader preview.
    await user.click(row)
    expect(onOpenCategory).toHaveBeenCalledWith('notifications', groupRow)
    expect(onSelect).not.toHaveBeenCalled()
  })

  it('switches between Focused List and Simple List from the Inbox header preview popover', async () => {
    const { default: userEvent } = await import('@testing-library/user-event')
    const user = userEvent.setup()
    const onChange = vi.fn()
    const onOpenSettings = vi.fn()
    render(
      <EmailList
        title="收件箱"
        emails={[email('a')]}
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
        inboxViewControl={{
          value: 'focused',
          onChange,
          onOpenSettings,
          groupConversations: { checked: true, onChange: vi.fn() },
          autoGroupSenders: { checked: false, onChange: vi.fn() },
        }}
        onFilterChange={vi.fn()}
        onSelect={vi.fn()}
        onLoadMore={vi.fn()}
      />,
    )
    const heading = screen.getByRole('heading', { level: 1, name: '收件箱' })
    const trigger = screen.getByRole('button', { name: '切换收件箱视图模式' })
    expect(trigger.closest('h1')).toBeNull()
    expect(heading.querySelector('button')).toBeNull()
    expect(trigger).toHaveTextContent('聚焦')
    await user.click(trigger)
    const group = await screen.findByRole('radiogroup', { name: '选择您的收件箱视图' })
    const focusedOption = within(group).getByRole('radio', { name: /聚焦列表/ })
    const simpleOption = within(group).getByRole('radio', { name: /简洁列表/ })
    expect(focusedOption).toBeChecked()
    expect(simpleOption).not.toBeChecked()
    expect(screen.getByText('列表聚合搭配')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: '打开收件箱视图设置' }))
    expect(onOpenSettings).toHaveBeenCalledTimes(1)
    await user.click(trigger)
    await user.click(within(await screen.findByRole('radiogroup', { name: '选择您的收件箱视图' })).getByRole('radio', { name: /简洁列表/ }))
    expect(onChange).toHaveBeenCalledWith('simple')
  })

  it('uses a compact filter icon when inactive and an active pill with one-click clear when filtered', async () => {
    const { default: userEvent } = await import('@testing-library/user-event')
    const user = userEvent.setup()
    const onFilterChange = vi.fn()
    const { rerender } = render(
      <EmailList
        title="收件箱"
        emails={[email('a')]}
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
        onFilterChange={onFilterChange}
        onSelect={vi.fn()}
        onLoadMore={vi.fn()}
      />,
    )
    expect(screen.queryByRole('tab', { name: '全部' })).not.toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: '筛选邮件' }))
    await user.click(await screen.findByRole('menuitemcheckbox', { name: '仅看未读' }))
    expect(onFilterChange).toHaveBeenLastCalledWith('unread')

    rerender(
      <EmailList
        title="收件箱"
        emails={[email('a')]}
        accounts={null}
        loading={false}
        syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
        hasMore={false}
        loadingMore={false}
        refreshing={false}
        stale={false}
        loadMoreError={null}
        error={null}
        filter="unread"
        search=""
        selectedId={null}
        previewLines="one"
        onFilterChange={onFilterChange}
        onSelect={vi.fn()}
        onLoadMore={vi.fn()}
      />,
    )
    const activePill = screen.getByRole('button', { name: '筛选：仅看未读' })
    expect(activePill).toHaveTextContent('未读')
    await user.click(activePill)
    await user.click(await screen.findByRole('menuitemcheckbox', { name: '仅优先发件人' }))
    expect(onFilterChange).toHaveBeenLastCalledWith('priority')
    await user.click(screen.getByRole('button', { name: '清除筛选' }))
    expect(onFilterChange).toHaveBeenLastCalledWith('all')
    // Clearing via × keeps focus on the stable filter trigger button instead of dropping to document.body.
    expect(activePill).toHaveFocus()
  })

  it('shows back button, mark-all-read, and archive-all in the category sub-view header', async () => {
    const { default: userEvent } = await import('@testing-library/user-event')
    const user = userEvent.setup()
    const onBack = vi.fn()
    const onMarkAllRead = vi.fn()
    const onArchiveAll = vi.fn()
    render(
      <EmailList
        title="通知"
        emails={[email('n1', { isRead: false })]}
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
        categoryHeading={{
          category: 'notifications',
          title: '通知',
          backTitle: '收件箱',
          unreadCount: 1,
          onBack,
          onMarkAllRead,
          onArchiveAll,
        }}
        onFilterChange={vi.fn()}
        onSelect={vi.fn()}
        onLoadMore={vi.fn()}
      />,
    )
    await user.click(screen.getByRole('button', { name: '全部已读' }))
    expect(onMarkAllRead).toHaveBeenCalledTimes(1)
    await user.click(screen.getByRole('button', { name: '全部归档' }))
    expect(onArchiveAll).toHaveBeenCalledTimes(1)
    const back = screen.getByRole('button', { name: '返回收件箱' })
    expect(back).toHaveTextContent('')
    await user.click(back)
    expect(onBack).toHaveBeenCalledTimes(1)
  })

  it('keeps mark-all-read enabled when page 1 has 0 unread but more pages remain (countsKnown: false)', () => {
    render(
      <EmailList
        title="通知"
        emails={[email('n1', { isRead: true })]}
        accounts={null}
        loading={false}
        syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
        hasMore
        loadingMore={false}
        refreshing={false}
        stale={false}
        loadMoreError={null}
        error={null}
        filter="all"
        search=""
        selectedId={null}
        previewLines="one"
        categoryHeading={{
          category: 'notifications',
          title: '通知',
          backTitle: '收件箱',
          unreadCount: 0,
          countsKnown: false,
          onBack: vi.fn(),
          onMarkAllRead: vi.fn(),
          onArchiveAll: vi.fn(),
        }}
        onFilterChange={vi.fn()}
        onSelect={vi.fn()}
        onLoadMore={vi.fn()}
      />,
    )
    expect(screen.getByRole('button', { name: '全部已读' })).toBeEnabled()
  })

  it('folds category actions and Select into the More menu as the header narrows', async () => {
    const { default: userEvent } = await import('@testing-library/user-event')
    const user = userEvent.setup()
    const observers: { cb: ResizeObserverCallback; target: Element }[] = []
    class FakeResizeObserver {
      private cb: ResizeObserverCallback
      constructor(cb: ResizeObserverCallback) { this.cb = cb }
      observe(target: Element) { observers.push({ cb: this.cb, target }) }
      unobserve() {}
      disconnect() {}
    }
    const originalRO = globalThis.ResizeObserver
    globalThis.ResizeObserver = FakeResizeObserver as unknown as typeof ResizeObserver
    const emitWidth = (width: number) => {
      act(() => {
        for (const { cb, target } of observers) {
          cb([{ target, contentRect: { width } } as ResizeObserverEntry], {} as ResizeObserver)
        }
      })
    }
    try {
      const onMarkAllRead = vi.fn()
      const onArchiveAll = vi.fn()
      const onEnterSelect = vi.fn()
      render(
        <EmailList
          title="通知"
          emails={[email('n1', { isRead: false })]}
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
          selection={{
            active: false,
            count: 0,
            allSelected: false,
            unreadSelected: false,
            truncated: false,
            items: [],
            isSelected: () => false,
            start: vi.fn(),
            enter: onEnterSelect,
            exit: vi.fn(),
            toggle: vi.fn(),
            extend: vi.fn(),
            selectAll: vi.fn(),
            selectUnread: vi.fn(),
            deselectAll: vi.fn(),
            drop: vi.fn(),
            keep: vi.fn(),
            updateTags: vi.fn(),
          }}
          selectionActions={{
            onSelectAll: vi.fn(),
            onFlag: vi.fn(),
            archiveMode: 'archive',
            canArchiveItem: () => true,
            onArchive: vi.fn(),
            onDelete: vi.fn(),
            canMovePicked: false,
            canRestorePicked: false,
            canSavePicked: false,
            busy: false,
          }}
          categoryHeading={{
            category: 'notifications',
            title: '通知',
            backTitle: '收件箱',
            unreadCount: 1,
            onBack: vi.fn(),
            onMarkAllRead,
            onArchiveAll,
          }}
          onFilterChange={vi.fn()}
          onSelect={vi.fn()}
          onLoadMore={vi.fn()}
        />,
      )

      // Wide header (480px): all buttons inline, no overflow trigger.
      emitWidth(480)
      expect(screen.getByRole('button', { name: '全部已读' })).toBeInTheDocument()
      expect(screen.getByRole('button', { name: '全部归档' })).toBeInTheDocument()
      expect(screen.getByRole('button', { name: '选择' })).toBeInTheDocument()
      expect(screen.queryByRole('button', { name: '更多操作' })).not.toBeInTheDocument()

      // Medium narrow header (380px): category actions fold into `···`, Select stays inline.
      emitWidth(380)
      expect(screen.queryByRole('button', { name: '全部已读' })).not.toBeInTheDocument()
      expect(screen.queryByRole('button', { name: '全部归档' })).not.toBeInTheDocument()
      expect(screen.getByRole('button', { name: '选择' })).toBeInTheDocument()
      await user.click(screen.getByRole('button', { name: '更多操作' }))
      const mediumMenu = await screen.findByRole('menu')
      expect(within(mediumMenu).getByRole('menuitem', { name: '全部已读' })).toBeInTheDocument()
      expect(within(mediumMenu).getByRole('menuitem', { name: '全部归档' })).toBeInTheDocument()
      expect(within(mediumMenu).queryByRole('menuitem', { name: '选择' })).not.toBeInTheDocument()
      await user.click(within(mediumMenu).getByRole('menuitem', { name: '全部已读' }))
      expect(onMarkAllRead).toHaveBeenCalledTimes(1)

      // Tight header (300px): Select also folds into `···`, keeping filter button visible.
      emitWidth(300)
      expect(screen.queryByRole('button', { name: '选择' })).not.toBeInTheDocument()
      expect(screen.getByRole('button', { name: '筛选邮件' })).toBeInTheDocument()
      await user.click(screen.getByRole('button', { name: '更多操作' }))
      const tightMenu = await screen.findByRole('menu')
      await user.click(within(tightMenu).getByRole('menuitem', { name: '选择' }))
      expect(onEnterSelect).toHaveBeenCalledTimes(1)
    } finally {
      globalThis.ResizeObserver = originalRO
    }
  })

  it('shows replied marker on conversation rows outside sentView and suppresses redundant replied marker in sentView while keeping forwarded', () => {
    const threadEmail = email('thread-replied', {
      subject: '报价确认',
      isReplied: true,
      isForwarded: false,
      threadGroup: {
        conversationId: 'conv-turn',
        total: 2,
        unread: 0,
        participants: [
          { name: '王芳', address: 'wang@example.com', isSelf: false, hasUnread: false },
          { name: '我自己', address: 'me@example.com', isSelf: true, hasUnread: false },
        ],
        participantCount: 2,
        counterpart: { name: '王芳', address: 'wang@example.com' },
        members: [{
          id: 'thread-replied', accountId: 'acc-1', folderId: 'inbox',
          isRead: true, isStarred: false, archived: false, localOnly: false,
        }],
      },
    })
    const forwardedSentThread = email('thread-sent-fwd', {
      ...threadEmail,
      id: 'thread-sent-fwd',
      isReplied: true,
      isForwarded: true,
    })

    const { rerender } = render(
      <EmailList
        title="收件箱"
        emails={[threadEmail]}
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
      />,
    )
    const inboxRow = screen.getByRole('listitem')
    expect(within(inboxRow).getByRole('img', { name: '已回复' })).toBeInTheDocument()

    rerender(
      <EmailList
        title="已发送"
        sentView
        emails={[threadEmail, forwardedSentThread]}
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
      />,
    )
    const [sentRepliedRow, sentForwardedRow] = screen.getAllByRole('listitem')
    expect(within(sentRepliedRow).queryByRole('img', { name: '已回复' })).not.toBeInTheDocument()
    expect(within(sentForwardedRow).getByRole('img', { name: '已转发' })).toBeInTheDocument()
  })
})
