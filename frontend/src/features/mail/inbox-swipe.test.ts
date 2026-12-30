import { describe, expect, it, vi } from 'vitest'
import type { EmailSummary, SwipeAction } from '@/generated/accounts'
import { emailMenuActions } from './email-menu-actions'
import { resolveSwipeAction, resolveSwipeVisual, type SwipeCallbacks, type SwipeVisualCapabilities } from './inbox-swipe'

function makeEmail(overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    id: 'm1',
    accountId: 'a1',
    folderId: 'inbox',
    subject: 'Hello',
    from: { name: 'Alice', address: 'alice@example.test' },
    to: { addresses: [{ name: 'Me', address: 'me@example.test' }], total: 1 },
    receivedAt: '2026-10-20T00:00:00Z',
    preview: 'Body preview',
    isRead: false,
    isStarred: false,
    hasAttachment: false,
    bodyState: 'ready',
    previewState: 'ready',
    offlineState: 'offlineReady',
    pendingChanges: false,
    matchSnippet: null,
    localOnly: false,
    archived: false,
    senderGroup: null,
    ...overrides,
  }
}

function makeCallbacks(overrides: Partial<SwipeCallbacks> = {}): SwipeCallbacks {
  return {
    onFlag: vi.fn(),
    onArchive: vi.fn(),
    canArchive: () => true,
    onSnooze: vi.fn(),
    onUnsnooze: vi.fn(),
    canSnooze: () => true,
    onSetAside: vi.fn(),
    onUnsetAside: vi.fn(),
    canSetAside: () => true,
    onDelete: vi.fn(),
    ...overrides,
  }
}

function capsFrom(email: EmailSummary, callbacks: SwipeCallbacks): SwipeVisualCapabilities {
  const canArchive = callbacks.canArchive?.(email) ?? false
  const canSnooze = callbacks.canSnooze?.(email) ?? callbacks.canArchive?.(email) ?? false
  const canSetAside = callbacks.canSetAside?.(email) ?? callbacks.canSnooze?.(email) ?? callbacks.canArchive?.(email) ?? false
  return {
    hasFlag: Boolean(callbacks.onFlag),
    hasArchive: Boolean(callbacks.onArchive),
    canArchive,
    hasSnooze: Boolean(callbacks.onSnooze),
    hasUnsnooze: Boolean(callbacks.onUnsnooze),
    canSnooze,
    hasSetAside: Boolean(callbacks.onSetAside),
    hasUnsetAside: Boolean(callbacks.onUnsetAside),
    canSetAside,
    hasDelete: Boolean(callbacks.onDelete),
  }
}

