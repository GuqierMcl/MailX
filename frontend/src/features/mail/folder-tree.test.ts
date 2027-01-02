import { describe, expect, it } from 'vitest'
import type { Folder } from '@/generated/accounts'
import {
  ARCHIVED_AT_START,
  archivedItemToken,
  buildFolderTree,
  countedUnread,
  countsUnread,
  deriveArchivedPlacement,
  loadArchivedPlacement,
  loadCollapsed,
  loadExpanded,
  partitionFolderTree,
  resolveAccountRootEntries,
  saveArchivedPlacement,
  saveCollapsed,
  saveExpanded,
} from './folder-tree'

function folder(id: string, overrides: Partial<Folder> = {}): Folder {
  return {
    id,
    accountId: 'account',
    parentId: null,
    name: id,
    role: 'other',
    selectable: true,
    countsKnown: true,
    unreadCount: 0,
    totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
    ...overrides,
  }
}

describe('buildFolderTree', () => {
  it('puts system folders first in a fixed order, then user folders by name with numeric order', () => {
    const tree = buildFolderTree([
      folder('trash', { role: 'trash' }),
      folder('archive', { role: 'archive' }),
      folder('Archive 2', { name: 'Archive 2' }),
      folder('inbox', { role: 'inbox' }),
      folder('Archive 10', { name: 'Archive 10' }),
      folder('sent', { role: 'sent' }),
    ])
    expect(tree.map((node) => node.folder.id)).toEqual(['inbox', 'sent', 'archive', 'trash', 'Archive 2', 'Archive 10'])
  })

  it('nests children and rolls unread counts up to every ancestor', () => {
    const [root] = buildFolderTree([
      folder('clients', { unreadCount: 1 }),
      folder('east', { parentId: 'clients', unreadCount: 2 }),
      folder('shanghai', { parentId: 'east', unreadCount: 3 }),
    ])
    expect(root.folder.id).toBe('clients')
    expect(root.unreadWithChildren).toBe(6)
    expect(root.children[0].unreadWithChildren).toBe(5)
    expect(root.children[0].children[0].folder.id).toBe('shanghai')
  })

  it('keeps a folder whose parent is missing at the top level', () => {
    expect(buildFolderTree([folder('orphan', { parentId: 'gone' })]).map((node) => node.folder.id)).toEqual(['orphan'])
  })

  it('propagates unknown counts and ignores stale counts on a Noselect container', () => {
    const [root] = buildFolderTree([
      folder('container', { selectable: false, countsKnown: false, unreadCount: 99 }),
      folder('child', { parentId: 'container', countsKnown: false }),
    ])
    expect(root.unreadWithChildren).toBe(0)
    expect(root.countsKnown).toBe(false)
    expect(buildFolderTree([folder('container', { selectable: false, countsKnown: false })])[0].countsKnown).toBe(true)
  })
})

describe('expanded state', () => {
  it('starts empty and round-trips', () => {
    expect(loadExpanded()).toEqual(new Set())
    saveExpanded(new Set(['more', 'role:inbox']))
    expect(loadExpanded()).toEqual(new Set(['more', 'role:inbox']))
    localStorage.removeItem('mailx.sidebar.expanded')
  })
})

describe('collapsed state', () => {
  it('round-trips through storage and ignores corrupt values', () => {
    saveCollapsed(new Set(['a', 'b']))
    expect([...loadCollapsed()]).toEqual(['a', 'b'])
    localStorage.setItem('mailx.sidebar.collapsed', '{not json')
    expect(loadCollapsed().size).toBe(0)
    localStorage.setItem('mailx.sidebar.collapsed', '[1, "c"]')
    expect([...loadCollapsed()]).toEqual(['c'])
    localStorage.clear()
  })
})

