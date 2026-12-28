import type { EmailListQuery } from '@/generated/accounts'
import { t } from '@/i18n'
import type { MailSearchQuery } from './date-search'

export type AdvancedTextField = 'from' | 'to' | 'subject' | 'body' | 'attachment'
export type AdvancedFocusField = AdvancedTextField | 'text'

export function normalizeMailSearch(query: MailSearchQuery): MailSearchQuery {
  const from = query.from?.trim() || undefined
  const to = query.to?.trim() || undefined
  const subject = query.subject?.trim() || undefined
  const body = query.body?.trim() || undefined
  const attachment = query.attachment?.trim() || undefined
  const tagIds = query.tagIds && query.tagIds.length > 0 ? [...query.tagIds] : undefined
  return {
    text: query.text.trim(),
    date: query.date,
    category: query.category ?? null,
    ...(tagIds ? { tagIds } : {}),
    ...(query.scope ? { scope: query.scope } : {}),
    ...(from ? { from } : {}),
    ...(to ? { to } : {}),
    ...(subject ? { subject } : {}),
    ...(body ? { body } : {}),
    ...(attachment ? { attachment } : {}),
    ...(query.hasAttachment ? { hasAttachment: true } : {}),
    ...(query.unread ? { unread: true } : {}),
    ...(query.starred ? { starred: true } : {}),
  }
}

export function hasActiveMailSearch(query: MailSearchQuery | null | undefined): boolean {
  if (!query) return false
  return Boolean(
    query.text.trim()
    || query.date
    || query.category
    || (query.tagIds && query.tagIds.length > 0)
    || query.from?.trim()
    || query.to?.trim()
    || query.subject?.trim()
    || query.body?.trim()
    || query.attachment?.trim()
    || query.hasAttachment
    || query.unread
    || query.starred,
  )
}

/**
 * Only general full-text (`text`) and explicit `body` searches inspect message
 * bodies; pure header/attachment/attribute searches do not need the
 * "N bodies indexed" coverage banner.
 */
export function mailSearchSearchesBody(query: MailSearchQuery | null | undefined): boolean {
  if (!query) return false
  return Boolean(query.text.trim() || query.body?.trim())
}

function sameTagIds(a?: readonly string[], b?: readonly string[]): boolean {
  const left = a ?? []
  const right = b ?? []
  return left.length === right.length && left.every((id, idx) => id === right[idx])
}

export function sameMailSearch(a: MailSearchQuery, b: MailSearchQuery): boolean {
  return (
    a.text.trim() === b.text.trim()
    && a.date === b.date
    && (a.category ?? null) === (b.category ?? null)
    && sameTagIds(a.tagIds, b.tagIds)
    && (a.from?.trim() ?? '') === (b.from?.trim() ?? '')
    && (a.to?.trim() ?? '') === (b.to?.trim() ?? '')
    && (a.subject?.trim() ?? '') === (b.subject?.trim() ?? '')
    && (a.body?.trim() ?? '') === (b.body?.trim() ?? '')
    && (a.attachment?.trim() ?? '') === (b.attachment?.trim() ?? '')
    && Boolean(a.hasAttachment) === Boolean(b.hasAttachment)
    && Boolean(a.unread) === Boolean(b.unread)
    && Boolean(a.starred) === Boolean(b.starred)
  )
}

function joinTerms(left?: string, right?: string): string | undefined {
  const combined = [left?.trim(), right?.trim()].filter(Boolean).join(' ')
  return combined || undefined
}

export function mergeMailSearchFields(
  base: MailSearchQuery,
  extra: Partial<MailSearchQuery>,
): MailSearchQuery {
  const mergedTagIds = [...(base.tagIds ?? [])]
  for (const tid of extra.tagIds ?? []) {
    if (!mergedTagIds.includes(tid)) mergedTagIds.push(tid)
  }
  return normalizeMailSearch({
    text: [base.text, extra.text].filter(Boolean).join(' '),
    date: extra.date !== undefined ? extra.date : base.date,
    category: extra.category !== undefined ? extra.category : (base.category ?? null),
    tagIds: mergedTagIds.length > 0 ? mergedTagIds : undefined,
    scope: extra.scope ?? base.scope,
    from: joinTerms(base.from, extra.from),
    to: joinTerms(base.to, extra.to),
    subject: joinTerms(base.subject, extra.subject),
    body: joinTerms(base.body, extra.body),
    attachment: joinTerms(base.attachment, extra.attachment),
    hasAttachment: Boolean(base.hasAttachment || extra.hasAttachment),
    unread: Boolean(base.unread || extra.unread),
    starred: Boolean(base.starred || extra.starred),
  })
}