describe('O(1) swipe action & visual parity with emailMenuActions', () => {
  it('matches emailMenuActions for read, star, archive, and delete across normal and thread states', () => {
    const cases: Array<{ name: string; email: EmailSummary; callbacks?: Partial<SwipeCallbacks> }> = [
      { name: 'unread unstarred normal', email: makeEmail() },
      { name: 'read starred archived', email: makeEmail({ isRead: true, isStarred: true, archived: true }) },
      { name: 'canArchive false', email: makeEmail(), callbacks: { canArchive: () => false } },
      { name: 'missing onFlag', email: makeEmail(), callbacks: { onFlag: undefined } },
      { name: 'missing onDelete', email: makeEmail(), callbacks: { onDelete: undefined } },
      {
        name: 'thread with mixed server + local members',
        email: makeEmail({
          threadGroup: {
            conversationId: 'conv-1',
            total: 2,
            unread: 1,
            participantCount: 2,
            participants: [],
            members: [
              { id: 'm1', accountId: 'a1', folderId: 'inbox', isRead: false, isStarred: false, archived: false, localOnly: false },
              { id: 'm2', accountId: 'a1', folderId: 'sent', isRead: true, isStarred: false, archived: false, localOnly: true },
            ],
          },
        }),
      },
      {
        name: 'thread whose members are all local-only (must return undefined for delete/read/star/archive)',
        email: makeEmail({
          localOnly: false,
          threadGroup: {
            conversationId: 'conv-1',
            total: 2,
            unread: 0,
            participantCount: 1,
            participants: [],
            members: [
              { id: 'm1', accountId: 'a1', folderId: 'sent', isRead: true, isStarred: false, archived: false, localOnly: true },
              { id: 'm2', accountId: 'a1', folderId: 'sent', isRead: true, isStarred: false, archived: false, localOnly: true },
            ],
          },
        }),
      },
    ]

    const choices: Array<Extract<SwipeAction, 'read' | 'star' | 'archive' | 'delete'>> = ['read', 'star', 'archive', 'delete']
    for (const tc of cases) {
      const callbacks = makeCallbacks(tc.callbacks)
      const onReaderAction = vi.fn()
      const menuActions = emailMenuActions(tc.email, { ...callbacks, onSnooze: undefined }).flat()
      for (const choice of choices) {
        const expectedKind = {
          read: tc.email.isRead ? 'unread' : 'read',
          archive: tc.email.archived ? 'unarchive' : 'archive',
          star: tc.email.isStarred ? 'unstar' : 'star',
          delete: 'delete',
        }[choice]
        const expected = menuActions.find((item) => item.kind === expectedKind)
        const action = resolveSwipeAction(tc.email, choice, callbacks, onReaderAction)
        const visual = resolveSwipeVisual(tc.email, choice, capsFrom(tc.email, callbacks))

        if (!expected) {
          expect(action, `${tc.name} / ${choice}`).toBeUndefined()
          expect(visual, `${tc.name} / ${choice} visual`).toBeUndefined()
        } else {
          expect(action?.label, `${tc.name} / ${choice} label`).toBe(expected.label)
          expect(action?.icon, `${tc.name} / ${choice} icon`).toBe(expected.icon)
          expect(Boolean(action?.destructive), `${tc.name} / ${choice} destructive`).toBe(Boolean(expected.destructive))
          expect(visual?.label, `${tc.name} / ${choice} visual label`).toBe(expected.label)
          expect(visual?.icon, `${tc.name} / ${choice} visual icon`).toBe(expected.icon)
        }
      }
    }
  })

  it('rejects senderGroup, categoryGroup, localOnly, and none', () => {
    const callbacks = makeCallbacks()
    const onReaderAction = vi.fn()
    const groupMail = makeEmail({ senderGroup: { address: 'a@b.test', total: 2, unread: 1 } })
    const catMail = makeEmail({ categoryGroup: { category: 'notifications', total: 2, unread: 1, senders: ['A'] } })
    const localMail = makeEmail({ localOnly: true })

    for (const target of [groupMail, catMail, localMail]) {
      expect(resolveSwipeAction(target, 'delete', callbacks, onReaderAction)).toBeUndefined()
      expect(resolveSwipeAction(target, 'summary', callbacks, onReaderAction)).toBeUndefined()
      expect(resolveSwipeVisual(target, 'delete', capsFrom(target, callbacks))).toBeUndefined()
    }
    expect(resolveSwipeAction(makeEmail(), 'none', callbacks, onReaderAction)).toBeUndefined()
  })

  it('returns referentially identical static visuals across calls and invokes callbacks on run()', () => {
    const callbacks = makeCallbacks()
    const onReaderAction = vi.fn()
    const item = makeEmail()
    const caps = capsFrom(item, callbacks)

    expect(resolveSwipeVisual(item, 'read', caps)).toBe(resolveSwipeVisual(item, 'read', caps))
    expect(resolveSwipeVisual(item, 'delete', caps)).toBe(resolveSwipeVisual(item, 'delete', caps))

    resolveSwipeAction(item, 'read', callbacks, onReaderAction)?.run()
    expect(callbacks.onFlag).toHaveBeenCalledWith(item, 'read', true)

    resolveSwipeAction(item, 'star', callbacks, onReaderAction)?.run()
    expect(callbacks.onFlag).toHaveBeenCalledWith(item, 'starred', true)

    resolveSwipeAction(item, 'archive', callbacks, onReaderAction)?.run()
    expect(callbacks.onArchive).toHaveBeenCalledWith(item, true)

    resolveSwipeAction(item, 'delete', callbacks, onReaderAction)?.run()
    expect(callbacks.onDelete).toHaveBeenCalledWith(item)

    resolveSwipeAction(item, 'summary', callbacks, onReaderAction)?.run()
    expect(onReaderAction).toHaveBeenCalledWith(item, 'summary')

    const snoozed = makeEmail({ snoozedUntil: '2026-11-01T00:00:00Z' })
    resolveSwipeAction(snoozed, 'snooze', callbacks, onReaderAction)?.run()
    expect(callbacks.onUnsnooze).toHaveBeenCalledWith(snoozed)

    const parked = makeEmail({ setAside: true })
    resolveSwipeAction(parked, 'setAside', callbacks, onReaderAction)?.run()
    expect(callbacks.onUnsetAside).toHaveBeenCalledWith(parked)
  })

  it('keeps snooze and setAside visual-vs-action parity across the canSetAside -> canSnooze -> canArchive fallback chain', () => {
    const onReaderAction = vi.fn()
    const base = makeEmail()
    const snoozed = makeEmail({ snoozedUntil: '2026-11-01T00:00:00Z' })
    const parked = makeEmail({ setAside: true })
    const fallbackCases: Array<{ name: string; email: EmailSummary; callbacks: Partial<SwipeCallbacks> }> = [
      { name: 'canSetAside undefined falls back to canSnooze=true', email: base, callbacks: { canSetAside: undefined, canSnooze: () => true, canArchive: () => false } },
      { name: 'canSetAside & canSnooze undefined fall back to canArchive=true', email: base, callbacks: { canSetAside: undefined, canSnooze: undefined, canArchive: () => true } },
      { name: 'all eligibility predicates false', email: base, callbacks: { canSetAside: () => false, canSnooze: () => false, canArchive: () => false } },
      { name: 'snoozed mail with missing onUnsnooze falls back to snooze', email: snoozed, callbacks: { onUnsnooze: undefined } },
      { name: 'parked mail with missing onUnsetAside falls back to setAside', email: parked, callbacks: { onUnsetAside: undefined } },
      { name: 'missing onSnooze and onSetAside', email: base, callbacks: { onSnooze: undefined, onSetAside: undefined } },
    ]
    for (const tc of fallbackCases) {
      const callbacks = makeCallbacks(tc.callbacks)
      const caps = capsFrom(tc.email, callbacks)
      for (const choice of ['snooze', 'setAside'] as const) {
        const action = resolveSwipeAction(tc.email, choice, callbacks, onReaderAction)
        const visual = resolveSwipeVisual(tc.email, choice, caps)
        expect(visual?.label, `${tc.name} / ${choice}`).toBe(action?.label)
        expect(visual?.icon, `${tc.name} / ${choice} icon`).toBe(action?.icon)
      }
    }
  })
})
