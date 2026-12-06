import { useCallback, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { EmailSummary, Folder } from '@/generated/accounts'
import { toast } from '@/components/ui/toast'
import type { MailxClient } from '@/lib/mailx-client'
import { formatScheduledTime } from './format'
import { canArchive } from './use-archive-email'

export type SnoozeTarget = Pick<EmailSummary, 'id' | 'accountId' | 'folderId' | 'localOnly'>

export function canSnoozeEmail(email: SnoozeTarget, folders: Folder[]): boolean {
  return canArchive(email, folders)
}

export function useSnoozeEmail(client: MailxClient) {
  const queryClient = useQueryClient()
  const [busy, setBusy] = useState(false)

  const refresh = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: ['emails'] })
    void queryClient.invalidateQueries({ queryKey: ['folders'] })
    void queryClient.invalidateQueries({ queryKey: ['email'] })
    void queryClient.invalidateQueries({ queryKey: ['conversation'] })
    void queryClient.invalidateQueries({ queryKey: ['mailOverview'] })
  }, [queryClient])

  const undo = useCallback(async (undoToken: string) => {
    try {
      await client.undoSnooze(undoToken)
      refresh()
    } catch (error) {
      toast.error(t('mail:undoSnoozeFailed'), { description: errorText(error) })
    }
  }, [client, refresh])

  const snooze = useCallback(async (
    emailIds: string[],
    until: Date,
    options?: { partial?: boolean; onSuccess?: () => void },
  ) => {
    if (emailIds.length === 0) return false
    setBusy(true)
    try {
      const outcome = await client.snoozeEmails(emailIds, until.toISOString(), options?.partial ?? false)
      refresh()
      options?.onSuccess?.()
      const timeLabel = formatScheduledTime(until)
      const message = outcome.changedCount > 1
        ? t('mail:snoozedBatch', { count: outcome.changedCount, time: timeLabel })
        : t('mail:snoozedUntil', { time: timeLabel })
      toast.success(message, outcome.undoToken ? {
        action: { label: t('mail:undo'), onClick: () => { void undo(outcome.undoToken!) } },
      } : undefined)
      return true
    } catch (error) {
      toast.error(t('mail:snoozeFailed'), { description: errorText(error) })
      return false
    } finally {
      setBusy(false)
    }
  }, [client, refresh, undo])

  const unsnooze = useCallback(async (
    emailIds: string[],
    options?: { partial?: boolean; onSuccess?: () => void },
  ) => {
    if (emailIds.length === 0) return false
    setBusy(true)
    try {
      const outcome = await client.unsnoozeEmails(emailIds, options?.partial ?? false)
      refresh()
      options?.onSuccess?.()
      const message = outcome.changedCount > 1
        ? t('mail:unsnoozedBatch', { count: outcome.changedCount })
        : t('mail:unsnoozed')
      toast.success(message, outcome.undoToken ? {
        action: { label: t('mail:undo'), onClick: () => { void undo(outcome.undoToken!) } },
      } : undefined)
      return true
    } catch (error) {
      toast.error(t('mail:unsnoozeFailed'), { description: errorText(error) })
      return false
    } finally {
      setBusy(false)
    }
  }, [client, refresh, undo])

  return { snooze, unsnooze, busy }
}
