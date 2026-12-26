import type { PreviewLines, SnippetSegment } from "@mailx/generated/accounts";

/** Same query limits as `core/src/storage/search_index.rs`. */
const MAX_HIGHLIGHT_CHARS = 256;
const MAX_HIGHLIGHT_TERMS = 16;
const MARK_START = "\uE000";
const MARK_END = "\uE001";
const WHITESPACE_RE = /\s/u;
const GRAPHEME_EXTEND_RE =
  /^(?:\p{Mark}|\p{Emoji_Modifier}|\u200D|\uFE0E|\uFE0F)$/u;
const REGIONAL_INDICATOR_RE = /^\p{Regional_Indicator}$/u;
const ASCII_WORD_RE = /^[A-Za-z0-9]$/;

const PREVIEW_LEADING_MAX_UNITS: Record<Exclude<PreviewLines, "none">, number> =
  {
    one: 16,
    two: 36,
    three: 60,
  };

const PREVIEW_CAPACITY_UNITS: Record<Exclude<PreviewLines, "none">, number> = {
  one: 32,
  two: 68,
  three: 102,
};

/** One normalized search term as an array of single-code-point folded strings. */
export type HighlightTerm = readonly string[];

const EMPTY_TERMS: readonly HighlightTerm[] = Object.freeze([]);

/**
 * Folds a single Unicode code point 1-to-1:
 * - Full-width ASCII (`U+FF01..=U+FF5E`) -> half-width ASCII
 * - Any Unicode whitespace (including `U+3000`, `\n`, `\t`) -> `' '`
 * - Lowercase with 1-code-point length guard (matching Rust `fold_char`)
 */
export function foldCodePoint(ch: string): string {
  const cp = ch.codePointAt(0);
  let folded = ch;
  if (cp !== undefined && cp >= 0xff01 && cp <= 0xff5e) {
    folded = String.fromCodePoint(cp - 0xfee0);
  } else if (WHITESPACE_RE.test(ch)) {
    return " ";
  }
  const lower = folded.toLowerCase();
  if (lower.length === 1) return lower;
  const first = Array.from(lower)[0];
  return first ?? folded;
}

/**
 * Splits a width-folded search string on whitespace while grouping double-quoted
 * phrases, matching `core/src/storage/search_index.rs::parse_query`.
 */
export function tokenizeSearchQuery(text: string): string[] {
  const raw: string[] = [];
  let current = "";
  let quoted = false;

  const flush = () => {
    const token = current.trim();
    if (token) raw.push(token);
    current = "";
  };

  for (const ch of Array.from(text)) {
    if (ch === MARK_START || ch === MARK_END) continue;
    const cp = ch.codePointAt(0);
    const widthFolded =
      cp !== undefined && cp >= 0xff01 && cp <= 0xff5e
        ? String.fromCodePoint(cp - 0xfee0)
        : ch === "\u3000"
          ? " "
          : ch;
    if (widthFolded === '"') {
      flush();
      quoted = !quoted;
    } else if (!quoted && WHITESPACE_RE.test(widthFolded)) {
      flush();
    } else {
      current += widthFolded;
    }
  }
  flush();
  return raw;
}

/**
 * Parses a search string into normalized highlight terms mirroring
 * `core/src/storage/search_index.rs::parse_query`.
 */
export function parseHighlightTerms(query: string): readonly HighlightTerm[] {
  if (!query) return EMPTY_TERMS;
  const trimmed = query.trim();
  if (!trimmed) return EMPTY_TERMS;

  const capped = Array.from(trimmed).slice(0, MAX_HIGHLIGHT_CHARS).join("");
  const raw = tokenizeSearchQuery(capped);
  if (raw.length === 0) return EMPTY_TERMS;

  const seen = new Set<string>();
  const terms: HighlightTerm[] = [];
  for (const token of raw) {
    if (terms.length >= MAX_HIGHLIGHT_TERMS) break;
    const folded = Array.from(token).map(foldCodePoint);
    if (folded.length === 0) continue;
    const key = folded.join("\0");
    if (seen.has(key)) continue;
    seen.add(key);
    terms.push(folded);
  }

  return terms.length > 0 ? terms : EMPTY_TERMS;
}

/**
 * Splits `text` into coalesced `{ text, hit }` segments for all occurrences of
 * `terms`, preserving original characters, casing, and Unicode grapheme
 * boundaries. Returns `null` when `terms` is empty or nothing matches.
 */
export function highlightSegments(
  text: string,
  terms: readonly HighlightTerm[],
): SnippetSegment[] | null {
  if (!text || terms.length === 0) return null;
  const chars = Array.from(text);
  const len = chars.length;
  if (len === 0) return null;

  const norm = new Array<string>(len);
  for (let i = 0; i < len; i += 1) norm[i] = foldCodePoint(chars[i]);

  const hits = new Uint8Array(len);
  let anyHit = false;

  for (const needle of terms) {
    const nLen = needle.length;
    if (nLen === 0 || nLen > len) continue;
    const first = needle[0];
    const lastStart = len - nLen;
    for (let i = 0; i <= lastStart; i += 1) {
      if (norm[i] !== first) continue;
      let matched = true;
      for (let k = 1; k < nLen; k += 1) {
        if (norm[i + k] !== needle[k]) {
          matched = false;
          break;
        }
      }
      if (!matched) continue;
      const end = i + nLen;
      if (
        i > 0 &&
        (chars[i - 1] === "\u200D" || GRAPHEME_EXTEND_RE.test(chars[i]))
      ) {
        continue;
      }
      if (end < len && GRAPHEME_EXTEND_RE.test(chars[end])) continue;
      hits.fill(1, i, end);
      anyHit = true;
    }
  }

  if (!anyHit) return null;

  const segments: SnippetSegment[] = [];
  let runStart = 0;
  while (runStart < len) {
    const isHit = hits[runStart] === 1;
    let runEnd = runStart + 1;
    while (runEnd < len && (hits[runEnd] === 1) === isHit) runEnd += 1;
    segments.push({ text: chars.slice(runStart, runEnd).join(""), hit: isHit });
    runStart = runEnd;
  }
  return segments;
}

