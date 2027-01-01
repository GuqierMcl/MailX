import { cleanup, fireEvent, render, screen, within } from '@/test/render'
import { act } from 'react'
import { DragDropProvider, useDragDropManager } from '@dnd-kit/react'
import { describe, expect, it, vi } from 'vitest'
import type { EmailSummary, ListDensity, PreviewLines, VerificationCodeStatus, WeekStartsOn } from '@/generated/accounts'
import { testViewport } from '@/test/viewport'
import { EmailList } from './email-list'
import { MemoizedEmailCard } from './email-card'
import type { MailDragData, MailDragItem } from './folder-dnd'
import { resolveSwipeAction } from './inbox-swipe'
import type { SelectionActions } from './selection-header'
import type { ListSelection } from './use-list-selection'
import type { VerificationCodes } from './use-verification-codes'

function email(index: number, overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    senderGroup: null,
    id: `m${index}`, accountId: 'work', folderId: 'inbox', subject: `主题 ${index}`,
    from: { name: 'GitHub', address: 'notifications@github.com' }, preview: '', receivedAt: '2026-10-20T00:00:00Z',
    isRead: true, isStarred: false, hasAttachment: false, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', pendingChanges: false, matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false, ...overrides,
  }
}

const many = (count: number) => Array.from({ length: count }, (_, index) => email(index))

type Options = {
  hasMore?: boolean
  loadingMore?: boolean
  loadMoreError?: string | null
  selectedId?: string | null
  listDensity?: ListDensity
  listDividers?: boolean
  previewLines?: PreviewLines
  groupByDate?: boolean
  weekStartsOn?: WeekStartsOn
  selection?: ListSelection
  selectionActions?: SelectionActions
}

function renderList(emails: EmailSummary[], options: Options = {}) {
  const onLoadMore = vi.fn()
  const onFilterChange = vi.fn()
  const onSelect = vi.fn()
  const list = (items: EmailSummary[], { hasMore = false, loadingMore = false, loadMoreError = null, selectedId = null, listDensity = 'default', listDividers, previewLines = 'one', groupByDate, weekStartsOn, selection, selectionActions }: Options) => (
    <EmailList
      title="全部收件箱" emails={items} accounts={null} loading={false}
      syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
      hasMore={hasMore} loadingMore={loadingMore} refreshing={false} stale={false} loadMoreError={loadMoreError} error={null}
      filter="all" search="" selectedId={selectedId} listDensity={listDensity} listDividers={listDividers} previewLines={previewLines}
      groupByDate={groupByDate} weekStartsOn={weekStartsOn}
      selection={selection} selectionActions={selectionActions}
      onFilterChange={onFilterChange} onSelect={onSelect} onLoadMore={onLoadMore}
    />
  )
  const { rerender } = render(list(emails, options))
  return {
    onLoadMore,
    rerenderList: (items: EmailSummary[], next: Options = {}) => rerender(list(items, { ...options, ...next })),
  }
}

const rows = () => within(screen.getByRole('list', { name: '邮件列表' })).queryAllByRole('listitem')
const viewport = () => document.querySelector<HTMLElement>('[data-slot="scroll-area-viewport"]')!

async function scrollTo(top: number) {
  await act(async () => {
    viewport().scrollTop = top
    viewport().dispatchEvent(new Event('scroll'))
  })
}

