import { useCallback, useEffect, useRef } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { ArchiveInboxCategoryRequest, ArchiveMode, EmailSummary, Folder, MailSettings, SelectedEmail } from '@/generated/accounts'
import { toast } from '@/components/ui/toast'
import type { MailxClient } from '@/lib/mailx-client'
import { categoryKeys, mailKeys } from '@/lib/query-client'
import type { BatchSettle } from './use-delete-email'
import { SELECTION_LIMIT } from './use-list-selection'

/** Effective archive mode (`local` or `server`) for `accountId` given current mail settings. */
export function effectiveArchiveMode(mail: MailSettings | undefined, accountId: string): ArchiveMode {
  const override = mail?.accountArchiveModes?.[accountId.toLowerCase()] ?? mail?.accountArchiveModes?.[accountId]
  return override ?? mail?.archiveMode ?? 'local'
}

/** Whether `email` is a non-local message currently in an Inbox folder (required for Snooze / Set aside). */
export function isInboxEmail(email: Pick<EmailSummary, 'folderId' | 'localOnly'>, folders: Folder[]) {
  return !email.localOnly && folders.find((folder) => folder.id === email.folderId)?.role === 'inbox'
}

/** Whether `email` resides in a server Archive folder (or Gmail All Mail when viewing Server Archive). */
export function isServerArchivedEmail(
  email: Pick<EmailSummary, 'folderId' | 'localOnly'>,
  folders: Folder[],
  inServerArchiveView = false,
) {
  if (email.localOnly) return false
  const folder = folders.find((item) => item.id === email.folderId)
  if (!folder) return false
  return folder.role === 'archive' || (inServerArchiveView && Boolean(folder.serverArchiveTarget))
}

/** Whether `email` should present Unarchive ("Move back to Inbox") instead of Archive. */
export function isArchivedOrInArchiveFolder(
  email: Pick<EmailSummary, 'folderId' | 'localOnly' | 'archived'>,
  folders: Folder[],
  inServerArchiveView = false,
) {
  return Boolean(email.archived) || isServerArchivedEmail(email, folders, inServerArchiveView)
}

/** Whether `email` can be archived (from Inbox) or unarchived (from local archive or server Archive folder). */
export function canArchive(
  email: Pick<EmailSummary, 'folderId' | 'localOnly'>,
  folders: Folder[],
  inServerArchiveView = false,
) {
  if (inServerArchiveView) {
    return isServerArchivedEmail(email, folders, true)
  }
  return isInboxEmail(email, folders) || isServerArchivedEmail(email, folders, false)
}

/** The shared archive call: changes the emails, then refreshes lists, counts and opened copies. */
function useArchiveChange(client: MailxClient) {
  const queryClient = useQueryClient()
  const refresh = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    // The inbox and archived unread numbers move together.
    void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
    void queryClient.invalidateQueries({ queryKey: categoryKeys.all })
  }, [queryClient])

  const invalidateDetails = useCallback((emailIds: string[]) => {
    if (emailIds.length === 0) return
    const targets = new Set(emailIds)
    void queryClient.invalidateQueries({
      queryKey: mailKeys.emailDetails(),
      predicate: (query) => typeof query.queryKey[2] === 'string' && targets.has(query.queryKey[2]),
    })
  }, [queryClient])

  const change = useCallback(async (emailIds: string[], archive: boolean, partial?: boolean) => {
    const receipt = await (partial
      ? archive ? client.archiveEmails(emailIds, true) : client.unarchiveEmails(emailIds, true)
      : archive ? client.archiveEmails(emailIds) : client.unarchiveEmails(emailIds))
    // An opened copy carries the archived mark.
    invalidateDetails(emailIds)
    refresh()
    return receipt
  }, [client, invalidateDetails, refresh])

  const undo = useCallback((undoToken: string, emailIds: string[]) => {
    void client.undoArchive(undoToken).then(() => {
      invalidateDetails(emailIds)
      refresh()
    }).catch((error: unknown) => {
      toast.error(t('mail:undoArchiveFailed'), { description: errorText(error) })
    })
  }, [client, invalidateDetails, refresh])

  return { change, undo }
}

/**
 * Archives and unarchives inbox emails on this device only; the server is not
 * touched. The toast restores exactly this change through a host receipt.
 * `onHidden` runs once an email left the view, so the reader can let go of it.
 */
