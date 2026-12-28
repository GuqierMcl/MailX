import type { EmailDetail, SnippetSegment } from '@/generated/accounts'
import { foldCodePoint, tokenizeSearchQuery } from '@/features/mail/search-highlight'

/** Same limits as the core's local search. */
export const MAX_SEARCH_TERMS = 16
export const MAX_SEARCH_CHARS = 256

function foldSearchText(text: string): string {
  return Array.from(text).map(foldCodePoint).join('')
}

/**
 * Browser-preview twin of the core's query parsing: whitespace-separated terms that
 * must all match, double quotes group a phrase, full-width ASCII folds to half-width.
 * `null` means the text breaks a limit.
 */
export function parseSearchTerms(text: string): string[] | null {
  const trimmed = text.trim()
  if (!trimmed) return []
  if ([...trimmed].length > MAX_SEARCH_CHARS) return null
  const raw = tokenizeSearchQuery(trimmed)
  if (raw.length > MAX_SEARCH_TERMS) return null
  return raw.map(foldSearchText).filter(Boolean)
}

const SNIPPET_RADIUS = 24

function snippetAround(text: string, centerTerms: string[], markTerms: string[]): SnippetSegment[] | null {
  const flat = text.replace(/\s+/g, ' ')
  const chars = Array.from(flat)
  const folded = chars.map(foldCodePoint)
  const needles = centerTerms.map((term) => Array.from(term)).filter((n) => n.length > 0)
  let first = -1
  for (const needle of needles) {
    if (needle.length > folded.length) continue
    for (let i = 0; i <= folded.length - needle.length; i++) {
      let ok = true
      for (let k = 0; k < needle.length; k++) {
        if (folded[i + k] !== needle[k]) {
          ok = false
          break
        }
      }
      if (ok) {
        if (first < 0 || i < first) first = i
        break
      }
    }
  }
  if (first < 0) return null

  const start = Math.max(0, first - SNIPPET_RADIUS)
  const end = Math.min(chars.length, first + SNIPPET_RADIUS * 2)
  const windowChars = chars.slice(start, end)
  const windowFolded = folded.slice(start, end)
  const hits = new Uint8Array(windowChars.length)
  for (const term of markTerms) {
    const needle = Array.from(term)
    if (needle.length === 0 || needle.length > windowFolded.length) continue
    for (let i = 0; i <= windowFolded.length - needle.length; i++) {
      let ok = true
      for (let k = 0; k < needle.length; k++) {
        if (windowFolded[i + k] !== needle[k]) {
          ok = false
          break
        }
      }
      if (ok) hits.fill(1, i, i + needle.length)
    }
  }

  const segments: SnippetSegment[] = []
  let runStart = 0
  while (runStart < windowChars.length) {
    const isHit = hits[runStart] === 1
    let runEnd = runStart + 1
    while (runEnd < windowChars.length && (hits[runEnd] === 1) === isHit) runEnd++
    segments.push({ text: windowChars.slice(runStart, runEnd).join(''), hit: isHit })
    runStart = runEnd
  }
  if (start > 0) segments.unshift({ text: '…', hit: false })
  if (end < chars.length) segments.push({ text: '…', hit: false })
  return segments
}

export type StructuredSearchTerms = {
  any: string[]
  from: string[]
  to: string[]
  subject: string[]
  body: string[]
  attachment: string[]
}

export function matchEmailStructured(
  email: EmailDetail,
  plan: StructuredSearchTerms,
): { matched: boolean; snippet: SnippetSegment[] | null } {
  const { summary } = email
  const fromFields = [summary.from.name ?? '', summary.from.address].map(foldSearchText)
  const toFields = [...email.to, ...email.cc, ...summary.to.addresses]
    .flatMap((person) => [person.name ?? '', person.address])
    .map(foldSearchText)
  const subjectFolded = foldSearchText(summary.subject)
  const previewFolded = foldSearchText(summary.preview)
  const body = (email.body?.text ?? '').replace(/\s+/g, ' ')
  const bodyFolded = foldSearchText(body)
  const attachmentNames = email.attachments.map((attachment) => attachment.filename)
  const attachmentFolded = attachmentNames.map(foldSearchText)

  if (!plan.from.every((term) => fromFields.some((f) => f.includes(term)))) return { matched: false, snippet: null }
  if (!plan.to.every((term) => toFields.some((f) => f.includes(term)))) return { matched: false, snippet: null }
  if (!plan.subject.every((term) => subjectFolded.includes(term))) return { matched: false, snippet: null }
  if (!plan.body.every((term) => previewFolded.includes(term) || bodyFolded.includes(term))) return { matched: false, snippet: null }
  if (!plan.attachment.every((term) => attachmentFolded.some((f) => f.includes(term)))) return { matched: false, snippet: null }

  const headerFields = [subjectFolded, previewFolded, ...fromFields, ...toFields]
  const deepFields = [bodyFolded, ...attachmentFolded]
  if (!plan.any.every((term) => headerFields.some((f) => f.includes(term)) || deepFields.some((f) => f.includes(term)))) {
    return { matched: false, snippet: null }
  }

  const bodyTerms = [...plan.any, ...plan.body]
  const attTerms = [...plan.any, ...plan.attachment]
  if (bodyTerms.length === 0 && attTerms.length === 0) {
    return { matched: true, snippet: null }
  }

  if (plan.body.length > 0 && body) {
    const bodySnippet = snippetAround(body, plan.body, bodyTerms)
    if (bodySnippet) return { matched: true, snippet: bodySnippet }
  }
  if (plan.attachment.length > 0) {
    for (const name of attachmentNames) {
      const attSnippet = snippetAround(name, plan.attachment, attTerms)
      if (attSnippet) return { matched: true, snippet: attSnippet }
    }
  }
  if (plan.any.length > 0) {
    const missing = plan.any.filter((term) => !headerFields.some((f) => f.includes(term)))
    if (missing.length > 0) {
      const bodySnippet = snippetAround(body, missing, bodyTerms)
      if (bodySnippet) return { matched: true, snippet: bodySnippet }
      for (const name of attachmentNames) {
        const attachmentSnippet = snippetAround(name, missing, attTerms)
        if (attachmentSnippet) return { matched: true, snippet: attachmentSnippet }
      }
    }
  }
  return { matched: true, snippet: null }
}

/**
 * Whether the message matches every term, and the snippet when a term is only found in
 * the body or the attachment names (a hit visible in the row's own fields needs none).
 */
export function matchEmail(email: EmailDetail, terms: string[]): { matched: boolean; snippet: SnippetSegment[] | null } {
  return matchEmailStructured(email, { any: terms, from: [], to: [], subject: [], body: [], attachment: [] })
}
