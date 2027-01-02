import { useCallback, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { LocalFolderSave } from '@/generated/accounts'
import { toast } from '@/components/ui/toast'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { forgetUserRemovals, removeAsUser } from './own-removals'
import { useCancelStaleTargets, type CaptureTargets } from './use-mail-targets'
import type { SaveToLocalRequest } from './save-to-local-dialog'

const MAX_UNDO_TOAST_MS = 60_000

function undoTimeout(undoUntil: string) {
  const left = Date.parse(undoUntil) - Date.now()
  return Number.isFinite(left) ? Math.min(Math.max(left, 0), MAX_UNDO_TOAST_MS) : 0
}

/**
 * Saves copies of messages to a local folder: opening the folder picker,
 * refreshing after the copies land, and offering the undo of an optional
 * deletion of the originals. See `SaveToLocalDialog`.
 */
export function useSaveToLocal(client: MailxClient, capture?: CaptureTargets) {
  const queryClient = useQueryClient()
  const [request, setRequest] = useState<SaveToLocalRequest | null>(null)

  useCancelStaleTargets(request, (r) => r.emailIds, capture, () => setRequest(null))

  const refresh = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailDetails() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
  }, [queryClient])

  const undoDelete = useCallback(async (batchId: string) => {
    try {
      await client.undoDelete(batchId)
      forgetUserRemovals(client)
      refresh()
    } catch (error) {
      toast.error(t('mail:undoDeleteFailed'), { description: errorText(error) })
    }
  }, [client, refresh])

  const finish = useCallback((save: LocalFolderSave) => {
    refresh()
    const title = t('mail:savedToLocal', { count: save.copiedIds.length })
    if (save.deletionFailed) {
      toast.error(title, { description: t('mail:savedToLocalDeleteFailed') })
      return
    }
    toast.success(title, save.deletion ? {
      timeout: undoTimeout(save.deletion.undoUntil),
      description: t('mail:savedToLocalDeleting'),
      action: { label: t('mail:undo'), onClick: () => void undoDelete(save.deletion!.batchId) },
    } : undefined)
  }, [refresh, undoDelete])

  const saveTo = useCallback(async (emailIds: string[], targetFolderId: string, deleteOriginal = false) => {
    if (emailIds.length === 0) return false
    try {
      const save = await removeAsUser(client, ({ id }) => emailIds.includes(id),
        () => client.saveEmailsToLocal(emailIds, targetFolderId, deleteOriginal), ({ deletion }) => deletion !== null)
      finish(save)
      return true
    } catch (error) {
      toast.error(t('mail:saveToLocalFailed'), { description: errorText(error) })
      return false
    }
  }, [client, finish])

  return {
    request,
    /** Opens the picker for these messages. */
    choose: (emailIds: string[]) => setRequest({ emailIds }),
    /** Directly saves copies to a chosen local folder (used by drag-and-drop). */
    saveTo,
    onSaved: (save: LocalFolderSave) => {
      setRequest((active) => active === request ? null : active)
      finish(save)
    },
    onCancel: () => setRequest(null),
  }
}
