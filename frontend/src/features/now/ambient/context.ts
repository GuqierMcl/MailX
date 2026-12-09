import { useMemo } from 'react'
import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import type { Holiday } from '../calendar'
import { daySegmentForHour } from '../greeting'
import { useDayClock } from '../visit'
import {
  ambientOccasionForParts,
  ambientOccasionKey,
  detectedLocalTimeZone,
  hemisphereForTimeZone,
  localDateParts,
  regionFromTimeZone,
  seasonForMonth,
  zonedDateParts,
} from './occasions'
import type { AmbientContext, AmbientOccasion, RegionalHoliday } from './types'

const BASE_HOLIDAYS = new Set<string>(['newYear', 'springFestival', 'lantern', 'dragonBoat', 'qixi', 'midAutumn'])
type ExtraHoliday = Exclude<RegionalHoliday, Holiday>

/** Localized display label for any ambient holiday or solar term. */
export function ambientOccasionLabel(occasion: AmbientOccasion): string {
  if (occasion.kind === 'solarTerm') return t(`now:solarTerms.${occasion.term}`)
  if (BASE_HOLIDAYS.has(occasion.holiday)) return t(`now:holidays.${occasion.holiday as Holiday}`)
  return t(`settings:nowAmbientHolidays.${occasion.holiday as ExtraHoliday}`)
}

function formatDayKey(year: number, month: number, day: number): string {
  const pad = (value: number) => String(value).padStart(2, '0')
  return `${year}-${pad(month)}-${pad(day)}`
}

/**
 * Pure builder for the unified `AmbientContext` snapshot.
 * Every ambient scene receives this snapshot from the host instead of computing
 * time, time-zone, hemisphere, season, or holiday rules on its own.
 */
export function buildAmbientContext(
  now: Date,
  language: string,
  timeZone?: string,
): AmbientContext {
  const detectedZone = timeZone ?? detectedLocalTimeZone()
  const resolvedZone = detectedZone ?? 'UTC'
  // If the runtime reports no IANA zone, read local Date parts directly so segment and
  // dayKey stay aligned with localDay(), dayStarts(), and useDayClock().
  const parts = detectedZone ? zonedDateParts(now, detectedZone) : localDateParts(now)
  const hemisphere = hemisphereForTimeZone(resolvedZone)
  const region = regionFromTimeZone(resolvedZone)
  const segment = daySegmentForHour(parts.hour)
  const season = seasonForMonth(parts.month, hemisphere)
  const occasion = ambientOccasionForParts(parts, language, region, resolvedZone)

  return {
    now,
    dayKey: formatDayKey(parts.year, parts.month, parts.day),
    hour: parts.hour,
    weekday: parts.weekday,
    timeZone: resolvedZone,
    hemisphere,
    region,
    segment,
    season,
    occasion,
    occasionKey: occasion ? ambientOccasionKey(occasion) : null,
    language,
  }
}

/**
 * Reactive `AmbientContext` synced to the Now page's segment/day boundary clock
 * (ticks at day-segment boundaries and midnight, not every hour) and UI language.
 */
export function useAmbientContext(): AmbientContext {
  const { i18n } = useTranslation()
  const now = useDayClock()
  const timestamp = now.getTime()
  const language = i18n.language

  return useMemo(
    () => buildAmbientContext(new Date(timestamp), language),
    [timestamp, language],
  )
}
