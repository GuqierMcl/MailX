import { createContext, useContext } from 'react'
import { PointerActivationConstraints, PointerSensor } from '@dnd-kit/dom'
import type { Account, EmailSummary, Folder, MailCategory } from '@/generated/accounts'
import { isInboxEmail } from './use-archive-email'
import { deletesForGood } from './use-delete-email'
import { accountMoveAbility, canRestoreToInbox, moveTargets, type MoveItem } from './use-move-email'

export const MAIL_DRAG_TYPE = 'mail-item'
export const PINNED_DRAG_TYPE = 'pinned-folder'
export const TAG_DRAG_TYPE = 'sidebar-tag'
export const ACCOUNT_DRAG_TYPE = 'sidebar-account'
export const GROUP_DRAG_TYPE = 'sidebar-account-group'

export function siblingDragType(groupKey: string): string {
  return `sibling:${groupKey}`
}

/** Drag activation threshold keeping normal clicks, selection, and wheel swipes crisp. */
export const MAIL_DND_ACTIVATION = (event: PointerEvent) => (
  event.pointerType === 'touch'
    ? [new PointerActivationConstraints.Delay({ value: 250, tolerance: 5 })]
    : [new PointerActivationConstraints.Distance({ value: 6 })]
)

/**
 * Shared pointer sensor for the mail workbench and sidebar:
 * - Email cards can be dragged from anywhere on the card (including their main
 *   row `<button>` and avatar `<button>`), excluding quick-action/swipe buttons
 *   and text inputs/links.
 * - Sortables with an explicit `handle` (pinned and sibling folder buttons)
 *   activate from anywhere inside that handle while ignoring sibling action buttons.
 */
export const MAIL_POINTER_SENSOR = PointerSensor.configure({
  activationConstraints: MAIL_DND_ACTIVATION,
  preventActivation(event, source) {
    const { target } = event
    if (!(target instanceof Element)) return false
    if (source.type === MAIL_DRAG_TYPE) {
      return Boolean(
        target.closest(
          '[data-slot="email-quick-actions"], [data-swipe-hint], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], [contenteditable]:not([contenteditable="false"])',
        ),
      )
    }
    if (source.handle) {
      return !source.handle.contains(target)
    }
    if (target === source.element) return false
    const interactive = target.closest(
      'input:not([disabled]), select:not([disabled]), textarea:not([disabled]), button:not([disabled]), a[href], [contenteditable]:not([contenteditable="false"])',
    )
    return Boolean(interactive && interactive !== source.element)
  },
})

export type MailDragItem = MoveItem & {
  isRead?: boolean
  isStarred?: boolean
  archived?: boolean
  setAside?: boolean
  tagIds?: readonly string[]
}

export type MailDragData = {
  kind: 'mail-item'
  email: EmailSummary
  items: MailDragItem[]
  label: string
  fromSelection: boolean
}

export type PinnedDragData =
  | { kind: 'pinned-folder'; key: string; folder: Folder }
  | { kind: 'pinned-tag'; key: string; tagId: string }

export type TagDragData = {
  kind: 'sidebar-tag'
  tagId: string
}

export type AccountDragData = {
  kind: 'sidebar-account'
  account: Account
  groupId: string | null
}

export type GroupDragData = {
  kind: 'sidebar-account-group'
  groupId: string
}

export type AccountUngroupDropData = {
  kind: 'account-ungroup-drop'
}

export type AccountGroupJoinDropData = {
  kind: 'account-group-join'
  groupId: string
}

export type SiblingDragData =
  | {
      kind: 'sibling-folder'
      folder: Folder
      accountId: string
      parentId: string | null
      groupKey: string
    }
  | {
      kind: 'sibling-archived'
      accountId: string
      parentId: null
      groupKey: string
    }

export function isSiblingDragData(data: { kind?: string } | undefined): data is SiblingDragData {
  return data?.kind === 'sibling-folder' || data?.kind === 'sibling-archived'
}

export type SidebarDropTarget =
  | { kind: 'folder'; folder: Folder; fromPinned?: boolean }
  | { kind: 'unifiedRole'; role: 'inbox' | 'trash' | 'junk' }
  | { kind: 'archive'; accountId: string | null }
  | { kind: 'setAside'; accountId: string | null }
  | { kind: 'star'; accountId: string | null }
  | { kind: 'tag'; tagId: string }
  | { kind: 'category'; category: MailCategory }

export type SidebarDropData = {
  kind: 'sidebar-drop'
  target: SidebarDropTarget
}

