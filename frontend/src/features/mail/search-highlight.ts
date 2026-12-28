import type { PreviewLines, SnippetSegment } from '@/generated/accounts'
import type { MailSearchQuery } from './date-search'

/** Same query limits as `core/src/storage/search_index.rs`. */
const MAX_HIGHLIGHT_CHARS = 256
const MAX_HIGHLIGHT_TERMS = 16
const MARK_START = '\uE000'
const MARK_END = '\uE001'
const WHITESPACE_RE = /\s/u
const GRAPHEME_EXTEND_RE = /^(?:\p{Mark}|\p{Emoji_Modifier}|\u200D|\uFE0E|\uFE0F)$/u
const REGIONAL_INDICATOR_RE = /^\p{Regional_Indicator}$/u
const ASCII_WORD_RE = /^[A-Za-z0-9]$/

/**
 * Maximum half-width display units kept before the first `<mark>` per preview
 * line setting (1 CJK/emoji char = 2 units, 1 ASCII char = 1 unit), sized for
 * `LIST_MIN = 300px` (~34–36 units per `text-xs` line) so line-clamp truncation
 * never hides the first matched keyword off-screen.
 */
const PREVIEW_LEADING_MAX_UNITS: Record<Exclude<PreviewLines, 'none'>, number> = {
  one: 16,
  two: 36,
  three: 60,
}

const PREVIEW_CAPACITY_UNITS: Record<Exclude<PreviewLines, 'none'>, number> = {
  one: 32,
  two: 68,
  three: 102,
}

/**
 * Shared highlight style for `<mark>` inside email cards and live palette hits.
 * Zero padding, zero border, and unchanged font metrics preserve fixed virtual
 * list row heights and macOS 1x glyph weight rules (`docs/architecture/ui-design.md`).
 */
export const SEARCH_MARK_CLASS = 'rounded-[2px] bg-amber-300/45 text-foreground dark:bg-amber-400/25 dark:text-foreground'

/** One normalized search term as an array of single-code-point folded strings. */
export type HighlightTerm = readonly string[]

/** Field-targeted highlight terms so subject/sender/recipient/body hits do not bleed across slots. */
export type SearchHighlightMap = {
  sender: readonly HighlightTerm[]
  recipient: readonly HighlightTerm[]
  subject: readonly HighlightTerm[]
  body: readonly HighlightTerm[]
}

const EMPTY_TERMS: readonly HighlightTerm[] = Object.freeze([])
export const EMPTY_HIGHLIGHTS: SearchHighlightMap = Object.freeze({
  sender: EMPTY_TERMS,
  recipient: EMPTY_TERMS,
  subject: EMPTY_TERMS,
  body: EMPTY_TERMS,
})

/**
 * Folds a single Unicode code point 1-to-1:
 * - Full-width ASCII (`U+FF01..=U+FF5E`) -> half-width ASCII
 * - Any Unicode whitespace (including `U+3000`, `\n`, `\t`) -> `' '`
 * - Lowercase with 1-code-point length guard (e.g. Turkish `İ` -> `'i'`, matching Rust `fold_char`)
 */
export function foldCodePoint(ch: string): string {
  const cp = ch.codePointAt(0)
  let folded = ch
  if (cp !== undefined && cp >= 0xFF01 && cp <= 0xFF5E) {
    folded = String.fromCodePoint(cp - 0xFEE0)
  } else if (WHITESPACE_RE.test(ch)) {
    return ' '
  }
  const lower = folded.toLowerCase()
  if (lower.length === 1) return lower
  const first = Array.from(lower)[0]
  return first ?? folded
}

/**
 * Splits a width-folded search string on whitespace while grouping double-quoted
 * phrases, matching `core/src/storage/search_index.rs::parse_query` (including
 * full-width ASCII quotes/spaces, unclosed trailing quotes, and adjacent quotes).
 */
export function tokenizeSearchQuery(text: string): string[] {
  const raw: string[] = []
  let current = ''
  let quoted = false

  const flush = () => {
    const token = current.trim()
    if (token) raw.push(token)
    current = ''
  }

  for (const ch of Array.from(text)) {
    if (ch === MARK_START || ch === MARK_END) continue
    const cp = ch.codePointAt(0)
    const widthFolded = cp !== undefined && cp >= 0xFF01 && cp <= 0xFF5E
      ? String.fromCodePoint(cp - 0xFEE0)
      : ch === '\u3000'
        ? ' '
        : ch
    if (widthFolded === '"') {
      flush()
      quoted = !quoted
    } else if (!quoted && WHITESPACE_RE.test(widthFolded)) {
      flush()
    } else {
      current += widthFolded
    }
  }
  flush()
  return raw
}