describe('junk mail in unread totals', () => {
  it('never adds to a parent or an account number, but is remembered for a dot', () => {
    const tree = buildFolderTree([
      folder('inbox', { role: 'inbox', unreadCount: 2 }),
      folder('junk', { role: 'junk', unreadCount: 7 }),
      folder('work', { unreadCount: 1 }),
      folder('spam-in-work', { parentId: 'work', role: 'junk', unreadCount: 4 }),
    ])
    const byId = Object.fromEntries(tree.map((node) => [node.folder.id, node]))
    expect(tree.reduce((total, node) => total + node.unreadWithChildren, 0)).toBe(3)
    expect(byId.junk.unreadWithChildren).toBe(0)
    expect(byId.junk.junkUnread).toBe(true)
    // A parent keeps only its own and its ordinary children's mail, and points at junk below.
    expect(byId.work.unreadWithChildren).toBe(1)
    expect(byId.work.junkUnread).toBe(true)
    expect(byId.inbox.junkUnread).toBe(false)
  })

  it('has no dot for a junk folder with nothing unread, unknown counts, or one that is only a container', () => {
    const tree = buildFolderTree([
      folder('junk', { role: 'junk', unreadCount: 0 }),
      folder('unknown-junk', { role: 'junk', countsKnown: false, unreadCount: 5 }),
      folder('parent', { unreadCount: 0 }),
      folder('child-unknown-junk', { parentId: 'parent', role: 'junk', countsKnown: false, unreadCount: 4 }),
      folder('box', { role: 'junk', selectable: false, unreadCount: 9 }),
    ])
    expect(tree.every((node) => !node.junkUnread && node.unreadWithChildren === 0 && node.countsKnown)).toBe(true)
  })
})

describe('uncounted system roles (trash, drafts, sent, junk)', () => {
  it('excludes trash, drafts, sent, junk, and Noselect folders from countsUnread and countedUnread', () => {
    for (const role of ['junk', 'trash', 'drafts', 'sent'] as const) {
      const item = folder(role, { role, unreadCount: 8 })
      expect(countsUnread(item)).toBe(false)
      expect(countedUnread(item)).toBe(0)
    }
    for (const role of ['inbox', 'archive', 'other'] as const) {
      const item = folder(role, { role, unreadCount: 6 })
      expect(countsUnread(item)).toBe(true)
      expect(countedUnread(item)).toBe(6)
      expect(countsUnread({ ...item, selectable: false })).toBe(false)
      expect(countedUnread({ ...item, selectable: false })).toBe(0)
    }
  })

  it('contributes 0 to unreadWithChildren and account totals and never holds countsKnown false', () => {
    const tree = buildFolderTree([
      folder('inbox', { role: 'inbox', unreadCount: 2 }),
      folder('archive', { role: 'archive', unreadCount: 3 }),
      folder('drafts', { role: 'drafts', unreadCount: 5, countsKnown: false }),
      folder('sent', { role: 'sent', unreadCount: 4, countsKnown: false }),
      folder('trash', { role: 'trash', unreadCount: 9, countsKnown: false }),
      folder('junk', { role: 'junk', unreadCount: 7, countsKnown: false }),
      folder('projects', { role: 'other', unreadCount: 1 }),
      folder('sub-trash', { parentId: 'projects', role: 'trash', unreadCount: 6, countsKnown: false }),
      folder('sub-other', { parentId: 'projects', role: 'other', unreadCount: 4 }),
    ])
    const byId = Object.fromEntries(tree.map((node) => [node.folder.id, node]))
    expect(tree.reduce((total, node) => total + node.unreadWithChildren, 0)).toBe(10)
    expect(tree.every((node) => node.countsKnown)).toBe(true)
    expect(byId.drafts.unreadWithChildren).toBe(0)
    expect(byId.sent.unreadWithChildren).toBe(0)
    expect(byId.trash.unreadWithChildren).toBe(0)
    expect(byId.projects.unreadWithChildren).toBe(5)
    expect(byId.projects.countsKnown).toBe(true)
  })

  it('still propagates unknown counts for inbox, archive, and custom folders', () => {
    for (const role of ['inbox', 'archive', 'other'] as const) {
      const [parent] = buildFolderTree([
        folder('trash-parent', { role: 'trash', countsKnown: false, unreadCount: 3 }),
        folder('child', { parentId: 'trash-parent', role, countsKnown: false, unreadCount: 0 }),
      ])
      expect(parent.countsKnown).toBe(false)
    }
  })

  it('excludes virtualSummary folders from countsUnread, account totals, and child mark-all-read stats', async () => {
    const { folderMarkReadStats } = await import('./folder-tree')
    const tree = buildFolderTree([
      folder('inbox', { role: 'inbox', unreadCount: 3 }),
      folder('work', { role: 'other', unreadCount: 2 }),
      folder('gmail-root', { role: 'other', selectable: false, countsKnown: false, unreadCount: 0 }),
      folder('all-mail', { parentId: 'gmail-root', role: 'other', unreadCount: 15, virtualSummary: true }),
      folder('starred', { parentId: 'gmail-root', role: 'other', unreadCount: 4, countsKnown: false, virtualSummary: true }),
      folder('important', { parentId: 'gmail-root', role: 'other', unreadCount: 9, countsKnown: false, virtualSummary: true }),
    ])
    const byId = Object.fromEntries(tree.map((node) => [node.folder.id, node]))
    const gmailRoot = byId['gmail-root']
    const allMail = gmailRoot.children.find((node) => node.folder.id === 'all-mail')!
    const starred = gmailRoot.children.find((node) => node.folder.id === 'starred')!

    expect(countsUnread(allMail.folder)).toBe(false)
    expect(countedUnread(allMail.folder)).toBe(0)
    expect(countsUnread(starred.folder)).toBe(false)
    expect(countedUnread(starred.folder)).toBe(0)
    expect(gmailRoot.unreadWithChildren).toBe(0)
    expect(gmailRoot.countsKnown).toBe(true)
    expect(tree.reduce((total, node) => total + node.unreadWithChildren, 0)).toBe(5)
    // Right-clicking the [Gmail] container skips virtualSummary children; right-clicking All Mail directly still targets it.
    expect(folderMarkReadStats(gmailRoot)).toBeNull()
    expect(folderMarkReadStats(allMail)).toEqual({ unreadCount: 15, countsKnown: true })
  })
})

