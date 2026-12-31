/**
 * Holidays and the 24 solar terms for the Now page's preset lines. Everything is
 * computed on this device from the local date; nothing is fetched.
 */

export type Holiday = 'newYear' | 'springFestival' | 'lantern' | 'dragonBoat' | 'qixi' | 'midAutumn'

export type SolarTerm =
  | 'xiaohan' | 'dahan' | 'lichun' | 'yushui' | 'jingzhe' | 'chunfen'
  | 'qingming' | 'guyu' | 'lixia' | 'xiaoman' | 'mangzhong' | 'xiazhi'
  | 'xiaoshu' | 'dashu' | 'liqiu' | 'chushu' | 'bailu' | 'qiufen'
  | 'hanlu' | 'shuangjiang' | 'lidong' | 'xiaoxue' | 'daxue' | 'dongzhi'

/** Festivals by Chinese calendar month and day (never in a leap month). */
const LUNAR_FESTIVALS: Record<string, Holiday> = {
  '1-1': 'springFestival',
  '1-15': 'lantern',
  '5-5': 'dragonBoat',
  '7-7': 'qixi',
  '8-15': 'midAutumn',
}

let lunarFormat: Intl.DateTimeFormat | null | undefined
const zonedLunarFormats = new Map<string, Intl.DateTimeFormat | null>()

/** The formatter, or null where the runtime has no Chinese calendar. */
function chineseCalendar(timeZone?: string): Intl.DateTimeFormat | null {
  if (!timeZone) {
    if (lunarFormat !== undefined) return lunarFormat
    try {
      const format = new Intl.DateTimeFormat('en-u-ca-chinese', { month: 'numeric', day: 'numeric' })
      lunarFormat = format.resolvedOptions().calendar === 'chinese' ? format : null
    } catch {
      lunarFormat = null
    }
    return lunarFormat
  }
  if (zonedLunarFormats.has(timeZone)) return zonedLunarFormats.get(timeZone) ?? null
  let resolved: Intl.DateTimeFormat | null
  try {
    const format = new Intl.DateTimeFormat('en-u-ca-chinese', { timeZone, month: 'numeric', day: 'numeric' })
    resolved = format.resolvedOptions().calendar === 'chinese' ? format : null
  } catch {
    resolved = null
  }
  zonedLunarFormats.set(timeZone, resolved)
  return resolved
}

/** Month and day in the Chinese calendar; `leap` for a leap month ("5bis"). Null when unavailable. */
export function lunarDate(date: Date, timeZone?: string): { month: number; day: number; leap: boolean } | null {
  const format = chineseCalendar(timeZone)
  if (!format) return null
  try {
    const parts = format.formatToParts(date)
    const month = parts.find((part) => part.type === 'month')?.value ?? ''
    const day = Number(parts.find((part) => part.type === 'day')?.value)
    const monthNumber = Number.parseInt(month, 10)
    if (!Number.isFinite(monthNumber) || !Number.isFinite(day)) return null
    return { month: monthNumber, day, leap: !/^\d+$/.test(month) }
  } catch {
    return null
  }
}

/** True when the BCP-47 language tag targets Simplified or Traditional Chinese (`zh`, `zh-CN`, `zh-TW`, `zh-HK`, `zh-Hant`, ...). */
export function isChineseLanguage(language: string): boolean {
  const norm = language.trim().toLowerCase()
  return norm === 'zh' || norm.startsWith('zh-')
}

const HEAVENLY_STEMS = ['甲', '乙', '丙', '丁', '戊', '己', '庚', '辛', '壬', '癸'] as const
const EARTHLY_BRANCHES = ['子', '丑', '寅', '卯', '辰', '巳', '午', '未', '申', '酉', '戌', '亥'] as const

/** True on Chinese New Year's Eve (both 29-day and 30-day 腊月 years): today is month 12 (non-leap) and tomorrow is 正月初一. */
export function isSpringFestivalEve(date: Date): boolean {
  const today = lunarDate(date)
  if (!today || today.leap || today.month !== 12) return false
  const tomorrow = new Date(date.getFullYear(), date.getMonth(), date.getDate() + 1, 12, 0, 0)
  const nextLunar = lunarDate(tomorrow)
  return Boolean(nextLunar && !nextLunar.leap && nextLunar.month === 1 && nextLunar.day === 1)
}

/**
 * The Gregorian year corresponding to the Chinese lunar year of `date`
 * (e.g., 2027-02-05 腊月廿九 -> 2026; 2027-02-06 正月初一 -> 2027).
 */
export function lunarRelatedYear(date: Date, lunar = lunarDate(date)): number | null {
  if (!lunar) return null
  const gYear = date.getFullYear()
  const gMonth = date.getMonth() + 1
  return lunar.month >= 11 && gMonth <= 3 ? gYear - 1 : gYear
}

