/**
 * Zero-dependency Chinese Pinyin initial & literal name matcher for frontend
 * local filtering and highlight fallback, built on `Intl.Collator('zh-CN-u-co-pinyin')`.
 */

// Exact CLDR `zh-CN-u-co-pinyin` first-letter boundary characters for Han
// ideographs in U+4E00..U+9FFF. Letters I, U, V have no Mandarin pinyin initials.
export const PINYIN_BOUNDARIES: readonly [string, string][] = [
  ['a', '吖'], ['b', '丷'], ['c', '嚓'], ['d', '咑'], ['e', '妸'], ['f', '发'],
  ['g', '旮'], ['h', '哈'], ['j', '丌'], ['k', '咔'], ['l', '垃'], ['m', '呣'],
  ['n', '拏'], ['o', '喔'], ['p', '妑'], ['q', '七'], ['r', '呥'], ['s', '仨'],
  ['t', '他'], ['w', '屲'], ['x', '夕'], ['y', '丫'], ['z', '帀'],
]

// Last Mandarin pinyin-collated character before unmapped/radical-sorted ideographs.
export const PINYIN_LAST_CHAR = '咗'

const MAX_CONSECUTIVE_SEPARATORS = 2
const MAX_PINYIN_QUERY_CHARS = 128

// Common Chinese polyphone surnames & business terms whose alternate readings
// start with a different initial than their CLDR primary collation order.
const POLYPHONE_INITIALS: Readonly<Record<string, string>> = {
  曾: 'zc',
  单: 'sdc',
  查: 'zc',
  区: 'oq',
  重: 'cz',
  长: 'cz',
  仇: 'qc',
  解: 'xj',
  乐: 'ly',
  翟: 'zd',
  覃: 'qt',
  沈: 'sc',
  尉: 'yw',
  万: 'wm',
  行: 'xh',
  朝: 'cz',
  厦: 'xs',
  调: 'td',
  传: 'cz',
  贾: 'jg',
  盛: 'sc',
  宿: 'sx',
  稽: 'jq',
  种: 'zc',
  阿: 'ae',
  艾: 'ay',
  卜: 'bp',
  参: 'cs',
  藏: 'cz',
  蕃: 'fbp',
  句: 'gj',
  卡: 'kq',
  秘: 'bm',
  奇: 'qj',
  强: 'qj',
  折: 'sz',
  省: 'sx',
  石: 'sd',
  汤: 'ts',
  系: 'xj',
  许: 'xh',
  於: 'wy',
  吁: 'xy',
  召: 'sz',
  殖: 'zs',
  属: 'sz',
  校: 'xj',
  率: 'ls',
  泊: 'bp',
  车: 'cj',
  给: 'gj',
  说: 'sy',
  提: 'td',
  降: 'jx',
  叶: 'yx',
}

const CJK_RE = /[\u1100-\u11ff\u2e80-\u2fdf\u3040-\u30ff\u3130-\u318f\u31f0-\u31ff\u3400-\u4dbf\u4e00-\u9fff\uac00-\ud7af\uf900-\ufaff\u{20000}-\u{3134f}]/u
const ALNUM_RE = /[\p{L}\p{N}]/u
const ASCII_LETTER_RE = /[a-z]/

let cachedPinyinCollator: Intl.Collator | null | undefined
const initialCache = new Map<string, string>()

export function getPinyinCollator(): Intl.Collator | null {
  if (cachedPinyinCollator !== undefined) return cachedPinyinCollator
  try {
    cachedPinyinCollator = new Intl.Collator('zh-CN-u-co-pinyin')
  } catch {
    cachedPinyinCollator = null
  }
  return cachedPinyinCollator
}

function isHanCodePoint(cp: number): boolean {
  return cp >= 0x4e00 && cp <= 0x9fff
}

/**
 * Primary lowercase pinyin initial (`'a'`..`'z'`) for a single Han character
 * according to `Intl.Collator('zh-CN-u-co-pinyin')`, or `null` when unavailable.
 */
export function hanPrimaryInitial(ch: string): string | null {
  const cp = ch.codePointAt(0) ?? 0
  if (!isHanCodePoint(cp)) return null
  const collator = getPinyinCollator()
  if (!collator) return null
  if (collator.compare(ch, PINYIN_BOUNDARIES[0][1]) < 0 || collator.compare(ch, PINYIN_LAST_CHAR) > 0) {
    return null
  }
  let bucket: string | null = null
  for (const [letter, boundary] of PINYIN_BOUNDARIES) {
    if (collator.compare(ch, boundary) >= 0) bucket = letter
    else break
  }
  return bucket
}

/**
 * All candidate lowercase pinyin initials for a Han character (primary CLDR
 * initial plus common polyphone readings).
 */
export function hanPinyinInitials(ch: string): string {
  const cached = initialCache.get(ch)
  if (cached !== undefined) return cached
  const primary = hanPrimaryInitial(ch)
  const extra = POLYPHONE_INITIALS[ch] ?? ''
  if (!primary && !extra) {
    initialCache.set(ch, '')
    return ''
  }
  let out = primary ?? ''
  for (const letter of extra) {
    if (!out.includes(letter)) out += letter
  }
  initialCache.set(ch, out)
  return out
}

type NameToken = {
  char: string
  lower: string
  utf16Start: number
  utf16End: number
  initials: string
  isAlnum: boolean
}

