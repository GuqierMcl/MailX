import { useCallback, useEffect, useRef, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { Folder } from '@/generated/accounts'
import { toast } from '@/components/ui/toast'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { folderLabel } from './mailbox'
import type { BatchSettle } from './use-delete-email'
import { SELECTION_LIMIT } from './use-list-selection'

/** What a move picks from: one server message or several of the same account. */
export type MoveItem = { id: string; accountId: string; folderId: string; localOnly?: boolean }

/** The picker's question: which messages, and what to do when it closes. */
export type MoveRequest = { items: MoveItem[]; settle?: BatchSettle }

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

/** Folders a message of `accountId` can be moved to: selectable, not Drafts, not where every item already is. */
export function moveTargets(folders: Folder[], accountId: string, items: Pick<MoveItem, 'folderId'>[]): Folder[] {
  const sources = new Set(items.map((item) => item.folderId))
  return folders.filter((folder) => folder.accountId === accountId && folder.selectable && folder.role !== 'drafts'
    && !(sources.size === 1 && sources.has(folder.id)))
}

/**
 * Whether these messages can be moved together: server messages of one
 * account, outside Drafts, with somewhere to go. Exchange accounts cannot move
 * yet (`ews` decides it).
 */
export function canMove(items: MoveItem[], folders: Folder[], isEws: (accountId: string) => boolean): boolean {
  const server = items.filter((item) => !item.localOnly)
  if (server.length === 0) return false
  const account = server[0].accountId
  if (isEws(account) || server.some((item) => item.accountId !== account)) return false
  if (server.some((item) => folders.find((folder) => folder.id === item.folderId)?.role === 'drafts')) return false
  return moveTargets(folders, account, server).length > 0
}

/** The account's inbox, for "move back to inbox" from Trash. */
export function inboxOf(folders: Folder[], accountId: string): Folder | undefined {
  return folders.find((folder) => folder.accountId === accountId && folder.role === 'inbox' && folder.selectable)
}

/**
 * Moves server messages to another folder of their account with a few
 * seconds to take it back. The messages show in the target at once; the core
 * only touches the server once the undo window passes. `onLeft` runs for each
 * moved message so the reader can let go of one that left the current view.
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
      const title = failed.length > 0
        ? t('mail:movePartial', { count: done.length, failed: failed.length, folder: name })
        : done.length > 1 ? t('mail:movedMany', { count: done.length, folder: name }) : t('mail:movedTo', { folder: name })
      toast.info(title, {
        timeout: undoTimeout(moved.undoUntil),
        action: { label: t('mail:undo'), onClick: () => void undo(moved.batchId) },
      })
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
