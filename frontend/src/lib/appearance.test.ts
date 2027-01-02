import { afterEach, describe, expect, it } from 'vitest'
import {
  DEFAULT_APPEARANCE,
  INTERFACE_FONT_SIZE_MAX,
  INTERFACE_FONT_SIZE_MIN,
  accentForeground,
  appLogoUrl,
  applyAppearance,
  cacheAppearance,
  cachedAppearance,
  clampInterfaceFontSize,
  clampMailFontSize,
  defaultInterfaceFonts,
  fontFamilyCss,
  installCrossTabAppearanceSync,
  parseFontFamilies,
  refreshInterfaceFont,
} from './appearance'

const root = () => document.documentElement

afterEach(() => {
  localStorage.clear()
  root().className = ''
  root().removeAttribute('style')
  root().removeAttribute('lang')
  delete root().dataset.translucent
  delete root().dataset.opaqueCanvas
  delete root().dataset.appIcon
})

describe('font families', () => {
  it('splits on commas, trims, unquotes and drops empty entries', () => {
    expect(parseFontFamilies(` "SF Pro Text" , 'PingFang SC',, system-ui `)).toEqual(['SF Pro Text', 'PingFang SC', 'system-ui'])
    expect(parseFontFamilies(' , ')).toEqual([])
  })

  it('uses the platform default stack only when the user list is empty', () => {
    expect(fontFamilyCss('', defaultInterfaceFonts('macos'))).toMatch(/^"Inter Variable", "PingFang SC", .*system-ui, sans-serif$/)
    expect(fontFamilyCss('', defaultInterfaceFonts('windows'))).toMatch(/^"Inter Variable", "Microsoft YaHei UI", "Microsoft YaHei", "PingFang SC", .*system-ui, sans-serif$/)
    expect(fontFamilyCss('', defaultInterfaceFonts('macos', 'zh-TW'))).toMatch(/^"Inter Variable", "PingFang TC", .*system-ui, sans-serif$/)
    expect(fontFamilyCss('', defaultInterfaceFonts('windows', 'zh-TW'))).toMatch(/^"Inter Variable", "Microsoft JhengHei UI", "Microsoft JhengHei", .*system-ui, sans-serif$/)
    expect(fontFamilyCss('', defaultInterfaceFonts('macos', 'ja'))).toMatch(/^"Inter Variable", "Hiragino Sans", .*system-ui, sans-serif$/)
    expect(fontFamilyCss('', defaultInterfaceFonts('windows', 'ja'))).toMatch(/^"Inter Variable", "Yu Gothic UI", "Yu Gothic", .*system-ui, sans-serif$/)
    expect(fontFamilyCss(' ,, ')).toBe(fontFamilyCss(''))
  })

  it('refreshes the active CJK fallback stack when document language changes', () => {
    root().lang = 'zh-CN'
    applyAppearance({ ...DEFAULT_APPEARANCE, interfaceFont: 'Georgia' })
    expect(root().style.getPropertyValue('--app-font-sans')).toContain('"Georgia"')
    expect(root().style.getPropertyValue('--app-font-sans')).toMatch(/PingFang SC|Microsoft YaHei UI/)

    root().lang = 'ja'
    refreshInterfaceFont()
    expect(root().style.getPropertyValue('--app-font-sans')).toContain('"Georgia"')
    expect(root().style.getPropertyValue('--app-font-sans')).toMatch(/Hiragino Sans|Yu Gothic UI/)

    root().lang = 'zh-TW'
    refreshInterfaceFont()
    expect(root().style.getPropertyValue('--app-font-sans')).toContain('"Georgia"')
    expect(root().style.getPropertyValue('--app-font-sans')).toMatch(/PingFang TC|Microsoft JhengHei UI/)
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
  it('restores an opaque canvas without losing the native material capability', () => {
    root().dataset.translucent = ''
    cacheAppearance({ ...DEFAULT_APPEARANCE, windowTranslucency: false })
    applyAppearance(cachedAppearance())
    expect(root()).toHaveAttribute('data-opaque-canvas')
    expect(root()).toHaveAttribute('data-translucent')
    applyAppearance(DEFAULT_APPEARANCE)
    expect(root()).not.toHaveAttribute('data-opaque-canvas')
    expect(root()).toHaveAttribute('data-translucent')
  })

  it('applies the theme, accent, font and clamped interface size, and resets them', () => {
    applyAppearance({ ...DEFAULT_APPEARANCE, theme: 'dark', appIcon: 'light', accentColor: '#facc15', interfaceFont: 'Georgia', interfaceFontSize: 18, mailFontSize: 16 })
    expect(root()).toHaveClass('dark')
    expect(root().dataset.appIcon).toBe('light')
    expect(appLogoUrl('dark')).toMatch(/logo\.svg$/)
    expect(appLogoUrl('light')).toMatch(/logo-light\.svg$/)
    expect(root().style.getPropertyValue('--primary')).toBe('#facc15')
    expect(root().style.getPropertyValue('--mail-selection-accent')).toBe('#facc15')
    expect(root().style.getPropertyValue('--primary-foreground')).toBe('#171717')
    expect(root().style.getPropertyValue('--app-font-sans')).toBe(fontFamilyCss('Georgia'))
    expect(root().style.getPropertyValue('--app-font-sans')).toMatch(/^"Georgia", "Inter Variable", .*system-ui, sans-serif$/)
    expect(root().style.fontSize).toBe('18px')

    // Out-of-range runtime values never push the root outside the safe layout bounds.
    applyAppearance({ ...DEFAULT_APPEARANCE, interfaceFontSize: 99 })
    expect(root().style.fontSize).toBe(`${INTERFACE_FONT_SIZE_MAX}px`)
    applyAppearance({ ...DEFAULT_APPEARANCE, interfaceFontSize: 8 })
    expect(root().style.fontSize).toBe(`${INTERFACE_FONT_SIZE_MIN}px`)
    expect(clampInterfaceFontSize(Number.NaN)).toBe(16)
    expect(clampMailFontSize(6)).toBe(12)
    expect(clampMailFontSize(30)).toBe(20)

    applyAppearance(DEFAULT_APPEARANCE)
    expect(root()).not.toHaveClass('dark')
    expect(root().dataset.appIcon).toBe('dark')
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
  it('round-trips, migrates legacy fontSize presets, and tolerates corrupt or out-of-range data', () => {
    const appearance = { ...DEFAULT_APPEARANCE, theme: 'light' as const, appIcon: 'light' as const, interfaceFont: 'Georgia', interfaceFontSize: 18, mailFontSize: 15, attachmentPosition: 'top' as const, listDividers: true, threadExpand: 'unreadAndLatest' as const, collapseLongThreads: false, foldQuotedReplies: 'conversationOnly' as const, groupByDate: false, weekStartsOn: 'sunday' as const, sidebarMotion: 'selection' as const, sidebarFolderStyle: 'compact' as const }
    cacheAppearance(appearance)
    expect(cachedAppearance()).toEqual(appearance)

    // Migrates legacy boolean foldQuotedReplies cache values from v0.9.15.
    localStorage.setItem('mailx.appearance', '{"foldQuotedReplies":false}')
    expect(cachedAppearance().foldQuotedReplies).toBe('never')
    localStorage.setItem('mailx.appearance', '{"foldQuotedReplies":true}')
    expect(cachedAppearance().foldQuotedReplies).toBe('always')

    localStorage.setItem('mailx.appearance', '{"fontSize":"large"}')
    expect(cachedAppearance()).toEqual({ ...DEFAULT_APPEARANCE, interfaceFontSize: 17, mailFontSize: 16 })
    localStorage.setItem('mailx.appearance', '{"fontSize":"small"}')
    expect(cachedAppearance()).toEqual({ ...DEFAULT_APPEARANCE, interfaceFontSize: 15, mailFontSize: 13 })

    localStorage.setItem('mailx.appearance', '{"theme":"sepia","appIcon":"neon","interfaceFontSize":99,"mailFontSize":3,"attachmentPosition":"side","threadExpand":"none","collapseLongThreads":"no","foldQuotedReplies":"no","listDividers":"yes","sidebarMotion":"bouncy","sidebarFolderStyle":"tree"}')
    expect(cachedAppearance()).toEqual(DEFAULT_APPEARANCE)
    localStorage.setItem('mailx.appearance', '{oops')
    expect(cachedAppearance()).toEqual(DEFAULT_APPEARANCE)
  })

  it('falls back to the legacy theme key before settings exist', () => {
    localStorage.setItem('mailx.theme', 'dark')
    expect(cachedAppearance().theme).toBe('dark')
  })
})

describe('cross-tab appearance sync', () => {
  it('updates document theme and appearance on storage changes and stops after cleanup', () => {
    const stop = installCrossTabAppearanceSync()
    cacheAppearance({ ...DEFAULT_APPEARANCE, theme: 'dark', accentColor: '#2563eb', interfaceFontSize: 18 })
    window.dispatchEvent(new StorageEvent('storage', { key: 'mailx.unrelated' }))
    expect(root()).not.toHaveClass('dark')

    window.dispatchEvent(new StorageEvent('storage', { key: 'mailx.appearance' }))
    expect(root()).toHaveClass('dark')
    expect(root().style.getPropertyValue('--primary')).toBe('#2563eb')
    expect(root().style.fontSize).toBe('18px')

    stop()
    cacheAppearance(DEFAULT_APPEARANCE)
    window.dispatchEvent(new StorageEvent('storage', { key: 'mailx.appearance' }))
    expect(root()).toHaveClass('dark')
  })
})
