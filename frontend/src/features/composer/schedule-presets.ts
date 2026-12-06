const MAX_SCHEDULE_MS = 366 * 86_400_000

export type SchedulePreset = {
  id: 'laterToday' | 'tomorrowMorning' | 'tomorrowAfternoon' | 'nextMondayMorning'
  date: Date
}

export function validateScheduleDate(date: Date): 'past' | 'tooFar' | null {
  const nowMs = Date.now()
  if (Number.isNaN(date.getTime()) || date.getTime() <= nowMs + 5_000) return 'past'
  if (date.getTime() > nowMs + MAX_SCHEDULE_MS) return 'tooFar'
  return null
}

export function atLocalTime(base: Date, daysOffset: number, hour: number, minute = 0): Date {
  return new Date(base.getFullYear(), base.getMonth(), base.getDate() + daysOffset, hour, minute, 0, 0)
}

/** Dynamic schedule presets relative to `now`, deduplicated by timestamp. */
export function buildSchedulePresets(now = new Date()): SchedulePreset[] {
  const list: SchedulePreset[] = []
  if (now.getHours() < 17) {
    list.push({ id: 'laterToday', date: atLocalTime(now, 0, 18, 0) })
  }
  const tomorrowMorning = atLocalTime(now, 1, 9, 0)
  list.push({ id: 'tomorrowMorning', date: tomorrowMorning })
  list.push({ id: 'tomorrowAfternoon', date: atLocalTime(now, 1, 14, 0) })

  // Next Monday at 09:00; if tomorrow is already Monday, advance to the following Monday.
  const day = now.getDay() // 0 Sun .. 6 Sat
  let daysToMonday = (8 - day) % 7
  if (daysToMonday === 0) daysToMonday = 7
  if (daysToMonday === 1) daysToMonday = 8
  list.push({ id: 'nextMondayMorning', date: atLocalTime(now, daysToMonday, 9, 0) })
  return list
}
