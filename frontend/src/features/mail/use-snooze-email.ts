import { useCallback, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { EmailSummary, Folder } from '@/generated/accounts'
import { toast } from '@/components/ui/toast'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { formatScheduledTime } from './format'
import { isInboxEmail } from './use-archive-email'

export type SnoozeTarget = Pick<EmailSummary, 'id' | 'accountId' | 'folderId' | 'localOnly'>

export function canSnoozeEmail(email: SnoozeTarget, folders: Folder[]): boolean {
  return isInboxEmail(email, folders)
}

export function useSnoozeEmail(client: MailxClient) {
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
      await client.undoSnooze(undoToken)
      refresh()
    } catch (error) {
      toast.error(t('mail:undoSnoozeFailed'), { description: errorText(error) })
    }
  }, [client, refresh])

  const snooze = useCallback(async (
    emailIds: string[],
    until: Date,
    options?: { partial?: boolean; onSuccess?: (skippedIds: string[]) => void },
  ) => {
    if (emailIds.length === 0) return false
    setBusy(true)
    try {
      const outcome = await client.snoozeEmails(emailIds, until.toISOString(), options?.partial ?? false)
      refresh()
      options?.onSuccess?.(outcome.skippedIds)
      if (outcome.changedCount > 0) {
        const timeLabel = formatScheduledTime(until)
        const message = outcome.changedCount > 1
          ? t('mail:snoozedBatch', { count: outcome.changedCount, time: timeLabel })
          : t('mail:snoozedUntil', { time: timeLabel })
        toast.success(message, outcome.undoToken ? {
          action: { label: t('mail:undo'), onClick: () => { void undo(outcome.undoToken!) } },
        } : undefined)
      }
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
    options?: { partial?: boolean; onSuccess?: (skippedIds: string[]) => void },
  ) => {
    if (emailIds.length === 0) return false
    setBusy(true)
    try {
      const outcome = await client.unsnoozeEmails(emailIds, options?.partial ?? false)
      refresh()
      options?.onSuccess?.(outcome.skippedIds)
      if (outcome.changedCount > 0) {
        const message = outcome.changedCount > 1
          ? t('mail:unsnoozedBatch', { count: outcome.changedCount })
          : t('mail:unsnoozed')
        toast.success(message, outcome.undoToken ? {
          action: { label: t('mail:undo'), onClick: () => { void undo(outcome.undoToken!) } },
        } : undefined)
      }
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
