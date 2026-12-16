import { render } from '@/test/render'
import { describe, expect, it } from 'vitest'
import { highlightSegments, parseHighlightTerms } from './search-highlight'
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