describe('per-account archived root placement', () => {
  it('round-trips placement map through localStorage and ignores corrupt entries', () => {
    localStorage.clear()
    expect(loadArchivedPlacement()).toEqual({})
    saveArchivedPlacement({ acc1: 'sent', acc2: ARCHIVED_AT_START })
    expect(loadArchivedPlacement()).toEqual({ acc1: 'sent', acc2: ARCHIVED_AT_START })
    saveArchivedPlacement({})
    expect(localStorage.getItem('mailx.sidebar.archivedPlacement')).toBeNull()
    localStorage.setItem('mailx.sidebar.archivedPlacement', '{bad')
    expect(loadArchivedPlacement()).toEqual({})
    localStorage.setItem('mailx.sidebar.archivedPlacement', JSON.stringify({ ok: 'sent', empty: '', bad: 123 }))
    expect(loadArchivedPlacement()).toEqual({ ok: 'sent' })
    localStorage.clear()
  })

  it('places Archived after Inbox by default, honors custom anchors, and handles hidden or deleted anchors', () => {
    const folders = [
      folder('inbox', { role: 'inbox' }),
      folder('drafts', { role: 'drafts' }),
      folder('sent', { role: 'sent' }),
      folder('trash', { role: 'trash' }),
    ]
    const full = buildFolderTree(folders)
    const token = archivedItemToken('acc')

    // Default: right after inbox
    expect(resolveAccountRootEntries('acc', full, full).map((e) => e.key)).toEqual(['inbox', token, 'drafts', 'sent', 'trash'])
    // After sent
    expect(resolveAccountRootEntries('acc', full, full, 'sent').map((e) => e.key)).toEqual(['inbox', 'drafts', 'sent', token, 'trash'])
    // At start
    expect(resolveAccountRootEntries('acc', full, full, ARCHIVED_AT_START).map((e) => e.key)).toEqual([token, 'inbox', 'drafts', 'sent', 'trash'])

    // Anchor folder hidden -> falls back to nearest visible predecessor (drafts)
    const hiddenSent = folders.map((f) => (f.id === 'sent' ? { ...f, hidden: true } : f))
    const part = partitionFolderTree(hiddenSent)
    expect(resolveAccountRootEntries('acc', part.visible, buildFolderTree(hiddenSent), 'sent').map((e) => e.key)).toEqual(['inbox', 'drafts', token, 'trash'])

    // Anchor folder deleted -> falls back to default (right after inbox)
    expect(resolveAccountRootEntries('acc', full, full, 'deleted-id').map((e) => e.key)).toEqual(['inbox', token, 'drafts', 'sent', 'trash'])

    // No selectable inbox (e.g. local folders) -> no Archived entry
    const localOnly = buildFolderTree([folder('notes')])
    expect(resolveAccountRootEntries('local', localOnly, localOnly).map((e) => e.key)).toEqual(['notes'])
  })

  it('derives custom anchor and canonicalizes default slot right after Inbox to undefined', () => {
    const token = archivedItemToken('acc')
    expect(deriveArchivedPlacement('acc', ['inbox', token, 'sent'], 'inbox')).toBeUndefined()
    expect(deriveArchivedPlacement('acc', ['inbox', 'sent', token], 'inbox')).toBe('sent')
    expect(deriveArchivedPlacement('acc', [token, 'inbox', 'sent'], 'inbox')).toBe(ARCHIVED_AT_START)
    expect(deriveArchivedPlacement('acc', ['inbox', 'sent'], 'inbox')).toBeUndefined()
  })
})
