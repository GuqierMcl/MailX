
/**
 * A deliberately small Markdown subset for release notes, rendered as React
 * elements only: no HTML passes through, with or without markup. The notes
 * come from `latest.json`, which is not signed (the signature covers the
 * installer), so they are untrusted text.
 *
 * Supported: `#`–`###` headings, paragraphs, `-` / `*` lists, `>` quotes,
 * `**bold**`, `` `code` `` and `[text](https://…)`. Anything else — raw HTML,
 * `####`, other link schemes — is shown as it was written.
 */

/**
 * Parsing for the release notes. Kept apart from the component so the pure
 * rules can be tested and reused without React.
 */

/** Longer notes are cut here; the full text stays on GitHub. */
export const NOTES_LIMIT = 40_000

export type Inline =
  | { kind: 'text'; text: string }
  | { kind: 'code'; text: string }
  | { kind: 'strong'; children: Inline[] }
  | { kind: 'link'; text: string; url: string }

export type ReferenceLink = { text: string; url: string }

export type Block =
  | { kind: 'heading'; level: 1 | 2 | 3; children: Inline[] }
  | { kind: 'paragraph'; children: Inline[] }
  | { kind: 'list'; items: Inline[][]; references?: ReferenceLink[][] }
  | { kind: 'quote'; lines: Inline[][] }

/** Only `https:` links are links; `javascript:`, `data:`, `file:` and the rest stay text. */
export function safeLink(url: string): string | null {
  const trimmed = url.trim()
  if (!/^https:\/\/[^\s/]+/i.test(trimmed)) return null
  if (trimmed.includes('\\') || [...trimmed].some((char) => char.charCodeAt(0) < 0x20)) return null
  try {
    const parsed = new URL(trimmed)
    return parsed.protocol === 'https:' && parsed.hostname.length > 0 ? trimmed : null
  } catch {
    return null
  }
}

/** Splits one line of text into text, code, bold and link runs. */
export function parseInline(text: string): Inline[] {
  const out: Inline[] = []
  let plain = ''
  const flush = () => {
    if (plain) out.push({ kind: 'text', text: plain })
    plain = ''
  }
  let rest = text
  while (rest) {
    const bold = rest.indexOf('**')
    const code = rest.indexOf('`')
    const link = rest.indexOf('[')
    const next = [bold, code, link].filter((index) => index >= 0).sort((a, b) => a - b)[0]
    if (next === undefined) {
      plain += rest
      break
    }
    plain += rest.slice(0, next)
    rest = rest.slice(next)
    if (rest.startsWith('**')) {
      const close = rest.indexOf('**', 2)
      // An unpaired `**` is text, not an empty bold run.
      if (close > 2) {
        flush()
        out.push({ kind: 'strong', children: parseInline(rest.slice(2, close)) })
        rest = rest.slice(close + 2)
      } else {
        plain += '**'
        rest = rest.slice(2)
      }
      continue
    }
    if (rest.startsWith('`')) {
      const close = rest.indexOf('`', 1)
      if (close > 1) {
        flush()
        out.push({ kind: 'code', text: rest.slice(1, close) })
        rest = rest.slice(close + 1)
      } else {
        plain += '`'
        rest = rest.slice(1)
      }
      continue
    }
    const close = rest.indexOf('](')
    const end = close > 1 ? rest.indexOf(')', close + 2) : -1
    if (close > 1 && end > close) {
      const label = rest.slice(1, close)
      const url = safeLink(rest.slice(close + 2, end))
      flush()
      // A rejected scheme keeps the words, without a way to follow them.
      out.push(url ? { kind: 'link', text: label, url } : { kind: 'text', text: label })
      rest = rest.slice(end + 1)
      continue
    }
    plain += '['
    rest = rest.slice(1)
  }
  flush()
  return out
}

