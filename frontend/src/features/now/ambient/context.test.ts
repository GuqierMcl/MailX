import { describe, expect, it } from 'vitest'
import { buildAmbientContext } from './context'
import {
  ambientOccasionKey,
  ambientOccasionOn,
  hemisphereForTimeZone,
  regionFromTimeZone,
  seasonForDate,
} from './occasions'

describe('regionFromTimeZone', () => {
  it('maps major IANA time zones to expected holiday regions', () => {
    expect(regionFromTimeZone('Asia/Shanghai')).toBe('CN')
    expect(regionFromTimeZone('Asia/Taipei')).toBe('CN')
    expect(regionFromTimeZone('America/New_York')).toBe('US')
    expect(regionFromTimeZone('America/Toronto')).toBe('CA')
    expect(regionFromTimeZone('Europe/London')).toBe('GB')
    expect(regionFromTimeZone('Europe/Paris')).toBe('FR')
    expect(regionFromTimeZone('Europe/Berlin')).toBe('DE')
    expect(regionFromTimeZone('Europe/Madrid')).toBe('EU')
    expect(regionFromTimeZone('Asia/Tokyo')).toBe('JP')
    expect(regionFromTimeZone('Asia/Seoul')).toBe('KR')
    expect(regionFromTimeZone('Asia/Singapore')).toBe('SG')
    expect(regionFromTimeZone('Australia/Sydney')).toBe('AU')
    expect(regionFromTimeZone('Asia/Kolkata')).toBe('IN')
    expect(regionFromTimeZone('UTC')).toBe('GLOBAL')
  })
})

describe('seasonForDate & hemisphereForTimeZone', () => {
  it('flips seasons between northern and southern hemispheres', () => {
    const january = new Date('2026-01-20T12:00:00Z')
    const july = new Date('2026-07-15T12:00:00Z')
    expect(hemisphereForTimeZone('Asia/Shanghai')).toBe('north')
    expect(hemisphereForTimeZone('Australia/Sydney')).toBe('south')
    expect(seasonForDate(january, 'Asia/Shanghai')).toBe('winter')
    expect(seasonForDate(july, 'Asia/Shanghai')).toBe('summer')
    expect(seasonForDate(january, 'Australia/Sydney')).toBe('summer')
    expect(seasonForDate(july, 'Australia/Sydney')).toBe('winter')
  })
})

