import type { PreviewLines, SnippetSegment } from '@/generated/accounts'
import { highlightSegments, SEARCH_MARK_CLASS, trimLeadingToFirstHit, type HighlightTerm } from './search-highlight'

/**
 * Renders pre-segmented search hits (`EmailSummary.matchSnippet`) as plain text,
 * trusting each segment's `hit` flag directly. When `previewLines` is provided,
 * trims overly long leading context before the first hit so single/narrow lines
 * keep the first `<mark>` visible.
 */
export function SnippetText({
  segments,
  previewLines,
}: {
  segments: SnippetSegment[]
  previewLines?: Exclude<PreviewLines, 'none'>
}) {
  const visible = previewLines ? trimLeadingToFirstHit(segments, previewLines) : segments
  return visible.map((segment, index) => (segment.hit
    ? <mark key={index} className={SEARCH_MARK_CLASS}>{segment.text}</mark>
    : <span key={index}>{segment.text}</span>))
}

/**
 * Highlights all occurrences of `terms` in `text` as plain text. Returns `text`
 * directly with zero extra DOM nodes when `terms` is empty or nothing matches.
 */
export function HighlightText({
  text,
  terms,
  previewLines,
}: {
  text: string
  terms?: readonly HighlightTerm[]
  previewLines?: Exclude<PreviewLines, 'none'>
}) {
  if (!text || !terms || terms.length === 0) return text
  const segments = highlightSegments(text, terms)
  if (!segments) return text
  return <SnippetText segments={segments} previewLines={previewLines} />
}