export function useArchiveEmail(client: MailxClient, onHidden: (email: EmailSummary) => void) {
  const { change, undo } = useArchiveChange(client)
  const latest = useRef(onHidden)
  useEffect(() => {
    latest.current = onHidden
  })

  return useCallback(async (email: EmailSummary, archive: boolean): Promise<boolean> => {
    let receipt
    try {
      receipt = await change([email.id], archive)
    } catch (error) {
      toast.error(t(archive ? 'mail:archiveFailed' : 'mail:unarchiveFailed'), { description: errorText(error) })
      return false
    }
    latest.current(email)
    if (receipt.changedCount === 0) return true
    const undoToken = receipt.undoToken
    toast.info(t(archive ? 'mail:archived' : 'mail:movedBackToInbox'), {
      action: undoToken ? { label: t('mail:undo'), onClick: () => undo(undoToken, [email.id]) } : undefined,
    })
    return true
  }, [change, undo])
}

/**
 * The list selection's archive and "move back to inbox": one partial call for
 * up to 500 messages. Messages that cannot change (not inbox mail, local
 * copies, gone meanwhile) are reported back as not done; one toast covers the
 * batch, and its undo restores everything the call changed.
 */
export function useArchiveEmails(client: MailxClient, onHidden: (email: { id: string }) => void) {
  const { change, undo } = useArchiveChange(client)
  const latest = useRef(onHidden)
  useEffect(() => {
    latest.current = onHidden
  })

  return useCallback(async (items: SelectedEmail[], archive: boolean, applicable: (item: SelectedEmail) => boolean, settle: BatchSettle) => {
    const ids = items.filter(applicable).map((item) => item.id).slice(0, SELECTION_LIMIT)
    const idSet = new Set(ids)
    const left = items.map((item) => item.id).filter((id) => !idSet.has(id))
    if (ids.length === 0) {
      settle({ done: [], failed: left })
      return
    }
    let receipt
    try {
      receipt = await change(ids, archive, true)
    } catch (error) {
      toast.error(t(archive ? 'mail:archiveFailed' : 'mail:unarchiveFailed'), { description: errorText(error) })
      settle({ done: [], failed: items.map((item) => item.id) })
      return
    }
    const skipped = new Set(receipt.skippedIds)
    const done = ids.filter((id) => !skipped.has(id))
    const failed = [...receipt.skippedIds, ...left]
    for (const id of done) latest.current({ id })
    const undoToken = receipt.undoToken
    const title = failed.length > 0
      ? t(archive ? 'mail:batchArchivePartial' : 'mail:batchUnarchivePartial', { count: done.length, failed: failed.length })
      : t(archive ? 'mail:batchArchived' : 'mail:batchUnarchived', { count: done.length })
    toast.info(title, {
      action: undoToken ? { label: t('mail:undo'), onClick: () => undo(undoToken, done) } : undefined,
    })
    settle({ done, failed })
  }, [change, undo])
}

/** Archives every visible inbox message matching a category with a 5-second Undo toast. */
export function useArchiveInboxCategory(client: MailxClient) {
  const queryClient = useQueryClient()
  const refresh = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailDetails() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
    void queryClient.invalidateQueries({ queryKey: categoryKeys.all })
  }, [queryClient])

  return useCallback(async (request: ArchiveInboxCategoryRequest) => {
    let receipt
    try {
      receipt = await client.archiveInboxCategory(request)
    } catch (error) {
      toast.error(t('mail:archiveFailed'), { description: errorText(error) })
      return null
    }
    refresh()
    if (receipt.changedCount === 0) {
      toast.info(t('mail:categoryArchiveEmpty'))
      return receipt
    }
    const undoToken = receipt.undoToken
    toast.info(t('mail:batchArchived', { count: receipt.changedCount }), {
      action: undoToken
        ? {
            label: t('mail:undo'),
            onClick: () => {
              void client.undoArchive(undoToken).then(() => {
                refresh()
              }).catch((error: unknown) => {
                toast.error(t('mail:undoArchiveFailed'), { description: errorText(error) })
              })
            },
          }
        : undefined,
    })
    return receipt
  }, [client, refresh])
}
