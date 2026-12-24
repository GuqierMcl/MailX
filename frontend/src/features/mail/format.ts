import { i18n, t } from '@/i18n'
import type { EmailListQuery, EmailRecipients, MailAddress } from '@/generated/accounts'

export function emailQuery(query: Partial<EmailListQuery>): EmailListQuery {
  return {
    accountIds: null,
    folderId: null,
    folderRole: null,
    excludeFolderRoles: [],
    archive: null,
    text: null,
    unread: null,
    keepIds: [],
    starred: null,
    hasAttachment: null,
    fromAddress: null,
    groupSenders: false,
    groupConversations: false,
    category: null,
    focusedInbox: false,
    receivedAfter: null,
    receivedBefore: null,
    limit: null,
    cursor: null,
    ...query,
  }
}

export function displayName(address: MailAddress) {
  return address.name?.trim() || address.address
}

/** Returns `replyTo` only when it contains a non-empty address distinct from `from`. */
export function distinctReplyTo(from: MailAddress, replyTo: MailAddress[]): MailAddress[] {
  const fromKey = from.address.trim().toLowerCase()
  const nonEmpty = replyTo.filter((entry) => entry.address.trim() !== '')
  if (nonEmpty.length === 0) return []
  const hasDistinct = nonEmpty.some((entry) => entry.address.trim().toLowerCase() !== fromKey)
  return hasDistinct ? nonEmpty : []
}

/** The sent-row line: "致：first", plus "等 N 人" once more than one recipient was addressed. */
export function recipientsLabel(to: EmailRecipients) {
  const first = to.addresses[0]
  if (!first) return t('mail:noRecipients')
  const name = displayName(first)
  return to.total > 1 ? t('mail:toRecipientsMany', { name, count: to.total }) : t('mail:toRecipient', { name })
}

export function initials(address: MailAddress) {
  return Array.from(displayName(address))[0]?.toUpperCase() ?? '?'
}

/** FNV-1a over the lowercase address, mapped onto the color wheel. */
export function avatarHue(address: string) {
  let hash = 0x811c9dc5
  for (const char of address.trim().toLowerCase()) {
    hash = Math.imul(hash ^ char.codePointAt(0)!, 0x01000193)
  }
  return (hash >>> 0) % 360
}

/** Site icons are tiny and often transparent: show them whole on white, not cropped like a photo. */
export function avatarImageClass(kind: 'photo' | 'icon') {
  return kind === 'icon' ? 'bg-white object-contain p-1.5' : undefined
}

const sameDay = (a: Date, b: Date) =>
  a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate()

const activeLocale = () => i18n.resolvedLanguage ?? i18n.language ?? 'zh-CN'

/**
 * Relative label for very recent messages (< 1 hour old, allowing up to 2 minutes
 * of forward clock skew from a sender's server). Older timestamps return `null`
 * so callers fall back to their normal clock/date format.
 */
export function formatRecentRelativeTime(date: Date, now: Date): string | null {
  const elapsed = now.getTime() - date.getTime()
  if (elapsed >= -120_000 && elapsed < 60_000) return t('mail:justNow')
  if (elapsed >= 60_000 && elapsed < 3_600_000) {
    return t('mail:minutesAgo', { count: Math.floor(elapsed / 60_000) })
  }
  return null
}

/** List timestamps: "刚刚" / "N 分钟前" within an hour, time today, "昨天", weekday this week, otherwise a date. */
export function formatListTime(value: string, now = new Date()) {
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return ''
  const recent = formatRecentRelativeTime(date, now)
  if (recent) return recent
  const locale = activeLocale()
  if (sameDay(date, now)) return date.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit', hourCycle: 'h23' })
  const yesterday = new Date(now)
  yesterday.setDate(now.getDate() - 1)
  if (sameDay(date, yesterday)) return t('mail:yesterday')
  const days = (now.getTime() - date.getTime()) / 86_400_000
  if (days >= 0 && days < 7) return date.toLocaleDateString(locale, { weekday: 'short' })
  if (date.getFullYear() === now.getFullYear()) return date.toLocaleDateString(locale, { month: 'numeric', day: 'numeric' })
  return date.toLocaleDateString(locale, { year: 'numeric', month: 'numeric', day: 'numeric' })
}

export function formatFullTime(value: string) {
  return new Date(value).toLocaleString(activeLocale(), {
    year: 'numeric',
    month: 'long',
    day: 'numeric',
    weekday: 'short',
    hour: '2-digit',
    minute: '2-digit',
  })
}

/** Compact label for a future scheduled send time ("今天 18:00", "明天 09:00", "12月10日 09:00"). */
export function formatScheduledTime(value: string | Date, now = new Date()) {
  const date = typeof value === 'string' ? new Date(value) : value
  if (Number.isNaN(date.getTime())) return ''
  const locale = activeLocale()
  const time = date.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit', hourCycle: 'h23' })
  if (sameDay(date, now)) return t('composer:schedule.todayAt', { time })
  const tomorrow = new Date(now)
  tomorrow.setDate(now.getDate() + 1)
  if (sameDay(date, tomorrow)) return t('composer:schedule.tomorrowAt', { time })
  const day = date.getFullYear() === now.getFullYear()
    ? date.toLocaleDateString(locale, { month: 'short', day: 'numeric' })
    : date.toLocaleDateString(locale, { year: 'numeric', month: 'short', day: 'numeric' })
  return `${day} ${time}`
}

export function formatSize(bytes: number) {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`
}

/** The subject without reply and forward prefixes ("Re:", "回复：", "Fwd:" ...), so a thread has one title. */
export function threadSubject(subject: string) {
  let rest = subject.trim()
  for (;;) {
    const next = rest.replace(/^(re|fwd|fw|回复|答复|转发)\s*[:：]\s*/i, '')
    if (next === rest) return rest
    rest = next.trim()
  }
}

/** Normalized thread base subject matching core's `normalize_subject` (prefixes stripped, trimmed, lowercased). */
export function normalizeThreadSubject(subject: string) {
  return threadSubject(subject).toLowerCase()
}
