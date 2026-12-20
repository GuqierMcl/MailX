import { describe, expect, it } from 'vitest'
import type { Folder } from '@/generated/accounts'
import { buildFolderTree, countedUnread, countsUnread, isGmailNamespaceContainer, loadCollapsed, loadExpanded, partitionFolderTree, saveCollapsed, saveExpanded, siblingsShareStoredParent, type FolderNode } from './folder-tree'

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

describe('Gmail namespace flattening (display only)', () => {
  const container = (overrides: Partial<Folder> = {}) => folder('gmail-root', {
    name: '[Gmail]', selectable: false, countsKnown: false, systemProtected: true, noInferiors: true, ...overrides,
  })
  const children = () => [
    folder('gmail-drafts', { parentId: 'gmail-root', name: '草稿', role: 'drafts' }),
    folder('gmail-sent', { parentId: 'gmail-root', name: '已发邮件', role: 'sent' }),
    folder('gmail-junk', { parentId: 'gmail-root', name: '垃圾邮件', role: 'junk' }),
    folder('gmail-trash', { parentId: 'gmail-root', name: '已删除邮件', role: 'trash' }),
    folder('gmail-all', { parentId: 'gmail-root', name: '所有邮件', virtualSummary: true, onDemandSync: true, systemProtected: true }),
    folder('gmail-starred', { parentId: 'gmail-root', name: '已加星标', virtualSummary: true, onDemandSync: true, systemProtected: true }),
    folder('gmail-important', { parentId: 'gmail-root', name: '重要', virtualSummary: true, onDemandSync: true, systemProtected: true }),
  ]
  const gmailFolders = () => [folder('inbox', { role: 'inbox' }), container(), ...children()]
  const unreadOf = (nodes: FolderNode[]) => nodes.reduce((sum, node) => sum + node.unreadWithChildren, 0)

  it('recognizes only the protected, non-selectable [Gmail] container that groups children', () => {
    expect(isGmailNamespaceContainer(container(), children())).toBe(true)
    expect(isGmailNamespaceContainer(container({ name: '[Google Mail]' }), children())).toBe(true)
    // A selectable [Gmail] folder is an ordinary folder.
    expect(isGmailNamespaceContainer(container({ selectable: true }), children())).toBe(false)
    // The name alone is not enough: the provider namespace protection is required.
    expect(isGmailNamespaceContainer(container({ systemProtected: false }), children())).toBe(false)
    // Nothing to lift when the container really has no children.
    expect(isGmailNamespaceContainer(container(), [])).toBe(false)
    // Other Noselect containers are never Gmail's namespace.
    expect(isGmailNamespaceContainer(container({ name: 'Projects' }), children())).toBe(false)
  })

  it('hides [Gmail], lifts its children to the root and leaves every folder record untouched', () => {
    const folders = gmailFolders()
    const tree = buildFolderTree(folders, { flattenGmailNamespace: true })
    expect(tree.map((node) => node.folder.id)).toEqual([
      'inbox', 'gmail-drafts', 'gmail-sent', 'gmail-junk', 'gmail-trash', 'gmail-all', 'gmail-starred', 'gmail-important',
    ])
    expect(tree.some((node) => node.folder.id === 'gmail-root')).toBe(false)
    // Lifted children are the same objects carrying the stored identity.
    const sent = tree.find((node) => node.folder.id === 'gmail-sent')!.folder
    expect(sent).toBe(folders.find((item) => item.id === 'gmail-sent'))
    expect(sent.parentId).toBe('gmail-root')
    expect(sent.name).toBe('已发邮件')
    expect(sent.role).toBe('sent')
    // Account-level unread math is unchanged by the display-only transform.
    expect(unreadOf(tree)).toBe(unreadOf(buildFolderTree(gmailFolders())))
  })

  it('flattens the [Google Mail] namespace the same way', () => {
    const folders = [
      folder('inbox', { role: 'inbox' }),
      container({ name: '[Google Mail]' }),
      folder('google-sent', { parentId: 'gmail-root', name: 'Sent', role: 'sent' }),
    ]
    expect(buildFolderTree(folders, { flattenGmailNamespace: true }).map((node) => node.folder.id)).toEqual(['inbox', 'google-sent'])
  })

  it('leaves the tree alone for accounts that are not Gmail', () => {
    const tree = buildFolderTree(gmailFolders())
    expect(tree.map((node) => node.folder.id)).toEqual(['inbox', 'gmail-root'])
    expect(tree[1]!.children).toHaveLength(7)
  })

  it('keeps a plain IMAP Noselect container nested', () => {
    const folders = [
      folder('container', { selectable: false, countsKnown: false }),
      folder('child', { parentId: 'container' }),
    ]
    const tree = buildFolderTree(folders, { flattenGmailNamespace: true })
    expect(tree.map((node) => node.folder.id)).toEqual(['container'])
    expect(tree[0]!.children.map((node) => node.folder.id)).toEqual(['child'])
  })

  it('does not hide a folder named [Gmail] that is selectable or not provider-protected', () => {
    expect(buildFolderTree([container({ selectable: true }), ...children()], { flattenGmailNamespace: true })[0]!.folder.id).toBe('gmail-root')
    expect(buildFolderTree([container({ systemProtected: false }), ...children()], { flattenGmailNamespace: true })[0]!.folder.id).toBe('gmail-root')
  })

  it('keeps same-named folders apart after flattening', () => {
    const folders = [
      container(),
      folder('gmail-project', { parentId: 'gmail-root', name: 'Project' }),
      folder('root-project', { name: 'Project' }),
    ]
    const tree = buildFolderTree(folders, { flattenGmailNamespace: true })
    expect(tree.map((node) => node.folder.id).sort()).toEqual(['gmail-project', 'root-project'])
    expect(new Set(tree.map((node) => node.folder.id)).size).toBe(2)
  })

  it('hides only a hidden lifted folder and its own subtree', () => {
    const folders = [
      folder('inbox', { role: 'inbox' }),
      container(),
      folder('gmail-drafts', { parentId: 'gmail-root', name: '草稿', role: 'drafts', hidden: true }),
      folder('gmail-draft-sub', { parentId: 'gmail-drafts', name: '子目录' }),
      folder('gmail-sent', { parentId: 'gmail-root', name: '已发邮件', role: 'sent' }),
    ]
    const partitioned = partitionFolderTree(folders, { flattenGmailNamespace: true })
    expect(partitioned.visible.map((node) => node.folder.id)).toEqual(['inbox', 'gmail-sent'])
    expect(partitioned.hidden.map((node) => node.folder.id)).toEqual(['gmail-drafts'])
    expect(partitioned.hidden[0]!.children.map((node) => node.folder.id)).toEqual(['gmail-draft-sub'])
    expect(partitioned.hiddenCount).toBe(1)
  })

  it('produces the same tree whenever the folder list refreshes', () => {
    const first = buildFolderTree(gmailFolders(), { flattenGmailNamespace: true })
    const refreshed = buildFolderTree(gmailFolders().map((item) => ({ ...item })), { flattenGmailNamespace: true })
    expect(refreshed.map((node) => node.folder.id)).toEqual(first.map((node) => node.folder.id))
    expect(refreshed.every((node) => node.children.length === 0)).toBe(true)
  })

  it('stops sibling drag sorting for a list that mixes stored parents', () => {
    expect(siblingsShareStoredParent(buildFolderTree(gmailFolders(), { flattenGmailNamespace: true }))).toBe(false)
    expect(siblingsShareStoredParent(buildFolderTree([folder('a'), folder('b')]))).toBe(true)
  })
})
