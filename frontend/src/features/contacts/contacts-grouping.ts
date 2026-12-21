import type { CollectedContact, Contact, ContactInteractionStats, WeekStartsOn } from '@/generated/accounts'
import { dateGroupBoundaries, emailDateGroup, type DateGroup } from '@/features/mail/date-groups'

export type ContactSortMode = 'name' | 'recent' | 'frequency' | 'organization'

export type ContactActivity = {
  sentCount: number
  receivedCount: number
  totalCount: number
  lastInteractionAt: string
}

const PUBLIC_EMAIL_DOMAINS = new Set([
  'gmail.com', 'googlemail.com', 'outlook.com', 'hotmail.com', 'hotmail.co.uk', 'hotmail.fr',
  'live.com', 'live.cn', 'msn.com', 'icloud.com', 'me.com', 'mac.com',
  'yahoo.com', 'yahoo.co.jp', 'yahoo.co.uk', 'ymail.com',
  'qq.com', 'vip.qq.com', 'foxmail.com', '163.com', 'vip.163.com', '126.com', 'yeah.net', '188.com',
  'sina.com', 'sina.cn', 'sohu.com', '139.com', '189.cn', 'wo.cn', 'aliyun.com',
  'proton.me', 'protonmail.com', 'pm.me', 'tutanota.com', 'tuta.com',
  'fastmail.com', 'fastmail.fm', 'zoho.com', 'zohomail.com',
  'gmx.com', 'gmx.net', 'gmx.de', 'web.de', 'yandex.com', 'yandex.ru', 'mail.ru',
  'aol.com', 'naver.com', 'daum.net', 'hanmail.net', 'hey.com', 'duck.com',
  'example.com', 'example.org', 'example.net',
])

// Standard GB2312 / pinyin first-letter boundary characters for `Intl.Collator('zh-CN-u-co-pinyin')`.
// Letters I, U, V have no Mandarin pinyin initials.
const PINYIN_BOUNDARIES: readonly [string, string][] = [
  ['A', '阿'], ['B', '八'], ['C', '嚓'], ['D', '哒'], ['E', '妸'], ['F', '发'],
  ['G', '旮'], ['H', '铪'], ['J', '讥'], ['K', '咔'], ['L', '垃'], ['M', '妈'],
  ['N', '拿'], ['O', '噢'], ['P', '趴'], ['Q', '七'], ['R', '然'], ['S', '仨'],
  ['T', '他'], ['W', '哇'], ['X', '夕'], ['Y', '丫'], ['Z', '匝'],
]

let cachedPinyinCollator: Intl.Collator | null | undefined

function getPinyinCollator(): Intl.Collator | null {
  if (cachedPinyinCollator !== undefined) return cachedPinyinCollator
  try {
    cachedPinyinCollator = new Intl.Collator('zh-CN-u-co-pinyin')
  } catch {
    cachedPinyinCollator = null
  }
  return cachedPinyinCollator
}

export function primaryAddressOf(contact: Contact): string {
  return (contact.emails.find((e) => e.isPrimary) ?? contact.emails[0])?.address ?? ''
}

export function isPublicEmailDomain(domain: string): boolean {
  return PUBLIC_EMAIL_DOMAINS.has(domain.trim().toLowerCase())
}

export function corporateDomainOf(address: string): string | null {
  const at = address.lastIndexOf('@')
  if (at < 0) return null
  const domain = address.slice(at + 1).trim().toLowerCase()
  if (!domain || !domain.includes('.') || isPublicEmailDomain(domain)) return null
  return domain
}

/**
 * Maps a display name (English or Chinese) to an A–Z or `#` index bucket
 * using standard `Intl.Collator('zh-CN-u-co-pinyin')` with zero external dictionaries.
 */
export function nameInitialBucket(rawName: string): string {
  const trimmed = rawName.trim()
  if (!trimmed) return '#'
  const first = Array.from(trimmed)[0] ?? ''
  if (/^[A-Za-z]$/.test(first)) return first.toUpperCase()
  const code = first.codePointAt(0) ?? 0
  if (code >= 0x4e00 && code <= 0x9fff) {
    const collator = getPinyinCollator()
    if (collator) {
      let bucket = '#'
      for (const [letter, boundary] of PINYIN_BOUNDARIES) {
        if (collator.compare(first, boundary) >= 0) bucket = letter
        else break
      }
      return bucket
    }
  }
  return '#'
}

