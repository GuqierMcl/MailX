import { useCallback, useEffect, useRef, useState } from 'react'
import { useQueryClient, type InfiniteData, type QueryClient, type QueryKey } from '@tanstack/react-query'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { Account, EmailListQuery, EmailPage, EmailSummary, Folder } from '@/generated/accounts'
import { toast } from '@/components/ui/toast'
import { instanceStorageKey } from '@/lib/instance-storage'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { isGraphAccount } from '@/features/accounts/account-status'
import { folderLabel } from './mailbox'
import { moveHistoryKey } from './move-history'
import type { BatchSettle } from './use-delete-email'
import { useCancelStaleTargets, type CaptureTargets } from './use-mail-targets'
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
  if ('pop3' in account) return 'local'
  if ('imap' in account || 'ews' in account || isGraphAccount(account)) return 'server'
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
export function loadRecentTargets(accountId: string, storageKey = instanceStorageKey(RECENT_KEY)): string[] {
  try {
    const value: unknown = JSON.parse(globalThis.localStorage?.getItem(storageKey) ?? '{}')
    const list = value && typeof value === 'object' ? (value as Record<string, unknown>)[accountId] : null
    return Array.isArray(list) ? list.filter((id): id is string => typeof id === 'string').slice(0, RECENT_LIMIT) : []
  } catch {
    return []
  }
}

