import { lunarDate, solarTermForYmd, type SolarTerm } from '../calendar'
import type { AmbientHemisphere, AmbientOccasion, AmbientRegion, AmbientSeason, RegionalHoliday } from './types'

export const REGIONAL_HOLIDAYS: readonly RegionalHoliday[] = [
  'newYear',
  'springFestivalEve',
  'springFestival',
  'lantern',
  'dragonBoat',
  'qixi',
  'midAutumn',
  'doubleNinth',
  'nationalDayCN',
  'laborDay',
  'valentine',
  'easter',
  'earthDay',
  'childrenDayJP',
  'canadaDay',
  'independenceDayUS',
  'bastilleDay',
  'germanUnityDay',
  'thanksgivingCA',
  'thanksgivingUS',
  'halloween',
  'christmas',
  'newYearEve',
  'australiaDay',
  'singaporeNationalDay',
  'indiaIndependenceDay',
]

export const SOLAR_TERMS: readonly SolarTerm[] = [
  'xiaohan', 'dahan', 'lichun', 'yushui', 'jingzhe', 'chunfen',
  'qingming', 'guyu', 'lixia', 'xiaoman', 'mangzhong', 'xiazhi',
  'xiaoshu', 'dashu', 'liqiu', 'chushu', 'bailu', 'qiufen',
  'hanlu', 'shuangjiang', 'lidong', 'xiaoxue', 'daxue', 'dongzhi',
]

const SOUTHERN_HEMISPHERE_PREFIXES = [
  'Australia/',
  'Pacific/Auckland',
  'Pacific/Fiji',
  'America/Sao_Paulo',
  'America/Argentina/',
  'America/Santiago',
  'America/Montevideo',
  'Africa/Johannesburg',
  'Antarctica/',
]

const CN_TIMEZONES = new Set([
  'Asia/Shanghai',
  'Asia/Chongqing',
  'Asia/Harbin',
  'Asia/Urumqi',
  'Asia/Hong_Kong',
  'Asia/Macau',
  'Asia/Taipei',
])

const US_TIMEZONES = new Set([
  'America/New_York',
  'America/Chicago',
  'America/Denver',
  'America/Los_Angeles',
  'America/Phoenix',
  'America/Anchorage',
  'America/Detroit',
  'Pacific/Honolulu',
])

const CA_TIMEZONES = new Set([
  'America/Toronto',
  'America/Vancouver',
  'America/Montreal',
  'America/Edmonton',
  'America/Winnipeg',
  'America/Halifax',
  'America/St_Johns',
])

const ASTRONOMICAL_TERMS = new Set<SolarTerm>(['chunfen', 'xiazhi', 'qiufen', 'dongzhi'])

export type ZonedDateParts = {
  year: number
  month: number
  day: number
  hour: number
  weekday: number
}

/** Reads the device's IANA time zone when available, or null if the runtime cannot report one. */
export function detectedLocalTimeZone(): string | null {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || null
  } catch {
    return null
  }
}

/** Reads the device's IANA time zone safely, falling back to `'UTC'`. */
export function localTimeZone(): string {
  return detectedLocalTimeZone() ?? 'UTC'
}

/** Infers northern vs. southern hemisphere from an IANA time zone. */
export function hemisphereForTimeZone(timeZone: string): AmbientHemisphere {
  return SOUTHERN_HEMISPHERE_PREFIXES.some((prefix) => timeZone === prefix || timeZone.startsWith(prefix))
    ? 'south'
    : 'north'
}