export type AutoExpandDropData = {
  kind: 'auto-expand'
  targetType: 'account' | 'account-group' | 'folder' | 'more' | 'section'
  id: string
}

export type MailDropOutcome =
  | { kind: 'move'; items: MailDragItem[]; target: Folder }
  | { kind: 'moveByAccount'; moves: Array<{ items: MailDragItem[]; target: Folder }>; unarchiveItems?: MailDragItem[]; unsetAsideItems?: MailDragItem[] }
  | { kind: 'copyToLocal'; emailIds: string[]; target: Folder }
  | { kind: 'trashBatch'; items: MailDragItem[] }
  | { kind: 'archive'; items: MailDragItem[] }
  | { kind: 'unarchive'; items: MailDragItem[] }
  | { kind: 'setAside'; items: MailDragItem[] }
  | { kind: 'unsetAside'; items: MailDragItem[] }
  | { kind: 'star'; items: MailDragItem[] }
  | { kind: 'tag'; emailIds: string[]; tagId: string }
  | { kind: 'category'; emailIds: string[]; category: MailCategory }
  | null

/**
 * Resolves what dropping `items` onto `targetFolder` should do:
 * - Same-account move (remote server move for IMAP/EWS/Graph, local move for POP3/local container,
 *   plus POP3 Trash -> Inbox restore).
 * - Locally-archived Inbox mail dropped onto its account's Inbox -> unarchive back to Inbox.
 * - Remote/POP3 -> Local Container user folder: safe copy archive (`deleteOriginal: false`).
 * - Cross-remote-account, non-selectable, Drafts, or same-folder drops are rejected (`null`).
 */
export function resolveMailDrop(
  rawItems: MailDragItem[],
  targetFolder: Folder,
  accountsById: ReadonlyMap<string, Account>,
  folders: Folder[],
): MailDropOutcome {
  const items = rawItems.filter((item) => !item.localOnly)
  if (items.length === 0) return null
  if (!targetFolder.selectable || targetFolder.role === 'drafts') return null

  const targetAccount = accountsById.get(targetFolder.accountId)
  if (!targetAccount) return null

  // Dropping onto a user folder inside the Local Container: either same-container move
  // or a safe copy-archive from one or more remote/POP3 accounts.
  if (targetAccount.authentication.kind === 'local' && targetFolder.origin === 'local' && targetFolder.role === 'other') {
    const allLocalContainer = items.every((item) => item.accountId === targetFolder.accountId)
    if (allLocalContainer) {
      if (items.every((item) => item.folderId === targetFolder.id)) return null
      return { kind: 'move', items, target: targetFolder }
    }
    const allNonLocalContainer = items.every((item) => {
      const sourceAccount = accountsById.get(item.accountId)
      return Boolean(sourceAccount && sourceAccount.authentication.kind !== 'local')
    })
    if (allNonLocalContainer) {
      return { kind: 'copyToLocal', emailIds: items.map((item) => item.id), target: targetFolder }
    }
    return null
  }

  // Same-account move (server folder for IMAP/EWS/Graph; own local folders + Trash->Inbox for POP3).
  const sourceAccountId = items[0].accountId
  if (sourceAccountId !== targetFolder.accountId) return null
  if (items.some((item) => item.accountId !== sourceAccountId)) return null
  if (items.some((item) => folders.find((folder) => folder.id === item.folderId)?.role === 'drafts')) return null

  const inTarget = items.filter((item) => item.folderId === targetFolder.id)
  const outsideTarget = items.filter((item) => item.folderId !== targetFolder.id)
  const archivedInTarget = targetFolder.role === 'inbox'
    ? inTarget.filter((item) => item.archived === true)
    : []
  const setAsideInTarget = targetFolder.role === 'inbox'
    ? inTarget.filter((item) => item.setAside === true)
    : []

  if (outsideTarget.length === 0) {
    if (archivedInTarget.length > 0 && setAsideInTarget.length === 0) {
      return { kind: 'unarchive', items: archivedInTarget }
    }
    if (setAsideInTarget.length > 0 && archivedInTarget.length === 0) {
      return { kind: 'unsetAside', items: setAsideInTarget }
    }
    if (archivedInTarget.length > 0 && setAsideInTarget.length > 0) {
      return {
        kind: 'moveByAccount',
        moves: [],
        unarchiveItems: archivedInTarget,
        unsetAsideItems: setAsideInTarget,
      }
    }
    return null
  }

  const ability = accountMoveAbility(targetAccount)
  const allowed = moveTargets(folders, sourceAccountId, outsideTarget, ability)
  const canMoveOutside = allowed.some((folder) => folder.id === targetFolder.id)
    || (targetFolder.role === 'inbox' && canRestoreToInbox(outsideTarget, folders, (id) => accountMoveAbility(accountsById.get(id))))
  if (!canMoveOutside) return null

  if (archivedInTarget.length > 0 || setAsideInTarget.length > 0) {
    return {
      kind: 'moveByAccount',
      moves: [{ items: outsideTarget, target: targetFolder }],
      ...(archivedInTarget.length > 0 ? { unarchiveItems: archivedInTarget } : {}),
      ...(setAsideInTarget.length > 0 ? { unsetAsideItems: setAsideInTarget } : {}),
    }
  }
  return { kind: 'move', items: outsideTarget, target: targetFolder }
}

