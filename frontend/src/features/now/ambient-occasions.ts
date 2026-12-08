import { localTimeZone } from './ambient-preference'
import { lunarDate, solarTermOn, type Holiday, type SolarTerm } from './calendar'

export type AmbientRegion =
  | 'CN'
  | 'US'
  | 'CA'
  | 'GB'
  | 'FR'
  | 'DE'
  | 'EU'
  | 'JP'
  | 'KR'
  | 'SG'
  | 'AU'
  | 'IN'
  | 'GLOBAL'

export type RegionalHoliday =
  | Holiday
  | 'springFestivalEve'
  | 'doubleNinth'
  | 'nationalDayCN'
  | 'laborDay'
  | 'valentine'
  | 'easter'
  | 'earthDay'
  | 'childrenDayJP'
  | 'canadaDay'
  | 'independenceDayUS'
  | 'bastilleDay'
  | 'germanUnityDay'
  | 'thanksgivingCA'
  | 'thanksgivingUS'
  | 'halloween'
  | 'christmas'
  | 'newYearEve'
  | 'australiaDay'
  | 'singaporeNationalDay'
  | 'indiaIndependenceDay'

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

export type AmbientOccasion =
  | { kind: 'holiday'; holiday: RegionalHoliday }
  | { kind: 'solarTerm'; term: SolarTerm }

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

/** Extracts calendar year/month/day for `date` in `timeZone` and constructs a noon local Date. */
function datePartsInTimeZone(date: Date, timeZone: string): { year: number; month: number; day: number; localNoon: Date } {
  try {
    const parts = new Intl.DateTimeFormat('en-US', {
      timeZone,
      year: 'numeric',
      month: 'numeric',
      day: 'numeric',
    }).formatToParts(date)
    const year = Number(parts.find((part) => part.type === 'year')?.value)
    const month = Number(parts.find((part) => part.type === 'month')?.value)
    const day = Number(parts.find((part) => part.type === 'day')?.value)
    if (Number.isFinite(year) && Number.isFinite(month) && Number.isFinite(day)) {
      return { year, month, day, localNoon: new Date(year, month - 1, day, 12, 0, 0) }
    }
  } catch {
    // Fall back to the runtime's local calendar parts if the time zone is unsupported.
  }
  const year = date.getFullYear()
  const month = date.getMonth() + 1
  const day = date.getDate()
  return { year, month, day, localNoon: new Date(year, month - 1, day, 12, 0, 0) }
}

/** Anonymous Gregorian algorithm for Western Easter Sunday (month 1-12, day 1-31). */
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

/** Returns the day-of-month (1-31) of the nth occurrence of `weekday` (0=Sun..6=Sat) in `month` (1-12). */
function nthWeekdayOfMonth(year: number, month: number, weekday: number, nth: number): number {
  const firstWeekday = new Date(year, month - 1, 1, 12, 0, 0).getDay()
  const offset = (weekday - firstWeekday + 7) % 7
  return 1 + offset + (nth - 1) * 7
}

function chineseTraditionalHoliday(localNoon: Date): RegionalHoliday | null {
  const lunar = lunarDate(localNoon)
  if (!lunar || lunar.leap) return null
  if (lunar.month === 1 && lunar.day === 1) return 'springFestival'
  if (lunar.month === 1 && lunar.day === 15) return 'lantern'
  if (lunar.month === 5 && lunar.day === 5) return 'dragonBoat'
  if (lunar.month === 7 && lunar.day === 7) return 'qixi'
  if (lunar.month === 8 && lunar.day === 15) return 'midAutumn'
  if (lunar.month === 9 && lunar.day === 9) return 'doubleNinth'

  const nextDay = new Date(localNoon.getFullYear(), localNoon.getMonth(), localNoon.getDate() + 1, 12, 0, 0)
  const nextLunar = lunarDate(nextDay)
  if (nextLunar && !nextLunar.leap && nextLunar.month === 1 && nextLunar.day === 1) {
    return 'springFestivalEve'
  }
  return null
}

function regionalHolidayOn(
  year: number,
  month: number,
  day: number,
  localNoon: Date,
  region: AmbientRegion,
  timeZone: string,
): RegionalHoliday | null {
  if (month === 1 && day === 1) return 'newYear'
  if (month === 4 && day === 22) return 'earthDay'
  if (month === 12 && day === 31) return 'newYearEve'

  const lunar = lunarDate(localNoon)
  const easter = easterDate(year)
  const isEaster = month === easter.month && day === easter.day

  switch (region) {
    case 'CN': {
      const chinese = chineseTraditionalHoliday(localNoon)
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
    case 'JP':
      if (month === 5 && day === 5) return 'childrenDayJP'
      if (month === 7 && day === 7) return 'qixi'
      if (lunar && !lunar.leap && lunar.month === 8 && lunar.day === 15) return 'midAutumn'
      if (month === 12 && day === 25) return 'christmas'
      return null
    case 'KR':
      if (lunar && !lunar.leap && lunar.month === 1 && lunar.day === 1) return 'springFestival'
      if (lunar && !lunar.leap && lunar.month === 8 && lunar.day === 15) return 'midAutumn'
      if (month === 12 && day === 25) return 'christmas'
      return null
    case 'SG':
      if (lunar && !lunar.leap && lunar.month === 1 && lunar.day === 1) return 'springFestival'
      if (lunar && !lunar.leap && lunar.month === 5 && lunar.day === 5) return 'dragonBoat'
      if (month === 8 && day === 9) return 'singaporeNationalDay'
      if (lunar && !lunar.leap && lunar.month === 8 && lunar.day === 15) return 'midAutumn'
      if (month === 12 && day === 25) return 'christmas'
      return null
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

const ASTRONOMICAL_TERMS = new Set<SolarTerm>(['chunfen', 'xiazhi', 'qiufen', 'dongzhi'])

/**
 * Resolves the holiday or solar term for the Now page's ambient backdrop, combining
 * the user's current time-zone region with Chinese solar terms and festivals.
 */
export function ambientOccasionOn(
  date: Date,
  language: string,
  timeZone = localTimeZone(),
): AmbientOccasion | null {
  const region = regionFromTimeZone(timeZone)
  const { year, month, day, localNoon } = datePartsInTimeZone(date, timeZone)

  const regional = regionalHolidayOn(year, month, day, localNoon, region, timeZone)
  if (regional) return { kind: 'holiday', holiday: regional }

  const isChinese = language.startsWith('zh')
  if (isChinese && region !== 'CN') {
    const chinese = chineseTraditionalHoliday(localNoon)
    if (chinese) return { kind: 'holiday', holiday: chinese }
  }

  const term = solarTermOn(localNoon)
  if (!term) return null

  if (region === 'CN' || isChinese || ASTRONOMICAL_TERMS.has(term)) {
    return { kind: 'solarTerm', term }
  }
  return null
}

/** Stable identifier used in `data-occasion` and scene cross-fade keys. */
export function ambientOccasionKey(occasion: AmbientOccasion): string {
  return occasion.kind === 'holiday' ? `holiday:${occasion.holiday}` : `solarTerm:${occasion.term}`
}
