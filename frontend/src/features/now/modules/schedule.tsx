import { t } from '@/i18n'
import { ScheduleView } from './schedule-view'
import type { NowModule } from './types'

/**
 * Awakened snoozes awaiting attention, upcoming snoozed reminders, and scheduled
 * outbox sends. Rises to the act zone when an email has awakened; stays compact
 * in the flow zone when only future schedules are pending.
 */
export const scheduleModule: NowModule = {
  id: 'schedule',
  zone: 'flow',
  hideable: true,
  fromOverview: true,
  title: () => t('now:scheduleTitle'),
  score: ({ data }) => (
    ((data.snoozes?.awakened.length ?? 0) > 0 || (data.snoozes?.overdueWatches?.length ?? 0) > 0)
      ? 310
      : 250
  ),
  signature: ({ snoozes, scheduledOutbox }) => {
    const awakened = (snoozes?.awakened ?? []).map((email) => email.id).join(',')
    const overdueWatches = (snoozes?.overdueWatches ?? []).map((email) => email.id).join(',')
    const scheduled = (scheduledOutbox ?? []).map((item) => `${item.id}:${item.notBefore}`).join(',')
    return `${awakened}|${overdueWatches}|${snoozes?.dueTodayCount ?? 0}|${snoozes?.activeCount ?? 0}|${snoozes?.activeWatchCount ?? 0}|${snoozes?.nextDueAt ?? ''}|${snoozes?.nextWatchDueAt ?? ''}|${scheduled}`
  },
  hasContent: ({ snoozes, scheduledOutbox }) =>
    (snoozes?.awakened.length ?? 0) > 0
    || (snoozes?.overdueWatches?.length ?? 0) > 0
    || (snoozes?.activeCount ?? 0) > 0
    || (snoozes?.activeWatchCount ?? 0) > 0
    || (scheduledOutbox?.length ?? 0) > 0,
  render: (env) => <ScheduleView env={env} />,
}
