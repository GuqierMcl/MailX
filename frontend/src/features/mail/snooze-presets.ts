const MAX_SNOOZE_MS = 366 * 86_400_000

export type SnoozePresetId = 'laterToday' | 'tomorrowMorning' | 'thisWeekend' | 'nextMondayMorning'

export type SnoozePreset = {
  id: SnoozePresetId
  date: Date
}

export function validateSnoozeDate(date: Date): 'past' | 'tooFar' | null {
  const nowMs = Date.now()
  if (Number.isNaN(date.getTime()) || date.getTime() <= nowMs + 5_000) return 'past'
  if (date.getTime() > nowMs + MAX_SNOOZE_MS) return 'tooFar'
  return null
}

export function atLocalTime(base: Date, daysOffset: number, hour: number, minute = 0): Date {
  return new Date(base.getFullYear(), base.getMonth(), base.getDate() + daysOffset, hour, minute, 0, 0)
}

/**
 * Dynamic snooze presets relative to `now`, deduplicated by timestamp:
 * - Later today (18:00, shown before 17:00)
 * - Tomorrow morning (09:00)
 * - This weekend (Saturday 09:00, shown Mon–Fri, deduplicated if tomorrow is Saturday)
 * - Next Monday morning (Monday 09:00, deduplicated if tomorrow is Monday)
 */
export function buildSnoozePresets(now = new Date()): SnoozePreset[] {
  const list: SnoozePreset[] = []
  const seen = new Set<number>()
  const push = (id: SnoozePresetId, date: Date) => {
    const ms = date.getTime()
    if (seen.has(ms)) return
    seen.add(ms)
    list.push({ id, date })
  }

  if (now.getHours() < 17) {
    push('laterToday', atLocalTime(now, 0, 18, 0))
  }
  push('tomorrowMorning', atLocalTime(now, 1, 9, 0))

  const day = now.getDay() // 0 Sun .. 6 Sat
  // Show "This weekend" (Saturday 09:00) on Mon–Fri (day 1..5); on Friday, Saturday 09:00 equals tomorrow morning so deduplicate skips it.
  if (day >= 1 && day <= 5) {
    const daysToSaturday = 6 - day
    push('thisWeekend', atLocalTime(now, daysToSaturday, 9, 0))
  }

  // Next Monday 09:00; on Sunday tomorrow is already Monday 09:00, so push following Monday (+8).
  let daysToMonday = (8 - day) % 7
  if (daysToMonday === 0) daysToMonday = 7
  if (daysToMonday === 1) daysToMonday = 8
  push('nextMondayMorning', atLocalTime(now, daysToMonday, 9, 0))

  return list
}

export function effectiveInboxTime(receivedAt: string, snoozeAwakenedAt?: string): string {
  return snoozeAwakenedAt && snoozeAwakenedAt > receivedAt ? snoozeAwakenedAt : receivedAt
}

export function snoozePresetLabelKey(id: SnoozePresetId) {
  switch (id) {
    case 'laterToday': return 'mail:snoozeLaterToday' as const
    case 'tomorrowMorning': return 'mail:snoozeTomorrowMorning' as const
    case 'thisWeekend': return 'mail:snoozeThisWeekend' as const
    case 'nextMondayMorning': return 'mail:snoozeNextMonday' as const
  }
}
