import type { MailCategory, MailCategoryDef, MailTag, WeekStartsOn } from '@/generated/accounts'
import { t } from '@/i18n'
import { categoryDisplayName } from './category-utils'
import { dateGroupBoundaries, localMidnight } from './date-groups'

type RelativeKind = 'today' | 'yesterday' | 'thisWeek' | 'lastWeek' | 'earlier'
  | 'thisMonth' | 'lastMonth' | 'thisYear' | 'lastYear'

export type DateSearchFilter =
  | { kind: RelativeKind }
  | { kind: 'lastDays'; days: number }
  | { kind: 'day'; day: string }
  | { kind: 'month'; month: string }
  | { kind: 'year'; year: string }
  | { kind: 'range'; startDay: string; endDay: string }
  | { kind: 'after'; startDay: string }
  | { kind: 'before'; endDay: string }

export type SearchScopeMode = 'current' | 'all'

export type MailSearchQuery = {
  text: string
  date: DateSearchFilter | null
  category?: MailCategory | null
  tagIds?: string[]
  scope?: SearchScopeMode
  from?: string
  to?: string
  subject?: string
  body?: string
  attachment?: string
  hasAttachment?: boolean
  unread?: boolean
  starred?: boolean
}

const SEARCH_SCOPE_KEY = 'mailx.search.scope'

export function readSavedSearchScope(): SearchScopeMode {
  try {
    return globalThis.localStorage?.getItem(SEARCH_SCOPE_KEY) === 'all' ? 'all' : 'current'
  } catch {
    return 'current'
  }
}

export function writeSavedSearchScope(mode: SearchScopeMode): void {
  try {
    if (mode === 'all') globalThis.localStorage?.setItem(SEARCH_SCOPE_KEY, 'all')
    else globalThis.localStorage?.removeItem(SEARCH_SCOPE_KEY)
  } catch {
    // Ignore storage failures in restricted contexts.
  }
}

function pad(value: number) {
  return String(value).padStart(2, '0')
}

export function localDayKey(date: Date) {
  return [String(date.getFullYear()).padStart(4, '0'), pad(date.getMonth() + 1), pad(date.getDate())].join('-')
}

// Use local calendar dates throughout. Parsing an ISO day with new Date(string) would use UTC.
export function localDateFromKey(key: string) {
  const [year, month = 1, day = 1] = key.split('-').map(Number)
  return localMidnight(year, month - 1, day)
}

function offsetDate(date: Date, days: number, months = 0, years = 0) {
  return localMidnight(date.getFullYear() + years, date.getMonth() + months, date.getDate() + days)
}

const FIRST_UTC = '0000-01-01T00:00:00.000Z'

function utcBound(value: number | Date | null) {
  if (value === null) return null
  const date = new Date(value)
  // Local midnight can lie outside the four-digit UTC years supported by the query.
  if (date.getUTCFullYear() < 0) return FIRST_UTC
  if (date.getUTCFullYear() > 9999) return null
  return date.toISOString()
}

function bounds(after: number | Date | null, before: number | Date | null) {
  const receivedAfter = utcBound(after)
  // A lower bound beyond the last representable instant must match no messages.
  if (after !== null && receivedAfter === null) return { receivedAfter: null, receivedBefore: FIRST_UTC }
  return { receivedAfter, receivedBefore: utcBound(before) }
}

export function resolveDateSearch(filter: DateSearchFilter | null, now: Date, weekStartsOn: WeekStartsOn) {
  if (!filter) return bounds(null, null)
  const b = dateGroupBoundaries(now, weekStartsOn)
  switch (filter.kind) {
    case 'today': return bounds(b.today, b.tomorrow)
    case 'yesterday': return bounds(b.yesterday, b.today)
    case 'earlier': return bounds(null, b.lastWeek)
    case 'lastWeek': return bounds(b.lastWeek, b.thisWeek)
    case 'thisWeek': return bounds(b.thisWeek, offsetDate(new Date(b.thisWeek), 7))
    case 'lastDays': return bounds(offsetDate(new Date(b.today), 1 - filter.days), b.tomorrow)
    case 'thisMonth':
    case 'lastMonth':
    case 'month': {
      const start = filter.kind === 'month' ? localDateFromKey(filter.month)
        : localMidnight(b.year, now.getMonth() - Number(filter.kind === 'lastMonth'), 1)
      return bounds(start, offsetDate(start, 0, 1))
    }
    case 'thisYear':
    case 'lastYear':
    case 'year': {
      const start = filter.kind === 'year' ? localDateFromKey(filter.year)
        : localMidnight(b.year - Number(filter.kind === 'lastYear'), 0, 1)
      return bounds(start, offsetDate(start, 0, 0, 1))
    }
    case 'day': {
      const start = localDateFromKey(filter.day)
      return bounds(start, offsetDate(start, 1))
    }
    case 'after': return bounds(localDateFromKey(filter.startDay), null)
    case 'before': return bounds(null, localDateFromKey(filter.endDay))
    case 'range': return bounds(localDateFromKey(filter.startDay), offsetDate(localDateFromKey(filter.endDay), 1))
  }
}

