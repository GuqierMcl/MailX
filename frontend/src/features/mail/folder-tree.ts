import type { Folder, FolderRole } from '@/generated/accounts'
import { instanceStorageKey } from '@/lib/instance-storage'
import { folderLabel } from './mailbox'

export type FolderNode = {
  folder: Folder
  children: FolderNode[]
  /**
   * Unread count of this folder and every descendant, shown when it is collapsed.
   * Junk, trash, drafts, and sent mail are left out so they never inflate a
   * parent's or an account's number.
   */
  unreadWithChildren: number
  /** Whether junk mail inside this folder or below it is unread, for a dot. */
  junkUnread: boolean
  countsKnown: boolean
}

export const UNCOUNTED_ROLES: ReadonlySet<FolderRole> = new Set(['junk', 'trash', 'drafts', 'sent'])

/** Whether a folder displays its own unread count and contributes to totals above it. */
export function countsUnread(folder: Folder): boolean {
  return folder.selectable && !UNCOUNTED_ROLES.has(folder.role) && !folder.virtualSummary
}

/** The unread number a folder contributes to totals above it. */
export function countedUnread(folder: Folder) {
  return countsUnread(folder) ? folder.unreadCount : 0
}

/**
 * Unread totals for right-click "Mark all as read" on a folder subtree, matching
 * the core `MarkReadScope::Folder` role guard: drafts and sent are never eligible;
 * junk and trash include themselves only when they are the target root; other
 * folders recursively include selectable non-junk/trash/drafts/sent descendants.
 * Returns `null` when the target has no eligible selectable folders.
 */
export function folderMarkReadStats(node: FolderNode): { unreadCount: number; countsKnown: boolean } | null {
  const rootRole = node.folder.role
  if (rootRole === 'drafts' || rootRole === 'sent') return null
  const isChildAllowed = (role: FolderRole) => {
    if (rootRole === 'junk') return role !== 'trash' && role !== 'drafts' && role !== 'sent'
    if (rootRole === 'trash') return role !== 'junk' && role !== 'drafts' && role !== 'sent'
    return !UNCOUNTED_ROLES.has(role)
  }
  let hasEligible = false
  let unreadCount = 0
  let countsKnown = true
  const visit = (current: FolderNode, isRoot: boolean) => {
    const { folder } = current
    if (!isRoot && (!isChildAllowed(folder.role) || folder.virtualSummary)) return
    if (folder.selectable) {
      hasEligible = true
      unreadCount += folder.unreadCount
      if (!folder.countsKnown) countsKnown = false
    }
    for (const child of current.children) visit(child, false)
  }
  visit(node, true)
  return hasEligible ? { unreadCount, countsKnown } : null
}

/** Finds a node by folder id within a forest built by `buildFolderTree`. */
export function findFolderNode(nodes: FolderNode[], folderId: string): FolderNode | null {
  for (const node of nodes) {
    if (node.folder.id === folderId) return node
    const found = findFolderNode(node.children, folderId)
    if (found) return found
  }
  return null
}

const ROLE_ORDER: FolderRole[] = ['inbox', 'drafts', 'sent', 'archive', 'junk', 'trash', 'other']

const collator = new Intl.Collator('zh-CN', { numeric: true })

function compareFolders(a: Folder, b: Folder) {
  if (a.sortOrder != null && b.sortOrder != null && a.sortOrder !== b.sortOrder) {
    return a.sortOrder - b.sortOrder
  }
  if (a.sortOrder != null) return -1
  if (b.sortOrder != null) return 1
  return ROLE_ORDER.indexOf(a.role) - ROLE_ORDER.indexOf(b.role) || collator.compare(a.name, b.name)
}

/** Label shown for a pinned folder: custom short alias when set, otherwise its regular label. */
export function pinnedFolderLabel(folder: Folder): string {
  const alias = folder.pinnedAlias?.trim()
  return alias && alias.length > 0 ? alias : folderLabel(folder)
}

/** Full display path for tooltips (e.g. `Projects / Tech`), guarding against cycles. */
export function folderPathLabel(folder: Folder, foldersById: ReadonlyMap<string, Folder>): string {
  const parts: string[] = [folderLabel(folder)]
  const seen = new Set<string>([folder.id])
  let parentId = folder.parentId
  while (parentId && !seen.has(parentId)) {
    seen.add(parentId)
    const parent = foldersById.get(parentId)
    if (!parent || parent.accountId !== folder.accountId) break
    parts.unshift(folderLabel(parent))
    parentId = parent.parentId
  }
  return parts.join(' / ')
}

export function folderSubtreeHasInbox(node: FolderNode): boolean {
  return node.folder.role === 'inbox' || node.children.some(folderSubtreeHasInbox)
}

export type PartitionedFolderTree = {
  /** Visible folder hierarchy; unread totals exclude hidden folders and their subtrees. */
  visible: FolderNode[]
  /** Hidden subtree roots (each keeping its own descendants intact) in display order. */
  hidden: FolderNode[]
  /** Number of top-level hidden entries shown when the hidden section is expanded. */
  hiddenCount: number
}

