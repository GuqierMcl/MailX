import { describe, expect, it } from 'vitest'
import type { EmailSummary } from '@/generated/accounts'
import { displayOrder, initialExpandedIds, initialScrollTarget, neighborAfterRemoval } from './conversation-state'

function email(id: string, overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    senderGroup: null,
    id, accountId: 'account', folderId: 'inbox', subject: id,
    from: { name: '王芳', address: 'wang@example.com' }, preview: `预览 ${id}`,
    receivedAt: '2026-10-18T08:00:00.000Z', isRead: true, isStarred: false,
    hasAttachment: false, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', pendingChanges: false, matchSnippet: null,
    to: { addresses: [], total: 0 }, localOnly: false, archived: false, ...overrides,
  }
}

const expandedAll = (messages: EmailSummary[]) => new Set(messages.map((message) => message.id))

describe('initialScrollTarget', () => {
  it('lands on the first unread message when the conversation has any', () => {
    const messages = [email('m1'), email('m2', { isRead: false }), email('m3', { isRead: false })]
    expect(initialScrollTarget(messages, expandedAll(messages), 'm3')).toBe('m2')
  })

  it('lands on the entry message when everything is already read and preferEntry is true', () => {
    const messages = [email('m1'), email('m2'), email('m3')]
    expect(initialScrollTarget(messages, expandedAll(messages), 'm2')).toBe('m2')
  })

  it('lands on the newest expanded message when everything is read and preferEntry is false', () => {
    const messages = [email('m1'), email('m2'), email('m3')]
    expect(initialScrollTarget(messages, expandedAll(messages), 'm2', false)).toBe('m3')
  })

  it('lands on the newest message instead of the oldest when the entry card is collapsed', () => {
    const messages = [email('m1'), email('m2'), email('m3')]
    const expanded = new Set(['m1', 'm2'])
    expect(initialScrollTarget(messages, expanded, 'm3')).toBe('m2')
  })

  it('has no target when every card is collapsed', () => {
    const messages = [email('m1'), email('m2')]
    expect(initialScrollTarget(messages, new Set(), 'm2')).toBeNull()
  })

  it('has no target for an empty conversation', () => {
    expect(initialScrollTarget([], new Set(), 'm1')).toBeNull()
  })
})

describe('displayOrder', () => {
  const messages = [email('m1'), email('m2'), email('m3')]

  it('keeps the oldest first by default', () => {
    expect(displayOrder(messages, 'oldestFirst').map((message) => message.id)).toEqual(['m1', 'm2', 'm3'])
  })

  it('reverses only the newest-first order', () => {
    expect(displayOrder(messages, 'newestFirst').map((message) => message.id)).toEqual(['m3', 'm2', 'm1'])
    expect(displayOrder(messages, 'oldestFirst')).toBe(messages)
  })
})

describe('neighborAfterRemoval', () => {
  const messages = [email('m1'), email('m2'), email('m3')]
  const noneLost = () => false

  it('moves to the next card in chronological order', () => {
    expect(neighborAfterRemoval(messages, 'm2', noneLost, 'oldestFirst')?.id).toBe('m3')
    expect(neighborAfterRemoval(messages, 'm3', noneLost, 'oldestFirst')?.id).toBe('m2')
  })

  it('moves to the next card in the reversed order', () => {
    expect(neighborAfterRemoval(messages, 'm2', noneLost, 'newestFirst')?.id).toBe('m1')
    expect(neighborAfterRemoval(messages, 'm1', noneLost, 'newestFirst')?.id).toBe('m2')
  })

  it('skips messages that are already gone', () => {
    const lost = (id: string) => id === 'm3'
    expect(neighborAfterRemoval(messages, 'm2', lost, 'oldestFirst')?.id).toBe('m1')
    expect(neighborAfterRemoval(messages, 'm2', lost, 'newestFirst')?.id).toBe('m1')
  })

  it('has no neighbor when the removed message is unknown and nothing else survived', () => {
    expect(neighborAfterRemoval(messages, 'gone', () => true, 'oldestFirst')).toBeNull()
  })
})

describe('initialExpandedIds', () => {
  it('expands unread messages (capped at 5 latest) plus the opened entry under unreadAndLatest', () => {
    const thread = [
      email('m1'),
      email('m2', { isRead: false }),
      email('m3', { isRead: false }),
    ]
    expect(initialExpandedIds(thread, 'm3', 'unreadAndLatest')).toEqual(['m3', 'm2'])
    expect(initialExpandedIds(thread, 'm1', 'unreadAndLatest')).toEqual(['m1', 'm2', 'm3'])

    const manyUnread = Array.from({ length: 8 }, (_, index) => email(`u${index + 1}`, { isRead: false }))
    expect(initialExpandedIds(manyUnread, 'u8', 'unreadAndLatest')).toEqual(['u8', 'u4', 'u5', 'u6', 'u7'])
  })

  it('expands only the opened entry or newest message when all messages are read under unreadAndLatest', () => {
    const thread = [email('m1'), email('m2'), email('m3')]
    expect(initialExpandedIds(thread, 'm3', 'unreadAndLatest')).toEqual(['m3'])
    expect(initialExpandedIds(thread, 'm1', 'unreadAndLatest')).toEqual(['m1'])
    expect(initialExpandedIds(thread, 'm1', 'unreadAndLatest', false)).toEqual(['m3'])
    expect(initialExpandedIds(thread, 'missing', 'unreadAndLatest')).toEqual(['m3'])
  })

  it('expands the newest message alongside unread ones when preferEntry is false', () => {
    const thread = [
      email('m1', { isRead: true }),
      email('m2', { isRead: false }),
      email('m3', { isRead: true }),
    ]
    expect(initialExpandedIds(thread, 'm1', 'unreadAndLatest', false)).toEqual(['m3', 'm2'])
  })
})
