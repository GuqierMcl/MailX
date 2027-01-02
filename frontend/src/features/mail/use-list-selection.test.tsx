import { act, renderHook } from '@testing-library/react'
import { describe, expect, it } from 'vitest'
import type { EmailSummary } from '@/generated/accounts'
import { SELECTION_LIMIT, useListSelection } from './use-list-selection'

function email(id: string, overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    senderGroup: null,
    id, accountId: 'work', folderId: 'inbox', subject: id,
    from: { name: 'Lin', address: 'lin@example.com' }, preview: '', receivedAt: '2026-10-20T00:00:00Z',
    isRead: true, isStarred: false, hasAttachment: false, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', pendingChanges: false, matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false, ...overrides,
  }
}

const list = ['a', 'b', 'c', 'd', 'e'].map((id) => email(id))

function setup(emails = list, scope = 'inbox') {
  return renderHook(({ emails, scope }) => useListSelection(emails, scope), { initialProps: { emails, scope } })
}

const ids = (result: { current: { items: { id: string }[] } }) => result.current.items.map((item) => item.id).sort()

describe('list selection', () => {
  it('starts with only the clicked row, never the opened one', () => {
    const { result } = setup()
    expect(result.current.active).toBe(false)
    act(() => result.current.start(list[2]))
    expect(result.current.active).toBe(true)
    expect(ids(result)).toEqual(['c'])
  })

  it('toggles rows on and off', () => {
    const { result } = setup()
    act(() => result.current.enter())
    expect(result.current.count).toBe(0)
    act(() => result.current.toggle(list[0]))
    act(() => result.current.toggle(list[3]))
    expect(ids(result)).toEqual(['a', 'd'])
    act(() => result.current.toggle(list[0]))
    expect(ids(result)).toEqual(['d'])
    expect(result.current.isSelected('d')).toBe(true)
  })

  it('auto-exits when an implicit start() selection becomes empty via toggle or drop, but stays active after enter() or deselectAll()', () => {
    const { result } = setup()
    act(() => result.current.start(list[1]))
    expect(result.current.active).toBe(true)
    act(() => result.current.toggle(list[1]))
    expect(result.current.active).toBe(false)
    expect(result.current.count).toBe(0)

    // Batch action dropping every implicitly picked row also exits selection mode.
    act(() => result.current.start(list[1]))
    act(() => result.current.drop(['b']))
    expect(result.current.active).toBe(false)
    expect(result.current.count).toBe(0)

    // Clicking Deselect all explicitly upgrades the session so subsequent unchecks stay in selection mode.
    act(() => result.current.start(list[1]))
    act(() => result.current.deselectAll())
    expect(result.current.active).toBe(true)
    act(() => result.current.toggle(list[2]))
    act(() => result.current.toggle(list[2]))
    expect(result.current.active).toBe(true)
    expect(result.current.count).toBe(0)
    act(() => result.current.exit())

    act(() => result.current.enter())
    act(() => result.current.toggle(list[1]))
    act(() => result.current.toggle(list[1]))
    expect(result.current.active).toBe(true)
    expect(result.current.count).toBe(0)
  })

  it('picks the range from the last clicked row, in list order, both directions', () => {
    const { result } = setup()
    act(() => result.current.start(list[3]))
    act(() => result.current.extend(list[1], list))
    expect(ids(result)).toEqual(['b', 'c', 'd'])
    act(() => result.current.toggle(list[4]))
    act(() => result.current.extend(list[4], list))
    expect(ids(result)).toEqual(['b', 'c', 'd', 'e'])
  })

  it('silently drops rows that leave the list, but keeps ones that were never loaded', async () => {
    const { result, rerender } = setup()
    act(() => result.current.enter())
    await act(() => result.current.selectAll(async () => ({
      items: [...list, email('unloaded')].map(({ id, accountId, folderId, isRead, isStarred, archived, localOnly }) => ({ id, accountId, folderId, isRead, isStarred, archived, localOnly })),
      truncated: false,
    })))
    expect(result.current.count).toBe(6)
    expect(result.current.allSelected).toBe(true)
    rerender({ emails: list.filter((row) => row.id !== 'b'), scope: 'inbox' })
    expect(ids(result)).toEqual(['a', 'c', 'd', 'e', 'unloaded'])
    expect(result.current.active).toBe(true)
  })

  it('prefers the live row over the stored copy', () => {
    const { result, rerender } = setup()
    act(() => result.current.start(list[0]))
    rerender({ emails: [{ ...list[0], isRead: false }, ...list.slice(1)], scope: 'inbox' })
    expect(result.current.items[0].isRead).toBe(false)
  })

  it('clears and leaves the mode when the scope changes', () => {
    const { result, rerender } = setup()
    act(() => result.current.start(list[0]))
    rerender({ emails: list, scope: 'inbox:unread' })
    expect(result.current.active).toBe(false)
    expect(result.current.count).toBe(0)
  })

  it('ignores late select-all and unread results after regrouping an explicit selection', async () => {
    const { result } = setup()
    act(() => result.current.enter())
    act(() => result.current.toggle(list[0]))
    const load = async () => ({ items: list.slice(0, 2), truncated: false })
    await act(async () => {
      const pending = result.current.selectAll(load)
      const unread = result.current.selectUnread(load)
      result.current.keep([])
      await Promise.all([pending, unread])
    })
    expect(result.current.active).toBe(true)
    expect(ids(result)).toEqual([])
  })

  it('restores only original member IDs after suspension, including unloaded picks', async () => {
    const { result, rerender } = renderHook(({ emails, suspended }) => useListSelection(emails, 'one', suspended), {
      initialProps: { emails: list, suspended: false },
    })
    await act(() => result.current.selectAll(async () => ({ items: [...list, email('unloaded')], truncated: false })))
    rerender({ emails: list.slice(0, 1), suspended: true })
    expect(ids(result)).toEqual([])
    const group = email('fresh', { threadGroup: { conversationId: 'one', total: 3, unread: 0, participants: [], participantCount: 0, members: [email('fresh'), list[3], email('unloaded')] } })
    rerender({ emails: [group], suspended: false })
    expect(ids(result)).toEqual(['d', 'unloaded'])
    expect(result.current.allSelected).toBe(false)
  })

  it('ignores a select-all answer that arrives after the scope changed', async () => {
    const { result, rerender } = setup()
    act(() => result.current.enter())
    let answer!: (value: { items: never[]; truncated: boolean }) => void
    let pending!: Promise<void>
    act(() => { pending = result.current.selectAll(() => new Promise((resolve) => { answer = resolve })) })
    rerender({ emails: list, scope: 'sent' })
    await act(async () => {
      answer({ items: [], truncated: true })
      await pending
    })
    expect(result.current.active).toBe(false)
    expect(result.current.truncated).toBe(false)
  })

  it('never holds more than the limit and says so', () => {
    const many = Array.from({ length: SELECTION_LIMIT + 3 }, (_, index) => email(`m${index}`))
    const { result } = setup(many)
    act(() => result.current.start(many[0]))
    act(() => result.current.extend(many.at(-1)!, many))
    expect(result.current.count).toBe(SELECTION_LIMIT)
    expect(result.current.truncated).toBe(true)
  })

  it('can enter implicit selection mode via selectAll directly, and stays inactive when nothing is selectable', async () => {
    const { result } = setup()
    expect(result.current.active).toBe(false)
    await act(() => result.current.selectAll(async () => ({ items: [], truncated: false })))
    expect(result.current.active).toBe(false)

    await act(() => result.current.selectAll(async () => ({
      items: list.map(({ id, accountId, folderId, isRead, isStarred, archived, localOnly }) => ({ id, accountId, folderId, isRead, isStarred, archived, localOnly })),
      truncated: false,
    })))
    expect(result.current.active).toBe(true)
    expect(result.current.count).toBe(5)
    expect(result.current.allSelected).toBe(true)

    // Implicit session exits automatically once every picked row is dropped.
    act(() => result.current.drop(list.map((row) => row.id)))
    expect(result.current.active).toBe(false)
  })

  it('selects unread subset explicitly, clears unreadSelected on single toggle, and respects empty/stale responses', async () => {
    const mixed = [
      email('a', { isRead: false }),
      email('b', { isRead: true }),
      email('c', { isRead: false }),
    ]
    const { result, rerender } = renderHook(
      ({ emails, scope }) => useListSelection(emails, scope),
      { initialProps: { emails: mixed, scope: 'inbox' } },
    )

    // Inactive empty response stays inactive and returns null.
    let outcome: number | null = -1
    await act(async () => {
      outcome = await result.current.selectUnread(async () => ({ items: [], truncated: false }))
    })
    expect(outcome).toBeNull()
    expect(result.current.active).toBe(false)

    // Implicitly started session upgrades to explicit once selectUnread succeeds.
    act(() => result.current.start(mixed[1]))
    await act(async () => {
      outcome = await result.current.selectUnread(async () => ({
        items: [mixed[0], mixed[2]].map(({ id, accountId, folderId, isRead, isStarred, archived, localOnly }) => ({ id, accountId, folderId, isRead, isStarred, archived, localOnly })),
        truncated: false,
      }))
    })
    expect(outcome).toBe(2)
    expect(result.current.active).toBe(true)
    expect(result.current.allSelected).toBe(false)
    expect(result.current.unreadSelected).toBe(true)
    expect(ids(result)).toEqual(['a', 'c'])

    // Empty unread response while active returns 0 and leaves the existing selection intact.
    await act(async () => {
      outcome = await result.current.selectUnread(async () => ({ items: [], truncated: false }))
    })
    expect(outcome).toBe(0)
    expect(ids(result)).toEqual(['a', 'c'])
    expect(result.current.unreadSelected).toBe(true)

    // Toggling off one message clears unreadSelected; emptying stays in selection mode (explicit).
    act(() => result.current.toggle(mixed[0]))
    expect(result.current.unreadSelected).toBe(false)
    expect(ids(result)).toEqual(['c'])
    act(() => result.current.toggle(mixed[2]))
    expect(result.current.active).toBe(true)
    expect(result.current.count).toBe(0)

    // Stale async response after scope change is ignored and returns null.
    let answer!: (value: { items: Array<{ id: string; accountId: string; folderId: string; isRead: boolean; isStarred: boolean; archived: boolean; localOnly: boolean }>; truncated: boolean }) => void
    let pending!: Promise<number | null>
    act(() => {
      pending = result.current.selectUnread(() => new Promise((resolve) => { answer = resolve }))
    })
    rerender({ emails: mixed, scope: 'sent' })
    await act(async () => {
      answer({
        items: [{ id: 'a', accountId: 'work', folderId: 'inbox', isRead: false, isStarred: false, archived: false, localOnly: false }],
        truncated: true,
      })
      outcome = await pending
    })
    expect(outcome).toBeNull()
    expect(result.current.active).toBe(false)
    expect(result.current.truncated).toBe(false)
  })

  it('caps selectUnread at SELECTION_LIMIT and marks truncated', async () => {
    const many = Array.from({ length: SELECTION_LIMIT + 2 }, (_, index) => email(`u${index}`, { isRead: false }))
    const { result } = setup(many)
    act(() => result.current.enter())
    let count: number | null = null
    await act(async () => {
      count = await result.current.selectUnread(async () => ({
        items: many.map(({ id, accountId, folderId, isRead, isStarred, archived, localOnly }) => ({ id, accountId, folderId, isRead, isStarred, archived, localOnly })),
        truncated: false,
      }))
    })
    expect(count).toBe(SELECTION_LIMIT)
    expect(result.current.count).toBe(SELECTION_LIMIT)
    expect(result.current.unreadSelected).toBe(true)
    expect(result.current.truncated).toBe(true)
  })
})