export function buildFieldQueryParams(
  search: MailSearchQuery,
): Pick<EmailListQuery, 'fromQuery' | 'toQuery' | 'subjectQuery' | 'bodyQuery' | 'attachmentQuery'> {
  const fromQuery = search.from?.trim()
  const toQuery = search.to?.trim()
  const subjectQuery = search.subject?.trim()
  const bodyQuery = search.body?.trim()
  const attachmentQuery = search.attachment?.trim()
  return {
    ...(fromQuery ? { fromQuery } : {}),
    ...(toQuery ? { toQuery } : {}),
    ...(subjectQuery ? { subjectQuery } : {}),
    ...(bodyQuery ? { bodyQuery } : {}),
    ...(attachmentQuery ? { attachmentQuery } : {}),
  }
}

export function advancedFieldLabels(search: MailSearchQuery): string[] {
  const out: string[] = []
  if (search.from?.trim()) out.push(t('mail:searchTokenFrom', { value: search.from.trim() }))
  if (search.to?.trim()) out.push(t('mail:searchTokenTo', { value: search.to.trim() }))
  if (search.subject?.trim()) out.push(t('mail:searchTokenSubject', { value: search.subject.trim() }))
  if (search.body?.trim()) out.push(t('mail:searchTokenBody', { value: search.body.trim() }))
  if (search.attachment?.trim()) out.push(t('mail:searchTokenAttachment', { value: search.attachment.trim() }))
  if (search.hasAttachment) out.push(t('mail:searchTokenHasAttachment'))
  if (search.unread) out.push(t('mail:searchTokenUnread'))
  if (search.starred) out.push(t('mail:searchTokenStarred'))
  return out
}

const KEY_TO_TEXT_FIELD: Record<string, AdvancedTextField> = {
  from: 'from',
  发件人: 'from',
  发件: 'from',
  to: 'to',
  cc: 'to',
  收件人: 'to',
  收件: 'to',
  抄送: 'to',
  subject: 'subject',
  主题: 'subject',
  标题: 'subject',
  body: 'body',
  正文: 'body',
  内容: 'body',
  filename: 'attachment',
  attachment: 'attachment',
  file: 'attachment',
  附件: 'attachment',
  附件名: 'attachment',
}

const STANDALONE_FLAGS: Record<string, 'hasAttachment' | 'unread' | 'starred'> = {
  有附件: 'hasAttachment',
  含附件: 'hasAttachment',
  带附件: 'hasAttachment',
}

function isQuoteOpen(ch: string): string | null {
  if (ch === '"') return '"'
  if (ch === '“') return '”'
  return null
}

function quoteIfNeeded(value: string): string {
  return /\s/.test(value) ? `"${value}"` : value
}

export type ParsedSearchOperators = {
  matched: boolean
  text: string
  fields: Partial<Pick<MailSearchQuery, 'from' | 'to' | 'subject' | 'body' | 'attachment' | 'hasAttachment' | 'unread' | 'starred'>>
}

/**
 * Parses bilingual inline search operators (`from:`, `to:`, `cc:`, `subject:`,
 * `body:`, `filename:`/`attachment:`, `has:attachment`, `is:unread`, `is:starred`,
 * and their Chinese equivalents with `:` or `：`) while preserving remaining
 * free-text words (including quoted phrases) untouched.
 */