export function compareContactNames(a: string, b: string): number {
  const collator = getPinyinCollator()
  if (collator) return collator.compare(a, b)
  return a.localeCompare(b)
}

export function buildActivityByContact(
  contacts: readonly Contact[],
  stats: readonly ContactInteractionStats[],
): Map<string, ContactActivity> {
  const byAddress = new Map<string, ContactInteractionStats>()
  for (const row of stats) {
    byAddress.set(row.address.trim().toLowerCase(), row)
  }
  const map = new Map<string, ContactActivity>()
  for (const contact of contacts) {
    let sentCount = 0
    let receivedCount = 0
    let lastInteractionAt = ''
    for (const email of contact.emails) {
      const stat = byAddress.get(email.address.trim().toLowerCase())
      if (!stat) continue
      sentCount += stat.sentCount
      receivedCount += stat.receivedCount
      if (stat.lastInteractionAt > lastInteractionAt) lastInteractionAt = stat.lastInteractionAt
    }
    map.set(contact.id, {
      sentCount,
      receivedCount,
      totalCount: sentCount + receivedCount,
      lastInteractionAt,
    })
  }
  return map
}

export function organizationLabelOf(contact: Contact): string | null {
  const company = contact.company.trim()
  if (company) return company
  for (const email of contact.emails) {
    const domain = corporateDomainOf(email.address)
    if (domain) return `@${domain}`
  }
  return null
}

export type ContactVirtualRow =
  | { kind: 'heading'; key: string; label: string; starredHeading?: boolean; dateGroup?: DateGroup }
  | { kind: 'contact'; key: string; contact: Contact; activity: ContactActivity | null }
  | { kind: 'collected'; key: string; item: CollectedContact }