/**
 * Parses a search string into normalized highlight terms mirroring
 * `core/src/storage/search_index.rs::parse_query` (double-quoted phrases +
 * whitespace-separated terms, full-width ASCII folding, case folding).
 * Never throws; returns a frozen empty singleton when nothing can be highlighted.
 */
export function parseHighlightTerms(query: string): readonly HighlightTerm[] {
  if (!query) return EMPTY_TERMS
  const trimmed = query.trim()
  if (!trimmed) return EMPTY_TERMS

  const capped = Array.from(trimmed).slice(0, MAX_HIGHLIGHT_CHARS).join('')
  const raw = tokenizeSearchQuery(capped)
  if (raw.length === 0) return EMPTY_TERMS

  const seen = new Set<string>()
  const terms: HighlightTerm[] = []
  for (const token of raw) {
    if (terms.length >= MAX_HIGHLIGHT_TERMS) break
    const folded = Array.from(token).map(foldCodePoint)
    if (folded.length === 0) continue
    const key = folded.join('\0')
    if (seen.has(key)) continue
    seen.add(key)
    terms.push(folded)
  }

  return terms.length > 0 ? terms : EMPTY_TERMS
}

function mergeHighlightTerms(
  base: readonly HighlightTerm[],
  extra: readonly HighlightTerm[],
): readonly HighlightTerm[] {
  if (extra.length === 0) return base
  if (base.length === 0) return extra
  const seen = new Set(base.map((term) => term.join('\0')))
  const merged: HighlightTerm[] = [...base]
  for (const term of extra) {
    const key = term.join('\0')
    if (seen.has(key)) continue
    seen.add(key)
    merged.push(term)
  }
  return merged
}

/**
 * Produces field-targeted highlight term lists from either a structured
 * `MailSearchQuery` or a legacy plain search string. Each field is tokenized
 * independently so an unclosed quote or length limit in `text` never corrupts
 * or truncates field-specific highlights.
 */
export function parseMailSearchHighlights(
  query?: MailSearchQuery | string | null,
): SearchHighlightMap {
  if (!query) return EMPTY_HIGHLIGHTS
  if (typeof query === 'string') {
    const terms = parseHighlightTerms(query)
    if (terms.length === 0) return EMPTY_HIGHLIGHTS
    return { sender: terms, recipient: terms, subject: terms, body: terms }
  }
  const general = parseHighlightTerms(query.text)
  const sender = mergeHighlightTerms(general, parseHighlightTerms(query.from ?? ''))
  const recipient = mergeHighlightTerms(general, parseHighlightTerms(query.to ?? ''))
  const subject = mergeHighlightTerms(general, parseHighlightTerms(query.subject ?? ''))
  const body = mergeHighlightTerms(general, parseHighlightTerms(query.body ?? ''))
  if (sender.length === 0 && recipient.length === 0 && subject.length === 0 && body.length === 0) {
    return EMPTY_HIGHLIGHTS
  }
  return { sender, recipient, subject, body }
}

/**
 * Splits `text` into coalesced `{ text, hit }` segments for all occurrences of
 * `terms`, preserving original characters, casing, and Unicode grapheme
 * boundaries. Returns `null` when `terms` is empty or nothing matches.
 */
export function highlightSegments(text: string, terms: readonly HighlightTerm[]): SnippetSegment[] | null {
  if (!text || terms.length === 0) return null
  const chars = Array.from(text)
  const len = chars.length
  if (len === 0) return null

  const norm = new Array<string>(len)
  for (let i = 0; i < len; i++) norm[i] = foldCodePoint(chars[i])

  const hits = new Uint8Array(len)
  let anyHit = false

  for (const needle of terms) {
    const nLen = needle.length
    if (nLen === 0 || nLen > len) continue
    const first = needle[0]
    const lastStart = len - nLen
    for (let i = 0; i <= lastStart; i++) {
      if (norm[i] !== first) continue
      let matched = true
      for (let k = 1; k < nLen; k++) {
        if (norm[i + k] !== needle[k]) {
          matched = false
          break
        }
      }
      if (!matched) continue
      const end = i + nLen
      // Never start or end a highlight inside a combining-mark, Emoji skin-tone, variation-selector, or ZWJ sequence.
      if (i > 0 && (chars[i - 1] === '\u200D' || GRAPHEME_EXTEND_RE.test(chars[i]))) continue
      if (end < len && GRAPHEME_EXTEND_RE.test(chars[end])) continue
      hits.fill(1, i, end)
      anyHit = true
    }
  }

  if (!anyHit) return null

  const segments: SnippetSegment[] = []
  let runStart = 0
  while (runStart < len) {
    const isHit = hits[runStart] === 1
    let runEnd = runStart + 1
    while (runEnd < len && (hits[runEnd] === 1) === isHit) runEnd++
    segments.push({ text: chars.slice(runStart, runEnd).join(''), hit: isHit })
    runStart = runEnd
  }
  return segments
}