function groupByAccount(items: MailDragItem[]): Map<string, MailDragItem[]> {
  const groups = new Map<string, MailDragItem[]>()
  for (const item of items) {
    const list = groups.get(item.accountId)
    if (list) list.push(item)
    else groups.set(item.accountId, [item])
  }
  return groups
}

/** Resolves dropping dragged messages onto any sidebar target (folder, unified role, archive, star, or tag). */
export function resolveSidebarDrop(
  rawItems: MailDragItem[],
  dropTarget: SidebarDropTarget,
  accountsById: ReadonlyMap<string, Account>,
  folders: Folder[],
): MailDropOutcome {
  if (dropTarget.kind === 'folder') {
    return resolveMailDrop(rawItems, dropTarget.folder, accountsById, folders)
  }

  const items = rawItems.filter((item) => !item.localOnly)
  if (items.length === 0) return null

  if (dropTarget.kind === 'archive') {
    const eligible = items.filter(
      (item) => !item.archived
        && isInboxEmail({ folderId: item.folderId, localOnly: Boolean(item.localOnly) }, folders)
        && (dropTarget.accountId === null || item.accountId === dropTarget.accountId),
    )
    return eligible.length > 0 ? { kind: 'archive', items: eligible } : null
  }

  if (dropTarget.kind === 'setAside') {
    const eligible = items.filter(
      (item) => !item.setAside
        && isInboxEmail({ folderId: item.folderId, localOnly: Boolean(item.localOnly) }, folders)
        && (dropTarget.accountId === null || item.accountId === dropTarget.accountId),
    )
    return eligible.length > 0 ? { kind: 'setAside', items: eligible } : null
  }

  if (dropTarget.kind === 'star') {
    const eligible = items.filter(
      (item) => !item.isStarred
        && (dropTarget.accountId === null || item.accountId === dropTarget.accountId),
    )
    return eligible.length > 0 ? { kind: 'star', items: eligible } : null
  }

  if (dropTarget.kind === 'tag') {
    const eligible = items.filter((item) => !(item.tagIds ?? []).includes(dropTarget.tagId))
    return eligible.length > 0
      ? { kind: 'tag', emailIds: eligible.map((item) => item.id), tagId: dropTarget.tagId }
      : null
  }

  if (dropTarget.kind === 'category') {
    const distinctIds = [...new Set(items.map((item) => item.id))]
    return distinctIds.length > 0
      ? { kind: 'category', emailIds: distinctIds, category: dropTarget.category }
      : null
  }

  // Unified role rows: Inbox, Trash, Junk.
  if (dropTarget.role === 'trash') {
    // Dropping onto Trash must never trigger permanent deletion for mail already in Trash
    // or accounts without a selectable Trash folder.
    const eligible = items.filter(
      (item) => !deletesForGood(item, folders)
        && folders.find((folder) => folder.id === item.folderId)?.role !== 'drafts',
    )
    if (eligible.length === 0) return null
    const groups = groupByAccount(eligible)
    if (groups.size === 1) {
      const [accountId, accountItems] = [...groups.entries()][0]
      const trashFolder = folders.find((folder) => folder.accountId === accountId && folder.role === 'trash' && folder.selectable)
      return trashFolder ? resolveMailDrop(accountItems, trashFolder, accountsById, folders) : null
    }
    return { kind: 'trashBatch', items: eligible }
  }

  if (dropTarget.role === 'junk') {
    const moves: Array<{ items: MailDragItem[]; target: Folder }> = []
    for (const [accountId, groupItems] of groupByAccount(items)) {
      const junkFolder = folders.find((folder) => folder.accountId === accountId && folder.role === 'junk' && folder.selectable)
      if (!junkFolder) continue
      const resolved = resolveMailDrop(groupItems, junkFolder, accountsById, folders)
      if (resolved?.kind === 'move') moves.push({ items: resolved.items, target: resolved.target })
    }
    if (moves.length === 0) return null
    if (moves.length === 1) return { kind: 'move', items: moves[0].items, target: moves[0].target }
    return { kind: 'moveByAccount', moves }
  }

  // Unified Inbox: move mail from other folders back to each account's Inbox and/or restore archived / set-aside mail.
  const moves: Array<{ items: MailDragItem[]; target: Folder }> = []
  const unarchiveItems: MailDragItem[] = []
  const unsetAsideItems: MailDragItem[] = []
  for (const [accountId, groupItems] of groupByAccount(items)) {
    const inboxFolder = folders.find((folder) => folder.accountId === accountId && folder.role === 'inbox' && folder.selectable)
    if (!inboxFolder) continue
    const resolved = resolveMailDrop(groupItems, inboxFolder, accountsById, folders)
    if (resolved?.kind === 'move') moves.push({ items: resolved.items, target: resolved.target })
    else if (resolved?.kind === 'unarchive') unarchiveItems.push(...resolved.items)
    else if (resolved?.kind === 'unsetAside') unsetAsideItems.push(...resolved.items)
    else if (resolved?.kind === 'moveByAccount') {
      moves.push(...resolved.moves)
      if (resolved.unarchiveItems) unarchiveItems.push(...resolved.unarchiveItems)
      if (resolved.unsetAsideItems) unsetAsideItems.push(...resolved.unsetAsideItems)
    }
  }
  if (moves.length === 0 && unarchiveItems.length === 0 && unsetAsideItems.length === 0) return null
  if (moves.length === 0 && unsetAsideItems.length === 0) return { kind: 'unarchive', items: unarchiveItems }
  if (moves.length === 0 && unarchiveItems.length === 0) return { kind: 'unsetAside', items: unsetAsideItems }
  if (moves.length === 1 && unarchiveItems.length === 0 && unsetAsideItems.length === 0) {
    return { kind: 'move', items: moves[0].items, target: moves[0].target }
  }
  return {
    kind: 'moveByAccount',
    moves,
    ...(unarchiveItems.length > 0 ? { unarchiveItems } : {}),
    ...(unsetAsideItems.length > 0 ? { unsetAsideItems } : {}),
  }
}

