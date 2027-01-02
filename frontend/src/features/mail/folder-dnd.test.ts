import { describe, expect, it } from 'vitest'
import type { Account, Folder } from '@/generated/accounts'
import { exampleAccount } from '@/features/accounts/test-fixtures'
import { resolveMailDrop, resolveSidebarDrop, type MailDragItem } from './folder-dnd'

const account: Account = exampleAccount({ id: 'acc-1', displayName: 'Work' })
const accountsById = new Map([[account.id, account]])

const inbox: Folder = {
  id: 'inbox-1',
  accountId: account.id,
  parentId: null,
  name: 'INBOX',
  role: 'inbox',
  selectable: true,
  countsKnown: true,
  unreadCount: 2,
  totalCount: 10,
  archivedCount: 1,
  archivedUnreadCount: 0,
  origin: 'remote',
}

const sent: Folder = {
  id: 'sent-1',
  accountId: account.id,
  parentId: null,
  name: 'Sent',
  role: 'sent',
  selectable: true,
  countsKnown: true,
  unreadCount: 0,
  totalCount: 5,
  archivedCount: 0,
  archivedUnreadCount: 0,
  origin: 'remote',
}

const archive: Folder = {
  id: 'archive-1',
  accountId: account.id,
  parentId: null,
  name: 'Archive',
  role: 'archive',
  selectable: true,
  countsKnown: true,
  unreadCount: 0,
  totalCount: 3,
  archivedCount: 0,
  archivedUnreadCount: 0,
  origin: 'remote',
  serverArchiveTarget: true,
}

const folders = [inbox, sent, archive]

function item(overrides: Partial<MailDragItem> = {}): MailDragItem {
  return {
    id: 'msg-1',
    accountId: account.id,
    folderId: inbox.id,
    isRead: false,
    isStarred: false,
    archived: false,
    setAside: false,
    localOnly: false,
    ...overrides,
  }
}

describe('folder-dnd set-aside drops', () => {
  it('parks inbox items when dropped onto the Set aside sidebar row and ignores non-inbox or already parked items', () => {
    const inboxItem = item({ id: 'm1' })
    const alreadyParked = item({ id: 'm2', setAside: true })
    const sentItem = item({ id: 'm3', folderId: sent.id })

    const outcome = resolveSidebarDrop(
      [inboxItem, alreadyParked, sentItem],
      { kind: 'setAside', accountId: null },
      accountsById,
      folders,
    )
    expect(outcome).toEqual({ kind: 'setAside', items: [inboxItem] })

    expect(resolveSidebarDrop([alreadyParked], { kind: 'setAside', accountId: null }, accountsById, folders)).toBeNull()
  })

  it('returns set-aside items to Inbox when dropped onto the Inbox folder or Unified Inbox', () => {
    const parked = item({ id: 'm1', setAside: true })
    expect(resolveMailDrop([parked], inbox, accountsById, folders)).toEqual({
      kind: 'unsetAside',
      items: [parked],
    })
    expect(resolveSidebarDrop([parked], { kind: 'unifiedRole', role: 'inbox' }, accountsById, folders)).toEqual({
      kind: 'unsetAside',
      items: [parked],
    })
  })

  it('preserves both unarchive and unsetAside items in a mixed Inbox drop', () => {
    const archived = item({ id: 'm1', archived: true })
    const parked = item({ id: 'm2', setAside: true })
    expect(resolveMailDrop([archived, parked], inbox, accountsById, folders)).toEqual({
      kind: 'moveByAccount',
      moves: [],
      unarchiveItems: [archived],
      unsetAsideItems: [parked],
    })
  })

  it('rejects dragging messages from a remote Archive folder onto Archive or Set aside targets', () => {
    const serverArchived = item({ id: 'm-arch', folderId: archive.id, archived: false })
    expect(
      resolveSidebarDrop([serverArchived], { kind: 'archive', accountId: null }, accountsById, folders),
    ).toBeNull()
    expect(
      resolveSidebarDrop([serverArchived], { kind: 'setAside', accountId: null }, accountsById, folders),
    ).toBeNull()
  })
})
