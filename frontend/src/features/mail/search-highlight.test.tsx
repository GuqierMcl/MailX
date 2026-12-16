import { render } from '@/test/render'
import { describe, expect, it } from 'vitest'
import { highlightSegments, parseHighlightTerms, trimLeadingToFirstHit } from './search-highlight'
import { HighlightText } from './search-highlight-text'

describe('parseHighlightTerms and highlightSegments', () => {
  it('returns a stable empty singleton for blank queries and null segments on misses', () => {
    const a = parseHighlightTerms('')
    const b = parseHighlightTerms('   \u3000  ')
    expect(a).toBe(b)
    expect(a).toHaveLength(0)
    expect(highlightSegments('Hello world', a)).toBeNull()
    expect(highlightSegments('Hello world', parseHighlightTerms('absent'))).toBeNull()
  })

  it('matches case-insensitively, folds full-width ASCII, and groups quoted phrases', () => {
    const terms = parseHighlightTerms('Ｑ４ "项目 进度" 发票')
    const segments = highlightSegments('【Q4】项目 进度确认与电子发票', terms)
    expect(segments).toEqual([
      { text: '【', hit: false },
      { text: 'Q4', hit: true },
      { text: '】', hit: false },
      { text: '项目 进度', hit: true },
      { text: '确认与电子', hit: false },
      { text: '发票', hit: true },
    ])
  })

  it('merges overlapping and adjacent hits without duplicating characters', () => {
    const terms = parseHighlightTerms('报销 销单 发票')
    const segments = highlightSegments('报销单发票', terms)
    expect(segments).toEqual([{ text: '报销单发票', hit: true }])
  })

  it('preserves Unicode surrogate pairs, avoids tearing NFD accents, and handles Turkish dotted I safely', () => {
    // Emoji surrogate pairs stay intact.
    const emojiTerms = parseHighlightTerms('🚀 launch')
    expect(highlightSegments('Ready 🚀 Launch!', emojiTerms)).toEqual([
      { text: 'Ready ', hit: false },
      { text: '🚀', hit: true },
      { text: ' ', hit: false },
      { text: 'Launch', hit: true },
      { text: '!', hit: false },
    ])

    // Searching base "e" does not tear NFD "e\u0301" apart.
    expect(highlightSegments('cafe\u0301', parseHighlightTerms('e'))).toBeNull()
    expect(highlightSegments('cafe\u0301', parseHighlightTerms('caf'))).toEqual([
      { text: 'caf', hit: true },
      { text: 'e\u0301', hit: false },
    ])

    // Turkish dotted uppercase İ (U+0130) lowercases to 2 code points in JS; 1-to-1 folding prevents index drift.
    expect(highlightSegments('İstanbul report', parseHighlightTerms('report'))).toEqual([
      { text: 'İstanbul ', hit: false },
      { text: 'report', hit: true },
    ])

    // Emoji skin-tone modifiers and ZWJ sequences are never torn apart at leading or trailing boundaries.
    expect(highlightSegments('👋🏽 hello', parseHighlightTerms('👋'))).toBeNull()
    expect(highlightSegments('👋🏽 hello', parseHighlightTerms('👋🏽'))).toEqual([
      { text: '👋🏽', hit: true },
      { text: ' hello', hit: false },
    ])
    expect(highlightSegments('👨‍💻 dev', parseHighlightTerms('👨'))).toBeNull()
    expect(highlightSegments('👨‍💻 dev', parseHighlightTerms('💻'))).toBeNull()
    expect(highlightSegments('👨‍💻 dev', parseHighlightTerms('👨‍💻'))).toEqual([
      { text: '👨‍💻', hit: true },
      { text: ' dev', hit: false },
    ])

    // Quoted phrases preserve internal multi-space sequences to match Rust `parse_query`.
    expect(highlightSegments('foo  bar baz', parseHighlightTerms('"foo  bar"'))).toEqual([
      { text: 'foo  bar', hit: true },
      { text: ' baz', hit: false },
    ])
  })

  it('caps oversized queries gracefully without throwing and renders plain text without extra wrappers on miss', () => {
    const huge = Array.from({ length: 24 }, (_, i) => `term${i}`).join(' ') + ' '.repeat(300)
    const terms = parseHighlightTerms(huge)
    expect(terms.length).toBeLessThanOrEqual(16)

    const { container, rerender } = render(<p><HighlightText text="Plain body" terms={parseHighlightTerms('miss')} /></p>)
    expect(container.querySelector('mark')).toBeNull()
    expect(container.querySelector('span')).toBeNull()
    expect(container.textContent).toBe('Plain body')

    rerender(<p><HighlightText text="Plain body" terms={parseHighlightTerms('body')} /></p>)
    const mark = container.querySelector('mark')!
    expect(mark.textContent).toBe('body')
    expect(mark).not.toHaveClass('border')
  })
})