const relativeLabels = {
  today: 'mail:dateGroupToday', yesterday: 'mail:dateGroupYesterday',
  thisWeek: 'mail:dateGroupThisWeek', lastWeek: 'mail:dateGroupLastWeek', earlier: 'mail:dateGroupEarlier',
  thisMonth: 'mail:dateSearchThisMonth', lastMonth: 'mail:dateSearchLastMonth',
  thisYear: 'mail:dateSearchThisYear', lastYear: 'mail:dateSearchLastYear',
} as const

export function dateSearchLabel(filter: DateSearchFilter, locale: string) {
  const options = { lng: locale }
  const format = (key: string, parts: Intl.DateTimeFormatOptions) =>
    key.startsWith('0000') ? key : localDateFromKey(key).toLocaleDateString(locale, parts)
  const day = (key: string) => format(key, { year: 'numeric', month: 'short', day: 'numeric' })
  switch (filter.kind) {
    case 'lastDays': return t('mail:dateSearchLastDays', { ...options, days: filter.days })
    case 'day': return day(filter.day)
    case 'month': return format(filter.month, { year: 'numeric', month: 'long' })
    case 'year': return format(filter.year, { year: 'numeric' })
    case 'after': return t('mail:dateSearchAfter', { ...options, date: day(filter.startDay) })
    case 'before': return t('mail:dateSearchBefore', { ...options, date: day(filter.endDay) })
    case 'range': return t('mail:dateSearchRange', { ...options, from: day(filter.startDay), to: day(filter.endDay) })
    default: return t(relativeLabels[filter.kind], options)
  }
}

const relativeWords: Record<string, RelativeKind> = {
  今天: 'today', today: 'today', 昨天: 'yesterday', yesterday: 'yesterday',
  本周: 'thisWeek', 'this week': 'thisWeek', 上周: 'lastWeek', 'last week': 'lastWeek',
  更早: 'earlier', earlier: 'earlier', 本月: 'thisMonth', 'this month': 'thisMonth',
  上月: 'lastMonth', 'last month': 'lastMonth', 今年: 'thisYear', 'this year': 'thisYear',
  去年: 'lastYear', 'last year': 'lastYear',
}

const dayPattern = '(?:\\d{4}-\\d{2}-\\d{2}|(?:\\d{4}年)?\\d{1,2}月\\d{1,2}日)'
const monthPattern = '(?:\\d{4}-\\d{2}|(?:\\d{4}年)?\\d{1,2}月)'
const relativePattern = Object.keys(relativeWords).join('|').replaceAll(' ', '\\s+')
// Longest expressions first so operands of a range or comparison are consumed together.
const expression = [
  '(' + dayPattern + ')\\s*(?:\\.\\.|到|至|\\bto\\b)\\s*(' + dayPattern + ')',
  '(after|before)\\s+(' + dayPattern + ')',
  '(' + dayPattern + ')\\s*(之后|以后|之前|以前)',
  '(?:最近|近)\\s*(\\d+)\\s*天|last\\s+(\\d+)\\s+days?',
  '(' + relativePattern + ')', '(' + dayPattern + ')', '(' + monthPattern + ')', '(\\d{4})年?',
].join('|')
const dateExpression = new RegExp('(?:^|\\s)(?:' + expression + ')(?=\\s|$)', 'gi')

function chineseDateKey(year: string | undefined, month: string, day: string | undefined, now: Date) {
  const monthNumber = Number(month)
  const currentMonth = now.getMonth() + 1
  const laterThisYear = monthNumber > currentMonth
    || (monthNumber === currentMonth && day !== undefined && Number(day) > now.getDate())
  const inferredYear = now.getFullYear() - (laterThisYear ? 1 : 0)
  const parts = [year ?? String(inferredYear).padStart(4, '0'), pad(monthNumber)]
  if (day !== undefined) parts.push(pad(Number(day)))
  return parts.join('-')
}

function parseDay(input: string, now: Date) {
  const chinese = input.match(/^(?:(\d{4})年)?(\d{1,2})月(\d{1,2})日$/)
  const day = chinese ? chineseDateKey(chinese[1], chinese[2], chinese[3], now) : input
  return localDayKey(localDateFromKey(day)) === day ? day : null
}