describe('virtualized mail list', () => {
  it('renders only a window of a long list', () => {
    testViewport.height = 600
    renderList(many(500))
    expect(rows().length).toBeGreaterThan(0)
    expect(rows().length).toBeLessThan(40)
    expect(rows()[0]).toHaveTextContent('主题 0')
  })

  it('numbers every row against the whole list', () => {
    testViewport.height = 600
    renderList(many(500))
    for (const [index, row] of rows().entries()) {
      expect(row).toHaveAttribute('aria-setsize', '500')
      expect(row).toHaveAttribute('aria-posinset', String(index + 1))
    }
  })

  it('keeps the selected row mounted after scrolling far away', async () => {
    testViewport.height = 600
    renderList(many(500), { selectedId: 'm3' })
    await scrollTo(30000)
    expect(rows().some((row) => row.textContent?.includes('主题 3'))).toBe(true)
    expect(rows().some((row) => row.textContent?.includes('主题 0'))).toBe(false)
    expect(rows().length).toBeLessThan(40)
  })

  it('asks for the next page near the end, once the list has more', async () => {
    testViewport.height = 600
    const { onLoadMore } = renderList(many(500), { hasMore: true })
    expect(onLoadMore).not.toHaveBeenCalled()
    await scrollTo(1_000_000)
    expect(onLoadMore).toHaveBeenCalled()
  })

  it.each([
    ['a load is already running', { loadingMore: true }],
    ['the last load failed', { loadMoreError: '操作未完成，请重试。' }],
    ['there is nothing more to load', { hasMore: false }],
  ] as const)('does not auto-load when %s', async (_, options) => {
    testViewport.height = 600
    const { onLoadMore } = renderList(many(500), { hasMore: true, ...options })
    await scrollTo(1_000_000)
    expect(onLoadMore).not.toHaveBeenCalled()
    cleanup()
  })

  it('reserves the same preview height for rows with and without a preview', () => {
    renderList([email(0, { preview: '这是预览' }), email(1)], { previewLines: 'two' })
    const slots = rows().map((row) => row.querySelector('p')!)
    expect(slots[0]).toHaveTextContent('这是预览')
    expect(slots[1]).toBeEmptyDOMElement()
    for (const slot of slots) expect(slot).toHaveClass('h-8', 'overflow-hidden', 'line-clamp-2')
  })

  it('reserves no preview slot when previews are off', () => {
    renderList([email(0, { preview: '这是预览' })], { previewLines: 'none' })
    expect(rows()[0].querySelector('p')).toBeNull()
  })

  it('adjusts row padding, avatar size and total list height across density modes', () => {
    const items = [email(0), email(1), email(2)]
    const { rerenderList } = renderList(items, { listDensity: 'comfortable', groupByDate: false })
    const listHeight = () => parseFloat((screen.getByRole('list', { name: '邮件列表' }) as HTMLElement).style.height)
    const comfortableHeight = listHeight()
    expect(rows()[0].querySelector('.mail-row-surface')).toHaveClass('py-3')
    expect(rows()[0].querySelector('[data-slot="avatar"]')).not.toHaveClass('size-7')

    rerenderList(items, { listDensity: 'default', groupByDate: false })
    const defaultHeight = listHeight()
    expect(rows()[0].querySelector('.mail-row-surface')).toHaveClass('py-2')
    expect(defaultHeight).toBeLessThan(comfortableHeight)

    rerenderList(items, { listDensity: 'compact', groupByDate: false })
    const compactHeight = listHeight()
    expect(rows()[0].querySelector('.mail-row-surface')).toHaveClass('py-1.5')
    expect(rows()[0].querySelector('[data-slot="avatar"]')).toHaveClass('size-7')
    expect(compactHeight).toBeLessThan(defaultHeight)
  })
})

