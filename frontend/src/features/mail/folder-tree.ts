import type { Folder, FolderRole } from '@/generated/accounts'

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

const UNCOUNTED_ROLES: ReadonlySet<FolderRole> = new Set(['junk', 'trash', 'drafts', 'sent'])

/** Whether a folder displays its own unread count and contributes to totals above it. */
export function countsUnread(folder: Folder): boolean {
  return folder.selectable && !UNCOUNTED_ROLES.has(folder.role)
}

/** The unread number a folder contributes to totals above it. */
export function countedUnread(folder: Folder) {
  return countsUnread(folder) ? folder.unreadCount : 0
}

const ROLE_ORDER: FolderRole[] = ['inbox', 'drafts', 'sent', 'archive', 'junk', 'trash', 'other']

const collator = new Intl.Collator('zh-CN', { numeric: true })

function compareFolders(a: Folder, b: Folder) {
  return ROLE_ORDER.indexOf(a.role) - ROLE_ORDER.indexOf(b.role) || collator.compare(a.name, b.name)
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
  return loadIds(COLLAPSED_KEY)
}

export function saveCollapsed(collapsed: Set<string>) {
  localStorage.setItem(COLLAPSED_KEY, JSON.stringify([...collapsed]))
}

/** Remembers which accounts and top rows (收件箱's accounts, 更多, ...) the user opened; they start collapsed. */
const EXPANDED_KEY = 'mailx.sidebar.expanded'

export function loadExpanded(): Set<string> {
  return loadIds(EXPANDED_KEY)
}

export function saveExpanded(expanded: Set<string>) {
  localStorage.setItem(EXPANDED_KEY, JSON.stringify([...expanded]))
}