const HEADING = /^(#{1,3})\s+(.*)$/
const LIST_ITEM = /^[-*]\s+(.*)$/
const QUOTE = /^>\s?(.*)$/

type BilingualLocale = 'zh-CN' | 'en'
type HeadingLocale = BilingualLocale | 'zh-TW'

const CJK = /[\u3000-\u303f\u3400-\u9fff\uff00-\uffef]/
const BILINGUAL_SEPARATOR = ' / '
const TRAILING_PR_LINKS = /\s*\((\s*\[#\d+\]\([^)\s]+\)(?:\s*,\s*\[#\d+\]\([^)\s]+\))*)\s*\)\s*$/
const SINGLE_PR_LINK = /\[(#\d+)\]\(([^)\s]+)\)/g

const SECTION_LABELS: Record<string, Record<HeadingLocale, string>> = {
  Feature: { en: 'New', 'zh-CN': '新功能', 'zh-TW': '新功能' },
  Optimization: { en: 'Improved', 'zh-CN': '改进', 'zh-TW': '改進' },
  Fixed: { en: 'Fixed', 'zh-CN': '修复', 'zh-TW': '修復' },
  Security: { en: 'Security', 'zh-CN': '安全', 'zh-TW': '安全' },
  Changed: { en: 'Changed', 'zh-CN': '变更', 'zh-TW': '變更' },
}

function bilingualLocale(language?: string): BilingualLocale | null {
  if (language === 'zh-CN' || language === 'zh-TW') return 'zh-CN'
  if (language === 'en' || language === 'ja') return 'en'
  return null
}

function headingLocale(language?: string): HeadingLocale | null {
  if (language === 'zh-CN' || language === 'zh-TW') return language
  if (language === 'en' || language === 'ja') return 'en'
  return null
}

/** CJK outside `code`: filenames such as `MailX_<版本>_…` may sit in the English half. */
function hasCjk(text: string): boolean {
  return CJK.test(text.replace(/`[^`]*`/g, ''))
}

/** Splits an `English. / 中文。` changelog bullet; falls back to the full text if not bilingual. */
export function splitBilingualEntry(text: string): Record<BilingualLocale, string> {
  const candidates: number[] = []
  for (let index = text.indexOf(BILINGUAL_SEPARATOR); index >= 0; index = text.indexOf(BILINGUAL_SEPARATOR, index + 1)) {
    const left = text.slice(0, index)
    const right = text.slice(index + BILINGUAL_SEPARATOR.length)
    if (!hasCjk(left) && hasCjk(right)) candidates.push(index)
  }
  if (candidates.length === 0) return { en: text.trim(), 'zh-CN': text.trim() }
  const sentence = candidates.filter((index) => /[.!?)"'`’”]$/.test(text.slice(0, index).trimEnd()))
  const at = sentence.length > 0 ? sentence[sentence.length - 1] : candidates[0]
  return {
    en: text.slice(0, at).trim(),
    'zh-CN': text.slice(at + BILINGUAL_SEPARATOR.length).trim(),
  }
}

function localizeHeading(text: string, locale: HeadingLocale): string {
  const match = text.match(/^([^A-Za-z]*)(Feature|Optimization|Fixed|Security|Changed)\s*$/)
  if (!match) return text
  const emoji = match[1].trim()
  const translated = SECTION_LABELS[match[2]]?.[locale]
  if (!translated) return text
  return emoji ? `${emoji} ${translated}` : translated
}

function extractTrailingReferences(text: string): { body: string; references: ReferenceLink[] } {
  const match = text.match(TRAILING_PR_LINKS)
  if (!match) return { body: text, references: [] }
  const references: ReferenceLink[] = []
  for (const item of match[1].matchAll(SINGLE_PR_LINK)) {
    const url = safeLink(item[2])
    if (!url) return { body: text, references: [] }
    references.push({ text: item[1], url })
  }
  if (references.length === 0) return { body: text, references: [] }
  return { body: text.slice(0, match.index).trimEnd(), references }
}

/** Cuts over-long notes at the cap; `truncated` tells the view to point at GitHub. */
export function truncateNotes(notes: string): { text: string; truncated: boolean } {
  return notes.length > NOTES_LIMIT
    ? { text: notes.slice(0, NOTES_LIMIT), truncated: true }
    : { text: notes, truncated: false }
}

/**
 * Parses release notes into blocks. Standard CHANGELOG category headings and
 * `English / 中文` bullets are localized for supported UI languages (`zh-CN` /
 * `zh-TW` use the Chinese half, `en` / `ja` use the English half); unknown
 * languages keep the bilingual text as-is.
 */
export function parseNotes(notes: string, language?: string): Block[] {
  const locale = bilingualLocale(language)
  const headingLoc = headingLocale(language)
  const blocks: Block[] = []
  let paragraph: string[] = []
  const flushParagraph = () => {
    if (paragraph.length) blocks.push({ kind: 'paragraph', children: parseInline(paragraph.join('\n')) })
    paragraph = []
  }
  const lines = notes.replace(/\r\n?/g, '\n').split('\n')
  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index]
    if (!line.trim()) {
      flushParagraph()
      continue
    }
    const heading = HEADING.exec(line)
    if (heading) {
      flushParagraph()
      const headingText = headingLoc ? localizeHeading(heading[2], headingLoc) : heading[2]
      blocks.push({ kind: 'heading', level: heading[1].length as 1 | 2 | 3, children: parseInline(headingText) })
      continue
    }
    if (LIST_ITEM.test(line)) {
      flushParagraph()
      const items: Inline[][] = []
      const references: ReferenceLink[][] = []
      while (index < lines.length) {
        const item = LIST_ITEM.exec(lines[index])
        if (!item) break
        if (language !== undefined) {
          const extracted = extractTrailingReferences(item[1])
          const body = locale ? splitBilingualEntry(extracted.body)[locale] : extracted.body
          items.push(parseInline(body))
          references.push(extracted.references)
        } else {
          items.push(parseInline(item[1]))
        }
        index += 1
      }
      index -= 1
      blocks.push(
        references.some((list) => list.length > 0)
          ? { kind: 'list', items, references }
          : { kind: 'list', items },
      )
      continue
    }
    if (QUOTE.test(line)) {
      flushParagraph()
      const quoted: Inline[][] = []
      while (index < lines.length) {
        const quote = QUOTE.exec(lines[index])
        if (!quote) break
        if (quote[1]) quoted.push(parseInline(quote[1]))
        index += 1
      }
      index -= 1
      blocks.push({ kind: 'quote', lines: quoted })
      continue
    }
    paragraph.push(line)
  }
  flushParagraph()
  return blocks
}

