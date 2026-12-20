import { Marked, type marked, type Tokenizer, type Tokens } from 'marked'

/**
 * Non-whitespace CJK characters and East Asian fullwidth/halfwidth CJK punctuation & symbols.
 * `(?!\s)` keeps U+3000 (ideographic space) classified as whitespace so CommonMark's whitespace
 * rules stay intact. Curly quotes (“ ” ‘ ’) and em-dash (—) intentionally stay in non-CJK
 * punctuation so pure Western prose keeps vanilla CommonMark behavior while CJK-adjacent quotes
 * still open and close through the CJK-friendly flanking rules.
 */
const CJK_SRC =
  '(?!\\s)[\\p{Script=Han}\\p{Script=Hiragana}\\p{Script=Katakana}\\p{Script=Hangul}\\p{Script=Bopomofo}\\p{Script=Yi}\\u2E80-\\u2FFF\\u3001-\\u303F\\u3040-\\u33FF\\uFE10-\\uFE1F\\uFE30-\\uFE6F\\uFF01-\\uFFEF]'

const VS_SRC = '[\\uFE00-\\uFE0E\\u{E0100}-\\u{E01EF}]'
const VS_SINGLE = new RegExp(`^${VS_SRC}$`, 'u')
const CJK_END = `(?:${CJK_SRC}${VS_SRC}?)`

type CjkRules = {
  emStrongLDelim: RegExp
  emStrongRDelimAst: RegExp
  delLDelim: RegExp
  delRDelim: RegExp
  prevAllowsPunctOpen: RegExp
  prevAllowsDelPunctOpen: RegExp
}

function buildRules(gfm: boolean): CjkRules {
  const P = gfm ? `(?!\\*)(?!~)(?!${CJK_SRC})[\\p{P}\\p{S}]` : `(?!\\*)(?!${CJK_SRC})[\\p{P}\\p{S}]`
  const W = gfm ? `(?:(?!${CJK_SRC})[^\\s\\p{P}\\p{S}]|~)` : `(?!${CJK_SRC})[^\\s\\p{P}\\p{S}]`
  const J = CJK_SRC
  const P_und = gfm ? `(?!_)(?!~)(?!${CJK_SRC})[\\p{P}\\p{S}]` : `(?!_)(?!${CJK_SRC})[\\p{P}\\p{S}]`

  const emStrongLDelim = new RegExp(
    `^(?:\\*+(?:(${P})|([^\\s*]))?)|^_+(?:(${P_und})|([^\\s_]))?`,
    'u',
  )

  // Capture groups:
  // - [1], [2]: right-flanking only (closes, cannot open)
  // - [3], [4], [5]: left-flanking only (opens nested emphasis)
  // - [6], [7], [8]: both left- and right-flanking (subject to CommonMark Rule-of-3)
  const emStrongRDelimAst = new RegExp(
    `^[^_*]*?__[^_*]*?\\*[^_*]*?(?=__)|[^*]+(?=[^*])` +
      `|(?:${P}|${J}|${W})(\\*+)(?=[\\s]|$)` +
      `|${W}(\\*+)(?!\\*)(?=${P})` +
      `|(?:(?:[\\s]|${P})(\\*+)(?=${W})|[\\s](\\*+)(?=${J}))` +
      `|[\\s](\\*+)(?!\\*)(?=${P})` +
      `|(?:${P}|${J})(\\*+)(?!\\*)(?=${P})` +
      `|(?:${P}(\\*+)(?=${J})|(?:${J}|${W})(\\*+)(?=${J}|${W}))`,
    'gu',
  )

  const P_del = `(?!~)(?!${CJK_SRC})[\\p{P}\\p{S}]`
  const W_del = `(?!${CJK_SRC})[^\\s\\p{P}\\p{S}]`
  const delLDelim = new RegExp(`^~~?(?:(${P_del})|[^\\s~])`, 'u')
  const delRDelim = new RegExp(
    `^[^~]+(?=[^~])` +
      `|(?:${P_del}|${J}|${W_del})(~~?)(?!~)(?=[\\s]|$)` +
      `|${W_del}(~~?)(?!~)(?=${P_del})` +
      `|(?:(?:[\\s]|${P_del})(~~?)(?=${W_del})|[\\s](~~?)(?=${J}))` +
      `|[\\s](~~?)(?!~)(?=${P_del})` +
      `|(?:${P_del}|${J})(~~?)(?!~)(?=${P_del})` +
      `|(?:${P_del}(~~?)(?!~)(?=${J})|(?:${J}|${W_del})(~~?)(?!~)(?=${J}|${W_del}))`,
    'gu',
  )

  const prevAllowsPunctOpen = new RegExp(`^(?:(?![*_])[\\s\\p{P}\\p{S}]|${CJK_END})$`, 'u')
  const prevAllowsDelPunctOpen = new RegExp(`^(?:(?![~])[\\s\\p{P}\\p{S}]|${CJK_END})$`, 'u')

  return {
    emStrongLDelim,
    emStrongRDelimAst,
    delLDelim,
    delRDelim,
    prevAllowsPunctOpen,
    prevAllowsDelPunctOpen,
  }
}

const GFM_RULES = buildRules(true)
const NORMAL_RULES = buildRules(false)

