import { describe, expect, it } from 'vitest'
import type { EmailSummary } from '@/generated/accounts'
import { nowSuggestions } from './now-suggestions'
import type { NowData } from './modules/types'

const emptyData: NowData = {
  attention: [],
  draftCount: 0,
  codes: [],
  inbox: { newMail: 0, unread: 0, starredUnread: 0, rows: [] },
  attachments: [],
  activity: undefined,
  away: { sinceTime: 0, ms: 0, total: 0, senders: [] },
  unreadSenders: [],
}

function mail(id: string, accountId: string, name: string | null, address: string): EmailSummary {
  return {
    id,
    accountId,
    folderId: 'inbox',
    subject: 'Subject',
    from: { name, address },
    to: { addresses: [], total: 0 },
    receivedAt: '2026-12-20T09:00:00.000Z',
    isRead: false,
    isStarred: false,
    hasAttachment: false,
    preview: '',
    bodyState: 'ready',
    pendingChanges: false,
    previewState: 'ready',
    offlineState: 'offlineReady',
    localOnly: false,
    archived: false,
    snoozePending: false,
    isPriority: false,
    isBlocked: false,
    category: 'personal',
    tagIds: [],
    senderGroup: null,
    matchSnippet: null,
  }
}

describe('nowSuggestions', () => {
  it('picks concrete dynamic prompts from awaiting replies, actions, and unread senders', () => {
    const picked = nowSuggestions({
      ...emptyData,
      awaitingReplies: [{ email: mail('r1', 'acc-1', 'Alice', 'alice@example.test') }],
      actionItems: [{
        email: mail('a1', 'acc-1', 'Bob', 'bob@example.test'),
        item: {
          id: 'i1', kind: 'event', source: 'ics', title: 'Sync', startAt: '2026-12-20T15:00:00.000Z',
          endAt: null, allDay: false, location: null, notes: null, rrule: null, url: null, matchedText: null, cancelled: false, status: 'pending',
        },
      }],
      inbox: { newMail: 2, unread: 4, starredUnread: 1, rows: [mail('u1', 'acc-1', 'Carol', 'carol@example.test')] },
    })
    expect(picked.map((item) => item.key)).toEqual(['replySender', 'actions', 'senderUnread'])
    expect(picked[0].text).toContain('Alice')
    expect(picked[2].text).toContain('Carol')
  })

  it('never leaks senders or filenames from AI-excluded accounts', () => {
    const picked = nowSuggestions({
      ...emptyData,
      awaitingReplies: [{ email: mail('r1', 'secret-acc', 'Secret Boss', 'boss@secret.test') }],
      inbox: { newMail: 1, unread: 1, starredUnread: 0, rows: [mail('u1', 'secret-acc', 'Secret Sender', 's@secret.test')] },
      attachments: [{ email: mail('f1', 'secret-acc', 'Secret', 's@secret.test'), fileNames: ['top-secret.pdf'] }],
      unreadSenders: [{ address: 'news@secret.test', name: 'Secret Digest', count: 5 }],
    }, { excludedAiAccounts: new Set(['secret-acc']) })
    const joined = picked.map((item) => item.text).join(' ')
    expect(joined).not.toContain('Secret')
    expect(joined).not.toContain('top-secret.pdf')
  })

  it('falls back to general daily prompts when nothing urgent is present', () => {
    const picked = nowSuggestions(emptyData)
    expect(picked.map((item) => item.key)).toEqual(['today', 'deadlines'])
    expect(picked.every((item) => item.text.length > 0)).toBe(true)
  })
})
