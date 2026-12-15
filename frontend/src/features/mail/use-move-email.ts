import { useCallback, useEffect, useRef, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { Account, Folder } from '@/generated/accounts'
import { toast } from '@/components/ui/toast'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { isGraphAccount } from '@/features/accounts/account-status'
import { folderLabel } from './mailbox'
import type { BatchSettle } from './use-delete-email'
import { SELECTION_LIMIT } from './use-list-selection'

/** What a move picks from: one server message or several of the same account. */
export type MoveItem = { id: string; accountId: string; folderId: string; localOnly?: boolean }

/** The picker's question: which messages, and what to do when it closes. */
export type MoveRequest = { items: MoveItem[]; settle?: BatchSettle }

/**
 * Where an account can file mail: on its server folders, between its own
 * local folders, or nowhere. POP3 and the local container have no server
 * folder to move into, so a move there only ever lands in a local folder.
 */
export type MoveAbility = 'server' | 'local' | 'none'

/** The move ability of an account, from the connection it uses. */
export function accountMoveAbility(account: Account | undefined): MoveAbility {
  if (!account) return 'none'
  if ('ews' in account) return 'none'
  if ('pop3' in account) return 'local'
  if ('imap' in account || isGraphAccount(account)) return 'server'
  return 'local'
}

// The core's window is a few seconds; never let a skewed clock close the toast at once.
const MAX_UNDO_TOAST_MS = 60_000
function undoTimeout(undoUntil: string) {
  const left = Date.parse(undoUntil) - Date.now()
  return Number.isFinite(left) ? Math.min(Math.max(left, 0), MAX_UNDO_TOAST_MS) : 0
}

const RECENT_KEY = 'mailx.move.recent'
const RECENT_LIMIT = 3

/** The last folders messages were moved to, newest first, per account. */
export function loadRecentTargets(accountId: string): string[] {
  try {
    const value: unknown = JSON.parse(globalThis.localStorage?.getItem(RECENT_KEY) ?? '{}')
    const list = value && typeof value === 'object' ? (value as Record<string, unknown>)[accountId] : null
    return Array.isArray(list) ? list.filter((id): id is string => typeof id === 'string').slice(0, RECENT_LIMIT) : []
  } catch {
    return []
  }
}

function rememberTarget(accountId: string, folderId: string) {
  try {
    const value: unknown = JSON.parse(globalThis.localStorage?.getItem(RECENT_KEY) ?? '{}')
    const all = value && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : {}
    const previous = loadRecentTargets(accountId).filter((id) => id !== folderId)
    all[accountId] = [folderId, ...previous].slice(0, RECENT_LIMIT)
    globalThis.localStorage?.setItem(RECENT_KEY, JSON.stringify(all))
  } catch { /* Optional memory. */ }
}

/**
 * Folders a message of `accountId` can be moved to: selectable, not Drafts,
 * not where every item already is, and on the side the account can file into.
 * A local target is a folder of the account itself (its own Sent and Trash,
 * or a folder of the local container); a server target is a folder the
 * account's server holds.
 */
export function moveTargets(folders: Folder[], accountId: string, items: Pick<MoveItem, 'folderId'>[], ability: MoveAbility = 'server'): Folder[] {
  if (ability === 'none') return []
  const wantOrigin = ability === 'local' ? 'local' : 'remote'
  const sources = new Set(items.map((item) => item.folderId))
  return folders.filter((folder) => folder.accountId === accountId && folder.selectable && folder.role !== 'drafts'
    && folder.origin === wantOrigin
    && !(sources.size === 1 && sources.has(folder.id)))
}

/**
 * Whether these messages can be moved together: messages of one account,
 * outside Drafts and outside local sent copies, with somewhere to go, and an
 * account whose folders can take a move at all. Exchange accounts cannot move
 * mail yet, and a POP3 or local account only moves between its local folders.
 */
export function canMove(items: MoveItem[], folders: Folder[], abilityOf: (accountId: string) => MoveAbility): boolean {
  const server = items.filter((item) => !item.localOnly)
  if (server.length === 0) return false
  const account = server[0].accountId
  const ability = abilityOf(account)
  if (ability === 'none' || server.some((item) => item.accountId !== account)) return false
  if (server.some((item) => folders.find((folder) => folder.id === item.folderId)?.role === 'drafts')) return false
  return moveTargets(folders, account, server, ability).length > 0
}

/** The account's inbox, for "move back to inbox" from Trash. */
export function inboxOf(folders: Folder[], accountId: string): Folder | undefined {
  return folders.find((folder) => folder.accountId === accountId && folder.role === 'inbox' && folder.selectable)
}

/**
 * Whether these messages can go back to their account's inbox: every one is
 * Trash mail of the same account, and that account has an inbox. An account
 * that cannot move mail at all (Exchange) has none.
 */
export function canRestoreToInbox(items: MoveItem[], folders: Folder[], abilityOf: (accountId: string) => MoveAbility): boolean {
  const movable = items.filter((item) => !item.localOnly)
  const account = movable[0]?.accountId
  if (!account || movable.length === 0 || movable.length !== items.length) return false
  if (abilityOf(account) === 'none' || movable.some((item) => item.accountId !== account)) return false
  if (!movable.every((item) => folders.find((folder) => folder.id === item.folderId)?.role === 'trash')) return false
  return Boolean(inboxOf(folders, account))
}

/**
 * Moves messages to another folder of their account. A server folder waits out
 * a few seconds and can be taken back; a local folder is done at once. The
 * messages show in the target at once either way. `onLeft` runs for each moved
 * message so the reader can let go of one that left the current view.
 */
export function useMoveEmail(client: MailxClient, folders: Folder[], onLeft: (email: { id: string }) => void) {
  const queryClient = useQueryClient()
  const [request, setRequest] = useState<MoveRequest | null>(null)
  const latest = useRef({ folders, onLeft })
  useEffect(() => { latest.current = { folders, onLeft } })

  const refresh = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    void queryClient.invalidateQueries({ queryKey: [...mailKeys.all, 'email'] })
    void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
  }, [queryClient])

  useEffect(() => client.onMoves(({ givenBack }) => {
    refresh()
    if (givenBack > 0) toast.error(t('mail:moveGivenBack', { count: givenBack }))
  }), [client, refresh])

  const undo = useCallback(async (batchId: string) => {
    try {
      await client.undoMove(batchId)
      refresh()
    } catch (error) {
      toast.error(t('mail:undoMoveFailed'), { description: errorText(error) })
    }
  }, [client, refresh])

  /** Moves `items` to `target` now, without asking. */
  const moveTo = useCallback(async (items: MoveItem[], target: Folder, settle?: BatchSettle) => {
    const local = items.filter((item) => item.localOnly).map((item) => item.id)
    const ids = items.filter((item) => !item.localOnly).map((item) => item.id).slice(0, SELECTION_LIMIT)
    const idSet = new Set(ids)
    const localSet = new Set(local)
    const left = items.map((item) => item.id).filter((id) => !idSet.has(id) && !localSet.has(id))
    if (ids.length === 0) {
      settle?.({ done: [], failed: items.map((item) => item.id) })
      return
    }
    try {
      const moved = await client.moveEmails(ids, target.id, items.length > 1)
      const skipped = new Set(moved.skippedIds)
      const done = ids.filter((id) => !skipped.has(id))
      const failed = [...moved.skippedIds, ...local, ...left]
      rememberTarget(target.accountId, target.id)
      for (const id of done) latest.current.onLeft({ id })
      refresh()
      const name = folderLabel(target)
      // Back from Trash into the inbox reads as a restore, not a filing move.
      const restoring = target.role === 'inbox' && items.every((item) =>
        latest.current.folders.find((folder) => folder.id === item.folderId)?.role === 'trash')
      const title = failed.length > 0
        ? t('mail:movePartial', { count: done.length, failed: failed.length, folder: name })
        : restoring
          ? t('mail:restoredToInbox')
          : done.length > 1 ? t('mail:movedMany', { count: done.length, folder: name }) : t('mail:movedTo', { folder: name })
      const description = moved.serverCopiesGone > 0
        ? t('mail:restoreServerCopiesGone', { count: moved.serverCopiesGone })
        : undefined
      // A move between local folders is already done: there is nothing to take
      // back, so the toast only reports it.
      toast.info(title, moved.undoable
        ? {
            description,
            timeout: undoTimeout(moved.undoUntil),
            action: { label: t('mail:undo'), onClick: () => void undo(moved.batchId) },
          }
        : { description, timeout: undoTimeout(moved.undoUntil) })
      settle?.({ done, failed })
    } catch (error) {
      toast.error(t('mail:moveFailed'), { description: errorText(error) })
      settle?.({ done: [], failed: items.map((item) => item.id) })
    }
  }, [client, refresh, undo])

  /** Opens the folder picker for `items`; `settle` hears how it ended (cancel counts as nothing done). */
  const choose = useCallback((items: MoveItem[], settle?: BatchSettle) => {
    setRequest({ items, settle })
  }, [])

  const picker = {
    request,
    onCancel: () => {
      request?.settle?.({ done: [], failed: request.items.map((item) => item.id) })
      setRequest(null)
    },
    onPick: (target: Folder) => {
      const pending = request
      setRequest(null)
      if (pending) void moveTo(pending.items, target, pending.settle)
    },
  }
  return { choose, moveTo, picker }
}
