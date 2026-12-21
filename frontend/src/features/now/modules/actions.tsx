import { t } from '@/i18n'
import { localDay } from '../greeting'
import { ActionsView } from './actions-view'
import type { NowModule } from './types'

function startsToday(startAt: string | null, allDay: boolean, now: Date): boolean {
  if (!startAt) return false
  const today = localDay(now)
  if (allDay || startAt.length <= 10) return startAt.slice(0, 10) === today
  const parsed = new Date(startAt)
  if (Number.isNaN(parsed.getTime())) return false
  return localDay(parsed) === today
}

/**
 * Pending calendar invitations (`.ics`) and extracted action items from recent
 * inbox mail, surfaced directly on Now with one-click Add to calendar / Dismiss.
 */
export const actionsModule: NowModule = {
  id: 'actions',
  zone: 'act',
  hideable: true,
  fromOverview: true,
  title: () => t('now:actionsTitle'),
  score: ({ now, data }) => {
    const items = data.actionItems ?? []
    const hasTodayEvent = items.some(({ item }) => item.kind === 'event' && startsToday(item.startAt, item.allDay, now))
    return hasTodayEvent ? 305 : 299
  },
  signature: ({ actionItems }) =>
    (actionItems ?? []).map(({ email, item }) => `${email.id}:${item.id}:${item.status}`).join(','),
  hasContent: ({ actionItems }) => (actionItems?.length ?? 0) > 0,
  render: (env) => <ActionsView env={env} />,
}
