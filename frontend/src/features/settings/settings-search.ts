import { matchNameRange, matchesTextOrPinyinInitials } from '@/lib/pinyin-match'
import type { SettingsSearchEntry } from './settings-search-index'

/**
 * Everything the matcher sees for one setting, already resolved to display text.
 * `alternate*` carries the other locale's wording so a Chinese UI finds
 * “network” and an English UI finds “网络”.
 */
export type SettingsSearchDocument = {
  entry: SettingsSearchEntry
  label: string
  description: string
  /** The page name, e.g. 外观 / Appearance. */
  category: string
  /** The navigation group heading, e.g. 应用 / App; empty for pages outside the navigation. */
  group: string
  keywords: string
  alternateShort: readonly string[]
  alternateLong: readonly string[]
}

export type SettingsSearchHit = SettingsSearchDocument & {
  /** Where in `label` the query matched, for emphasis. */
  labelRange: [number, number] | null
  score: number
}

const NO_MATCH = Number.POSITIVE_INFINITY

function normalize(query: string): string {
  return query.trim().toLowerCase()
}

function literalScore(text: string, term: string): number {
  if (!text) return NO_MATCH
  const value = text.toLowerCase()
  if (value.startsWith(term)) return 0
  if (value.includes(term)) return 1
  return NO_MATCH
}

/** Labels, category names and keywords also match Chinese Pinyin initials. */
function shortScore(text: string, term: string): number {
  const literal = literalScore(text, term)
  if (literal !== NO_MATCH) return literal
  return text && matchesTextOrPinyinInitials(text, term) ? 2 : NO_MATCH
}

/** Long descriptions only match literally; initial-letter matching a whole sentence is noise. */
function longScore(text: string, term: string): number {
  return literalScore(text, term)
}

function documentScore(document: SettingsSearchDocument, term: string): number {
  let best = shortScore(document.label, term)
  for (const text of document.alternateShort) best = Math.min(best, shortScore(text, term) + 4)
  if (document.keywords) best = Math.min(best, shortScore(document.keywords, term) + 6)
  best = Math.min(best, shortScore(document.category, term) + 8)
  best = Math.min(best, shortScore(document.group, term) + 8)
  best = Math.min(best, longScore(document.description, term) + 12)
  for (const text of document.alternateLong) best = Math.min(best, longScore(text, term) + 14)
  return best
}

/**
 * Range in the visible label to emphasise: literal substrings anywhere, or the
 * Chinese characters whose Pinyin initials matched (via the shared helper).
 */
export function settingsSearchHighlight(text: string, query: string): [number, number] | null {
  const term = normalize(query)
  if (!term || !text) return null
  const at = text.toLowerCase().indexOf(term)
  if (at >= 0) return [at, at + term.length]
  return matchNameRange(text, term)
}

/**
 * Ranks label matches above keyword, category and description matches while
 * keeping the index order stable for equal scores.
 */
export function filterSettingsSearch(documents: readonly SettingsSearchDocument[], query: string): SettingsSearchHit[] {
  const term = normalize(query)
  if (!term) return []
  const ranked: { document: SettingsSearchDocument; order: number; score: number }[] = []
  documents.forEach((document, order) => {
    const score = documentScore(document, term)
    if (score !== NO_MATCH) ranked.push({ document, order, score })
  })
  ranked.sort((a, b) => a.score - b.score || a.order - b.order)
  return ranked.map(({ document, score }) => ({
    ...document,
    score,
    labelRange: settingsSearchHighlight(document.label, term),
  }))
}
