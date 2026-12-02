import { describe, expect, it } from 'vitest'
import type { EmailSummary } from '@/generated/accounts'
import { initialScrollTarget } from './conversation-state'

function email(id: string, overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    senderGroup: null,
    id, accountId: 'account', folderId: 'inbox', subject: id,
    from: { name: '王芳', address: 'wang@example.com' }, preview: `预览 ${id}`,
    receivedAt: '2026-10-18T08:00:00.000Z', isRead: true, isStarred: false,
    hasAttachment: false, bodyState: 'ready', previewState: 'ready', pendingChanges: false, matchSnippet: null,
    to: { addresses: [], total: 0 }, localOnly: false, archived: false, ...overrides,
  }
}

const expandedAll = (messages: EmailSummary[]) => new Set(messages.map((message) => message.id))

describe('initialScrollTarget', () => {
  it('lands on the first unread message when the conversation has any', () => {
    const messages = [email('m1'), email('m2', { isRead: false }), email('m3', { isRead: false })]
    expect(initialScrollTarget(messages, expandedAll(messages), 'm3')).toBe('m2')
  })

  it('lands on the entry message when everything is already read', () => {
    const messages = [email('m1'), email('m2'), email('m3')]
    expect(initialScrollTarget(messages, expandedAll(messages), 'm2')).toBe('m2')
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