describe('date headings in the virtualized list', () => {
  const monday = new Date(2026, 10, 23, 12)
  const receivedOn = (index: number, day: number, hour: number) => email(index, {
    receivedAt: new Date(2026, 10, day, hour).toISOString(),
  })
  const headingTexts = () => Array.from(document.querySelectorAll('[data-slot="email-date-heading"]'), (heading) => heading.textContent)

  it('updates the groups for a different week start and can return to a flat list', () => {
    vi.useFakeTimers({ now: monday, toFake: ['Date'] })
    try {
      const emails = [receivedOn(0, 23, 9), receivedOn(1, 22, 9), receivedOn(2, 21, 9)]
      const { rerenderList } = renderList(emails, { selectedId: 'm2' })
      expect(headingTexts()).toEqual(['今天', '昨天', '上周'])

      const rowButton = within(rows()[2]).getByRole('button')
      act(() => { rowButton.focus() })
      rerenderList(emails, { weekStartsOn: 'saturday' })
      expect(headingTexts()).toEqual(['今天', '昨天', '本周'])
      expect(rowButton).toHaveAccessibleDescription('本周')
      expect(rowButton).toHaveFocus()
      expect(rows()[2]).toHaveAttribute('aria-current', 'true')
      expect(rows()[1].querySelector('time')).toHaveTextContent('09:00')

      rerenderList(emails, { groupByDate: false })
      expect(headingTexts()).toEqual([])
      expect(rowButton).not.toHaveAttribute('aria-description')
      expect(rowButton).toHaveFocus()
      expect(rows()[1].querySelector('time')).toHaveTextContent('昨天')
    } finally {
      vi.useRealTimers()
    }
  })

  it('extends the current group when the next page starts in it and numbers only emails', () => {
    vi.useFakeTimers({ now: monday, toFake: ['Date'] })
    try {
      const firstPage = [receivedOn(0, 23, 9), receivedOn(1, 22, 9)]
      const { rerenderList } = renderList(firstPage, { hasMore: true })
      expect(headingTexts()).toEqual(['今天', '昨天'])

      const nextPage = [receivedOn(2, 22, 8), receivedOn(3, 21, 9)]
      rerenderList([...firstPage, ...nextPage], { hasMore: false })
      expect(headingTexts()).toEqual(['今天', '昨天', '上周'])
      expect(rows()).toHaveLength(4)
      for (const [index, row] of rows().entries()) {
        expect(row).toHaveAttribute('aria-setsize', '4')
        expect(row).toHaveAttribute('aria-posinset', String(index + 1))
      }
    } finally {
      vi.useRealTimers()
    }
  })

  it('moves the current groups forward at local midnight', () => {
    vi.useFakeTimers({ now: new Date(2026, 10, 23, 23, 59, 59, 500) })
    try {
      renderList([receivedOn(0, 23, 9), receivedOn(1, 22, 9)])
      expect(headingTexts()).toEqual(['今天', '昨天'])

      act(() => { vi.advanceTimersByTime(500) })
      expect(headingTexts()).toEqual(['昨天', '上周'])
    } finally {
      vi.useRealTimers()
    }
  })

  it('renders optional row dividers without changing list height, skipping headings and hiding next to selected or picked rows', () => {
    vi.useFakeTimers({ now: monday, toFake: ['Date'] })
    try {
      const flat = [email(0), email(1), email(2)]
      const dividers = () => Array.from(document.querySelectorAll<HTMLElement>('[data-slot="mail-list-divider"]'))
      const listHeight = () => (screen.getByRole('list', { name: '邮件列表' }) as HTMLElement).style.height

      const { rerenderList } = renderList(flat, { groupByDate: false })
      const heightWithoutDividers = listHeight()
      expect(dividers()).toHaveLength(0)

      rerenderList(flat, { groupByDate: false, listDividers: true })
      expect(listHeight()).toBe(heightWithoutDividers)
      expect(dividers()).toHaveLength(2)
      expect(dividers().every((node) => !node.hasAttribute('data-hidden'))).toBe(true)

      rerenderList(flat, { groupByDate: false, listDividers: true, selectedId: 'm1' })
      expect(dividers().every((node) => node.hasAttribute('data-hidden'))).toBe(true)

      rerenderList(flat, { groupByDate: false, listDividers: true, selectedId: 'm0' })
      expect(dividers()[0]).toHaveAttribute('data-hidden')
      expect(dividers()[1]).not.toHaveAttribute('data-hidden')

      const selection: ListSelection = {
        active: true,
        count: 1,
        items: [],
        isSelected: (id) => id === 'm2',
        allSelected: false,
        unreadSelected: false,
        truncated: false,
        start: vi.fn(),
        enter: vi.fn(),
        exit: vi.fn(),
        toggle: vi.fn(),
        extend: vi.fn(),
        deselectAll: vi.fn(),
        selectAll: vi.fn(),
        selectUnread: vi.fn(),
        drop: vi.fn(),
        keep: vi.fn(),
        updateTags: vi.fn(),
      }
      const selectionActions: SelectionActions = {
        onSelectAll: vi.fn(),
        onFlag: vi.fn(),
        archiveMode: 'archive',
        canArchiveItem: () => false,
        onArchive: vi.fn(),
        onDelete: vi.fn(),
        canMovePicked: false,
        canRestorePicked: false,
        canSavePicked: false,
        busy: false,
      }
      rerenderList(flat, { groupByDate: false, listDividers: true, selectedId: 'm0', selection, selectionActions })
      // In selection mode, the opened highlight steps aside; only dividers adjacent to picked rows hide.
      expect(dividers()[0]).not.toHaveAttribute('data-hidden')
      expect(dividers()[1]).toHaveAttribute('data-hidden')

      const grouped = [receivedOn(0, 23, 10), receivedOn(1, 23, 9), receivedOn(2, 22, 9)]
      rerenderList(grouped, { groupByDate: true, listDividers: true, selectedId: null, selection: undefined, selectionActions: undefined })
      expect(headingTexts()).toEqual(['今天', '昨天'])
      expect(dividers()).toHaveLength(1)
    } finally {
      vi.useRealTimers()
    }
  })
})