/** Maps an IANA time zone to a broad cultural/holiday region, locally without network calls. */
export function regionFromTimeZone(timeZone: string): AmbientRegion {
  if (CN_TIMEZONES.has(timeZone)) return 'CN'
  if (timeZone === 'Asia/Tokyo') return 'JP'
  if (timeZone === 'Asia/Seoul') return 'KR'
  if (timeZone === 'Asia/Singapore' || timeZone === 'Asia/Kuala_Lumpur') return 'SG'
  if (timeZone === 'Asia/Kolkata' || timeZone === 'Asia/Calcutta') return 'IN'
  if (timeZone.startsWith('Australia/') || timeZone === 'Pacific/Auckland') return 'AU'
  if (US_TIMEZONES.has(timeZone) || timeZone.startsWith('America/Indiana/') || timeZone.startsWith('US/')) return 'US'
  if (CA_TIMEZONES.has(timeZone) || timeZone.startsWith('Canada/')) return 'CA'
  if (timeZone === 'Europe/London') return 'GB'
  if (timeZone === 'Europe/Paris') return 'FR'
  if (timeZone === 'Europe/Berlin') return 'DE'
  if (timeZone.startsWith('Europe/')) return 'EU'
  return 'GLOBAL'
}

/** Extracts calendar parts from the runtime's local clock without time-zone re-projection. */
export function localDateParts(date: Date): ZonedDateParts {
  return {
    year: date.getFullYear(),
    month: date.getMonth() + 1,
    day: date.getDate(),
    hour: date.getHours(),
    weekday: date.getDay(),
  }
}

/** Extracts calendar year, month (1–12), day (1–31), hour (0–23), and weekday (0–6) in `timeZone`. */
export function zonedDateParts(date: Date, timeZone: string): ZonedDateParts {
  try {
    const parts = new Intl.DateTimeFormat('en-US', {
      timeZone,
      year: 'numeric',
      month: 'numeric',
      day: 'numeric',
      hour: 'numeric',
      hourCycle: 'h23',
    }).formatToParts(date)
    const year = Number(parts.find((part) => part.type === 'year')?.value)
    const month = Number(parts.find((part) => part.type === 'month')?.value)
    const day = Number(parts.find((part) => part.type === 'day')?.value)
    const rawHour = Number(parts.find((part) => part.type === 'hour')?.value)
    if (Number.isFinite(year) && Number.isFinite(month) && Number.isFinite(day) && Number.isFinite(rawHour)) {
      const hour = rawHour === 24 ? 0 : rawHour
      const weekday = new Date(Date.UTC(year, month - 1, day, 12, 0, 0)).getUTCDay()
      return { year, month, day, hour, weekday }
    }
  } catch {
    // Fall back to the runtime's local calendar parts if the time zone is unsupported.
  }
  return localDateParts(date)
}

/** Resolves the meteorological season for a month (1–12) in `hemisphere`. */
export function seasonForMonth(month: number, hemisphere: AmbientHemisphere): AmbientSeason {
  const northern: AmbientSeason = month >= 3 && month <= 5
    ? 'spring'
    : month >= 6 && month <= 8
      ? 'summer'
      : month >= 9 && month <= 11
        ? 'autumn'
        : 'winter'
  if (hemisphere === 'north') return northern
  switch (northern) {
    case 'spring': return 'autumn'
    case 'summer': return 'winter'
    case 'autumn': return 'spring'
    case 'winter': return 'summer'
  }
}

/** Resolves the meteorological season for `date` in `timeZone`, flipping for the southern hemisphere. */
export function seasonForDate(date: Date, timeZone = localTimeZone()): AmbientSeason {
  const { month } = zonedDateParts(date, timeZone)
  return seasonForMonth(month, hemisphereForTimeZone(timeZone))
}

/** Anonymous Gregorian algorithm for Western Easter Sunday (month 1–12, day 1–31). */
function easterDate(year: number): { month: number; day: number } {
  const a = year % 19
  const b = Math.floor(year / 100)
  const c = year % 100
  const d = Math.floor(b / 4)
  const e = b % 4
  const f = Math.floor((b + 8) / 25)
  const g = Math.floor((b - f + 1) / 3)
  const h = (19 * a + b - d - g + 15) % 30
  const i = Math.floor(c / 4)
  const k = c % 4
  const l = (32 + 2 * e + 2 * i - h - k) % 7
  const m = Math.floor((a + 11 * h + 22 * l) / 451)
  const month = Math.floor((h + l - 7 * m + 114) / 31)
  const day = ((h + l - 7 * m + 114) % 31) + 1
  return { month, day }
}

