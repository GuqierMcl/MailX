import type { SnippetSegment } from '@/generated/accounts'
import { highlightSegments, SEARCH_MARK_CLASS, type HighlightTerm } from './search-highlight'

/**
 * Renders pre-segmented search hits (`EmailSummary.matchSnippet`) as plain text,
 * trusting each segment's `hit` flag directly.
 */
export function SnippetText({ segments }: { segments: SnippetSegment[] }) {
  return segments.map((segment, index) => (segment.hit
    ? <mark key={index} className={SEARCH_MARK_CLASS}>{segment.text}</mark>
    : <span key={index}>{segment.text}</span>))
}

/**
 * Highlights all occurrences of `terms` in `text` as plain text. Returns `text`
 * directly with zero extra DOM nodes when `terms` is empty or nothing matches.
 */
export function HighlightText({ text, terms }: { text: string; terms?: readonly HighlightTerm[] }) {
  if (!text || !terms || terms.length === 0) return text
  const segments = highlightSegments(text, terms)
  if (!segments) return text
  return <SnippetText segments={segments} />
}
