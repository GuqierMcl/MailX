import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { Contact, EmailSummary, Folder, MailRule, MailTag } from '@/generated/accounts'
import { ChatInput } from './chat-input'
import { applyMention, buildMentionCandidates, detectActiveMention, type ChatMentionSources } from './chat-mention-utils'

afterEach(() => { cleanup() })

const CONTACTS: Contact[] = [
  {
    id: 'c1',
    bookId: 'book-1',
    displayName: 'Alice Lin',
    company: '',
    title: '',
    phone: '',
    notes: '',
    isStarred: false,
    source: 'manual',
    emails: [{ address: 'alice@example.test', label: 'work', isPrimary: true }],
    groupIds: [],
    createdAt: '2026-12-01T00:00:00.000Z',
    updatedAt: '2026-12-01T00:00:00.000Z',
  },
]

const EMAILS: EmailSummary[] = [
  {
    id: 'email-visible',
    accountId: 'acc-1',
    folderId: 'f-1',
    subject: 'Q4 Budget Review',
    from: { name: 'Bob', address: 'bob@example.test' },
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
  },
  {
    id: 'email-excluded',
    accountId: 'acc-secret',
    folderId: 'f-secret',
    subject: 'Secret Payroll',
    from: { name: 'HR', address: 'hr@secret.test' },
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
  },
]

const FOLDERS: Folder[] = [
  {
    id: 'f-1',
    accountId: 'acc-1',
    parentId: null,
    name: 'Projects',
    role: 'other',
    origin: 'remote',
    selectable: true,
    unreadCount: 2,
    totalCount: 10,
    countsKnown: true,
    archivedCount: 0,
    archivedUnreadCount: 0,
  },
  {
    id: 'f-secret',
    accountId: 'acc-secret',
    parentId: null,
    name: 'PrivateVault',
    role: 'other',
    origin: 'remote',
    selectable: true,
    unreadCount: 0,
    totalCount: 1,
    countsKnown: true,
    archivedCount: 0,
    archivedUnreadCount: 0,
  },
]

const TAGS: MailTag[] = [
  {
    id: 'tag-1',
    name: 'Urgent',
    color: '#ef4444',
    sortOrder: 0,
    unreadCount: 1,
    totalCount: 2,
    createdAt: '2026-12-01T00:00:00.000Z',
    updatedAt: '2026-12-01T00:00:00.000Z',
  },
]

const RULES: MailRule[] = [
  {
    id: 'rule-visible',
    name: 'Invoice Triage',
    enabled: true,
    sortOrder: 0,
    accountId: 'acc-1',
    matchMode: 'all',
    conditions: [{ field: 'subject', op: 'contains', values: ['Invoice'] }],
    actions: { tagIds: [], skipInbox: true, moveToFolderId: null, markRead: false, markStarred: false, muteNotification: false, moveToTrash: false, setCategory: null },
    stopProcessing: false,
    hitCount: 0,
    lastHitAt: null,
    unresolvedFolderName: null,
    createdAt: '2026-12-01T00:00:00.000Z',
    updatedAt: '2026-12-01T00:00:00.000Z',
  },
  {
    id: 'rule-global',
    name: 'Newsletter Cleanup',
    enabled: true,
    sortOrder: 1,
    accountId: null,
    matchMode: 'all',
    conditions: [{ field: 'from', op: 'contains', values: ['news'] }],
    actions: { tagIds: [], skipInbox: false, moveToFolderId: null, markRead: true, markStarred: false, muteNotification: false, moveToTrash: false, setCategory: null },
    stopProcessing: false,
    hitCount: 0,
    lastHitAt: null,
    unresolvedFolderName: null,
    createdAt: '2026-12-01T00:00:00.000Z',
    updatedAt: '2026-12-01T00:00:00.000Z',
  },
  {
    id: 'rule-excluded',
    name: 'Secret Rule',
    enabled: true,
    sortOrder: 2,
    accountId: 'acc-secret',
    matchMode: 'all',
    conditions: [{ field: 'subject', op: 'contains', values: ['Secret'] }],
    actions: { tagIds: [], skipInbox: true, moveToFolderId: null, markRead: false, markStarred: false, muteNotification: false, moveToTrash: false, setCategory: null },
    stopProcessing: false,
    hitCount: 0,
    lastHitAt: null,
    unresolvedFolderName: null,
    createdAt: '2026-12-01T00:00:00.000Z',
    updatedAt: '2026-12-01T00:00:00.000Z',
  },
]