/** Returns the day-of-month (1–31) of the nth occurrence of `weekday` (0=Sun..6=Sat) in `month` (1–12). */
function nthWeekdayOfMonth(year: number, month: number, weekday: number, nth: number): number {
  const firstWeekday = new Date(Date.UTC(year, month - 1, 1, 12, 0, 0)).getUTCDay()
  const offset = (weekday - firstWeekday + 7) % 7
  return 1 + offset + (nth - 1) * 7
}

function lunarForYmd(year: number, month: number, day: number) {
  return lunarDate(new Date(Date.UTC(year, month - 1, day, 12, 0, 0)), 'UTC')
}

function chineseTraditionalHoliday(year: number, month: number, day: number): RegionalHoliday | null {
  const lunar = lunarForYmd(year, month, day)
  if (!lunar || lunar.leap) return null
  if (lunar.month === 1 && lunar.day === 1) return 'springFestival'
  if (lunar.month === 1 && lunar.day === 15) return 'lantern'
  if (lunar.month === 5 && lunar.day === 5) return 'dragonBoat'
  if (lunar.month === 7 && lunar.day === 7) return 'qixi'
  if (lunar.month === 8 && lunar.day === 15) return 'midAutumn'
  if (lunar.month === 9 && lunar.day === 9) return 'doubleNinth'

  const nextLunar = lunarForYmd(year, month, day + 1)
  if (nextLunar && !nextLunar.leap && nextLunar.month === 1 && nextLunar.day === 1) {
    return 'springFestivalEve'
  }
  return null
}

function regionalHolidayOn(
  year: number,
  month: number,
  day: number,
  region: AmbientRegion,
  timeZone: string,
): RegionalHoliday | null {
  if (month === 1 && day === 1) return 'newYear'
  if (month === 4 && day === 22) return 'earthDay'
  if (month === 12 && day === 31) return 'newYearEve'

  const easter = easterDate(year)
  const isEaster = month === easter.month && day === easter.day

  switch (region) {
    case 'CN': {
      const chinese = chineseTraditionalHoliday(year, month, day)
      if (chinese) return chinese
      if (month === 5 && day === 1) return 'laborDay'
      if (month === 10 && day === 1) return 'nationalDayCN'
      return null
    }
    case 'US':
      if (month === 2 && day === 14) return 'valentine'
      if (isEaster) return 'easter'
      if (month === 7 && day === 4) return 'independenceDayUS'
      if (month === 10 && day === 31) return 'halloween'
      if (month === 11 && day === nthWeekdayOfMonth(year, 11, 4, 4)) return 'thanksgivingUS'
      if (month === 12 && day === 25) return 'christmas'
      return null
    case 'CA':
      if (month === 2 && day === 14) return 'valentine'
      if (isEaster) return 'easter'
      if (month === 7 && day === 1) return 'canadaDay'
      if (month === 10 && day === nthWeekdayOfMonth(year, 10, 1, 2)) return 'thanksgivingCA'
      if (month === 10 && day === 31) return 'halloween'
      if (month === 12 && day === 25) return 'christmas'
      return null
    case 'GB':
      if (month === 2 && day === 14) return 'valentine'
      if (isEaster) return 'easter'
      if (month === 10 && day === 31) return 'halloween'
      if (month === 12 && day === 25) return 'christmas'
      return null
    case 'FR':
      if (month === 2 && day === 14) return 'valentine'
      if (isEaster) return 'easter'
      if (month === 5 && day === 1) return 'laborDay'
      if (month === 7 && day === 14) return 'bastilleDay'
      if (month === 12 && day === 25) return 'christmas'
      return null
    case 'DE':
      if (month === 2 && day === 14) return 'valentine'
      if (isEaster) return 'easter'
      if (month === 5 && day === 1) return 'laborDay'
      if (month === 10 && day === 3) return 'germanUnityDay'
      if (month === 12 && day === 25) return 'christmas'
      return null
    case 'EU':
      if (month === 2 && day === 14) return 'valentine'
      if (isEaster) return 'easter'
      if (month === 5 && day === 1) return 'laborDay'
      if (month === 10 && day === 31) return 'halloween'
      if (month === 12 && day === 25) return 'christmas'
      return null
    case 'JP': {
      const lunar = lunarForYmd(year, month, day)
      if (month === 5 && day === 5) return 'childrenDayJP'
      if (month === 7 && day === 7) return 'qixi'
      if (lunar && !lunar.leap && lunar.month === 8 && lunar.day === 15) return 'midAutumn'
      if (month === 12 && day === 25) return 'christmas'
      return null
    }
    case 'KR': {
      const lunar = lunarForYmd(year, month, day)
      if (lunar && !lunar.leap && lunar.month === 1 && lunar.day === 1) return 'springFestival'
      if (lunar && !lunar.leap && lunar.month === 8 && lunar.day === 15) return 'midAutumn'
      if (month === 12 && day === 25) return 'christmas'
      return null
    }
    case 'SG': {
      const lunar = lunarForYmd(year, month, day)
      if (lunar && !lunar.leap && lunar.month === 1 && lunar.day === 1) return 'springFestival'
      if (lunar && !lunar.leap && lunar.month === 5 && lunar.day === 5) return 'dragonBoat'
      if (month === 8 && day === 9) return 'singaporeNationalDay'
      if (lunar && !lunar.leap && lunar.month === 8 && lunar.day === 15) return 'midAutumn'
      if (month === 12 && day === 25) return 'christmas'
      return null
    }
    case 'AU':
      if (timeZone.startsWith('Australia/') && month === 1 && day === 26) return 'australiaDay'
      if (isEaster) return 'easter'
      if (month === 10 && day === 31) return 'halloween'
      if (month === 12 && day === 25) return 'christmas'
      return null
    case 'IN':
      if (month === 8 && day === 15) return 'indiaIndependenceDay'
      if (month === 12 && day === 25) return 'christmas'
      return null
    case 'GLOBAL':
      if (month === 5 && day === 1) return 'laborDay'
      if (month === 12 && day === 25) return 'christmas'
      return null
  }
}