function rememberTarget(storageKey: string, accountId: string, folderId: string) {
  try {
    const value: unknown = JSON.parse(globalThis.localStorage?.getItem(storageKey) ?? '{}')
    const all = value && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : {}
    const previous = loadRecentTargets(accountId, storageKey).filter((id) => id !== folderId)
    all[accountId] = [folderId, ...previous].slice(0, RECENT_LIMIT)
    globalThis.localStorage?.setItem(storageKey, JSON.stringify(all))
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
 * account whose folders can take a move at all. IMAP, Exchange, and Microsoft
 * Graph accounts move on the server, while POP3 and local accounts only move
 * between their local folders.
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
 * Whether one message can go back to its account's inbox: Trash mail (for any
 * movable account, including POP3 local Trash) or Junk mail (for server-backed
 * accounts), when that account has a selectable inbox.
 */
export function canItemRestoreToInbox(item: MoveItem, folders: Folder[], abilityOf: (accountId: string) => MoveAbility): boolean {
  if (item.localOnly) return false
  const ability = abilityOf(item.accountId)
  if (ability === 'none') return false
  const role = folders.find((folder) => folder.id === item.folderId)?.role
  const validRole = role === 'trash' || (role === 'junk' && ability === 'server')
  return validRole && Boolean(inboxOf(folders, item.accountId))
}

/**
 * Whether at least one selected message can go back to its own account's inbox
 * (supports Junk and cross-account Trash/Junk selections).
 */
export function canRestoreToInbox(items: MoveItem[], folders: Folder[], abilityOf: (accountId: string) => MoveAbility): boolean {
  return items.some((item) => canItemRestoreToInbox(item, folders, abilityOf))
}

function queryLeavesMovedItems(listQuery: EmailListQuery | undefined, target: Folder): boolean {
  if (!listQuery) return false
  if (listQuery.folderId) return listQuery.folderId !== target.id
  if (listQuery.folderRole) return listQuery.folderRole !== target.role
  if (listQuery.excludeFolderRoles && listQuery.excludeFolderRoles.length > 0) {
    return listQuery.excludeFolderRoles.includes(target.role)
  }
  return target.role === 'trash' || target.role === 'junk'
}

type OptimisticListSnapshot = {
  queryKey: QueryKey
  previous: InfiniteData<EmailPage>
  optimistic: InfiniteData<EmailPage>
}

function pruneMovedItem(item: EmailSummary, idSet: ReadonlySet<string>, target: Folder): EmailSummary | null {
  if (item.senderGroup || item.categoryGroup) return item
  if (item.threadGroup && item.threadGroup.members.length > 0) {
    const remaining = item.threadGroup.members.filter((member) => !idSet.has(member.id))
    if (remaining.length === item.threadGroup.members.length) return item
    if (remaining.length === 0) return null
    const removedCount = item.threadGroup.members.length - remaining.length
    // `ThreadGroup.total` tracks the account-wide conversation count (excluding Trash/Junk),
    // so only moving to Trash/Junk reduces `total`; keep outer summary fields intact until
    // `refresh()` reconciles so we never mix two messages' metadata on one row.
    const leavesConversation = target.role === 'trash' || target.role === 'junk'
    const unread = remaining.filter((member) => !member.isRead).length
    return {
      ...item,
      isRead: unread === 0,
      threadGroup: {
        ...item.threadGroup,
        members: remaining,
        total: leavesConversation ? Math.max(remaining.length, item.threadGroup.total - removedCount) : item.threadGroup.total,
        unread,
      },
    }
  }
  return idSet.has(item.id) ? null : item
}

function optimisticallyRemoveMovedFromLists(
  queryClient: QueryClient,
  idSet: ReadonlySet<string>,
  target: Folder,
): OptimisticListSnapshot[] {
  const snapshots: OptimisticListSnapshot[] = []
  for (const [queryKey, data] of queryClient.getQueriesData<InfiniteData<EmailPage>>({ queryKey: mailKeys.emailLists() })) {
    if (!data) continue
    const listQuery = queryKey[3] as EmailListQuery | undefined
    if (!queryLeavesMovedItems(listQuery, target)) continue
    let changed = false
    const pages = data.pages.map((page) => {
      let pageChanged = false
      const nextItems: EmailSummary[] = []
      for (const item of page.items) {
        const next = pruneMovedItem(item, idSet, target)
        if (next !== item) pageChanged = true
        if (next) nextItems.push(next)
      }
      if (!pageChanged) return page
      changed = true
      return { ...page, items: nextItems }
    })
    if (changed) {
      const optimistic: InfiniteData<EmailPage> = { ...data, pages }
      snapshots.push({ queryKey, previous: data, optimistic })
      queryClient.setQueryData<InfiniteData<EmailPage>>(queryKey, optimistic)
    }
  }
  return snapshots
}

function restoreSnapshotsIfCurrent(queryClient: QueryClient, snapshots: readonly OptimisticListSnapshot[]) {
  for (const { queryKey, previous, optimistic } of snapshots) {
    if (queryClient.getQueryData(queryKey) === optimistic) {
      queryClient.setQueryData(queryKey, previous)
    }
  }
}

/**
 * Moves messages to another folder of their account. A server folder waits out
 * a few seconds and can be taken back; a local folder is done at once. The
 * messages show in the target at once either way. `onLeft` runs for each moved
 * message so the reader can let go of one that left the current view.
 */
export function useMoveEmail(client: MailxClient, folders: Folder[], onLeft: (email: { id: string }) => void, capture?: CaptureTargets) {
  const queryClient = useQueryClient()
  const recentKey = instanceStorageKey(RECENT_KEY)
  const [request, setRequest] = useState<MoveRequest | null>(null)
  const latest = useRef({ folders, onLeft })
  useEffect(() => { latest.current = { folders, onLeft } })

  const refresh = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailDetails() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.reminders() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
  }, [queryClient])

  useEffect(() => client.onMoves(({ accountId }) => {
    refresh()
    void queryClient.invalidateQueries({ queryKey: moveHistoryKey(accountId) })
  }), [client, refresh, queryClient])

  const undo = useCallback(async (batchId: string) => {
    try {
      await client.undoMove(batchId)
      void queryClient.invalidateQueries({ queryKey: ['move-history'] })
      refresh()
    } catch (error) {
      toast.error(t('mail:undoMoveFailed'), { description: errorText(error) })
    }
  }, [client, refresh, queryClient])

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
    void queryClient.cancelQueries({ queryKey: mailKeys.emailLists() }, { silent: true })
    const snapshots = optimisticallyRemoveMovedFromLists(queryClient, idSet, target)
    try {
      const moved = await client.moveEmails(ids, target.id, items.length > 1)
      if (moved.undoable) void queryClient.invalidateQueries({ queryKey: moveHistoryKey(target.accountId) })
      const skipped = new Set(moved.skippedIds)
      const done = ids.filter((id) => !skipped.has(id))
      const failed = [...moved.skippedIds, ...local, ...left]
      if (done.length === 0) restoreSnapshotsIfCurrent(queryClient, snapshots)
      rememberTarget(recentKey, target.accountId, target.id)
      for (const id of done) latest.current.onLeft({ id })
      refresh()
      const name = folderLabel(target)
      // Back from Trash or Junk into the inbox reads as a restore, not a filing move.
      const restoring = target.role === 'inbox' && items.every((item) => {
        const role = latest.current.folders.find((folder) => folder.id === item.folderId)?.role
        return role === 'trash' || role === 'junk'
      })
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
      restoreSnapshotsIfCurrent(queryClient, snapshots)
      void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
      toast.error(t('mail:moveFailed'), { description: errorText(error) })
      settle?.({ done: [], failed: items.map((item) => item.id) })
    }
  }, [client, queryClient, recentKey, refresh, undo])

  /** Restores Trash / Junk messages back to each message's own account inbox (supports cross-account batches). */
  const restoreToInbox = useCallback(async (
    items: MoveItem[],
    abilityOf: (accountId: string) => MoveAbility,
    settle?: BatchSettle,
  ) => {
    const capped = items.slice(0, SELECTION_LIMIT)
    const overflow = items.slice(SELECTION_LIMIT).map((item) => item.id)
    const byAccount = new Map<string, MoveItem[]>()
    const ineligible: string[] = []
    for (const item of capped) {
      if (canItemRestoreToInbox(item, latest.current.folders, abilityOf)) {
        const list = byAccount.get(item.accountId)
        if (list) list.push(item)
        else byAccount.set(item.accountId, [item])
      } else {
        ineligible.push(item.id)
      }
    }
    if (byAccount.size === 0) {
      settle?.({ done: [], failed: items.map((item) => item.id) })
      return
    }
    const done: string[] = []
    const failed: string[] = [...ineligible, ...overflow]
    const undoableBatches: Array<{ batchId: string; undoUntil: string }> = []
    let serverCopiesGone = 0
    let firstError: unknown = null
    const partial = items.length > 1
    for (const [accountId, group] of byAccount) {
      const target = inboxOf(latest.current.folders, accountId)
      if (!target) {
        failed.push(...group.map((item) => item.id))
        continue
      }
      const ids = group.map((item) => item.id)
      try {
        const moved = await client.moveEmails(ids, target.id, partial)
        if (moved.undoable) void queryClient.invalidateQueries({ queryKey: moveHistoryKey(target.accountId) })
        const skipped = new Set(moved.skippedIds)
        const groupDone = ids.filter((id) => !skipped.has(id))
        done.push(...groupDone)
        failed.push(...moved.skippedIds)
        serverCopiesGone += moved.serverCopiesGone
        if (moved.undoable && groupDone.length > 0) {
          undoableBatches.push({ batchId: moved.batchId, undoUntil: moved.undoUntil })
        }
        if (groupDone.length > 0) rememberTarget(recentKey, target.accountId, target.id)
      } catch (error) {
        firstError ??= error
        failed.push(...ids)
      }
    }
    for (const id of done) latest.current.onLeft({ id })
    if (done.length > 0) refresh()
    if (done.length === 0) {
      toast.error(t('mail:moveFailed'), firstError ? { description: errorText(firstError) } : undefined)
    } else {
      const title = failed.length > 0
        ? t('mail:movePartial', { count: done.length, failed: failed.length, folder: t('mail:inbox') })
        : t('mail:restoredToInbox')
      const description = serverCopiesGone > 0
        ? t('mail:restoreServerCopiesGone', { count: serverCopiesGone })
        : undefined
      const timeout = undoableBatches.length > 0
        ? Math.min(...undoableBatches.map((batch) => undoTimeout(batch.undoUntil)))
        : undefined
      toast.info(title, undoableBatches.length > 0
        ? {
            description,
            timeout,
            action: {
              label: t('mail:undo'),
              onClick: () => { void Promise.all(undoableBatches.map((batch) => undo(batch.batchId))) },
            },
          }
        : { description })
    }
    settle?.({ done, failed })
  }, [client, queryClient, recentKey, refresh, undo])

  /** Opens the folder picker for `items`; `settle` hears how it ended (cancel counts as nothing done). */
  const choose = useCallback((items: MoveItem[], settle?: BatchSettle) => {
    setRequest({ items, settle })
  }, [])

  const onCancel = () => {
    request?.settle?.({ done: [], failed: request.items.map((item) => item.id) })
    setRequest(null)
  }
  const current = useCancelStaleTargets(request, (r) => r.items.map((item) => item.id), capture, onCancel)
  const picker = {
    request,
    onCancel,
    onPick: (target: Folder) => {
      if (!current()) return
      const pending = request
      setRequest(null)
      if (pending) void moveTo(pending.items, target, pending.settle)
    },
  }
  return { choose, moveTo, restoreToInbox, picker }
}