describe('ambientOccasionOn (time-zone aware)', () => {
  it('resolves Chinese solar terms and traditional festivals in Asia/Shanghai regardless of UI language', () => {
    expect(ambientOccasionOn(new Date('2026-01-20T04:00:00Z'), 'en', 'Asia/Shanghai')).toEqual({
      kind: 'solarTerm',
      term: 'dahan',
    })
    expect(ambientOccasionOn(new Date('2026-02-16T04:00:00Z'), 'en', 'Asia/Shanghai')).toEqual({
      kind: 'holiday',
      holiday: 'springFestivalEve',
    })
    expect(ambientOccasionOn(new Date('2026-02-17T04:00:00Z'), 'en', 'Asia/Shanghai')).toEqual({
      kind: 'holiday',
      holiday: 'springFestival',
    })
    expect(ambientOccasionOn(new Date('2026-10-01T04:00:00Z'), 'zh-CN', 'Asia/Shanghai')).toEqual({
      kind: 'holiday',
      holiday: 'nationalDayCN',
    })
  })

  it('resolves US, Canadian, European, Japanese, and Australian regional holidays from the time zone', () => {
    expect(ambientOccasionOn(new Date('2026-07-04T16:00:00Z'), 'en', 'America/New_York')).toEqual({
      kind: 'holiday',
      holiday: 'independenceDayUS',
    })
    expect(ambientOccasionOn(new Date('2026-11-26T17:00:00Z'), 'en', 'America/New_York')).toEqual({
      kind: 'holiday',
      holiday: 'thanksgivingUS',
    })
    expect(ambientOccasionOn(new Date('2026-07-01T16:00:00Z'), 'en', 'America/Toronto')).toEqual({
      kind: 'holiday',
      holiday: 'canadaDay',
    })
    expect(ambientOccasionOn(new Date('2026-10-12T16:00:00Z'), 'en', 'America/Toronto')).toEqual({
      kind: 'holiday',
      holiday: 'thanksgivingCA',
    })
    expect(ambientOccasionOn(new Date('2026-07-14T12:00:00Z'), 'en', 'Europe/Paris')).toEqual({
      kind: 'holiday',
      holiday: 'bastilleDay',
    })
    expect(ambientOccasionOn(new Date('2026-04-05T12:00:00Z'), 'en', 'Europe/Paris')).toEqual({
      kind: 'holiday',
      holiday: 'easter',
    })
    expect(ambientOccasionOn(new Date('2026-05-05T03:00:00Z'), 'en', 'Asia/Tokyo')).toEqual({
      kind: 'holiday',
      holiday: 'childrenDayJP',
    })
    expect(ambientOccasionOn(new Date('2026-01-26T02:00:00Z'), 'en', 'Australia/Sydney')).toEqual({
      kind: 'holiday',
      holiday: 'australiaDay',
    })
  })

  it('uses the calendar date in the target time zone at UTC day boundaries', () => {
    // 2026-01-19T18:00:00Z is already 2026-01-20 02:00 in Asia/Shanghai (大寒),
    // while it is still 2026-01-19 10:00 in America/Los_Angeles.
    const instant = new Date('2026-01-19T18:00:00Z')
    expect(ambientOccasionOn(instant, 'zh-CN', 'Asia/Shanghai')).toEqual({
      kind: 'solarTerm',
      term: 'dahan',
    })
    expect(ambientOccasionOn(instant, 'en', 'America/Los_Angeles')).toBeNull()
  })

  it('shows astronomical equinoxes and solstices globally even outside Chinese locales', () => {
    expect(ambientOccasionOn(new Date('2026-06-21T16:00:00Z'), 'en', 'America/New_York')).toEqual({
      kind: 'solarTerm',
      term: 'xiazhi',
    })
    expect(ambientOccasionKey({ kind: 'solarTerm', term: 'dahan' })).toBe('solarTerm:dahan')
    expect(ambientOccasionKey({ kind: 'holiday', holiday: 'thanksgivingUS' })).toBe('holiday:thanksgivingUS')
  })
})

describe('buildAmbientContext', () => {
  it('produces a complete, timezone-consistent snapshot for any scene to consume', () => {
    // 2026-01-19T18:00:00Z -> 2026-01-20 02:00 (Tuesday) in Asia/Shanghai; 2026-01-19 10:00 (Monday) in America/Los_Angeles
    const instant = new Date('2026-01-19T18:00:00Z')

    const shanghai = buildAmbientContext(instant, 'zh-CN', 'Asia/Shanghai')
    expect(shanghai).toMatchObject({
      dayKey: '2026-01-20',
      hour: 2,
      weekday: 2,
      timeZone: 'Asia/Shanghai',
      hemisphere: 'north',
      region: 'CN',
      segment: 'night',
      season: 'winter',
      occasion: { kind: 'solarTerm', term: 'dahan' },
      occasionKey: 'solarTerm:dahan',
      language: 'zh-CN',
    })

    const losAngeles = buildAmbientContext(instant, 'en', 'America/Los_Angeles')
    expect(losAngeles).toMatchObject({
      dayKey: '2026-01-19',
      hour: 10,
      weekday: 1,
      timeZone: 'America/Los_Angeles',
      hemisphere: 'north',
      region: 'US',
      segment: 'morning',
      season: 'winter',
      occasion: null,
      occasionKey: null,
      language: 'en',
    })

    const sydney = buildAmbientContext(instant, 'en', 'Australia/Sydney')
    expect(sydney).toMatchObject({
      dayKey: '2026-01-20',
      hemisphere: 'south',
      region: 'AU',
      season: 'summer',
    })
  })
})
