export type WatchReplyPresetId = 'in1Day' | 'in2Days' | 'in3Days' | 'in1Week'

export type WatchReplyPreset = {
  id: WatchReplyPresetId
  date: Date
}

const MAX_WATCH_DAYS = 366

export function addDaysAtMorningOrSameTime(base: Date, days: number): Date {
  const next = new Date(base.getTime())
  next.setDate(next.getDate() + days)
  next.setSeconds(0, 0)
  return next
}

/**
 * Builds Watch-for-Reply deadline presets relative to `base` (either `scheduledAt`
 * when composing a scheduled send, or `now`).
 */
export function buildWatchReplyPresets(base: Date): WatchReplyPreset[] {
  return [
    { id: 'in1Day', date: addDaysAtMorningOrSameTime(base, 1) },
    { id: 'in2Days', date: addDaysAtMorningOrSameTime(base, 2) },
    { id: 'in3Days', date: addDaysAtMorningOrSameTime(base, 3) },
    { id: 'in1Week', date: addDaysAtMorningOrSameTime(base, 7) },
  ]
}

export function validateWatchReplyDate(
  candidate: Date,
  base: Date = new Date(),
): 'past' | 'tooFar' | null {
  const ms = candidate.getTime()
  if (Number.isNaN(ms) || ms <= base.getTime() + 5_000) return 'past'
  if (ms > base.getTime() + MAX_WATCH_DAYS * 86_400_000) return 'tooFar'
  return null
}
