import { act, renderHook } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { DateSearchFilter } from './date-search'
import { defaultBuiltinCategories } from './category-utils'
import { dateSearchLabel, localDateFromKey, localDayKey, parseCategorySearch, parseDateSearch, parseTagSearch, resolveDateSearch } from './date-search'
import { useLocalDate } from './use-local-date'

const now = new Date(2026, 10, 29, 14)

describe('natural date search', () => {
  it.each<[string, DateSearchFilter]>([
    ['今天', { kind: 'today' }], ['Yesterday', { kind: 'yesterday' }],
    ['本周', { kind: 'thisWeek' }], ['上周', { kind: 'lastWeek' }],
    ['更早', { kind: 'earlier' }], ['本月', { kind: 'thisMonth' }], ['last month', { kind: 'lastMonth' }],
    ['今年', { kind: 'thisYear' }], ['去年', { kind: 'lastYear' }],
    ['最近7天', { kind: 'lastDays', days: 7 }], ['近30天', { kind: 'lastDays', days: 30 }],
    ['Last 7 days', { kind: 'lastDays', days: 7 }],
    ['2026-10', { kind: 'month', month: '2026-10' }],
    ['2026年10月', { kind: 'month', month: '2026-10' }], ['10月', { kind: 'month', month: '2026-10' }],
    ['2026-10-15', { kind: 'day', day: '2026-10-15' }],
    ['10月15日', { kind: 'day', day: '2026-10-15' }], ['2025年', { kind: 'year', year: '2025' }],
    ['10月1日之后', { kind: 'after', startDay: '2026-10-01' }],
    ['10月1日以后', { kind: 'after', startDay: '2026-10-01' }],
    ['after 2026-10-01', { kind: 'after', startDay: '2026-10-01' }],
    ['10月15日之前', { kind: 'before', endDay: '2026-10-15' }],
    ['BEFORE 2026-10-15', { kind: 'before', endDay: '2026-10-15' }],
    ['10月1日到10月15日', { kind: 'range', startDay: '2026-10-01', endDay: '2026-10-15' }],
    ['2026-10-01..2026-10-15', { kind: 'range', startDay: '2026-10-01', endDay: '2026-10-15' }],
  ])('recognizes %s', (input, date) => {
    expect(parseDateSearch(input, now)).toEqual({ text: '', date })
  })

  it('retains words on either side of one expression', () => {
    expect(parseDateSearch('发票 上月', now)).toEqual({ text: '发票', date: { kind: 'lastMonth' } })
    expect(parseDateSearch('路线图 2026-10 初稿', now)).toEqual({ text: '路线图 初稿', date: { kind: 'month', month: '2026-10' } })
    expect(parseDateSearch('before 2024-02-29 invoice', now)).toEqual({ text: 'invoice', date: { kind: 'before', endDay: '2024-02-29' } })
  })

  it('only treats plausible four-digit numbers as bare years', () => {
    for (const number of ['8080', '2048', '1024', '1969', '2028']) {
      expect(parseDateSearch(number, now)).toBeNull()
      expect(parseDateSearch(number + '年', now)?.date).toEqual({ kind: 'year', year: number })
    }
    for (const year of ['1970', '2026', '2027']) {
      expect(parseDateSearch(year, now)?.date).toEqual({ kind: 'year', year })
    }
    expect(parseDateSearch('8080 今天', now)).toEqual({ text: '8080', date: { kind: 'today' } })
  })

  it('infers the previous year for yearless dates later in the calendar', () => {
    const january = new Date(2026, 0, 3)
    expect(parseDateSearch('12月31日', january)?.date).toEqual({ kind: 'day', day: '2025-12-31' })
    expect(parseDateSearch('12月', january)?.date).toEqual({ kind: 'month', month: '2025-12' })
    expect(parseDateSearch('1月4日之前', january)?.date).toEqual({ kind: 'before', endDay: '2025-01-04' })
    expect(parseDateSearch('1月3日', january)?.date).toEqual({ kind: 'day', day: '2026-01-03' })
    expect(parseDateSearch('1月', january)?.date).toEqual({ kind: 'month', month: '2026-01' })
    expect(parseDateSearch('2026年12月31日', january)?.date).toEqual({ kind: 'day', day: '2026-12-31' })
    expect(parseDateSearch('12月31日到1月2日', january)?.date).toEqual({
      kind: 'range', startDay: '2025-12-31', endDay: '2026-01-02',
    })
    expect(parseDateSearch('12月32日', january)).toBeNull()
    expect(parseDateSearch('2月29日', january)).toBeNull()
    expect(parseDateSearch('1月3日到1月2日', january)).toBeNull()
  })

  it.each(['近0天', 'last 99999999999999 days', '2026-02-29', '13月', '2月31日以后',
    '2026-01-03..2026-01-01', 'today yesterday', 'notoday', '2026-10-xx', '发票'])('leaves %s as literal text', (input) => {
    expect(parseDateSearch(input, now)).toBeNull()
  })

  it('labels rules in both UI languages', () => {
    expect(dateSearchLabel({ kind: 'lastMonth' }, 'zh-CN')).toBe('上月')
    expect(dateSearchLabel({ kind: 'lastDays', days: 7 }, 'en')).toBe('Last 7 days')
  })

  it('preserves four-digit local years when parsing and labeling January in year zero', () => {
    const first = localDateFromKey('0000-01-01')
    expect(parseDateSearch('1月1日', first)?.date).toEqual({ kind: 'day', day: '0000-01-01' })
    expect(parseDateSearch('1月', first)?.date).toEqual({ kind: 'month', month: '0000-01' })
    expect(dateSearchLabel({ kind: 'day', day: '0000-01-01' }, 'en')).toBe('0000-01-01')
  })
})

