import { useCallback, useEffect, useMemo, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { ReminderItem, RemindersSnapshot } from '@/generated/accounts'
import { toast } from '@/components/ui/toast'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys, tagKeys } from '@/lib/query-client'
import { formatScheduledTime } from '@/features/mail/format'

const EMPTY_SNAPSHOT: RemindersSnapshot = {
  due: [],
  upcomingCount: 0,
  accounts: [],
}

export function reminderBannerKey(item: Pick<ReminderItem, 'id' | 'dueAt'>): string {
  return `${item.id}:${item.dueAt}`
}

export function useReminders(
  client: MailxClient,
  accountIds?: string[] | null,
) {
  const queryClient = useQueryClient()
  const [collapsedKeys, setCollapsedKeys] = useState<ReadonlySet<string>>(() => new Set())
  const [busy, setBusy] = useState(false)

  const query = useQuery({
    queryKey: mailKeys.remindersScoped(accountIds),
    queryFn: () => client.listReminders(accountIds ?? null),
  })

  const refresh = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: mailKeys.reminders() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailDetails() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
  }, [queryClient])

  useEffect(() => {
    const stopReminders = client.onRemindersDue(() => {
      void queryClient.invalidateQueries({ queryKey: mailKeys.all })
      void queryClient.invalidateQueries({ queryKey: tagKeys.all })
    })
    const stopSnooze = client.onSnoozeDue(() => {
      void queryClient.invalidateQueries({ queryKey: mailKeys.all })
      void queryClient.invalidateQueries({ queryKey: tagKeys.all })
    })
    return () => {
      stopReminders()
      stopSnooze()
    }
  }, [client, queryClient])

  const snapshot = query.data ?? EMPTY_SNAPSHOT
  const due = snapshot.due
  const unseenDue = useMemo(
    () => due.filter((item) => !collapsedKeys.has(reminderBannerKey(item))),
    [due, collapsedKeys],
  )

  const collapseBanner = useCallback((items: readonly ReminderItem[]) => {
    if (items.length === 0) return
    setCollapsedKeys((prev) => {
      const next = new Set(prev)
      for (const item of items) next.add(reminderBannerKey(item))
      return next
    })
  }, [])

  const dismiss = useCallback(async (request: { reminderIds?: string[]; emailIds?: string[] }) => {
    const reminderIds = request.reminderIds ?? []
    const emailIds = request.emailIds ?? []
    if (reminderIds.length === 0 && emailIds.length === 0) return false
    setBusy(true)
    try {
      await client.dismissReminders({ reminderIds, emailIds })
      refresh()
      return true
    } catch (error) {
      toast.error(t('mail:reminderDismissFailed'), { description: errorText(error) })
      return false
    } finally {
      setBusy(false)
    }
  }, [client, refresh])

  const snooze = useCallback(async (reminderId: string, until: Date) => {
    setBusy(true)
    try {
      await client.snoozeReminder(reminderId, until.toISOString())
      refresh()
      toast.success(t('mail:reminderRescheduled', { time: formatScheduledTime(until) }))
      return true
    } catch (error) {
      toast.error(t('mail:snoozeFailed'), { description: errorText(error) })
      return false
    } finally {
      setBusy(false)
    }
  }, [client, refresh])

  const dueCount = due.length
  const totalCount = dueCount + snapshot.upcomingCount

  return {
    snapshot,
    due,
    unseenDue,
    dueCount,
    upcomingCount: snapshot.upcomingCount,
    totalCount,
    isLoading: query.isPending,
    busy,
    collapseBanner,
    dismiss,
    snooze,
  }
}
