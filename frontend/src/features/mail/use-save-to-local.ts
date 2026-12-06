import { useCallback, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { LocalFolderSave } from '@/generated/accounts'
import { toast } from '@/components/ui/toast'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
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
export function useSaveToLocal(client: MailxClient) {
  const queryClient = useQueryClient()
  const [request, setRequest] = useState<SaveToLocalRequest | null>(null)

  const refresh = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    void queryClient.invalidateQueries({ queryKey: [...mailKeys.all, 'email'] })
    void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
  }, [queryClient])

  const undoDelete = useCallback(async (batchId: string) => {
    try {
      await client.undoDelete(batchId)
      refresh()
    } catch (error) {
      toast.error(t('mail:undoDeleteFailed'), { description: errorText(error) })
    }
  }, [client, refresh])

  const finish = useCallback((save: LocalFolderSave) => {
    refresh()
    toast.success(t('mail:savedToLocal', { count: save.copiedIds.length }), save.deletion ? {
      timeout: undoTimeout(save.deletion.undoUntil),
      description: t('mail:savedToLocalDeleting'),
      action: { label: t('mail:undo'), onClick: () => void undoDelete(save.deletion!.batchId) },
    } : undefined)
  }, [refresh, undoDelete])

  return {
    request,
    /** Opens the picker for these messages. */
    choose: (emailIds: string[]) => setRequest({ emailIds }),
    onSaved: (save: LocalFolderSave) => {
      setRequest(null)
      finish(save)
    },
    onCancel: () => setRequest(null),
  }
}