describe('trimLeadingToFirstHit', () => {
  it('trims long leading CJK context for one-line previews without double ellipsis while keeping short prefixes intact', () => {
    const longSnippet = [
      { text: '…orce 官方账号 微信公众号 视频号 隐私政策 退订及管理您的', hit: false },
      { text: '订阅', hit: true },
      { text: '偏好设置…', hit: false },
    ]
    const oneLine = trimLeadingToFirstHit(longSnippet, 'one')
    expect(oneLine[0].hit).toBe(false)
    expect(oneLine[0].text.startsWith('…')).toBe(true)
    expect(oneLine[0].text.startsWith('……')).toBe(false)
    expect(Array.from(oneLine[0].text).length).toBeLessThanOrEqual(9) // '…' + <= 8 CJK chars
    expect(oneLine[1]).toEqual({ text: '订阅', hit: true })
    expect(oneLine[2]).toEqual({ text: '偏好设置…', hit: false })

    // Short prefix stays untouched.
    const shortSnippet = [
      { text: 'Apple ', hit: false },
      { text: '订阅', hit: true },
      { text: '续期', hit: false },
    ]
    expect(trimLeadingToFirstHit(shortSnippet, 'one')).toBe(shortSnippet)
  })

  it('shrinks leading context further when the matched phrase itself is long', () => {
    const longHitSnippet = [
      { text: '这是一段很长的前导说明文字请仔细阅读后确认您的', hit: false },
      { text: '立即升级以重新激活您的', hit: true },
      { text: '账户', hit: false },
    ]
    const trimmed = trimLeadingToFirstHit(longHitSnippet, 'one')
    // Hit is 22 half-width units (11 CJK chars); capacity 32 leaves 10 units (5 CJK chars) + '…'.
    expect(trimmed[0].text).toBe('…后确认您的')
    expect(trimmed[1]).toEqual({ text: '立即升级以重新激活您的', hit: true })
  })

  it('never splits composite Emoji or Regional Indicator flags and snaps nearby ASCII word boundaries', () => {
    const emojiSnippet = [
      { text: 'prefix text 🇨🇳👋🏽👨‍💻 你好世界', hit: false },
      { text: '订阅', hit: true },
    ]
    const emojiTrimmed = trimLeadingToFirstHit(emojiSnippet, 'one')
    expect(emojiTrimmed[0].text.startsWith('…')).toBe(true)
    // No orphaned ZWJ, skin-tone modifier, or lone regional indicator.
    expect(emojiTrimmed[0].text).not.toMatch(/^…(?:\u200D|\p{Emoji_Modifier})/u)
    expect([...emojiTrimmed[0].text.matchAll(/\p{Regional_Indicator}/gu)].length % 2).toBe(0)

    const englishSnippet = [
      { text: 'some extraordinary preamble text before the ', hit: false },
      { text: 'invoice', hit: true },
    ]
    const englishTrimmed = trimLeadingToFirstHit(englishSnippet, 'one')
    // 'some extraordinary preamble text before the ' cut at 16 units is 'text before the ' (or snapped cleanly on word boundary).
    expect(englishTrimmed[0].text).toBe('…text before the ')
    expect(englishTrimmed[1]).toEqual({ text: 'invoice', hit: true })
  })
})
