import { describe, expect, it } from 'vitest'
import {
  hanPinyinInitials,
  hanPrimaryInitial,
  matchNameRange,
  matchesTextOrPinyinInitials,
} from './pinyin-match'

describe('pinyin-match', () => {
  it('maps CLDR edge characters accurately to their pinyin initial', () => {
    expect(hanPrimaryInitial('哈')).toBe('h')
    expect(hanPrimaryInitial('尔')).toBe('e')
    expect(hanPrimaryInitial('滨')).toBe('b')
    expect(hanPrimaryInitial('挖')).toBe('w')
    expect(hanPrimaryInitial('蛙')).toBe('w')
    expect(hanPrimaryInitial('吖')).toBe('a')
    expect(hanPrimaryInitial('喔')).toBe('o')
    expect(hanPrimaryInitial('呥')).toBe('r')
  })

  it('includes common polyphone initials', () => {
    expect(hanPinyinInitials('单')).toContain('s')
    expect(hanPinyinInitials('单')).toContain('d')
    expect(hanPinyinInitials('曾')).toContain('z')
    expect(hanPinyinInitials('曾')).toContain('c')
    expect(hanPinyinInitials('查')).toContain('z')
    expect(hanPinyinInitials('查')).toContain('c')
    expect(hanPinyinInitials('区')).toContain('o')
    expect(hanPinyinInitials('区')).toContain('q')
  })

  it('matches Chinese names by pinyin initials and returns exact UTF-16 ranges', () => {
    expect(matchNameRange('张三', 'zs')).toEqual([0, 2])
    expect(matchNameRange('王晓明', 'wxm')).toEqual([0, 3])
    expect(matchNameRange('王晓明', 'xm')).toEqual([1, 3])
    expect(matchNameRange('哈尔滨办事处', 'heb')).toEqual([0, 3])
    expect(matchNameRange('青蛙', 'qw')).toEqual([0, 2])
    expect(matchNameRange('单雄信', 'sxx')).toEqual([0, 3])
    expect(matchNameRange('单雄信', 'dxx')).toEqual([0, 3])
    expect(matchNameRange('曾国藩', 'zgf')).toEqual([0, 3])
    expect(matchNameRange('曾国藩', 'cgf')).toEqual([0, 3])
    expect(matchNameRange('查理', 'zl')).toEqual([0, 2])
    expect(matchNameRange('查理', 'cl')).toEqual([0, 2])
    expect(matchNameRange('区先生', 'oxs')).toEqual([0, 3])
    expect(matchNameRange('区先生', 'qxs')).toEqual([0, 3])
  })

  it('skips intra-name separators without including trailing suffixes', () => {
    expect(matchNameRange('华东-采购', 'hdcg')).toEqual([0, 5])
    expect(matchNameRange('华东- 采购', 'hdcg')).toEqual([0, 6])
    expect(matchNameRange('华东---采购', 'hdcg')).toBeNull()
    expect(matchNameRange('欧阳·娜娜', 'oynn')).toEqual([0, 5])
    expect(matchNameRange('张三（财务）', 'zs')).toEqual([0, 2])
    expect(matchNameRange('AI研发', 'aiyf')).toEqual([0, 4])
    expect(matchNameRange('王晓明', 'wm')).toBeNull()
  })

  it('handles long separator runs safely without stack overflow', () => {
    expect(matchNameRange(`张${'-'.repeat(4000)}三`, 'zs')).toBeNull()
    expect(matchNameRange(`${'-'.repeat(4000)}张三`, 'zs')).toEqual([4000, 4002])
  })

  it('computes UTF-16 offsets accurately around surrogate pairs and case-folding expansions', () => {
    expect(matchNameRange('😀张三', 'zs')).toEqual([2, 4])
    expect(matchNameRange('İ张', '张')).toEqual([1, 2])
    expect(matchNameRange('İ abc', 'abc')).toEqual([2, 5])
  })

  it('preserves English word-boundary matching rules', () => {
    expect(matchNameRange('Robert Stone', 'rob')).toEqual([0, 3])
    expect(matchNameRange('Robert Stone', 'stone')).toEqual([7, 12])
    expect(matchNameRange('Robert Stone', 'obert')).toBeNull()
  })

  it('supports loose substring or pinyin initial matching for local filters', () => {
    expect(matchesTextOrPinyinInitials('负责华东采购发票', 'hdcg')).toBe(true)
    expect(matchesTextOrPinyinInitials('负责华东采购发票', '采购')).toBe(true)
    expect(matchesTextOrPinyinInitials('Robert Stone', 'obert')).toBe(true)
    expect(matchesTextOrPinyinInitials('张三', 'ls')).toBe(false)
  })
})
