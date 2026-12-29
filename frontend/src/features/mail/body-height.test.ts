import { describe, expect, it } from 'vitest'
import { MAX_AUTO_HEIGHT, bodyHeightCacheKey, clearBodyHeightCache, getCachedBodyHeight, rememberBodyHeight } from './body-height'

const STORAGE_KEY = 'mailx.bodyHeights.v1'

describe('remembered body heights', () => {
  it('survive a restart: a new client starts with the heights measured before', () => {
    const before = {}
    rememberBodyHeight(before, bodyHeightCacheKey('one'), 321.2)
    rememberBodyHeight(before, bodyHeightCacheKey('two', 'en'), 640)
    const after = {}
    expect(getCachedBodyHeight(after, bodyHeightCacheKey('one'))).toBe(322)
    expect(getCachedBodyHeight(after, bodyHeightCacheKey('two', 'en'))).toBe(640)
    expect(getCachedBodyHeight(after, bodyHeightCacheKey('three'))).toBeNull()

    clearBodyHeightCache(after)
    expect(getCachedBodyHeight(after, bodyHeightCacheKey('one'))).toBeNull()
    expect(getCachedBodyHeight({}, bodyHeightCacheKey('one'))).toBeNull()
  })

  it('ignores stored entries that are not plausible heights', () => {
    localStorage.setItem(STORAGE_KEY, JSON.stringify([
      ['one:orig', 300], ['bad\u0001key', 300], ['tiny:orig', 3], ['huge:orig', MAX_AUTO_HEIGHT + 1],
      ['nan:orig', 'tall'], ['short'], 'junk',
    ]))
    const client = {}
    expect(getCachedBodyHeight(client, 'one:orig')).toBe(300)
    for (const key of ['bad\u0001key', 'tiny:orig', 'huge:orig', 'nan:orig', 'short']) {
      expect(getCachedBodyHeight(client, key)).toBeNull()
    }
  })

  it('starts empty when the stored value is unreadable', () => {
    localStorage.setItem(STORAGE_KEY, '{not json')
    expect(getCachedBodyHeight({}, 'one:orig')).toBeNull()
    rememberBodyHeight({}, 'one:orig', 200)
    expect(JSON.parse(localStorage.getItem(STORAGE_KEY) ?? '[]')).toContainEqual(['one:orig', 200])
  })

  it('separates folded and expanded quote height cache entries while keeping default keys unchanged', () => {
    expect(bodyHeightCacheKey('one')).toBe('one:orig')
    expect(bodyHeightCacheKey('one', undefined, undefined, true)).toBe('one:orig')
    expect(bodyHeightCacheKey('one', undefined, undefined, false)).toBe('one:orig:expanded')
    expect(bodyHeightCacheKey('one', 'en', 'quote', false)).toBe('one:en:bilingual:quote:expanded')

    const client = {}
    rememberBodyHeight(client, bodyHeightCacheKey('one', undefined, undefined, true), 240)
    rememberBodyHeight(client, bodyHeightCacheKey('one', undefined, undefined, false), 1200)
    expect(getCachedBodyHeight(client, bodyHeightCacheKey('one', undefined, undefined, true))).toBe(240)
    expect(getCachedBodyHeight(client, bodyHeightCacheKey('one', undefined, undefined, false))).toBe(1200)
  })
})