describe('local date bounds', () => {
  const at = (day: string | null) => day === null ? null : localDateFromKey(day).toISOString()
  it.each<[DateSearchFilter | null, string | null, string | null]>([
    [null, null, null],
    [{ kind: 'today' }, '2026-11-29', '2026-11-30'],
    [{ kind: 'yesterday' }, '2026-11-28', '2026-11-29'],
    [{ kind: 'thisWeek' }, '2026-11-23', '2026-11-30'],
    [{ kind: 'lastWeek' }, '2026-11-16', '2026-11-23'],
    [{ kind: 'earlier' }, null, '2026-11-16'],
    [{ kind: 'lastDays', days: 7 }, '2026-11-23', '2026-11-30'],
    [{ kind: 'month', month: '2024-02' }, '2024-02-01', '2024-03-01'],
    [{ kind: 'year', year: '0099' }, '0099-01-01', '0100-01-01'],
    [{ kind: 'range', startDay: '2024-02-28', endDay: '2024-02-29' }, '2024-02-28', '2024-03-01'],
    [{ kind: 'after', startDay: '2024-03-01' }, '2024-03-01', null],
    [{ kind: 'before', endDay: '2024-03-01' }, null, '2024-03-01'],
  ])('converts %o to a half-open interval', (filter, start, end) => {
    expect(resolveDateSearch(filter, now, 'monday')).toEqual({ receivedAfter: at(start), receivedBefore: at(end) })
  })

  it('uses an open upper bound when the end of the last year exceeds RFC 3339', () => {
    vi.stubEnv('TZ', 'UTC')
    try {
      expect(resolveDateSearch({ kind: 'year', year: '9999' }, now, 'sunday')).toEqual({
        receivedAfter: '9999-01-01T00:00:00.000Z', receivedBefore: null,
      })
    } finally {
      vi.unstubAllEnvs()
    }
  })

  it.each<[string, string, string | null]>([
    ['Etc/GMT-8', '0000-01-01T00:00:00.000Z', '9999-12-31T16:00:00.000Z'],
    ['Etc/GMT+8', '0000-01-01T08:00:00.000Z', null],
  ])('intersects an inclusive endpoint range with the UTC domain in %s', (zone, after, before) => {
    vi.stubEnv('TZ', zone)
    try {
      const parsed = parseDateSearch('0000-01-01..9999-12-31', now)
      expect(parsed?.date.kind).toBe('range')
      expect(resolveDateSearch(parsed?.date ?? null, now, 'monday')).toEqual({ receivedAfter: after, receivedBefore: before })
      expect(resolveDateSearch({ kind: 'before', endDay: '0000-01-01' }, now, 'monday')).toEqual({
        receivedAfter: null, receivedBefore: after,
      })
    } finally {
      vi.unstubAllEnvs()
    }
  })

  it('recomputes a stored rule as weeks, months and years change', () => {
    expect(resolveDateSearch({ kind: 'lastWeek' }, now, 'sunday').receivedAfter).toBe(at('2026-11-22'))
    const yearEnd = new Date(2026, 11, 31, 23, 59)
    const newYear = new Date(2027, 0, 1)
    for (const [kind, before, after] of [
      ['lastMonth', '2026-11-01', '2026-12-01'], ['thisYear', '2026-01-01', '2027-01-01'],
    ] as const) {
      expect(resolveDateSearch({ kind }, yearEnd, 'monday').receivedAfter).toBe(at(before))
      expect(resolveDateSearch({ kind }, newYear, 'monday').receivedAfter).toBe(at(after))
    }
  })

  it('includes exactly one local day across the autumn clock change', () => {
    vi.stubEnv('TZ', 'America/New_York')
    try {
      expect(resolveDateSearch({ kind: 'day', day: '2026-11-01' }, now, 'monday')).toEqual({
        receivedAfter: '2026-11-01T04:00:00.000Z', receivedBefore: '2026-11-02T05:00:00.000Z',
      })
    } finally {
      vi.unstubAllEnvs()
    }
  })
})