/**
 * Accounts whose folder trees should ephemerally auto-expand while dragging `rawItems`:
 * - The source account itself when all movable items belong to a single account;
 * - Any Local Container account with user folders whenever `rawItems` can drop there
 *   (same-container move or remote/POP3 copy-archive).
 */
export function dragExpandableAccountIds(
  rawItems: MailDragItem[],
  accountsById: ReadonlyMap<string, Account>,
  folders: Folder[],
): Set<string> {
  const result = new Set<string>()
  const items = rawItems.filter((item) => !item.localOnly)
  if (items.length === 0) return result

  const firstAccountId = items[0].accountId
  const singleAccount = items.every((item) => item.accountId === firstAccountId)
  if (singleAccount && folders.some((folder) => folder.accountId === firstAccountId)) {
    result.add(firstAccountId)
  }

  const allNonLocal = items.every((item) => {
    const sourceAccount = accountsById.get(item.accountId)
    return Boolean(sourceAccount && sourceAccount.authentication.kind !== 'local')
  })
  for (const account of accountsById.values()) {
    if (account.authentication.kind !== 'local') continue
    if (!folders.some((folder) => folder.accountId === account.id && folder.role !== 'trash')) continue
    if (allNonLocal || (singleAccount && firstAccountId === account.id)) {
      result.add(account.id)
    }
  }
  return result
}

export type ActiveMailDrag = {
  items: MailDragItem[]
  label: string
  fromSelection: boolean
}

export type MailDndContextValue = {
  hasProvider: boolean
  activeMailDrag: ActiveMailDrag | null
  canDropOnFolder: (targetFolder: Folder) => MailDropOutcome
  canDropOnTarget: (target: SidebarDropTarget) => MailDropOutcome
}

const DEFAULT_CONTEXT: MailDndContextValue = {
  hasProvider: false,
  activeMailDrag: null,
  canDropOnFolder: () => null,
  canDropOnTarget: () => null,
}

export const MailDndContext = createContext<MailDndContextValue>(DEFAULT_CONTEXT)

export function useMailDnd(): MailDndContextValue {
  return useContext(MailDndContext)
}