export function buildSavedContactRows(options: {
  contacts: readonly Contact[]
  sort: ContactSortMode
  activityById: ReadonlyMap<string, ContactActivity>
  now: Date
  weekStartsOn: WeekStartsOn
  labels: {
    starred: string
    noOrganization: string
    other: string
    dateGroup: (group: DateGroup) => string
  }
}): ContactVirtualRow[] {
  const { contacts, sort, activityById, now, weekStartsOn, labels } = options
  if (contacts.length === 0) return []

  if (sort === 'frequency') {
    const sorted = [...contacts].sort((a, b) => {
      const aa = activityById.get(a.id)
      const ab = activityById.get(b.id)
      const scoreA = (aa?.sentCount ?? 0) * 3 + (aa?.receivedCount ?? 0)
      const scoreB = (ab?.sentCount ?? 0) * 3 + (ab?.receivedCount ?? 0)
      if (scoreB !== scoreA) return scoreB - scoreA
      return compareContactNames(a.displayName, b.displayName)
    })
    return sorted.map((contact) => ({
      kind: 'contact',
      key: `c:${contact.id}`,
      contact,
      activity: activityById.get(contact.id) ?? null,
    }))
  }

  if (sort === 'recent') {
    const bounds = dateGroupBoundaries(now, weekStartsOn)
    const sorted = [...contacts].sort((a, b) => {
      const ta = activityById.get(a.id)?.lastInteractionAt ?? ''
      const tb = activityById.get(b.id)?.lastInteractionAt ?? ''
      if (tb !== ta) return tb.localeCompare(ta)
      return compareContactNames(a.displayName, b.displayName)
    })
    const rows: ContactVirtualRow[] = []
    let currentKey: string | null = null
    for (const contact of sorted) {
      const activity = activityById.get(contact.id) ?? null
      const ts = activity?.lastInteractionAt
      const group = ts ? emailDateGroup(ts, bounds) : null
      const headingKey = group ? `date:${group}` : 'date:none'
      const headingLabel = group ? labels.dateGroup(group) : labels.other
      if (headingKey !== currentKey) {
        currentKey = headingKey
        rows.push({ kind: 'heading', key: headingKey, label: headingLabel, dateGroup: group ?? undefined })
      }
      rows.push({ kind: 'contact', key: `c:${contact.id}`, contact, activity })
    }
    return rows
  }

  if (sort === 'organization') {
    const buckets = new Map<string, { label: string; ungrouped: boolean; items: Contact[] }>()
    for (const contact of contacts) {
      const org = organizationLabelOf(contact)
      const key = org ? org.toLowerCase() : '__none__'
      const bucket = buckets.get(key) ?? {
        label: org ?? labels.noOrganization,
        ungrouped: org === null,
        items: [],
      }
      bucket.items.push(contact)
      buckets.set(key, bucket)
    }
    const ordered = [...buckets.entries()].sort(([, a], [, b]) => {
      if (a.ungrouped !== b.ungrouped) return a.ungrouped ? 1 : -1
      return compareContactNames(a.label, b.label)
    })
    const rows: ContactVirtualRow[] = []
    for (const [key, bucket] of ordered) {
      rows.push({ kind: 'heading', key: `org:${key}`, label: `${bucket.label} · ${bucket.items.length}` })
      const sorted = [...bucket.items].sort((a, b) => compareContactNames(a.displayName, b.displayName))
      for (const contact of sorted) {
        rows.push({
          kind: 'contact',
          key: `c:${contact.id}`,
          contact,
          activity: activityById.get(contact.id) ?? null,
        })
      }
    }
    return rows
  }

  // Default: `name` — starred first (when mixed), then A–Z / `#` pinyin buckets.
  const rows: ContactVirtualRow[] = []
  const starred = contacts.filter((c) => c.isStarred).sort((a, b) => compareContactNames(a.displayName, b.displayName))
  const regular = contacts.filter((c) => !c.isStarred).sort((a, b) => compareContactNames(a.displayName, b.displayName))

  if (starred.length > 0 && regular.length > 0) {
    rows.push({ kind: 'heading', key: 'alpha:starred', label: labels.starred, starredHeading: true })
    for (const contact of starred) {
      rows.push({ kind: 'contact', key: `c:${contact.id}`, contact, activity: activityById.get(contact.id) ?? null })
    }
  }

  const targetList = starred.length > 0 && regular.length > 0 ? regular : [...contacts].sort((a, b) => compareContactNames(a.displayName, b.displayName))
  const byBucket = new Map<string, Contact[]>()
  for (const contact of targetList) {
    const bucket = nameInitialBucket(contact.displayName)
    const list = byBucket.get(bucket)
    if (list) list.push(contact)
    else byBucket.set(bucket, [contact])
  }
  const bucketKeys = [...byBucket.keys()].sort((a, b) => {
    if (a === '#') return 1
    if (b === '#') return -1
    return a.localeCompare(b)
  })
  for (const bucket of bucketKeys) {
    rows.push({ kind: 'heading', key: `alpha:${bucket}`, label: bucket })
    for (const contact of byBucket.get(bucket) ?? []) {
      rows.push({ kind: 'contact', key: `c:${contact.id}`, contact, activity: activityById.get(contact.id) ?? null })
    }
  }
  return rows
}

/**
 * Local duplicate candidate detection for a saved contact:
 * - exact normalized display name match (ignoring whitespace & case), OR
 * - same non-public corporate domain + matching email local-part stem.
 */
export function findDuplicateCandidates(contact: Contact, allContacts: readonly Contact[]): Contact[] {
  const normName = normalizeLooseName(contact.displayName)
  const myDomainsAndStems = new Set<string>()
  for (const email of contact.emails) {
    const domain = corporateDomainOf(email.address)
    const local = email.address.split('@')[0]?.replace(/[._+-]/g, '').toLowerCase() ?? ''
    if (domain && local.length >= 3) {
      myDomainsAndStems.add(`${domain}:${local}`)
    }
  }

  const matches: Contact[] = []
  for (const other of allContacts) {
    if (other.id === contact.id || other.bookId !== contact.bookId) continue
    const otherName = normalizeLooseName(other.displayName)
    if (normName.length >= 2 && normName === otherName) {
      matches.push(other)
      continue
    }
    const sameCorpStem = other.emails.some((e) => {
      const domain = corporateDomainOf(e.address)
      const local = e.address.split('@')[0]?.replace(/[._+-]/g, '').toLowerCase() ?? ''
      return Boolean(domain && local.length >= 3 && myDomainsAndStems.has(`${domain}:${local}`))
    })
    if (sameCorpStem) {
      matches.push(other)
    }
  }
  return matches
}

function normalizeLooseName(name: string): string {
  return name.trim().replace(/\s+/g, ' ').toLowerCase()
}