function tokenize(text: string): { tokens: NameToken[]; hasHan: boolean } {
  const tokens: NameToken[] = []
  let utf16 = 0
  let hasHan = false
  for (const char of text) {
    const start = utf16
    utf16 += char.length
    const initials = hanPinyinInitials(char)
    if (initials.length > 0) hasHan = true
    tokens.push({
      char,
      lower: char.toLowerCase(),
      utf16Start: start,
      utf16End: utf16,
      initials,
      isAlnum: ALNUM_RE.test(char),
    })
  }
  return { tokens, hasHan }
}

/**
 * Maps a `[matchStart, matchEnd)` span in `text.toLowerCase()` back to exact
 * UTF-16 code-unit offsets in `text`. Fast-paths when lowercasing did not
 * change length (nearly all strings) and handles expanding characters like `İ`.
 */
function lowerSpanToSourceRange(text: string, lowerLength: number, matchStart: number, matchEnd: number): [number, number] | null {
  if (lowerLength === text.length) return [matchStart, matchEnd]
  let lowerPos = 0
  let srcPos = 0
  let outStart = -1
  let outEnd = -1
  for (const char of text) {
    const srcStart = srcPos
    const srcEnd = srcPos + char.length
    const lowered = char.toLowerCase()
    const lStart = lowerPos
    const lEnd = lowerPos + lowered.length
    if (outStart < 0 && lStart <= matchStart && matchStart < lEnd) outStart = srcStart
    if (outEnd < 0 && lStart < matchEnd && matchEnd <= lEnd) {
      outEnd = srcEnd
      break
    }
    srcPos = srcEnd
    lowerPos = lEnd
  }
  return outStart >= 0 && outEnd > outStart ? [outStart, outEnd] : null
}

/**
 * Matches `query` against a display / group / company name and returns a UTF-16
 * `[start, end)` span in `text` for highlighting, or `null` when it does not match.
 *
 * Phase 1 preserves literal semantics: CJK-containing text matches anywhere;
 * non-CJK text matches at word starts (start or after whitespace, `.`, `-`, `_`).
 * Phase 2 matches Chinese Pinyin initials (including polyphones and skipping
 * up to two consecutive intra-name separators like `-`, `·`, spaces).
 */
export function matchNameRange(text: string, query: string): [number, number] | null {
  const term = query.trim().toLowerCase()
  if (!term || !text) return null

  const lower = text.toLowerCase()
  const hasCjk = CJK_RE.test(lower)
  if (hasCjk) {
    const at = lower.indexOf(term)
    if (at >= 0) return lowerSpanToSourceRange(text, lower.length, at, at + term.length)
  } else {
    for (let at = lower.indexOf(term); at >= 0; at = lower.indexOf(term, at + 1)) {
      if (at === 0 || /[\s.\-_]/u.test(lower[at - 1])) {
        return lowerSpanToSourceRange(text, lower.length, at, at + term.length)
      }
    }
  }

  if (!ASCII_LETTER_RE.test(term)) return null
  const queryChars = Array.from(term)
  const qLen = queryChars.length
  if (qLen > MAX_PINYIN_QUERY_CHARS) return null

  const { tokens, hasHan } = tokenize(text)
  if (!hasHan) return null

  const isSeparator = (tok: NameToken) => tok.initials.length === 0 && !tok.isAlnum
  let failed: Set<number> | null = null
  const stride = qLen + 1

  const dfs = (
    idx: number,
    qIdx: number,
    lastEnd: number,
    started: boolean,
  ): number | null => {
    if (qIdx >= qLen) return lastEnd
    if (idx >= tokens.length) return null
    const memoKey = idx * stride + qIdx
    if (started && failed?.has(memoKey)) return null

    const tok = tokens[idx]
    const wanted = queryChars[qIdx]

    if (tok.initials.length > 0) {
      if (tok.lower === wanted || tok.initials.includes(wanted)) {
        const res = dfs(idx + 1, qIdx + 1, tok.utf16End, true)
        if (res !== null) return res
      }
    } else if (tok.isAlnum) {
      if (tok.lower === wanted) {
        const res = dfs(idx + 1, qIdx + 1, tok.utf16End, true)
        if (res !== null) return res
      }
    } else if (started) {
      if (tok.lower === wanted) {
        const res = dfs(idx + 1, qIdx + 1, tok.utf16End, true)
        if (res !== null) return res
      }
      // Advance across a bounded separator run iteratively so recursion depth
      // stays strictly bounded by `qLen`.
      let nextIdx = idx
      let skipped = 0
      while (nextIdx < tokens.length && skipped < MAX_CONSECUTIVE_SEPARATORS && isSeparator(tokens[nextIdx])) {
        nextIdx += 1
        skipped += 1
      }
      if (nextIdx > idx && nextIdx < tokens.length && !isSeparator(tokens[nextIdx])) {
        const res = dfs(nextIdx, qIdx, lastEnd, true)
        if (res !== null) return res
      }
    }

    if (started) {
      failed ??= new Set()
      failed.add(memoKey)
    }
    return null
  }

  for (let startIdx = 0; startIdx < tokens.length; startIdx++) {
    const tok = tokens[startIdx]
    const canStart = tok.initials.length > 0
      || (tok.isAlnum && (startIdx === 0 || !tokens[startIdx - 1].isAlnum))
    if (!canStart) continue
    const end = dfs(startIdx, 0, tok.utf16Start, false)
    if (end !== null) return [tok.utf16Start, end]
  }

  return null
}

/**
 * Loose matcher for local contact / group / company filtering: matches
 * case-insensitive substrings OR Chinese Pinyin initials.
 */
export function matchesTextOrPinyinInitials(text: string, query: string): boolean {
  const term = query.trim().toLowerCase()
  if (!term) return true
  if (!text) return false
  return text.toLowerCase().includes(term) || matchNameRange(text, term) !== null
}
