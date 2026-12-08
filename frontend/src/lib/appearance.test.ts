import { afterEach, describe, expect, it } from 'vitest'
import {
  DEFAULT_APPEARANCE,
  accentForeground,
  applyAppearance,
  cacheAppearance,
  cachedAppearance,
  defaultInterfaceFonts,
  fontFamilyCss,
  parseFontFamilies,
} from './appearance'

const root = () => document.documentElement

afterEach(() => {
  localStorage.clear()
  root().className = ''
  root().removeAttribute('style')
})

describe('font families', () => {
  it('splits on commas, trims, unquotes and drops empty entries', () => {
    expect(parseFontFamilies(` "SF Pro Text" , 'PingFang SC',, system-ui `)).toEqual(['SF Pro Text', 'PingFang SC', 'system-ui'])
    expect(parseFontFamilies(' , ')).toEqual([])
  })

  it('uses the platform default stack only when the user list is empty', () => {
    expect(fontFamilyCss('', defaultInterfaceFonts('macos'))).toMatch(/^"Inter Variable", "PingFang SC", .*system-ui, sans-serif$/)
    expect(fontFamilyCss('', defaultInterfaceFonts('windows'))).toMatch(/^"Inter Variable", "Microsoft YaHei UI", "Microsoft YaHei", "PingFang SC", .*system-ui, sans-serif$/)
    expect(fontFamilyCss(' ,, ')).toBe(fontFamilyCss(''))
  })

  it('keeps an explicit generic fallback chain as written', () => {
    expect(fontFamilyCss('LXGW WenKai, Georgia, serif')).toBe('"LXGW WenKai", "Georgia", serif')
  })

  it('appends deduplicated platform CJK fallbacks when a custom font has no generic family', () => {
    const win = defaultInterfaceFonts('windows')
    expect(fontFamilyCss('Segoe UI', win)).toBe(
      '"Segoe UI", "Inter Variable", "Microsoft YaHei UI", "Microsoft YaHei", "PingFang SC", "Hiragino Sans GB", "Noto Sans CJK SC", "Noto Sans SC", "Source Han Sans SC", system-ui, sans-serif',
    )
    // Picking a family already in the platform stack moves it to the front without duplicating it.
    expect(fontFamilyCss('Noto Sans SC', win)).toBe(
      '"Noto Sans SC", "Inter Variable", "Microsoft YaHei UI", "Microsoft YaHei", "PingFang SC", "Hiragino Sans GB", "Noto Sans CJK SC", "Source Han Sans SC", system-ui, sans-serif',
    )
    expect(fontFamilyCss('Noto Sans SC', [])).toBe('"Noto Sans SC", sans-serif')
  })

  it('never emits a name that could break out of its quotes', () => {
    expect(fontFamilyCss('Inter, a"b, c\\d', [])).toBe('"Inter", sans-serif')
    expect(fontFamilyCss('Inter, a"b, c\\d')).not.toMatch(/a"b|c\\d/)
  })
})

describe('applyAppearance', () => {
  it('applies the theme, accent, font and size, and resets them', () => {
    applyAppearance({ ...DEFAULT_APPEARANCE, theme: 'dark', accentColor: '#facc15', interfaceFont: 'Georgia', fontSize: 'large' })
    expect(root()).toHaveClass('dark')
    expect(root().style.getPropertyValue('--primary')).toBe('#facc15')
    expect(root().style.getPropertyValue('--mail-selection-accent')).toBe('#facc15')
    expect(root().style.getPropertyValue('--primary-foreground')).toBe('#171717')
    expect(root().style.getPropertyValue('--app-font-sans')).toBe(fontFamilyCss('Georgia'))
    expect(root().style.getPropertyValue('--app-font-sans')).toMatch(/^"Georgia", "Inter Variable", .*system-ui, sans-serif$/)
    expect(root().style.fontSize).toBe('17px')

    applyAppearance(DEFAULT_APPEARANCE)
    expect(root()).not.toHaveClass('dark')
    expect(root().style.getPropertyValue('--primary')).toBe('')
    expect(root().style.getPropertyValue('--mail-selection-accent')).toBe('')
    expect(root().style.fontSize).toBe('')
  })

  it('picks readable text for light and dark accents', () => {
    expect(accentForeground('#1d4ed8')).toBe('#ffffff')
    expect(accentForeground('#fde047')).toBe('#171717')
  })

  it.each([
    { theme: 'light', accentColor: '#ffffff' },
    { theme: 'dark', accentColor: '#000000' },
    { theme: 'light', accentColor: '#808080' },
    { theme: 'dark', accentColor: '#6b7280' },
    { theme: 'light', accentColor: '#ffff70' },
    { theme: 'dark', accentColor: '#220000' },
  ] as const)('keeps a visible selection fallback for $accentColor in $theme mode without changing the chosen accent', (appearance) => {
    applyAppearance({ ...DEFAULT_APPEARANCE, accentColor: '#2563eb' })
    expect(root().style.getPropertyValue('--mail-selection-accent')).toBe('#2563eb')

    applyAppearance({ ...DEFAULT_APPEARANCE, ...appearance })
    expect(root().style.getPropertyValue('--primary')).toBe(appearance.accentColor)
    // Removing an earlier override restores the light/dark blue token in CSS.
    expect(root().style.getPropertyValue('--mail-selection-accent')).toBe('')
  })
})

describe('first-paint cache', () => {
  it('round-trips and tolerates corrupt or partial data', () => {
    const appearance = { ...DEFAULT_APPEARANCE, theme: 'light' as const, interfaceFont: 'Georgia', listDividers: true, groupByDate: false, weekStartsOn: 'sunday' as const }
    cacheAppearance(appearance)
    expect(cachedAppearance()).toEqual(appearance)

    localStorage.setItem('mailx.appearance', '{"theme":"sepia","fontSize":3,"listDividers":"yes"}')
    expect(cachedAppearance()).toEqual(DEFAULT_APPEARANCE)
    localStorage.setItem('mailx.appearance', '{oops')
    expect(cachedAppearance()).toEqual(DEFAULT_APPEARANCE)
  })

  it('falls back to the legacy theme key before settings exist', () => {
    localStorage.setItem('mailx.theme', 'dark')
    expect(cachedAppearance().theme).toBe('dark')
  })
})