describe('local date clock', () => {
  afterEach(() => vi.useRealTimers())
  it('preserves its reference on repeated focus and refreshes for a new UTC offset', () => {
    vi.stubEnv('TZ', 'UTC')
    vi.useFakeTimers({ now: new Date('2026-11-24T12:00:00Z') })
    const { result, unmount } = renderHook(() => useLocalDate())
    try {
      const initial = result.current
      vi.setSystemTime(new Date('2026-11-24T13:00:00Z'))
      act(() => { window.dispatchEvent(new Event('focus')) })
      act(() => { document.dispatchEvent(new Event('visibilitychange')) })
      expect(result.current).toBe(initial)

      vi.stubEnv('TZ', 'America/New_York')
      act(() => { window.dispatchEvent(new Event('focus')) })
      expect(localDayKey(result.current)).toBe('2026-11-24')
      expect(result.current.getTimezoneOffset()).toBe(300)
      expect(result.current).not.toBe(initial)
    } finally {
      unmount()
      vi.unstubAllEnvs()
    }
  })
  it('refreshes at local midnight and on focus after sleeping', () => {
    vi.useFakeTimers()
    vi.setSystemTime(new Date(2026, 11, 31, 23, 59, 59))
    const { result, unmount } = renderHook(() => useLocalDate())
    expect(localDayKey(result.current)).toBe('2026-12-31')
    act(() => vi.advanceTimersByTime(1000))
    expect(localDayKey(result.current)).toBe('2027-01-01')
    vi.setSystemTime(new Date(2027, 0, 5, 12))
    act(() => { window.dispatchEvent(new Event('focus')) })
    expect(localDayKey(result.current)).toBe('2027-01-05')
    unmount()
  })
})

describe('category search syntax', () => {
  const categories = [
    ...defaultBuiltinCategories(),
    {
      id: 'cat-research',
      isBuiltin: false,
      name: '学术',
      icon: 'academic' as const,
      color: '#7c3aed',
      sortOrder: 30,
      enabled: true,
      foldInFocused: true,
      muteNotifications: false,
      inboxUnreadCount: 0,
      inboxTotalCount: 0,
      createdAt: '2026-01-01T00:00:00Z',
      updatedAt: '2026-01-01T00:00:00Z',
    },
  ]

  it('extracts builtin and custom category tokens alongside keywords', () => {
    expect(parseCategorySearch('category:notifications invoice', categories)).toEqual({
      text: 'invoice',
      category: 'notifications',
    })
    expect(parseCategorySearch('论文 分类:学术', categories)).toEqual({
      text: '论文',
      category: 'cat-research',
    })
    expect(parseCategorySearch('分类：订阅 周刊', categories)).toEqual({
      text: '周刊',
      category: 'newsletters',
    })
  })

  it('ignores unknown or duplicate category tokens', () => {
    expect(parseCategorySearch('category:unknown hello', categories)).toBeNull()
    expect(parseCategorySearch('category:notifications 分类:学术', categories)).toBeNull()
  })
})

describe('tag search syntax', () => {
  const tags = [
    {
      id: 't-reply',
      name: '待回复',
      color: '#d97706',
      sortOrder: 0,
      unreadCount: 2,
      totalCount: 5,
      createdAt: '2026-01-01T00:00:00Z',
      updatedAt: '2026-01-01T00:00:00Z',
    },
    {
      id: 't-finance',
      name: '财务',
      color: '#2563eb',
      sortOrder: 1,
      unreadCount: 0,
      totalCount: 3,
      createdAt: '2026-01-01T00:00:00Z',
      updatedAt: '2026-01-01T00:00:00Z',
    },
    {
      id: 't-quarter',
      name: '季度 汇报',
      color: '#7c3aed',
      sortOrder: 2,
      unreadCount: 1,
      totalCount: 1,
      createdAt: '2026-01-01T00:00:00Z',
      updatedAt: '2026-01-01T00:00:00Z',
    },
  ]

  it('extracts single, multiple, Chinese-prefixed, and quoted tag tokens alongside keywords', () => {
    expect(parseTagSearch('tag:待回复 发票', tags)).toEqual({
      text: '发票',
      tagIds: ['t-reply'],
    })
    expect(parseTagSearch('tag:待回复 标签:财务 合同', tags)).toEqual({
      text: '合同',
      tagIds: ['t-reply', 't-finance'],
    })
    expect(parseTagSearch('标签："季度 汇报" tag:财务', tags)).toEqual({
      text: '',
      tagIds: ['t-quarter', 't-finance'],
    })
  })

  it('deduplicates repeated tag tokens and ignores unknown tags', () => {
    expect(parseTagSearch('tag:待回复 标签：待回复', tags)).toEqual({
      text: '',
      tagIds: ['t-reply'],
    })
    expect(parseTagSearch('tag:不存在 发票', tags)).toBeNull()
  })
})
