import type { WeekStartsOn } from '@/generated/accounts'
import { cachedDateTimeFormat, formatRecentRelativeTime } from './format'

export type DateGroup = 'today' | 'yesterday' | 'thisWeek' | 'lastWeek' | 'earlier' | 'future'

const weekdays: Record<WeekStartsOn, number> = {
  sunday: 0,
  monday: 1,
  tuesday: 2,
  wednesday: 3,
  thursday: 4,
  friday: 5,
  saturday: 6,
}

/** Construct a local calendar midnight without Date's 1900 offset for years 0–99. */
export function localMidnight(year: number, monthIndex: number, day: number) {
  const date = new Date(2000, 0, 1)
  date.setFullYear(year, monthIndex, day)
  date.setHours(0, 0, 0, 0)
  return date
}

export function dateGroupBoundaries(now: Date, weekStartsOn: WeekStartsOn) {
  const year = now.getFullYear()
  const month = now.getMonth()
  const date = now.getDate()
  const daysFromWeekStart = (now.getDay() - weekdays[weekStartsOn] + 7) % 7
  // Construct each local midnight separately so short and long days stay in their calendar dates.
  const startOfDay = (offset: number) => localMidnight(year, month, date + offset).getTime()

  return {
    year,
    tomorrow: startOfDay(1),
    today: startOfDay(0),
    yesterday: startOfDay(-1),
    thisWeek: startOfDay(-daysFromWeekStart),
    lastWeek: startOfDay(-daysFromWeekStart - 7),
  }
}

export type DateGroupBoundaries = ReturnType<typeof dateGroupBoundaries>

export function emailDateGroup(receivedAt: string, bounds: DateGroupBoundaries): DateGroup {
  const received = Date.parse(receivedAt)
  if (received >= bounds.tomorrow) return 'future'
  if (received >= bounds.today) return 'today'
  if (received >= bounds.yesterday) return 'yesterday'
  if (received >= bounds.thisWeek) return 'thisWeek'
  if (received >= bounds.lastWeek) return 'lastWeek'
  return 'earlier'
}

const GROUPED_TIME_OPTIONS: Intl.DateTimeFormatOptions = { hour: '2-digit', minute: '2-digit', hourCycle: 'h23' }
const GROUPED_MONTH_DAY_OPTIONS: Intl.DateTimeFormatOptions = { month: 'numeric', day: 'numeric' }
const GROUPED_YEAR_MONTH_DAY_OPTIONS: Intl.DateTimeFormatOptions = { month: 'numeric', day: 'numeric', year: 'numeric' }

export function formatGroupedListTime(receivedAt: string, group: DateGroup, bounds: DateGroupBoundaries, locale: string, now?: Date) {
  const date = new Date(receivedAt)
  if (Number.isNaN(date.getTime())) return ''
  if (now) {
    const recent = formatRecentRelativeTime(date, now)
    if (recent) return recent
  }
  if (group === 'today' || group === 'yesterday') {
    return cachedDateTimeFormat(locale, 'grouped-time', GROUPED_TIME_OPTIONS).format(date)
  }
  return date.getFullYear() === bounds.year
    ? cachedDateTimeFormat(locale, 'grouped-month-day', GROUPED_MONTH_DAY_OPTIONS).format(date)
    : cachedDateTimeFormat(locale, 'grouped-year-month-day', GROUPED_YEAR_MONTH_DAY_OPTIONS).format(date)
}
