import type { Folder, FolderRole } from '@/generated/accounts'
import type { BackupScope } from '@/lib/mail-backup'
import { buildFolderTree, type FolderNode } from '@/features/mail/folder-tree'
import { folderLabel } from '@/features/mail/mailbox'

export type Kind = FolderRole | 'special'
export const kinds: Kind[] = ['inbox', 'sent', 'archive', 'drafts', 'junk', 'trash', 'special', 'other']
export type Branch = { folder: Folder; children: Branch[]; ids: string[]; own: boolean }
export type FolderRange = ReturnType<typeof folderRange>
export type FolderPick = { range: FolderRange; ids: string[]; mailbox?: string }
export type FolderAction = 'recommended' | 'all' | { kind: Kind; checked: boolean }

// Only scope grants membership. Sidebar metadata contributes ordering and non-selectable ancestors.
export function folderRange(scope: Pick<BackupScope, 'accountId' | 'folders'>, tree: Folder[]) {
  const folders = tree.filter(f => f.accountId === scope.accountId && f.origin === 'remote')
  const metadata = new Map(folders.map(f => [f.id, f]))
  const allowed = new Map(scope.folders.map(f => [f.id, f]))
  const groups = new Map<Kind, string[]>(kinds.map(kind => [kind, []]))
  const recommended: string[] = []
  const seen = new Set<string>()
  function visit(nodes: FolderNode[], excluded = false): Branch[] {
    return nodes.flatMap(({ folder, children }) => {
      const entry = allowed.get(folder.id)
      const role = entry?.role ?? folder.role
      const skip = excluded || role === 'junk' || role === 'trash' || role === 'drafts'
      const nested = visit(children, skip)
      if (!entry && !nested.length) return []
      const ids = nested.flatMap(child => child.ids)
      if (entry) {
        seen.add(folder.id)
        ids.unshift(folder.id)
        const special = folder.virtualSummary || entry.onDemand || (role === 'other' && folder.systemProtected)
        groups.get(special ? 'special' : role)!.push(folder.id)
        if (!skip && !special) recommended.push(folder.id)
      }
      return [{ folder: entry ? { ...folder, name: entry.name, role } : folder, children: nested, own: !!entry, ids }]
    })
  }
  const branches = visit(buildFolderTree(folders))
  // Until sidebar metadata arrives, use the scope role and keep unknown custom folders opt-in.
  for (const item of scope.folders) {
    if (seen.has(item.id)) continue
    const folder: Folder = metadata.get(item.id) ?? { ...item, accountId: scope.accountId, origin: 'remote', parentId: null,
      selectable: true, countsKnown: false, unreadCount: 0, totalCount: 0, archivedCount: 0, archivedUnreadCount: 0 }
    branches.push({ folder, own: true, ids: [item.id], children: [] })
    groups.get(item.onDemand ? 'special' : item.role)!.push(item.id)
    if (!item.onDemand && (item.selectedByDefault || item.role === 'archive')) recommended.push(item.id)
  }
  const all = [...allowed.keys()]
  const selected = new Set(recommended)
  return { accountId: scope.accountId, branches, groups, allowed, all, recommended: all.filter(id => selected.has(id)) }
}

// A standard folder is editable only in the type grid. Promote its custom children
// without lending the parent checkbox any of their IDs (or vice versa).
export function groupBranches(range: FolderRange, kind: 'special' | 'other') {
  const targets = new Set(range.groups.get(kind))
  function visit(nodes: Branch[]): Branch[] {
    return nodes.flatMap(node => {
      const children = visit(node.children)
      const own = targets.has(node.folder.id)
      const container = !node.own && node.folder.role === 'other' && !node.folder.systemProtected && !node.folder.virtualSummary
      if (!own && (!container || !children.length)) return children
      const ids = children.flatMap(child => child.ids)
      if (own) ids.unshift(node.folder.id)
      return [{ ...node, own, children, ids }]
    })
  }
  return visit(range.branches)
}

export function folderTrails(range: FolderRange) {
  const paths = new Map<string, string[]>()
  function visit(branch: Branch, parents: string[]) {
    const path = [...parents, folderLabel(branch.folder)]
    paths.set(branch.folder.id, path)
    for (const child of branch.children) visit(child, path)
  }
  for (const root of range.branches) visit(root, [])
  return paths
}

export function folderPaths(range: FolderRange, selected?: ReadonlySet<string>, distinguish = true) {
  const paths = new Map<string, string>()
  const seen = new Set<string>()
  const duplicates = new Set<string>()
  for (const [id, trail] of folderTrails(range)) {
    if (!range.allowed.has(id)) continue
    const path = trail.join(' / ')
    if (seen.has(path)) duplicates.add(path)
    seen.add(path)
    if (!selected || selected.has(id)) paths.set(id, path)
  }
  if (distinguish && duplicates.size) {
    for (const [id, path] of paths) if (duplicates.has(path)) paths.set(id, path + ' [' + id + ']')
  }
  return paths
}

export function selectedPaths({ range, ids }: FolderPick) {
  return Array.from(folderPaths(range, new Set(ids)).values())
}

export function toggleFolders(ids: string[], targets: string[], checked: boolean) {
  const next = new Set(ids)
  for (const id of targets) {
    if (checked) next.add(id)
    else next.delete(id)
  }
  return [...next]
}

export function applyFolders({ range, ids }: FolderPick, action: FolderAction) {
  if (typeof action === 'string') return range[action]
  return toggleFolders(ids, range.groups.get(action.kind)!, action.checked)
}

export function filterBranches(branches: Branch[], term: string, paths: Map<string, string[]>): Branch[] {
  if (!term) return branches
  return branches.flatMap(node => {
    const path = paths.get(node.folder.id)?.join(' / ') ?? ''
    const normalize = (name: string) => name.toLocaleLowerCase().replace(/\s*\/\s*/g, '/')
    if ([node.folder.name, folderLabel(node.folder), path].some(name => normalize(name).includes(normalize(term)))) return [node]
    const children = filterBranches(node.children, term, paths)
    // A filtered parent toggles visible results only.
    return children.length ? [{ ...node, own: false, children, ids: children.flatMap(child => child.ids) }] : []
  })
}