export function parseSearchOperators(input: string): ParsedSearchOperators {
  const len = input.length
  let i = 0
  let matched = false
  const remaining: string[] = []
  const textBuckets: Record<AdvancedTextField, string[]> = {
    from: [],
    to: [],
    subject: [],
    body: [],
    attachment: [],
  }
  let hasAttachment = false
  let unread = false
  let starred = false

  while (i < len) {
    while (i < len && /\s/.test(input[i])) i++
    if (i >= len) break
    const tokenStart = i

    // Preserve top-level quoted phrases verbatim as free text.
    const openQuote = isQuoteOpen(input[i])
    if (openQuote) {
      i++
      while (i < len && input[i] !== openQuote) i++
      if (i < len) i++
      remaining.push(input.slice(tokenStart, i))
      continue
    }

    // Scan until whitespace or operator colon.
    let colonPos = -1
    while (i < len && !/\s/.test(input[i])) {
      if (colonPos === -1 && (input[i] === ':' || input[i] === '：')) {
        colonPos = i
        break
      }
      i++
    }

    if (colonPos !== -1) {
      const rawKey = input.slice(tokenStart, colonPos).toLowerCase()
      const valStart = colonPos + 1
      let valEnd = valStart
      let rawValue = ''
      let quotedValue = false

      if (valStart < len) {
        const valCloseQuote = isQuoteOpen(input[valStart])
        if (valCloseQuote) {
          quotedValue = true
          let j = valStart + 1
          while (j < len && input[j] !== valCloseQuote) j++
          rawValue = input.slice(valStart + 1, j).trim()
          valEnd = j < len ? j + 1 : j
        } else {
          let j = valStart
          while (j < len && !/\s/.test(input[j])) j++
          rawValue = input.slice(valStart, j).trim()
          valEnd = j
        }
      }

      i = valEnd

      const textField = KEY_TO_TEXT_FIELD[rawKey]
      if (textField && rawValue) {
        // Special case: `附件:有` / `attachment:yes` -> hasAttachment flag.
        if (textField === 'attachment' && !quotedValue && /^(?:有|是|yes|true)$/i.test(rawValue)) {
          hasAttachment = true
          matched = true
          continue
        }
        textBuckets[textField].push(quoteIfNeeded(rawValue))
        matched = true
        continue
      }

      if ((rawKey === 'has' || rawKey === '含' || rawKey === '包含') && /^(?:attachment|attachments|file|files|附件)$/i.test(rawValue)) {
        hasAttachment = true
        matched = true
        continue
      }

      if (rawKey === 'is' || rawKey === '状态') {
        const lowerVal = rawValue.toLowerCase()
        if (lowerVal === 'unread' || lowerVal === '未读') {
          unread = true
          matched = true
          continue
        }
        if (lowerVal === 'starred' || lowerVal === 'flagged' || lowerVal === '星标' || lowerVal === '已加星标') {
          starred = true
          matched = true
          continue
        }
        if (lowerVal === 'attachment' || lowerVal === '有附件') {
          hasAttachment = true
          matched = true
          continue
        }
      }

      // Unrecognized operator (e.g. `category:`, `tag:`, URLs, times): keep verbatim.
      remaining.push(input.slice(tokenStart, valEnd))
      continue
    }

    const rawWord = input.slice(tokenStart, i)
    const standalone = STANDALONE_FLAGS[rawWord]
    if (standalone === 'hasAttachment') {
      hasAttachment = true
      matched = true
      continue
    }
    remaining.push(rawWord)
  }

  const fields: ParsedSearchOperators['fields'] = {}
  for (const key of ['from', 'to', 'subject', 'body', 'attachment'] as const) {
    if (textBuckets[key].length > 0) {
      fields[key] = textBuckets[key].join(' ')
    }
  }
  if (hasAttachment) fields.hasAttachment = true
  if (unread) fields.unread = true
  if (starred) fields.starred = true

  return {
    matched,
    text: remaining.join(' ').trim(),
    fields,
  }
}

const TRAILING_PEOPLE_RE = /^(.*?(?:^|\s))(from|发件人|发件|to|cc|收件人|收件|抄送)[:：]([^\s"“”]*)$/i

/**
 * Detects an in-progress `from:` / `to:` / `cc:` (or Chinese equivalent) token
 * at the end of the search box so the command palette can offer live contact
 * autocomplete suggestions.
 */
export function detectTrailingPeopleOperator(
  input: string,
): { field: 'from' | 'to'; query: string; prefixText: string } | null {
  const match = input.match(TRAILING_PEOPLE_RE)
  if (!match) return null
  const prefixText = (match[1] ?? '').trim()
  const key = (match[2] ?? '').toLowerCase()
  const query = match[3] ?? ''
  const field = KEY_TO_TEXT_FIELD[key]
  if (field !== 'from' && field !== 'to') return null
  return { field, query, prefixText }
}