function matchedFilter(match: RegExpMatchArray, now: Date): DateSearchFilter | null {
  const [, from, to, prefix, prefixDay, suffixDay, suffix, countZh, countEn, relative, singleDay, month, year] = match
  if (from) {
    const startDay = parseDay(from, now)
    const endDay = parseDay(to, now)
    return startDay && endDay && startDay <= endDay ? { kind: 'range', startDay, endDay } : null
  }
  if (prefixDay || suffixDay) {
    const day = parseDay(prefixDay || suffixDay, now)
    if (!day) return null
    return prefix?.toLowerCase() === 'before' || suffix === '之前' || suffix === '以前'
      ? { kind: 'before', endDay: day } : { kind: 'after', startDay: day }
  }
  if (countZh || countEn) {
    const days = Number(countZh || countEn)
    // Reject counts that would require an unrepresentable RFC 3339 year.
    return days > 0 && offsetDate(now, 1 - days).getFullYear() >= 0 ? { kind: 'lastDays', days } : null
  }
  if (relative) return { kind: relativeWords[relative.toLowerCase().replace(/\s+/g, ' ')] }
  if (singleDay) {
    const day = parseDay(singleDay, now)
    return day ? { kind: 'day', day } : null
  }
  if (month) {
    const chinese = month.match(/^(?:(\d{4})年)?(\d{1,2})月$/)
    const key = chinese ? chineseDateKey(chinese[1], chinese[2], undefined, now) : month
    return localDayKey(localDateFromKey(key)).slice(0, 7) === key ? { kind: 'month', month: key } : null
  }
  return { kind: 'year', year }
}

/** Extract one whole date expression, leaving the other words available for text search. */
export function parseDateSearch(input: string, now: Date): { text: string; date: DateSearchFilter } | null {
  let match: RegExpExecArray | undefined
  for (const candidate of input.matchAll(dateExpression)) {
    const word = candidate[0].trim()
    if (/^\d{4}$/.test(word) && (Number(word) < 1970 || Number(word) > now.getFullYear() + 1)) continue
    if (match) return null
    match = candidate
  }
  if (!match) return null
  const date = matchedFilter(match, now)
  if (!date) return null
  const before = input.slice(0, match.index).trim()
  const after = input.slice(match.index + match[0].length).trim()
  return { text: [before, after].filter(Boolean).join(' '), date }
}

const categoryExpression = /(?:^|\s)(?:category:|分类[:：])([^\s]+)/gi

/** Extract one `category:<name>` / `分类:<name>` token matching any defined category. */
export function parseCategorySearch(
  input: string,
  categories: readonly MailCategoryDef[],
): { text: string; category: MailCategory } | null {
  const candidates = Array.from(input.matchAll(categoryExpression))
  if (candidates.length !== 1) return null
  const match = candidates[0]
  const rawToken = match[1]?.trim().toLowerCase()
  if (!rawToken) return null

  const builtinAliases: Record<string, MailCategory> = {
    personal: 'personal',
    个人: 'personal',
    notifications: 'notifications',
    notification: 'notifications',
    通知: 'notifications',
    newsletters: 'newsletters',
    newsletter: 'newsletters',
    订阅: 'newsletters',
    订阅邮件: 'newsletters',
  }

  let resolved: MailCategory | null = builtinAliases[rawToken] ?? null
  if (!resolved) {
    for (const cat of categories) {
      if (
        cat.id.toLowerCase() === rawToken
        || cat.name.trim().toLowerCase() === rawToken
        || categoryDisplayName(cat).trim().toLowerCase() === rawToken
      ) {
        resolved = cat.id
        break
      }
    }
  }
  if (!resolved) return null
  const before = input.slice(0, match.index).trim()
  const after = input.slice((match.index ?? 0) + match[0].length).trim()
  return { text: [before, after].filter(Boolean).join(' '), category: resolved }
}

const tagExpression = /(?:^|\s)(?:tag:|标签[:：])(?:"([^"]+)"|'([^']+)'|([^\s]+))/gi

/**
 * Extract one or more `tag:<name>` / `标签:<name>` tokens matching defined tags
 * (supports quoted names with spaces), returning deduplicated `tagIds` and the
 * remaining free-text search query.
 */
export function parseTagSearch(
  input: string,
  tags: readonly MailTag[],
): { text: string; tagIds: string[] } | null {
  if (tags.length === 0) return null
  const matches = Array.from(input.matchAll(tagExpression))
  if (matches.length === 0) return null
  const matchedIds: string[] = []
  const ranges: Array<[number, number]> = []
  for (const match of matches) {
    const rawToken = (match[1] ?? match[2] ?? match[3] ?? '').trim().toLowerCase()
    if (!rawToken) continue
    const found = tags.find(
      (tag) => tag.name.trim().toLowerCase() === rawToken || tag.id.toLowerCase() === rawToken,
    )
    if (!found) continue
    if (!matchedIds.includes(found.id)) matchedIds.push(found.id)
    const start = match.index ?? 0
    ranges.push([start, start + match[0].length])
  }
  if (matchedIds.length === 0) return null
  let remaining = ''
  let cursor = 0
  for (const [start, end] of ranges) {
    if (start > cursor) remaining += `${input.slice(cursor, start)} `
    cursor = end
  }
  if (cursor < input.length) remaining += input.slice(cursor)
  return { text: remaining.replace(/\s+/g, ' ').trim(), tagIds: matchedIds }
}
