import type { SnippetSegment } from '@/generated/accounts'

/** Same query limits as `core/src/storage/search_index.rs`. */
const MAX_HIGHLIGHT_CHARS = 256
const MAX_HIGHLIGHT_TERMS = 16
const MARK_START = '\uE000'
const MARK_END = '\uE001'
const WHITESPACE_RE = /\s/u
const GRAPHEME_EXTEND_RE = /^(?:\p{Mark}|\p{Emoji_Modifier}|\u200D|\uFE0E|\uFE0F)$/u

/**
 * Shared highlight style for `<mark>` inside email cards and live palette hits.
 * Zero padding, zero border, and unchanged font metrics preserve fixed virtual
 * list row heights and macOS 1x glyph weight rules (`docs/architecture/ui-design.md`).
 */
export const SEARCH_MARK_CLASS = 'rounded-[2px] bg-amber-300/45 text-foreground dark:bg-amber-400/25 dark:text-foreground'

/** One normalized search term as an array of single-code-point folded strings. */
export type HighlightTerm = readonly string[]

const EMPTY_TERMS: readonly HighlightTerm[] = Object.freeze([])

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