/**
 * Splits one account's folders into visible and hidden hierarchies without
 * promoting children of a hidden parent to the account root, and ensures
 * hidden subtrees never inflate collapsed parent or account unread totals.
 */
export function partitionFolderTree(folders: Folder[]): PartitionedFolderTree {
  const ids = new Set(folders.map((folder) => folder.id))
  const byParent = new Map<string | null, Folder[]>()
  for (const folder of folders) {
    const parent = folder.parentId && ids.has(folder.parentId) ? folder.parentId : null
    byParent.set(parent, [...(byParent.get(parent) ?? []), folder])
  }
  const hasInboxInSubtree = (folder: Folder): boolean =>
    folder.role === 'inbox' || (byParent.get(folder.id) ?? []).some(hasInboxInSubtree)
  const buildFull = (folder: Folder): FolderNode => {
    const children = (byParent.get(folder.id) ?? []).slice().sort(compareFolders).map(buildFull)
    return {
      folder,
      children,
      unreadWithChildren: countedUnread(folder) + children.reduce((total, child) => total + child.unreadWithChildren, 0),
      junkUnread: (folder.role === 'junk' && folder.selectable && folder.countsKnown && folder.unreadCount > 0) || children.some((child) => child.junkUnread),
      countsKnown: (!countsUnread(folder) || folder.countsKnown) && children.every((child) => child.countsKnown),
    }
  }
  const hidden: FolderNode[] = []
  const buildVisible = (parent: string | null): FolderNode[] => {
    const siblings = (byParent.get(parent) ?? []).slice().sort(compareFolders)
    const visible: FolderNode[] = []
    for (const folder of siblings) {
      if (folder.hidden && !hasInboxInSubtree(folder)) {
        hidden.push(buildFull(folder))
        continue
      }
      const children = buildVisible(folder.id)
      visible.push({
        folder,
        children,
        unreadWithChildren: countedUnread(folder) + children.reduce((total, child) => total + child.unreadWithChildren, 0),
        junkUnread: (folder.role === 'junk' && folder.selectable && folder.countsKnown && folder.unreadCount > 0) || children.some((child) => child.junkUnread),
        countsKnown: (!countsUnread(folder) || folder.countsKnown) && children.every((child) => child.countsKnown),
      })
    }
    return visible
  }
  const visible = buildVisible(null)
  return { visible, hidden, hiddenCount: hidden.length }
}

/**
 * Builds one account's folder tree: system folders first in a fixed order,
 * then user folders by name. A folder whose parent is missing is shown at the
 * top level rather than dropped.
 */
export function buildFolderTree(folders: Folder[]): FolderNode[] {
  const ids = new Set(folders.map((folder) => folder.id))
  const byParent = new Map<string | null, Folder[]>()
  for (const folder of folders) {
    const parent = folder.parentId && ids.has(folder.parentId) ? folder.parentId : null
    byParent.set(parent, [...(byParent.get(parent) ?? []), folder])
  }
  const build = (parent: string | null): FolderNode[] =>
    (byParent.get(parent) ?? []).sort(compareFolders).map((folder) => {
      const children = build(folder.id)
      return {
        folder,
        children,
        unreadWithChildren: countedUnread(folder) + children.reduce((total, child) => total + child.unreadWithChildren, 0),
        junkUnread: (folder.role === 'junk' && folder.selectable && folder.countsKnown && folder.unreadCount > 0) || children.some((child) => child.junkUnread),
        countsKnown: (!countsUnread(folder) || folder.countsKnown) && children.every((child) => child.countsKnown),
      }
    })
  return build(null)
}

function loadIds(key: string): Set<string> {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(key) ?? '[]')
    return new Set(Array.isArray(value) ? value.filter((item) => typeof item === 'string') : [])
  } catch {
    return new Set()
  }
}

/** Remembers which folders with subfolders the user collapsed; they start expanded. */
const COLLAPSED_KEY = 'mailx.sidebar.collapsed'

export function loadCollapsed(): Set<string> {
  return loadIds(instanceStorageKey(COLLAPSED_KEY))
}

export function saveCollapsed(collapsed: Set<string>) {
  localStorage.setItem(instanceStorageKey(COLLAPSED_KEY), JSON.stringify([...collapsed]))
}

/** Remembers which accounts and top rows (收件箱's accounts, 更多, ...) the user opened; they start collapsed. */
const EXPANDED_KEY = 'mailx.sidebar.expanded'

export function loadExpanded(): Set<string> {
  return loadIds(instanceStorageKey(EXPANDED_KEY))
}

export function saveExpanded(expanded: Set<string>) {
  localStorage.setItem(instanceStorageKey(EXPANDED_KEY), JSON.stringify([...expanded]))
}

/** A folder and everything below it, as deleting the folder takes them all. */
export function folderWithDescendants(folders: readonly Folder[], id: string): string[] {
  const subtree = new Set([id])
  for (let changed = true; changed;) {
    changed = false
    for (const row of folders) {
      if (row.parentId && subtree.has(row.parentId) && !subtree.has(row.id)) {
        subtree.add(row.id)
        changed = true
      }
    }
  }
  return [...subtree]
}