function splitGraphemes(text: string): string[] {
  const clusters: string[] = [];
  let prev = "";
  let riCount = 0;
  for (const ch of Array.from(text)) {
    const isRI = REGIONAL_INDICATOR_RE.test(ch);
    if (
      clusters.length > 0 &&
      (GRAPHEME_EXTEND_RE.test(ch) || prev === "\u200D")
    ) {
      clusters[clusters.length - 1] += ch;
      if (!isRI) riCount = 0;
    } else if (clusters.length > 0 && riCount === 1 && isRI) {
      clusters[clusters.length - 1] += ch;
      riCount = 2;
    } else {
      clusters.push(ch);
      riCount = isRI ? 1 : 0;
    }
    prev = ch;
  }
  return clusters;
}

function isWideCodePoint(cp: number): boolean {
  return (
    (cp >= 0x1100 && cp <= 0x115f) ||
    (cp >= 0x231a && cp <= 0x23ff) ||
    (cp >= 0x2600 && cp <= 0x27bf) ||
    (cp >= 0x2e80 && cp <= 0xa4cf) ||
    (cp >= 0xac00 && cp <= 0xd7a3) ||
    (cp >= 0xf900 && cp <= 0xfaff) ||
    (cp >= 0xfe10 && cp <= 0xfe6f) ||
    (cp >= 0xff01 && cp <= 0xff60) ||
    (cp >= 0xffe0 && cp <= 0xffe6) ||
    (cp >= 0x1f000 && cp <= 0x3fffd)
  );
}

function graphemeUnits(grapheme: string): number {
  if (grapheme.includes("\uFE0F")) return 2;
  for (const ch of Array.from(grapheme)) {
    const cp = ch.codePointAt(0);
    if (cp !== undefined && isWideCodePoint(cp)) return 2;
  }
  return 1;
}

function textDisplayUnits(text: string): number {
  let units = 0;
  for (const grapheme of splitGraphemes(text)) units += graphemeUnits(grapheme);
  return units;
}

/**
 * Trims leading non-hit context before the first highlighted segment so narrow
 * mobile preview rows keep the first matched keyword visible before truncation.
 */
export function trimLeadingToFirstHit(
  segments: SnippetSegment[],
  previewLines?: Exclude<PreviewLines, "none">,
): SnippetSegment[] {
  if (!previewLines || segments.length === 0) return segments;
  const firstHitIndex = segments.findIndex((segment) => segment.hit);
  if (firstHitIndex <= 0) return segments;

  const rawLeading = segments
    .slice(0, firstHitIndex)
    .map((segment) => segment.text)
    .join("");
  const firstHitUnits = textDisplayUnits(segments[firstHitIndex].text);
  const capacity = PREVIEW_CAPACITY_UNITS[previewLines];
  const maxLeading = Math.max(
    4,
    Math.min(
      PREVIEW_LEADING_MAX_UNITS[previewLines],
      capacity - Math.min(firstHitUnits, capacity),
    ),
  );

  if (textDisplayUnits(rawLeading) <= maxLeading + 2) return segments;

  const stripped = rawLeading.replace(/^…+\s*/u, "");
  const graphemes = splitGraphemes(stripped);
  let used = 0;
  let cutIndex = graphemes.length;
  for (let i = graphemes.length - 1; i >= 0; i -= 1) {
    const units = graphemeUnits(graphemes[i]);
    if (used + units > maxLeading) break;
    used += units;
    cutIndex = i;
  }

  if (
    cutIndex > 0 &&
    cutIndex < graphemes.length &&
    ASCII_WORD_RE.test(graphemes[cutIndex - 1]) &&
    ASCII_WORD_RE.test(graphemes[cutIndex])
  ) {
    const snapLimit = Math.min(graphemes.length - 1, cutIndex + 6);
    for (let j = cutIndex + 1; j <= snapLimit; j += 1) {
      if (!WHITESPACE_RE.test(graphemes[j])) continue;
      if (
        graphemes
          .slice(j + 1)
          .some((grapheme) => !WHITESPACE_RE.test(grapheme))
      ) {
        cutIndex = j + 1;
      }
      break;
    }
  }

  while (
    cutIndex < graphemes.length &&
    WHITESPACE_RE.test(graphemes[cutIndex])
  ) {
    cutIndex += 1;
  }

  const prefix = `…${graphemes.slice(cutIndex).join("")}`;
  return [{ text: prefix, hit: false }, ...segments.slice(firstHitIndex)];
}
