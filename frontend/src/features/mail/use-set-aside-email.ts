import { useCallback, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { EmailSummary, Folder } from '@/generated/accounts'
import { toast } from '@/components/ui/toast'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { isInboxEmail } from './use-archive-email'

export type SetAsideTarget = Pick<EmailSummary, 'id' | 'accountId' | 'folderId' | 'localOnly'>

export function canSetAsideEmail(email: SetAsideTarget, folders: Folder[]): boolean {
  return isInboxEmail(email, folders)
}

export function useSetAsideEmail(client: MailxClient) {
  const queryClient = useQueryClient()
  const [busy, setBusy] = useState(false)

  const refresh = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailDetails() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.reminders() })
  }, [queryClient])

  const undo = useCallback(async (undoToken: string) => {
    try {
      await client.undoSetAside(undoToken)
      refresh()
    } catch (error) {
      toast.error(t('mail:undoSetAsideFailed'), { description: errorText(error) })
    }
  }, [client, refresh])

  const setAside = useCallback(async (
    emailIds: string[],
    options?: { partial?: boolean; onSuccess?: (skippedIds: string[]) => void },
  ) => {
    if (emailIds.length === 0) return false
    setBusy(true)
    try {
      const outcome = await client.setAsideEmails(emailIds, options?.partial ?? false)
      refresh()
      options?.onSuccess?.(outcome.skippedIds)
      if (outcome.changedCount > 0) {
        const message = outcome.skippedIds.length > 0
          ? t('mail:setAsidePartial', { count: outcome.changedCount, failed: outcome.skippedIds.length })
          : outcome.changedCount > 1
            ? t('mail:setAsideBatch', { count: outcome.changedCount })
            : t('mail:setAsideDone')
        toast.success(message, outcome.undoToken ? {
          action: { label: t('mail:undo'), onClick: () => { void undo(outcome.undoToken!) } },
        } : undefined)
      }
      return true
    } catch (error) {
      toast.error(t('mail:setAsideFailed'), { description: errorText(error) })
      return false
    } finally {
      setBusy(false)
    }
  }, [client, refresh, undo])

  const unsetAside = useCallback(async (
    emailIds: string[],
    options?: { partial?: boolean; onSuccess?: (skippedIds: string[]) => void },
  ) => {
    if (emailIds.length === 0) return false
    setBusy(true)
    try {
      const outcome = await client.unsetAsideEmails(emailIds, options?.partial ?? false)
      refresh()
      options?.onSuccess?.(outcome.skippedIds)
      if (outcome.changedCount > 0) {
        const message = outcome.skippedIds.length > 0
          ? t('mail:unsetAsidePartial', { count: outcome.changedCount, failed: outcome.skippedIds.length })
          : outcome.changedCount > 1
            ? t('mail:unsetAsideBatch', { count: outcome.changedCount })
            : t('mail:unsetAsideDone')
        toast.success(message, outcome.undoToken ? {
          action: { label: t('mail:undo'), onClick: () => { void undo(outcome.undoToken!) } },
        } : undefined)
      }
      return true
    } catch (error) {
      toast.error(t('mail:unsetAsideFailed'), { description: errorText(error) })
      return false
    } finally {
      setBusy(false)
    }
  }, [client, refresh, undo])

  return { setAside, unsetAside, busy }
}