/**
 * Resolves the holiday or solar term for a calendar date in `timeZone`,
 * combining the time-zone's regional holidays with Chinese solar terms and festivals.
 */
export function ambientOccasionForParts(
  parts: Pick<ZonedDateParts, 'year' | 'month' | 'day'>,
  language: string,
  region: AmbientRegion,
  timeZone: string,
): AmbientOccasion | null {
  const { year, month, day } = parts

  const regional = regionalHolidayOn(year, month, day, region, timeZone)
  if (regional) return { kind: 'holiday', holiday: regional }

  const isChinese = language.startsWith('zh')
  if (isChinese && region !== 'CN') {
    const chinese = chineseTraditionalHoliday(year, month, day)
    if (chinese) return { kind: 'holiday', holiday: chinese }
  }

  const term = solarTermForYmd(year, month, day)
  if (!term) return null

  if (region === 'CN' || isChinese || ASTRONOMICAL_TERMS.has(term)) {
    return { kind: 'solarTerm', term }
  }
  return null
}

/**
 * Resolves the holiday or solar term for `date` in `timeZone`, locally without network calls.
 */
export function ambientOccasionOn(
  date: Date,
  language: string,
  timeZone = localTimeZone(),
): AmbientOccasion | null {
  const region = regionFromTimeZone(timeZone)
  const parts = zonedDateParts(date, timeZone)
  return ambientOccasionForParts(parts, language, region, timeZone)
}

/** Stable identifier used in `data-occasion` and scene cross-fade keys. */
export function ambientOccasionKey(occasion: AmbientOccasion): string {
  return occasion.kind === 'holiday' ? `holiday:${occasion.holiday}` : `solarTerm:${occasion.term}`
}
