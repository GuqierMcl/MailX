import { createContext, useContext } from 'react'
import { PointerActivationConstraints } from '@dnd-kit/dom'
import type { Account, EmailSummary, Folder } from '@/generated/accounts'
import { accountMoveAbility, moveTargets, type MoveItem } from './use-move-email'

export const MAIL_DRAG_TYPE = 'mail-item'
export const PINNED_DRAG_TYPE = 'pinned-folder'

export function siblingDragType(groupKey: string): string {
  return `sibling:${groupKey}`
}

/** Drag activation threshold keeping normal clicks, selection, and wheel swipes crisp. */
export const MAIL_DND_ACTIVATION = (event: PointerEvent) => (
  event.pointerType === 'touch'
    ? [new PointerActivationConstraints.Delay({ value: 250, tolerance: 5 })]
    : [new PointerActivationConstraints.Distance({ value: 6 })]
)

export type MailDragData = {
  kind: 'mail-item'
  email: EmailSummary
  items: MoveItem[]
  label: string
  fromSelection: boolean
}

export type PinnedDragData = {
  kind: 'pinned-folder'
  folder: Folder
}

export type SiblingDragData = {
  kind: 'sibling-folder'
  folder: Folder
  accountId: string
  parentId: string | null
  groupKey: string
}

export type FolderDropData = {
  kind: 'folder-drop'
  folder: Folder
  fromPinned?: boolean
}

export type AutoExpandDropData = {
  kind: 'auto-expand'
  targetType: 'account' | 'folder'
  id: string
}

export type MailDropOutcome =
  | { kind: 'move'; items: MoveItem[]; target: Folder }
  | { kind: 'copyToLocal'; emailIds: string[]; target: Folder }
  | null

/**
 * Resolves what dropping `items` onto `targetFolder` should do:
 * - Same-account move (remote server move for IMAP/EWS/Graph, local move for POP3/local container).
 * - Remote/POP3 -> Local Container user folder: safe copy archive (`deleteOriginal: false`).
 * - Cross-remote-account, non-selectable, Drafts, or same-folder drops are rejected (`null`).
 */
export function resolveMailDrop(
  rawItems: MoveItem[],
  targetFolder: Folder,
  accountsById: ReadonlyMap<string, Account>,
  folders: Folder[],
): MailDropOutcome {
  const items = rawItems.filter((item) => !item.localOnly)
  if (items.length === 0) return null
  if (!targetFolder.selectable || targetFolder.role === 'drafts') return null
  if (items.every((item) => item.folderId === targetFolder.id)) return null

  const targetAccount = accountsById.get(targetFolder.accountId)
  if (!targetAccount) return null

  // Dropping onto a user folder inside the Local Container: either same-container move
  // or a safe copy-archive from one or more remote/POP3 accounts.
  if (targetAccount.authentication.kind === 'local' && targetFolder.origin === 'local' && targetFolder.role === 'other') {
    const allLocalContainer = items.every((item) => item.accountId === targetFolder.accountId)
    if (allLocalContainer) {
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

  // Same-account move (server folder for IMAP/EWS/Graph; own local folders for POP3/local).
  const sourceAccountId = items[0].accountId
  if (sourceAccountId !== targetFolder.accountId) return null
  if (items.some((item) => item.accountId !== sourceAccountId)) return null
  if (items.some((item) => folders.find((folder) => folder.id === item.folderId)?.role === 'drafts')) return null

  const ability = accountMoveAbility(targetAccount)
  const allowed = moveTargets(folders, sourceAccountId, items, ability)
  if (!allowed.some((folder) => folder.id === targetFolder.id)) return null
  return { kind: 'move', items, target: targetFolder }
}

export type ActiveMailDrag = {
  items: MoveItem[]
  label: string
  fromSelection: boolean
}

export type MailDndContextValue = {
  hasProvider: boolean
  activeMailDrag: ActiveMailDrag | null
  canDropOnFolder: (targetFolder: Folder) => MailDropOutcome
}

const DEFAULT_CONTEXT: MailDndContextValue = {
  hasProvider: false,
  activeMailDrag: null,
  canDropOnFolder: () => null,
}

export const MailDndContext = createContext<MailDndContextValue>(DEFAULT_CONTEXT)

export function useMailDnd(): MailDndContextValue {
  return useContext(MailDndContext)
}
