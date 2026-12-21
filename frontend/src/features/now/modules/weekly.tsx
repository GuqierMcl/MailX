import { t } from '@/i18n'
import { WeeklyView } from './weekly-view'
import type { NowModule } from './types'

/** True on Monday, Friday afternoon (17:00+), or the weekend. */
export function isWeeklyWindow(now: Date): boolean {
  const day = now.getDay()
  if (day === 1 || day === 0 || day === 6) return true
  if (day === 5 && now.getHours() >= 17) return true
  return false
}

/**
 * Deterministic 7-day review surfaced on Mondays, Friday evenings, and weekends
 * when the past week had mail activity. Rises into the flow zone (225) on a
 * Monday first visit or Friday >= 17:00, and sits at 95 otherwise (above
 * attachments 90, below activity 100).
 */
export const weeklyModule: NowModule = {
  id: 'weekly',
  zone: 'review',
  hideable: true,
  fromOverview: true,
  title: () => t('now:weeklyTitle'),
  score: ({ now, firstToday }) => {
    const day = now.getDay()
    if ((day === 1 && firstToday) || (day === 5 && now.getHours() >= 17)) return 225
    return 95
  },
  signature: ({ activity }) => {
    if (!activity) return ''
    return `${activity.receivedLastWeek}|${activity.sentLastWeek}|${activity.topContacts.map((c) => `${c.address}:${c.count}`).join(',')}`
  },
  hasContent: ({ activity, now }) => {
    if (!activity) return false
    if (activity.receivedLastWeek + activity.sentLastWeek === 0) return false
    return isWeeklyWindow(now ?? new Date())
  },
  render: (env) => <WeeklyView env={env} />,
}