describe('scroll performance optimizations', () => {
  it('suppresses synthetic hover actions and warmup while scrolling, preserves keyboard focus, and wakes after idle', () => {
    vi.useFakeTimers()
    const originalElementFromPoint = document.elementFromPoint
    let hitTarget: Element | null = null
    document.elementFromPoint = vi.fn(() => hitTarget)
    try {
      testViewport.height = 600
      const onWarmBody = vi.fn()
      const onPrefetchEmail = vi.fn()
      const items = many(100).map((item) => ({ ...item, bodyState: 'missing' as const }))
      render(
        <EmailList
          title="全部收件箱" emails={items} accounts={null} loading={false}
          syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
          hasMore={false} loadingMore={false} refreshing={false} stale={false} loadMoreError={null} error={null}
          filter="all" search="" selectedId={null} previewLines="one" groupByDate={false}
          onWarmBody={onWarmBody} onPrefetchEmail={onPrefetchEmail}
          onFlag={vi.fn()} onArchive={vi.fn()} canArchive={() => true} onDelete={vi.fn()}
          onFilterChange={vi.fn()} onSelect={vi.fn()} onLoadMore={vi.fn()}
        />,
      )
      const list = screen.getByRole('list', { name: '邮件列表' })
      const firstRow = rows()[0]!
      const secondRow = rows()[1]!

      // Keyboard focus opens the toolbar and must stay open even when a scroll occurs.
      act(() => {
        fireEvent.keyDown(firstRow, { key: 'ArrowDown' })
        within(firstRow).getByRole('button').focus()
      })
      expect(firstRow.querySelector('[data-slot="email-quick-actions"]')).toBeInTheDocument()

      // Active scrolling marks `data-list-scrolling` and suppresses synthetic pointer hover on passing rows.
      act(() => {
        viewport().scrollTop = 74
        viewport().dispatchEvent(new Event('scroll'))
      })
      expect(list).toHaveAttribute('data-list-scrolling')
      expect(firstRow.querySelector('[data-slot="email-quick-actions"]')).toBeInTheDocument()

      hitTarget = secondRow
      act(() => {
        fireEvent.mouseEnter(secondRow, { clientX: 200, clientY: 120 })
        fireEvent.mouseMove(secondRow, { clientX: 202, clientY: 120 })
      })
      expect(secondRow.querySelector('[data-slot="email-quick-actions"]')).not.toBeInTheDocument()
      act(() => { vi.advanceTimersByTime(100) })
      expect(onWarmBody).not.toHaveBeenCalled()
      expect(onPrefetchEmail).not.toHaveBeenCalled()

      // Once scrolling goes idle (120ms), `data-list-scrolling` clears and wakes the row under the pointer.
      act(() => { vi.advanceTimersByTime(25) })
      expect(list).not.toHaveAttribute('data-list-scrolling')
      expect(secondRow.querySelector('[data-slot="email-quick-actions"]')).toBeInTheDocument()
      act(() => { vi.advanceTimersByTime(160) })
      expect(onPrefetchEmail).toHaveBeenCalledWith(items[1])
      expect(onWarmBody).toHaveBeenCalledWith('m1')
    } finally {
      document.elementFromPoint = originalElementFromPoint
      vi.useRealTimers()
    }
  })

  it('requests verification codes immediately on mount, debounces rapid scroll steps, and flushes after idle', () => {
    vi.useFakeTimers()
    try {
      testViewport.height = 600
      const requestVisible = vi.fn()
      const verification: VerificationCodes = {
        status: () => undefined,
        requestVisible,
        copy: vi.fn().mockResolvedValue(undefined),
        busy: () => false,
        copied: () => false,
      }
      render(
        <EmailList
          title="全部收件箱" emails={many(500)} accounts={null} loading={false}
          syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
          hasMore={false} loadingMore={false} refreshing={false} stale={false} loadMoreError={null} error={null}
          filter="all" search="" selectedId={null} previewLines="one" groupByDate={false}
          verification={verification}
          onFilterChange={vi.fn()} onSelect={vi.fn()} onLoadMore={vi.fn()}
        />,
      )
      // Initial mount requests immediately without waiting for any debounce timer.
      expect(requestVisible).toHaveBeenCalledTimes(1)
      expect(requestVisible.mock.calls[0]![0].some((t: { emailId: string }) => t.emailId === 'm0')).toBe(true)

      // Rapid scroll steps during active scroll do not spam `requestVisible`.
      for (const offset of [600, 1200, 2400, 4800]) {
        act(() => {
          viewport().scrollTop = offset
          viewport().dispatchEvent(new Event('scroll'))
          vi.advanceTimersByTime(40)
        })
      }
      expect(requestVisible).toHaveBeenCalledTimes(1)

      // Once scrolling settles, the final visible viewport flushes once.
      act(() => { vi.advanceTimersByTime(150) })
      expect(requestVisible).toHaveBeenCalledTimes(2)
      const settledIds = requestVisible.mock.calls[1]![0].map((t: { emailId: string }) => t.emailId)
      expect(settledIds).not.toContain('m0')
      expect(settledIds.length).toBeGreaterThan(0)
    } finally {
      vi.useRealTimers()
    }
  })

  it('memoizes unchanged EmailCards across verification controller refreshes for other rows and keeps DOM refs stable on scroll', () => {
    const item = email(0, { watchReplyUntil: new Date(2026, 9, 21, 9, 0, 0).toISOString() })
    const refCallback = vi.fn()
    const statusSpy = vi.fn<(id: string) => VerificationCodeStatus | undefined>()
    const copy = vi.fn().mockResolvedValue(undefined)
    const reportFailure = vi.fn()
    const mkVerification = (status: VerificationCodeStatus | undefined): VerificationCodes => {
      statusSpy.mockReturnValue(status)
      return {
        status: statusSpy,
        requestVisible: vi.fn(),
        copy,
        busy: () => false,
        copied: () => false,
        reportFailure,
      }
    }
    const onRowSelect = vi.fn()
    const dayOne = new Date(2026, 9, 20, 0, 0, 0).getTime()
    const dayTwo = new Date(2026, 9, 21, 0, 0, 0).getTime()
    const baseProps = {
      email: item,
      sentView: false,
      account: null,
      selected: false,
      previewLines: 'one' as const,
      index: 0,
      count: 10,
      offsetY: 0,
      locale: 'zh-CN',
      todayStartMs: dayOne,
      timeLabel: '09:00',
      ref: refCallback,
      onRowSelect,
      verificationToken: '',
    }

    const { rerender } = render(<MemoizedEmailCard {...baseProps} verification={mkVerification(undefined)} />)
    const initialStatusCalls = statusSpy.mock.calls.length
    expect(initialStatusCalls).toBeGreaterThan(0)
    expect(refCallback).toHaveBeenCalledTimes(1)
    expect(refCallback).toHaveBeenLastCalledWith(expect.any(HTMLDivElement))
    const badge = document.querySelector('[data-slot="watch-reply-active-badge"]')!
    expect(badge.textContent).toContain('明天')

    // A new `verification` object where this row's token and copy/reportFailure identities
    // did not change must bail out via `MemoizedEmailCard` (no inner render calls `statusSpy`).
    rerender(<MemoizedEmailCard {...baseProps} verification={mkVerification(undefined)} />)
    expect(statusSpy).toHaveBeenCalledTimes(initialStatusCalls)
    expect(refCallback).toHaveBeenCalledTimes(1)

    // When this row's own token changes (or `offsetY` changes), it re-renders cleanly
    // while `setRowNode` stays stable (still zero ref detach/reattach cycles!).
    rerender(
      <MemoizedEmailCard
        {...baseProps}
        offsetY={74}
        verification={mkVerification({ emailId: 'm0', state: 'ready', code: '123456', recognitionId: 'rec-1' })}
        verificationToken={'123456\x00rec-1\x000\x000'}
      />,
    )
    const callsAfterTokenChange = statusSpy.mock.calls.length
    expect(callsAfterTokenChange).toBeGreaterThan(initialStatusCalls)
    expect(refCallback).toHaveBeenCalledTimes(1)
    expect(screen.getByText('123456')).toBeInTheDocument()

    // Advancing `todayStartMs` across local midnight re-renders inline scheduled badges ("明天" -> "今天").
    rerender(
      <MemoizedEmailCard
        {...baseProps}
        offsetY={74}
        todayStartMs={dayTwo}
        verification={mkVerification({ emailId: 'm0', state: 'ready', code: '123456', recognitionId: 'rec-1' })}
        verificationToken={'123456\x00rec-1\x000\x000'}
      />,
    )
    expect(statusSpy.mock.calls.length).toBeGreaterThan(callsAfterTokenChange)
    expect(document.querySelector('[data-slot="watch-reply-active-badge"]')!.textContent).toContain('今天')
    expect(refCallback).toHaveBeenCalledTimes(1)
  })

  it('wakes quick actions after a small scroll on a mouse-clicked row under the resting pointer', () => {
    vi.useFakeTimers()
    const originalElementFromPoint = document.elementFromPoint
    let hitTarget: Element | null = null
    document.elementFromPoint = vi.fn(() => hitTarget)
    try {
      testViewport.height = 600
      const items = many(50)
      render(
        <EmailList
          title="全部收件箱" emails={items} accounts={null} loading={false}
          syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
          hasMore={false} loadingMore={false} refreshing={false} stale={false} loadMoreError={null} error={null}
          filter="all" search="" selectedId={null} previewLines="one" groupByDate={false}
          onFlag={vi.fn()} onArchive={vi.fn()} canArchive={() => true} onDelete={vi.fn()}
          onFilterChange={vi.fn()} onSelect={vi.fn()} onLoadMore={vi.fn()}
        />,
      )
      const firstRow = rows()[0]!
      hitTarget = firstRow

      // Simulate hovering and mouse-clicking the row (which gives DOM focus with keyboardFocus=false).
      act(() => {
        fireEvent.mouseEnter(firstRow, { clientX: 180, clientY: 30 })
        fireEvent.pointerDown(firstRow)
        within(firstRow).getByRole('button').focus()
        fireEvent.pointerUp(firstRow)
        fireEvent.click(firstRow)
      })
      expect(firstRow.querySelector('[data-slot="email-quick-actions"]')).toBeInTheDocument()

      // Small scroll dismisses actions while scrolling (since focus came from pointer, not keyboard).
      act(() => {
        viewport().scrollTop = 10
        viewport().dispatchEvent(new Event('scroll'))
      })
      act(() => { vi.advanceTimersByTime(150) })
      // Once scroll settles (120ms) with pointer still over the clicked row, actions wake cleanly.
      expect(firstRow.querySelector('[data-slot="email-quick-actions"]')).toBeInTheDocument()
    } finally {
      document.elementFromPoint = originalElementFromPoint
      vi.useRealTimers()
    }
  })

  it('keeps EmailList readable and reports failure via FailureBoundary if verification.status throws', () => {
    const consoleError = vi.spyOn(console, 'error').mockImplementation(() => undefined)
    try {
      const reportFailure = vi.fn()
      const onSelect = vi.fn()
      const verification: VerificationCodes = {
        status: () => { throw new Error('status crash') },
        requestVisible: vi.fn(),
        copy: vi.fn().mockResolvedValue(undefined),
        busy: () => false,
        copied: () => false,
        reportFailure,
      }
      render(
        <EmailList
          title="全部收件箱" emails={[email(0, { preview: 'Hello body' })]} accounts={null} loading={false}
          syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
          hasMore={false} loadingMore={false} refreshing={false} stale={false} loadMoreError={null} error={null}
          filter="all" search="" selectedId={null} previewLines="one" groupByDate={false}
          verification={verification}
          onFilterChange={vi.fn()} onSelect={onSelect} onLoadMore={vi.fn()}
        />,
      )
      expect(screen.getByText('主题 0')).toBeInTheDocument()
      expect(screen.getByText('Hello body')).toBeInTheDocument()
      expect(reportFailure).toHaveBeenCalledWith('verificationCode')
      fireEvent.click(screen.getByText('主题 0'))
      expect(onSelect).toHaveBeenCalledWith(expect.objectContaining({ id: 'm0' }))
    } finally {
      consoleError.mockRestore()
    }
  })

  it('updates multi-selection drag payload on picked rows, disables empty/local-only selection drag, and matches swipe DOM labels', () => {
    const items = [email(0), email(1), email(2)]
    const managerRef: { current: ReturnType<typeof useDragDropManager> } = { current: null }
    function CaptureManager() {
      managerRef.current = useDragDropManager()
      return null
    }
    const mkSelection = (pickedIds: string[], selectionItems: MailDragItem[]): ListSelection => ({
      active: true,
      count: selectionItems.length,
      items: selectionItems.map((it) => ({
        id: it.id,
        accountId: it.accountId,
        folderId: it.folderId,
        isRead: it.isRead ?? true,
        isStarred: it.isStarred ?? false,
        archived: it.archived ?? false,
        localOnly: it.localOnly ?? false,
      })),
      isSelected: (id) => pickedIds.includes(id),
      allSelected: false,
      unreadSelected: false,
      truncated: false,
      start: vi.fn(),
      enter: vi.fn(),
      exit: vi.fn(),
      toggle: vi.fn(),
      extend: vi.fn(),
      deselectAll: vi.fn(),
      selectAll: vi.fn(),
      selectUnread: vi.fn(),
      drop: vi.fn(),
      keep: vi.fn(),
      updateTags: vi.fn(),
    })
    const selectionActions: SelectionActions = {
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
    }
    const renderWithSelection = (selection?: ListSelection) => (
      <DragDropProvider>
        <CaptureManager />
        <EmailList
          title="全部收件箱" emails={items} accounts={null} loading={false}
          syncStatus={{ phase: 'idle', failure: null, windowCapped: false }}
          hasMore={false} loadingMore={false} refreshing={false} stale={false} loadMoreError={null} error={null}
          filter="all" search="" selectedId={null} previewLines="one" groupByDate={false}
          canDragEmails
          selection={selection}
          selectionActions={selection ? selectionActions : undefined}
          swipe={{ swipeLeft: 'delete', swipeRight: 'read', onReaderAction: vi.fn() }}
          onFlag={vi.fn()} onArchive={vi.fn()} canArchive={() => true} onDelete={vi.fn()}
          onFilterChange={vi.fn()} onSelect={vi.fn()} onLoadMore={vi.fn()}
        />
      </DragDropProvider>
    )

    // 1. Outside selection mode: rendered swipe DOM labels match `resolveSwipeAction` labels 1:1.
    const { rerender } = render(renderWithSelection(undefined))
    const row0 = rows()[0]!
    const expectedLeft = resolveSwipeAction(items[0]!, 'delete', { onDelete: vi.fn() }, vi.fn())
    const expectedRight = resolveSwipeAction(items[0]!, 'read', { onFlag: vi.fn() }, vi.fn())
    expect(row0).toHaveAttribute('data-swipe-left', expectedLeft!.label)
    expect(row0).toHaveAttribute('data-swipe-right', expectedRight!.label)

    // 2. In selection mode: picked row carries multi-selection payload and updates on equal-count replacement.
    const selAB = mkSelection(['m0', 'm1'], [
      { id: 'm0', accountId: 'work', folderId: 'inbox' },
      { id: 'm1', accountId: 'work', folderId: 'inbox' },
    ])
    rerender(renderWithSelection(selAB))
    const drag0 = managerRef.current?.registry.draggables.get('mail-drag:m0')
    expect(drag0?.disabled).toBe(false)
    expect((drag0?.data as MailDragData | undefined)?.fromSelection).toBe(true)
    expect((drag0?.data as MailDragData | undefined)?.items.map((x) => x.id)).toEqual(['m0', 'm1'])

    const selAC = mkSelection(['m0', 'm2'], [
      { id: 'm0', accountId: 'work', folderId: 'inbox' },
      { id: 'm2', accountId: 'work', folderId: 'inbox' },
    ])
    rerender(renderWithSelection(selAC))
    const drag0After = managerRef.current?.registry.draggables.get('mail-drag:m0')
    expect((drag0After?.data as MailDragData | undefined)?.items.map((x) => x.id)).toEqual(['m0', 'm2'])

    // 3. Selection containing only localOnly items has no payload, so the picked row
    // registers no draggable at all (drag stays off, registration is lazy).
    const selLocalOnly = mkSelection(['m0'], [{ id: 'm0', accountId: 'work', folderId: 'inbox', localOnly: true }])
    rerender(renderWithSelection(selLocalOnly))
    expect(managerRef.current?.registry.draggables.get('mail-drag:m0')).toBeUndefined()
  })
})