function splitGraphemes(text: string): string[] {
  const clusters: string[] = []
  let prev = ''
  let riCount = 0
  for (const ch of Array.from(text)) {
    const isRI = REGIONAL_INDICATOR_RE.test(ch)
    if (clusters.length > 0 && (GRAPHEME_EXTEND_RE.test(ch) || prev === '\u200D')) {
      clusters[clusters.length - 1] += ch
      if (!isRI) riCount = 0
    } else if (clusters.length > 0 && riCount === 1 && isRI) {
      clusters[clusters.length - 1] += ch
      riCount = 2
    } else {
      clusters.push(ch)
      riCount = isRI ? 1 : 0
    }
    prev = ch
  }
  return clusters
}

function isWideCodePoint(cp: number): boolean {
  return (cp >= 0x1100 && cp <= 0x115F)
    || (cp >= 0x231A && cp <= 0x23FF)
    || (cp >= 0x2600 && cp <= 0x27BF)
    || (cp >= 0x2E80 && cp <= 0xA4CF)
    || (cp >= 0xAC00 && cp <= 0xD7A3)
    || (cp >= 0xF900 && cp <= 0xFAFF)
    || (cp >= 0xFE10 && cp <= 0xFE6F)
    || (cp >= 0xFF01 && cp <= 0xFF60)
    || (cp >= 0xFFE0 && cp <= 0xFFE6)
    || (cp >= 0x1F000 && cp <= 0x3FFFD)
}

function graphemeUnits(grapheme: string): number {
  if (grapheme.includes('\uFE0F')) return 2
  for (const ch of Array.from(grapheme)) {
    const cp = ch.codePointAt(0)
    if (cp !== undefined && isWideCodePoint(cp)) return 2
  }
  return 1
}

function textDisplayUnits(text: string): number {
  let units = 0
  for (const grapheme of splitGraphemes(text)) units += graphemeUnits(grapheme)
  return units
}

/**
 * Trims leading non-hit context before the first highlighted segment so that
 * narrow / single-line preview slots keep the first `<mark>` visible before
 * CSS `line-clamp-*` truncation.
 */
export function trimLeadingToFirstHit(
  segments: SnippetSegment[],
  previewLines?: Exclude<PreviewLines, 'none'>,
): SnippetSegment[] {
  if (!previewLines || segments.length === 0) return segments
  const firstHitIndex = segments.findIndex((segment) => segment.hit)
  if (firstHitIndex <= 0) return segments

  const rawLeading = segments.slice(0, firstHitIndex).map((segment) => segment.text).join('')
  const firstHitUnits = textDisplayUnits(segments[firstHitIndex].text)
  const capacity = PREVIEW_CAPACITY_UNITS[previewLines]
  const maxLeading = Math.max(
    4,
    Math.min(
      PREVIEW_LEADING_MAX_UNITS[previewLines],
      capacity - Math.min(firstHitUnits, capacity),
    ),
  )

  if (textDisplayUnits(rawLeading) <= maxLeading + 2) return segments

  const stripped = rawLeading.replace(/^…+\s*/u, '')
  const graphemes = splitGraphemes(stripped)
  let used = 0
  let cutIndex = graphemes.length
  for (let i = graphemes.length - 1; i >= 0; i--) {
    const units = graphemeUnits(graphemes[i])
    if (used + units > maxLeading) break
    used += units
    cutIndex = i
  }

  if (
    cutIndex > 0
    && cutIndex < graphemes.length
    && ASCII_WORD_RE.test(graphemes[cutIndex - 1])
    && ASCII_WORD_RE.test(graphemes[cutIndex])
  ) {
    const snapLimit = Math.min(graphemes.length - 1, cutIndex + 6)
    for (let j = cutIndex + 1; j <= snapLimit; j++) {
      if (!WHITESPACE_RE.test(graphemes[j])) continue
      if (graphemes.slice(j + 1).some((grapheme) => !WHITESPACE_RE.test(grapheme))) {
        cutIndex = j + 1
      }
      break
    }
  }

  while (cutIndex < graphemes.length && WHITESPACE_RE.test(graphemes[cutIndex])) {
    cutIndex++
  }

  const prefix = `…${graphemes.slice(cutIndex).join('')}`
  return [{ text: prefix, hit: false }, ...segments.slice(firstHitIndex)]
}
