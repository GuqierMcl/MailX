import { useCallback, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { EmailSummary, Folder } from '@/generated/accounts'
import { toast } from '@/components/ui/toast'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { formatScheduledTime } from './format'

export type WatchReplyTarget = Pick<EmailSummary, 'id' | 'accountId' | 'folderId' | 'localOnly' | 'from'>

export function canWatchReplyEmail(
  email: WatchReplyTarget,
  folders: Folder[],
  ownMatcher?: ReadonlySet<string> | ((email: EmailSummary) => boolean),
): boolean {
  if (email.localOnly || email.id.startsWith('local-sent:')) return true
  const folder = folders.find((f) => f.id === email.folderId)
  if (!folder) return false
  if (folder.role === 'drafts' || folder.role === 'trash' || folder.role === 'junk') return false
  if (folder.role === 'sent') return true
  if (typeof ownMatcher === 'function') {
    return ownMatcher(email as EmailSummary)
  }
  if (ownMatcher && email.from.address) {
    return ownMatcher.has(email.from.address.trim().toLowerCase())
  }
  return false
}

export function useWatchReplyEmail(client: MailxClient) {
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
      await client.undoWatchReply(undoToken)
      refresh()
    } catch (error) {
      toast.error(t('mail:undoWatchReplyFailed'), { description: errorText(error) })
    }
  }, [client, refresh])

  const watch = useCallback(async (
    emailIds: string[],
    until: Date,
    options?: { partial?: boolean; onSuccess?: (skippedIds: string[]) => void },
  ) => {
    if (emailIds.length === 0) return false
    setBusy(true)
    try {
      const outcome = await client.watchReplyEmails(emailIds, until.toISOString(), options?.partial ?? false)
      refresh()
      options?.onSuccess?.(outcome.skippedIds)
      if (outcome.changedCount > 0) {
        const timeLabel = formatScheduledTime(until)
        const message = outcome.changedCount > 1
          ? t('mail:watchReplySetBatch', { count: outcome.changedCount, time: timeLabel })
          : t('mail:watchReplySetUntil', { time: timeLabel })
        toast.success(message, outcome.undoToken ? {
          action: { label: t('mail:undo'), onClick: () => { void undo(outcome.undoToken!) } },
        } : undefined)
      }
      return true
    } catch (error) {
      toast.error(t('mail:watchReplyFailed'), { description: errorText(error) })
      return false
    } finally {
      setBusy(false)
    }
  }, [client, refresh, undo])

  const unwatch = useCallback(async (
    emailIds: string[],
    options?: { partial?: boolean; onSuccess?: (skippedIds: string[]) => void },
  ) => {
    if (emailIds.length === 0) return false
    setBusy(true)
    try {
      const outcome = await client.unwatchReplyEmails(emailIds, options?.partial ?? false)
      refresh()
      options?.onSuccess?.(outcome.skippedIds)
      if (outcome.changedCount > 0) {
        const message = outcome.changedCount > 1
          ? t('mail:watchReplyClearedBatch', { count: outcome.changedCount })
          : t('mail:watchReplyCleared')
        toast.success(message, outcome.undoToken ? {
          action: { label: t('mail:undo'), onClick: () => { void undo(outcome.undoToken!) } },
        } : undefined)
      }
      return true
    } catch (error) {
      toast.error(t('mail:watchReplyClearFailed'), { description: errorText(error) })
      return false
    } finally {
      setBusy(false)
    }
  }, [client, refresh, undo])

  return { watch, unwatch, busy }
}