/**
 * Recovers the full preceding Unicode code point (or CJK base + variation selector) from
 * `maskedSrc`. Marked's inline loop passes `prevChar = raw.slice(-1)`, which is only one UTF-16
 * code unit and splits astral CJK characters (e.g. U+20BB7) or trailing variation selectors.
 */
function prevContext(maskedSrc: string, src: string, prevChar: string): string {
  if (!prevChar) return ''
  const prefix = maskedSrc.slice(0, maskedSrc.length - src.length)
  const codePoints = [...prefix.slice(-4)]
  if (codePoints.length === 0) return prevChar
  const last = codePoints[codePoints.length - 1]
  if (VS_SINGLE.test(last) && codePoints.length >= 2) {
    return codePoints[codePoints.length - 2] + last
  }
  return last
}

/**
 * CJK-friendly `marked` `Tokenizer.emStrong` implementation following the CommonMark CJK-friendly
 * delimiter flanking rules.
 */
export function cjkEmStrong(
  tokenizer: Tokenizer,
  src: string,
  maskedSrc: string,
  prevChar = '',
): Tokens.Em | Tokens.Strong | undefined {
  const rules = tokenizer.options.gfm ? GFM_RULES : NORMAL_RULES
  let match = rules.emStrongLDelim.exec(src)
  if (!match || (!match[1] && !match[2] && !match[3] && !match[4])) return

  const prev = prevContext(maskedSrc, src, prevChar)
  if (match[4] && prev.match(tokenizer.rules.other.unicodeAlphaNumeric)) return
  if ((match[1] || match[3]) && prev && !rules.prevAllowsPunctOpen.test(prev)) return

  const lLength = [...match[0]].length - 1
  let delimTotal = lLength
  let midDelimTotal = 0

  const endReg = match[0][0] === '*' ? rules.emStrongRDelimAst : tokenizer.rules.inline.emStrongRDelimUnd
  endReg.lastIndex = 0
  const searchSrc = maskedSrc.slice(-1 * src.length + lLength)

  while ((match = endReg.exec(searchSrc)) !== null) {
    const rDelim =
      match[1] || match[2] || match[3] || match[4] || match[5] || match[6] || match[7] || match[8]
    if (!rDelim) continue

    let rLength = rDelim.length
    if (match[3] || match[4] || match[5]) {
      delimTotal += rLength
      continue
    }
    if ((match[6] || match[7] || match[8]) && lLength % 3 && !((lLength + rLength) % 3)) {
      midDelimTotal += rLength
      continue
    }

    delimTotal -= rLength
    if (delimTotal > 0) continue

    rLength = Math.min(rLength, rLength + delimTotal + midDelimTotal)
    const prefixUtf16 = match[0].length - rDelim.length
    const raw = src.slice(0, lLength + match.index + prefixUtf16 + rLength)

    if (Math.min(lLength, rLength) % 2) {
      const text = raw.slice(1, -1)
      return { type: 'em', raw, text, tokens: tokenizer.lexer.inlineTokens(text) }
    }
    const text = raw.slice(2, -2)
    return { type: 'strong', raw, text, tokens: tokenizer.lexer.inlineTokens(text) }
  }
}

/**
 * CJK-friendly `marked` `Tokenizer.del` implementation for GFM strikethrough (`~~...~~`).
 */
export function cjkDel(
  tokenizer: Tokenizer,
  src: string,
  maskedSrc: string,
  prevChar = '',
): Tokens.Del | undefined {
  if (!tokenizer.options.gfm) return
  const rules = GFM_RULES
  let match = rules.delLDelim.exec(src)
  if (!match) return

  const prev = prevContext(maskedSrc, src, prevChar)
  if (match[1] && prev && !rules.prevAllowsDelPunctOpen.test(prev)) return

  const lLength = [...match[0]].length - 1
  let delimTotal = lLength

  const endReg = rules.delRDelim
  endReg.lastIndex = 0
  const searchSrc = maskedSrc.slice(-1 * src.length + lLength)

  while ((match = endReg.exec(searchSrc)) !== null) {
    const rDelim =
      match[1] || match[2] || match[3] || match[4] || match[5] || match[6] || match[7] || match[8]
    if (!rDelim) continue

    let rLength = rDelim.length
    if (rLength !== lLength) continue

    if (match[3] || match[4] || match[5]) {
      delimTotal += rLength
      continue
    }

    delimTotal -= rLength
    if (delimTotal > 0) continue

    rLength = Math.min(rLength, rLength + delimTotal)
    const prefixUtf16 = match[0].length - rDelim.length
    const raw = src.slice(0, lLength + match.index + prefixUtf16 + rLength)
    const text = raw.slice(lLength, -lLength)
    return { type: 'del', raw, text, tokens: tokenizer.lexer.inlineTokens(text) }
  }
}

/**
 * Creates an isolated `Marked` instance configured with CJK-friendly `emStrong` and `del`
 * tokenizers, suitable for passing to `@tiptap/markdown` without mutating the global `marked`
 * singleton.
 */
export function createCjkMarked(): typeof marked {
  return new Marked({
    tokenizer: {
      emStrong(src, maskedSrc, prevChar) {
        return cjkEmStrong(this, src, maskedSrc, prevChar)
      },
      del(src, maskedSrc, prevChar) {
        return cjkDel(this, src, maskedSrc, prevChar)
      },
    },
  }) as unknown as typeof marked
}