/** Traditional Sexagenary stem-branch name for a lunar year (e.g., 2026 -> 丙午, 2027 -> 丁未). */
export function lunarStemBranch(lunarYear: number): string {
  const offset = (((lunarYear - 4) % 60) + 60) % 60
  return `${HEAVENLY_STEMS[offset % 10]}${EARTHLY_BRANCHES[offset % 12]}`
}

/**
 * The holiday on this local date. English shows only New Year's Day; Chinese adds
 * the lunar festivals, which quietly drop out where the calendar is unavailable.
 */
export function holidayOn(date: Date, language: string): Holiday | null {
  if (date.getMonth() === 0 && date.getDate() === 1) return 'newYear'
  if (!isChineseLanguage(language)) return null
  const lunar = lunarDate(date)
  if (!lunar || lunar.leap) return null
  return LUNAR_FESTIVALS[`${lunar.month}-${lunar.day}`] ?? null
}

/**
 * The 21st-century constants of the usual solar-term formula, two per month
 * from January (小寒) to December (冬至):
 *   day = floor(Y × 0.2422 + C) − floor(L / 4)
 * where Y is the year's last two digits and L is Y, or Y − 1 for the January
 * and February terms (小寒, 大寒, 立春, 雨水). It gives the date in China
 * (UTC+8) and holds for 2000–2099 with the corrections below.
 */
const TERMS: [SolarTerm, number][] = [
  ['xiaohan', 5.4055], ['dahan', 20.12],
  ['lichun', 3.87], ['yushui', 18.73],
  ['jingzhe', 5.63], ['chunfen', 20.646],
  ['qingming', 4.81], ['guyu', 20.1],
  ['lixia', 5.52], ['xiaoman', 21.04],
  ['mangzhong', 5.678], ['xiazhi', 21.37],
  ['xiaoshu', 7.108], ['dashu', 22.83],
  ['liqiu', 7.5], ['chushu', 23.13],
  ['bailu', 7.646], ['qiufen', 23.042],
  ['hanlu', 8.318], ['shuangjiang', 23.438],
  ['lidong', 7.438], ['xiaoxue', 22.36],
  ['daxue', 7.18], ['dongzhi', 21.94],
]

/** Years where the formula is a day off, with the fix. */
const CORRECTIONS: Record<string, number> = {
  '2002:liqiu': 1,
  '2008:xiaoman': 1,
  '2016:xiaoshu': 1,
  '2019:xiaohan': -1,
  '2021:dongzhi': -1,
  '2026:yushui': -1,
  '2082:dahan': 1,
  '2084:chunfen': 1,
  '2089:shuangjiang': 1,
  '2089:lidong': 1,
}

/** Month (1–12) and day of a solar term, or null outside 2000–2099. */
export function solarTermDate(year: number, term: SolarTerm): { month: number; day: number } | null {
  if (year < 2000 || year > 2099) return null
  const index = TERMS.findIndex(([name]) => name === term)
  const [, c] = TERMS[index]
  const y = year % 100
  const l = index < 4 ? y - 1 : y
  const day = Math.floor(y * 0.2422 + c) - Math.floor(l / 4) + (CORRECTIONS[`${year}:${term}`] ?? 0)
  return { month: Math.floor(index / 2) + 1, day }
}

/** The solar term that falls on the given calendar date (`month` 1–12, `day` 1–31), if any. */
export function solarTermForYmd(year: number, month: number, day: number): SolarTerm | null {
  if (month < 1 || month > 12) return null
  for (const index of [(month - 1) * 2, (month - 1) * 2 + 1]) {
    const term = TERMS[index][0]
    const at = solarTermDate(year, term)
    if (at && at.month === month && at.day === day) return term
  }
  return null
}

/** The solar term that falls on this local date, if any. */
export function solarTermOn(date: Date): SolarTerm | null {
  return solarTermForYmd(date.getFullYear(), date.getMonth() + 1, date.getDate())
}

/** What a local date is, if anything: a holiday, or (for Chinese interfaces only) a solar term. */
export type DayOccasion = { kind: 'holiday'; holiday: Holiday } | { kind: 'solarTerm'; term: SolarTerm }

/**
 * The one rule behind the preset line and the AI line: the holiday for this language, else, only when the
 * language is Chinese, the solar term. A holiday wins.
 */
export function occasionOn(date: Date, language: string): DayOccasion | null {
  const holiday = holidayOn(date, language)
  if (holiday) return { kind: 'holiday', holiday }
  if (isChineseLanguage(language)) {
    const term = solarTermOn(date)
    if (term) return { kind: 'solarTerm', term }
  }
  return null
}
