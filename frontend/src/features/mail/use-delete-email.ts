import { useCallback, useEffect, useRef, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { EmailSummary, Folder, SelectedEmail } from '@/generated/accounts'
import { toast } from '@/components/ui/toast'
import { MailxClientError, type MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { forgetUserRemovals, removeAsUser } from './own-removals'
import { useCancelStaleTargets, type CaptureTargets } from './use-mail-targets'
import { SELECTION_LIMIT } from './use-list-selection'

/**
 * Whether deleting `email` expunges it for good instead of moving it to Trash:
 * it already is in Trash, or its account has none. The core makes the same
 * call and refuses a permanent delete the user did not confirm.
 */
export function deletesForGood(email: Pick<EmailSummary, 'accountId' | 'folderId'>, folders: Folder[]) {
  const source = folders.find((folder) => folder.id === email.folderId)
  if (source?.role === 'trash') return true
  return !folders.some((folder) => folder.accountId === email.accountId && folder.role === 'trash' && folder.selectable)
}

function permanentDeleteChecker(folders: Folder[]) {
  const trashFolderIds = new Set(folders.filter((folder) => folder.role === 'trash').map((folder) => folder.id))
  const accountsWithTrash = new Set(
    folders.filter((folder) => folder.role === 'trash' && folder.selectable).map((folder) => folder.accountId),
  )
  return (email: Pick<EmailSummary, 'accountId' | 'folderId'>) =>
    trashFolderIds.has(email.folderId) || !accountsWithTrash.has(email.accountId)
}

// The core's window is a few seconds; a skewed clock must neither close the
// toast at once nor overflow the browser's 32-bit timer (which also fires at once).
const MAX_UNDO_TOAST_MS = 60_000

export function undoTimeout(undoUntil: string) {
  const left = Date.parse(undoUntil) - Date.now()
  return Number.isFinite(left) ? Math.min(Math.max(left, 0), MAX_UNDO_TOAST_MS) : 0
}

/**
 * Deletes server emails with a few seconds to take it back. The email leaves
 * every list at once; the core only touches the server once the undo window
 * of the returned deletion passes, and the toast stays up until then.
 * `onHidden` runs once an email is hidden, so the reader can let go of it.
 */
export function useDeleteEmail(client: MailxClient, folders: Folder[], onHidden: (email: { id: string }) => void, capture?: CaptureTargets) {
  const queryClient = useQueryClient()
  const [confirming, setConfirming] = useState<Confirming | null>(null)
  const latest = useRef({ folders, onHidden })
  useEffect(() => {
    latest.current = { folders, onHidden }
  })

  const refresh = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.reminders() })
    // Unread numbers in the sidebar move with hidden unread messages.
    void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
  }, [queryClient])

  useEffect(() => client.onDeletions(({ givenBack }) => {
    refresh()
    if (givenBack > 0) {
      forgetUserRemovals(client)
      toast.error(t('mail:deleteGivenBack', { count: givenBack }))
    }
  }), [client, refresh])

  const undo = useCallback(async (batchId: string) => {
    try {
      await client.undoDelete(batchId)
      forgetUserRemovals(client)
      refresh()
    } catch (error) {
      toast.error(t('mail:undoDeleteFailed'), { description: errorText(error) })
    }
  }, [client, refresh])

  const run = useCallback(async (email: Pick<SelectedEmail, 'id' | 'accountId' | 'folderId'>, confirmed: boolean, settle?: BatchSettle) => {
    const valid = capture?.([email.id])
    try {
      const deletion = await removeAsUser(client, ({ id }) => id === email.id, () => client.deleteEmails([email.id], confirmed))
      latest.current.onHidden(email)
      refresh()
      toast.info(deletion.permanent ? t('mail:deletedForGood') : t('mail:movedToTrash'), {
        timeout: undoTimeout(deletion.undoUntil),
        action: { label: t('mail:undo'), onClick: () => void undo(deletion.batchId) },
      })
      settle?.({ done: [email.id], failed: [] })
    } catch (error) {
      // The folder list was out of date; ask now rather than fail.
      if (error instanceof MailxClientError && error.failure.code === 'confirmationRequired' && !confirmed) {
        if (valid && !valid()) return settle?.({ done: [], failed: [email.id] })
        setConfirming({ kind: 'one', email, settle })
        return
      }
      toast.error(t('mail:deleteFailed'), { description: errorText(error) })
      settle?.({ done: [], failed: [email.id] })
    }
  }, [capture, client, refresh, undo])

  const request = useCallback((email: Pick<SelectedEmail, 'id' | 'accountId' | 'folderId'>, settle?: BatchSettle) => {
    if (deletesForGood(email, latest.current.folders)) setConfirming({ kind: 'one', email, settle })
    else void run(email, false, settle)
  }, [run])

  // Several messages at once. Server messages go through `deleteEmails` (with
  // undo), while local-only sent copies are never sent to `deleteEmails` and
  // are removed via `removeLocalCopy` after the user confirms.
  const runBatch = useCallback(async (items: SelectedEmail[], confirmed: boolean, settle: BatchSettle) => {
    const valid = capture?.(items.map((item) => item.id))
    const capped = items.slice(0, SELECTION_LIMIT)
    const left = items.slice(SELECTION_LIMIT).map((item) => item.id)
    const serverIds = capped.filter((item) => !item.localOnly).map((item) => item.id)
    const localIds = capped.filter((item) => item.localOnly).map((item) => item.id)
    if (serverIds.length === 0 && localIds.length === 0) {
      settle({ done: [], failed: left })
      return
    }

    let serverDeletion: Awaited<ReturnType<MailxClient['deleteEmails']>> | null = null
    let serverDone: string[] = []
    let serverSkipped: string[] = []
    if (serverIds.length > 0) {
      try {
        serverDeletion = await removeAsUser(client, ({ id }) => serverIds.includes(id), () => client.deleteEmails(serverIds, confirmed, true))
        const skipped = new Set(serverDeletion.skippedIds)
        serverDone = serverIds.filter((id) => !skipped.has(id))
        serverSkipped = serverDeletion.skippedIds
      } catch (error) {
        if (error instanceof MailxClientError && error.failure.code === 'confirmationRequired' && !confirmed) {
          if (valid && !valid()) return settle({ done: [], failed: items.map((item) => item.id) })
          setConfirming({ kind: 'batch', items, permanent: localIds.length, settle })
          return
        }
        toast.error(t('mail:batchDeleteFailed', { count: items.length }), { description: errorText(error) })
        settle({ done: [], failed: items.map((item) => item.id) })
        return
      }
    }

    const localDone: string[] = []
    const localFailed: string[] = []
    let localError: unknown = null
    for (const id of localIds) {
      try {
        await client.removeLocalCopy(id)
        localDone.push(id)
      } catch (error) {
        localFailed.push(id)
        localError ??= error
      }
    }

    const done = [...serverDone, ...localDone]
    const failed = [...serverSkipped, ...localFailed, ...left]
    for (const id of done) latest.current.onHidden({ id })
    if (done.length > 0) refresh()

    if (done.length === 0) {
      toast.error(
        serverIds.length === 0 ? t('mail:removeLocalCopyFailed') : t('mail:batchDeleteFailed', { count: items.length }),
        localError ? { description: errorText(localError) } : undefined,
      )
    } else if (serverDeletion) {
      const doneSet = new Set(done)
      const isPermanent = permanentDeleteChecker(latest.current.folders)
      const permanentCount = items.filter((item) => doneSet.has(item.id) && (item.localOnly || isPermanent(item))).length
      const title = failed.length > 0
        ? t('mail:batchDeletePartial', { count: done.length, failed: failed.length })
        : !serverDeletion.permanent && localDone.length === 0 ? t('mail:batchMovedToTrash', { count: done.length })
          : permanentCount >= done.length ? t('mail:batchDeletedForGood', { count: done.length })
            : t('mail:batchDeleted', { count: done.length })
      const description = serverDone.length > 0 && localDone.length > 0
        ? t('mail:batchDeleteMixedLocalNote', { count: localDone.length })
        : undefined
      toast.info(title, serverDone.length > 0
        ? {
            description,
            timeout: undoTimeout(serverDeletion.undoUntil),
            action: { label: t('mail:undo'), onClick: () => void undo(serverDeletion.batchId) },
          }
        : undefined)
    } else if (failed.length > 0) {
      toast.info(t('mail:batchDeletePartial', { count: localDone.length, failed: failed.length }))
    } else {
      toast.info(t('mail:batchRemovedLocalCopies', { count: localDone.length }))
    }
    settle({ done, failed })
  }, [capture, client, refresh, undo])

  /** Deletes the selected messages, asking once first if any of them would be deleted for good. */
  const requestBatch = useCallback((items: SelectedEmail[], settle: BatchSettle) => {
    const isPermanent = permanentDeleteChecker(latest.current.folders)
    const permanent = items.slice(0, SELECTION_LIMIT).filter((item) => item.localOnly || isPermanent(item)).length
    if (permanent > 0) setConfirming({ kind: 'batch', items, permanent, settle })
    else void runBatch(items, false, settle)
  }, [runBatch])

  /**
   * Executes a deletion already confirmed in a caller-owned dialog (such as
   * {@link DeleteConversationDialog}), avoiding a duplicate confirmation modal.
   */
  const runConfirmed = useCallback((items: SelectedEmail[], settle: BatchSettle) => {
    const isPermanent = permanentDeleteChecker(latest.current.folders)
    if (items.length === 1 && !items[0]!.localOnly) {
      const only = items[0]!
      void run(only, isPermanent(only), settle)
      return
    }
    const confirmedPermanent = items.slice(0, SELECTION_LIMIT).some((item) => !item.localOnly && isPermanent(item))
    void runBatch(items, confirmedPermanent, settle)
  }, [run, runBatch])

  /** Props for {@link DeleteForGoodDialog}, which asks before deleting for good. */
  const confirmation = {
    open: confirming !== null,
    count: confirming?.kind === 'batch' ? confirming.items.length : 1,
    permanentCount: confirming?.kind === 'batch' ? confirming.permanent : 1,
    onCancel: () => {
      if (confirming?.kind === 'batch') confirming.settle({ done: [], failed: confirming.items.map((item) => item.id) })
      else if (confirming?.kind === 'one') confirming.settle?.({ done: [], failed: [confirming.email.id] })
      setConfirming(null)
    },
    onConfirm: () => {
      const pending = confirming
      setConfirming(null)
      if (pending?.kind === 'one') void run(pending.email, true, pending.settle)
      else if (pending) void runBatch(pending.items, true, pending.settle)
    },
  }
  useCancelStaleTargets(confirming, (c) => c.kind === 'batch' ? c.items.map((item) => item.id) : [c.email.id], capture, confirmation.onCancel)
  return { request, requestBatch, runConfirmed, confirmation }
}

/** What a batch action finished, and what stays selected for another try. */
export type BatchResult = { done: string[]; failed: string[] }
export type BatchSettle = (result: BatchResult) => void

type Confirming =
  | { kind: 'one'; email: Pick<SelectedEmail, 'id' | 'accountId' | 'folderId'>; settle?: BatchSettle }
  | { kind: 'batch'; items: SelectedEmail[]; permanent: number; settle: BatchSettle }