const SOURCES: ChatMentionSources = {
  contacts: CONTACTS,
  emails: EMAILS,
  folders: FOLDERS,
  tags: TAGS,
  rules: RULES,
  excludedAccountIds: new Set(['acc-secret']),
}

describe('detectActiveMention', () => {
  it('triggers at start or after whitespace/punctuation, never inside an email address', () => {
    expect(detectActiveMention('@ali', 4)).toEqual({ start: 0, end: 4, query: 'ali' })
    expect(detectActiveMention('check @Q4', 9)).toEqual({ start: 6, end: 9, query: 'Q4' })
    expect(detectActiveMention('问一下，@Ur', 7)).toEqual({ start: 4, end: 7, query: 'Ur' })
    expect(detectActiveMention('（@Alice）', 7)).toEqual({ start: 1, end: 7, query: 'Alice' })
    expect(detectActiveMention('alice@example.com', 17)).toBeNull()
    expect(detectActiveMention('send to bob@ex', 14)).toBeNull()
    expect(detectActiveMention('@alice done', 11)).toBeNull()
  })

  it('replaces the exact mention slice and advances the caret', () => {
    expect(applyMention('check @Q4 please', { start: 6, end: 9 }, '[Q4](mailx://email/1) '))
      .toEqual({ text: 'check [Q4](mailx://email/1)  please', caret: 28 })
  })
})

describe('buildMentionCandidates', () => {
  it('filters out emails, folders, and single-account rules belonging to AI-excluded accounts', () => {
    const all = buildMentionCandidates('', SOURCES)
    expect(all.map((item) => item.label)).toEqual([
      'Alice Lin',
      'Q4 Budget Review',
      'Projects',
      'Urgent',
      'Invoice Triage',
    ])
    expect(buildMentionCandidates('Secret', SOURCES)).toEqual([])
    expect(buildMentionCandidates('PrivateVault', SOURCES)).toEqual([])
    expect(buildMentionCandidates('Invoice', SOURCES)[0]).toMatchObject({
      kind: 'rule',
      insertText: '[Invoice Triage](mailx://rule/rule-visible) ',
    })
    expect(buildMentionCandidates('Newsletter', SOURCES)[0]).toMatchObject({
      kind: 'rule',
      insertText: '[Newsletter Cleanup](mailx://rule/rule-global) ',
    })
  })
})

describe('ChatInput @ mention picker', () => {
  it('opens on @, navigates with arrows, inserts on Enter without sending, and closes on Escape without calling onEscape', async () => {
    const onSend = vi.fn()
    const onStop = vi.fn()
    const onEscape = vi.fn()
    render(
      <ChatInput
        working={false}
        onSend={onSend}
        onStop={onStop}
        onEscape={onEscape}
        mentionSources={SOURCES}
      />,
    )
    const input = screen.getByRole('textbox')
    await userEvent.type(input, 'review @')
    const listbox = await screen.findByRole('listbox')
    expect(within(listbox).getByText('Alice Lin')).toBeInTheDocument()
    expect(within(listbox).getByText('Q4 Budget Review')).toBeInTheDocument()
    expect(within(listbox).queryByText('Secret Payroll')).not.toBeInTheDocument()

    // Escape closes the picker only — must not call onEscape.
    await userEvent.keyboard('{Escape}')
    expect(screen.queryByRole('listbox')).not.toBeInTheDocument()
    expect(onEscape).not.toHaveBeenCalled()

    // Typing a new @ token opens again; ArrowDown + Enter inserts the email link without submitting.
    await userEvent.clear(input)
    await userEvent.type(input, '@')
    await screen.findByRole('listbox')
    await userEvent.keyboard('{ArrowDown}{Enter}')
    expect(onSend).not.toHaveBeenCalled()
    expect(input).toHaveValue('[Q4 Budget Review](mailx://email/email-visible) ')
    expect(screen.queryByRole('listbox')).not.toBeInTheDocument()

    // Typing a normal email address never opens the picker.
    await userEvent.clear(input)
    fireEvent.change(input, { target: { value: 'alice@example.com', selectionStart: 17 } })
    expect(screen.queryByRole('listbox')).not.toBeInTheDocument()

    // Blurring the textarea closes the mention popover so no orphaned listbox lingers.
    await userEvent.clear(input)
    await userEvent.type(input, '@')
    await screen.findByRole('listbox')
    fireEvent.blur(input)
    expect(screen.queryByRole('listbox')).not.toBeInTheDocument()
  })
})
