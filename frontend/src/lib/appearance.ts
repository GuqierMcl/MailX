import { syncWindowTheme } from '@/features/window-chrome/window-host'
import { os, type HostOs } from '@/lib/host'
import { instanceStorageKey } from '@/lib/instance-storage'
import type { AppIcon, AppearanceSettings, AttachmentPosition, ConversationMode, ListDensity, MailboxLabel, MailTheme, PreviewLines, QuoteFoldMode, SidebarFolderStyle, SidebarMotion, TagIndicatorStyle, ThemeMode, ThreadExpand, ThreadOrder, WeekStartsOn } from '@/generated/accounts'

export const INTERFACE_FONT_SIZE_MIN = 14
export const INTERFACE_FONT_SIZE_MAX = 20
export const INTERFACE_FONT_SIZE_DEFAULT = 16

export const MAIL_FONT_SIZE_MIN = 12
export const MAIL_FONT_SIZE_MAX = 20
export const MAIL_FONT_SIZE_DEFAULT = 14

export const DEFAULT_APPEARANCE: AppearanceSettings = {
  theme: 'system',
  appIcon: 'dark',
  windowTranslucency: true,
  accentColor: '',
  interfaceFont: '',
  mailFont: '',
  mailTheme: 'follow',
  interfaceFontSize: INTERFACE_FONT_SIZE_DEFAULT,
  mailFontSize: MAIL_FONT_SIZE_DEFAULT,
  attachmentDisplay: 'full',
  attachmentPosition: 'bottom',
  listDensity: 'default',
  listDividers: false,
  showOfflineMarker: true,
  previewLines: 'one',
  mailboxLabel: 'name',
  tagIndicator: 'dotAndName',
  conversationMode: 'listAndReader',
  threadOrder: 'oldestFirst',
  threadExpand: 'all',
  collapseLongThreads: true,
  foldQuotedReplies: 'always',
  groupByDate: true,
  weekStartsOn: 'monday',
  sidebarMotion: 'full',
  sidebarFolderStyle: 'standard',
}

/** Used only when the user leaves the interface font empty. Keep in sync with `index.css`. */
export const DEFAULT_INTERFACE_FONTS = [
  'Inter Variable',
  'PingFang SC',
  'Hiragino Sans GB',
  'Microsoft YaHei UI',
  'Microsoft YaHei',
  'Noto Sans CJK SC',
  'Noto Sans SC',
  'Source Han Sans SC',
  'system-ui',
  'sans-serif',
]

/**
 * Windows puts its ClearType-hinted UI faces ahead of macOS CJK fonts so an
 * installed `PingFang SC` (unhinted on DirectWrite, or a partial Light-only
 * copy) does not override `Microsoft YaHei UI`. Keep in sync with `index.css`.
 */
export const WINDOWS_INTERFACE_FONTS = [
  'Inter Variable',
  'Microsoft YaHei UI',
  'Microsoft YaHei',
  'PingFang SC',
  'Hiragino Sans GB',
  'Noto Sans CJK SC',
  'Noto Sans SC',
  'Source Han Sans SC',
  'system-ui',
  'sans-serif',
]

export const DEFAULT_INTERFACE_FONTS_ZH_TW = [
  'Inter Variable',
  'PingFang TC',
  'Heiti TC',
  'Microsoft JhengHei UI',
  'Microsoft JhengHei',
  'Noto Sans CJK TC',
  'Noto Sans TC',
  'Source Han Sans TC',
  'system-ui',
  'sans-serif',
]

export const WINDOWS_INTERFACE_FONTS_ZH_TW = [
  'Inter Variable',
  'Microsoft JhengHei UI',
  'Microsoft JhengHei',
  'PingFang TC',
  'Heiti TC',
  'Noto Sans CJK TC',
  'Noto Sans TC',
  'Source Han Sans TC',
  'system-ui',
  'sans-serif',
]

export const DEFAULT_INTERFACE_FONTS_JA = [
  'Inter Variable',
  'Hiragino Sans',
  'Hiragino Kaku Gothic ProN',
  'Yu Gothic UI',
  'Yu Gothic',
  'Meiryo UI',
  'Meiryo',
  'Noto Sans CJK JP',
  'Noto Sans JP',
  'Source Han Sans JP',
  'system-ui',
  'sans-serif',
]

export const WINDOWS_INTERFACE_FONTS_JA = [
  'Inter Variable',
  'Yu Gothic UI',
  'Yu Gothic',
  'Meiryo UI',
  'Meiryo',
  'Hiragino Sans',
  'Hiragino Kaku Gothic ProN',
  'Noto Sans CJK JP',
  'Noto Sans JP',
  'Source Han Sans JP',
  'system-ui',
  'sans-serif',
]

export function defaultInterfaceFonts(
  platform: HostOs = os,
  locale: string = typeof document !== 'undefined' ? document.documentElement.lang : '',
): string[] {
  const normalized = locale.trim().toLowerCase()
  if (normalized === 'zh-tw') {
    return platform === 'windows' ? WINDOWS_INTERFACE_FONTS_ZH_TW : DEFAULT_INTERFACE_FONTS_ZH_TW
  }
  if (normalized === 'ja' || normalized.startsWith('ja-')) {
    return platform === 'windows' ? WINDOWS_INTERFACE_FONTS_JA : DEFAULT_INTERFACE_FONTS_JA
  }
  return platform === 'windows' ? WINDOWS_INTERFACE_FONTS : DEFAULT_INTERFACE_FONTS
}

/** Preview-only mirror of core's default message font stack (`DEFAULT_MAIL_FONTS`). */
export const DEFAULT_MAIL_FONTS = [
  '-apple-system',
  'BlinkMacSystemFont',
  'Segoe UI',
  'PingFang SC',
  'Hiragino Sans GB',
  'Microsoft YaHei UI',
  'Microsoft YaHei',
  'Noto Sans CJK SC',
  'Noto Sans SC',
  'Roboto',
  'Helvetica Neue',
  'Arial',
  'sans-serif',
]

/** `''` keeps the brand's graphite tokens from `index.css`. */
export const ACCENT_PRESETS = [
  { value: '', label: 'settings:accentGraphite' },
  { value: '#2563eb', label: 'settings:accentBlue' },
  { value: '#7c3aed', label: 'settings:accentPurple' },
  { value: '#0d9488', label: 'settings:accentTeal' },
  { value: '#16a34a', label: 'settings:accentGreen' },
  { value: '#ea580c', label: 'settings:accentOrange' },
  { value: '#e11d48', label: 'settings:accentRose' },
] as const

export function clampInterfaceFontSize(size: number): number {
  if (!Number.isFinite(size)) return INTERFACE_FONT_SIZE_DEFAULT
  return Math.min(INTERFACE_FONT_SIZE_MAX, Math.max(INTERFACE_FONT_SIZE_MIN, Math.round(size)))
}

export function clampMailFontSize(size: number): number {
  if (!Number.isFinite(size)) return MAIL_FONT_SIZE_DEFAULT
  return Math.min(MAIL_FONT_SIZE_MAX, Math.max(MAIL_FONT_SIZE_MIN, Math.round(size)))
}

const GENERIC_FAMILIES = new Set([
  'serif', 'sans-serif', 'monospace', 'cursive', 'fantasy', 'system-ui', 'math', 'emoji', 'fangsong',
  'ui-serif', 'ui-sans-serif', 'ui-monospace', 'ui-rounded',
])

/** Mirrors core's normalization: split on commas, trim, unquote, drop empty entries. */
export function parseFontFamilies(value: string): string[] {
  return value
    .split(',')
    .map((family) => family.trim().replace(/^(["'])(.*)\1$/, '$2').trim())
    .filter(Boolean)
}

/**
 * Builds the CSS `font-family` value. User-chosen families lead in order; when
 * the user list does not end with its own generic family, the platform default
 * stack is appended (deduplicated) so picking a Latin-only font still keeps
 * native CJK fallbacks instead of dropping to bare `sans-serif`.
 */
export function fontFamilyCss(interfaceFont: string, defaults: string[] = defaultInterfaceFonts()): string {
  const user = parseFontFamilies(interfaceFont).filter((family) => !/["\\]/.test(family))
  const hasUserGeneric = user.some((family) => GENERIC_FAMILIES.has(family.toLowerCase()))
  const merged = user.length === 0 ? defaults : hasUserGeneric ? user : [...user, ...defaults]
  const seen = new Set<string>()
  const families = merged.filter((family) => {
    const key = family.toLowerCase()
    if (seen.has(key)) return false
    seen.add(key)
    return true
  })
  const css = families.map((family) => (GENERIC_FAMILIES.has(family.toLowerCase()) ? family : `"${family}"`))
  if (!families.some((family) => GENERIC_FAMILIES.has(family.toLowerCase()))) css.push('sans-serif')
  return css.join(', ')
}

function relativeLuminance(hex: string) {
  const channel = (offset: number) => {
    const value = parseInt(hex.slice(offset, offset + 2), 16) / 255
    return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4
  }
  return 0.2126 * channel(1) + 0.7152 * channel(3) + 0.0722 * channel(5)
}

/** Picks whichever of white or near-black text contrasts more with the accent. */
export function accentForeground(hex: string) {
  const luminance = relativeLuminance(hex)
  const onWhite = 1.05 / (luminance + 0.05)
  const onNearBlack = (luminance + 0.05) / (relativeLuminance('#171717') + 0.05)
  return onWhite >= onNearBlack ? '#ffffff' : '#171717'
}

/** A pale selection wash needs enough hue and luminance to survive mixing
 * with both light and dark surfaces. Other accents keep the CSS blue fallback. */
function hasDistinctSelectionTint(hex: string) {
  const channels = [1, 3, 5].map((offset) => parseInt(hex.slice(offset, offset + 2), 16))
  const luminance = relativeLuminance(hex)
  return Math.max(...channels) - Math.min(...channels) >= 32 && luminance >= 0.08 && luminance <= 0.8
}

const ACCENT_PROPERTIES = ['--primary', '--ring', '--sidebar-primary', '--sidebar-ring']
const ACCENT_FOREGROUND_PROPERTIES = ['--primary-foreground', '--sidebar-primary-foreground']

let stopFollowingSystem: (() => void) | undefined
let activeInterfaceFont = ''

function applyTheme(theme: ThemeMode) {
  stopFollowingSystem?.()
  stopFollowingSystem = undefined
  const query = window.matchMedia('(prefers-color-scheme: dark)')
  const update = () =>
    document.documentElement.classList.toggle('dark', theme === 'dark' || (theme === 'system' && query.matches))
  update()
  if (theme !== 'system') return
  query.addEventListener('change', update)
  stopFollowingSystem = () => query.removeEventListener('change', update)
}

export function appLogoUrl(appIcon: AppIcon = 'dark'): string {
  return `${import.meta.env.BASE_URL}${appIcon === 'light' ? 'logo-light.svg' : 'logo.svg'}`
}

/**
 * Applies appearance through CSSOM custom properties on `<html>`, which the
 * `style-src 'self'` CSP allows, and which override both light and dark tokens.
 */
export function applyAppearance(appearance: AppearanceSettings) {
  const style = document.documentElement.style
  document.documentElement.dataset.appIcon = appearance.appIcon
  // Keep the user's preference separate from the material reported by window_get_chrome.
  document.documentElement.toggleAttribute('data-opaque-canvas', appearance.windowTranslucency === false)
  syncWindowTheme(appearance.theme, appearance.windowTranslucency)
  applyTheme(appearance.theme)
  const hasAccent = /^#[0-9a-f]{6}$/i.test(appearance.accentColor)
  if (hasAccent) {
    const foreground = accentForeground(appearance.accentColor)
    for (const property of ACCENT_PROPERTIES) style.setProperty(property, appearance.accentColor)
    for (const property of ACCENT_FOREGROUND_PROPERTIES) style.setProperty(property, foreground)
  } else {
    for (const property of [...ACCENT_PROPERTIES, ...ACCENT_FOREGROUND_PROPERTIES]) style.removeProperty(property)
  }
  if (hasAccent && hasDistinctSelectionTint(appearance.accentColor)) {
    style.setProperty('--mail-selection-accent', appearance.accentColor)
  } else {
    style.removeProperty('--mail-selection-accent')
  }
  activeInterfaceFont = appearance.interfaceFont
  style.setProperty('--app-font-sans', fontFamilyCss(appearance.interfaceFont))
  const px = clampInterfaceFontSize(appearance.interfaceFontSize)
  style.fontSize = px === INTERFACE_FONT_SIZE_DEFAULT ? '' : `${px}px`
}

/** Recomputes the active interface font stack after `document.documentElement.lang` changes. */
export function refreshInterfaceFont() {
  if (typeof document === 'undefined') return
  const style = document.documentElement.style
  if (!style.getPropertyValue('--app-font-sans')) return
  style.setProperty('--app-font-sans', fontFamilyCss(activeInterfaceFont))
}

export function appearanceCacheKey() {
  return instanceStorageKey('mailx.appearance')
}

/** Pre-`settings.json` theme preference, imported once and then removed. */
const LEGACY_THEME_KEY = 'mailx.theme'

const THEMES: readonly string[] = ['system', 'light', 'dark'] satisfies ThemeMode[]
const MAIL_THEMES: readonly string[] = ['follow', 'light'] satisfies MailTheme[]
const LIST_DENSITIES: readonly string[] = ['compact', 'default', 'comfortable'] satisfies ListDensity[]
const MAILBOX_LABELS: readonly string[] = ['name', 'bar', 'icon'] satisfies MailboxLabel[]
const ATTACHMENT_POSITIONS: readonly string[] = ['bottom', 'top'] satisfies AttachmentPosition[]
const CONVERSATION_MODES: readonly string[] = ['readerOnly', 'listAndReader', 'off'] satisfies ConversationMode[]
const THREAD_ORDERS: readonly string[] = ['oldestFirst', 'newestFirst'] satisfies ThreadOrder[]
const THREAD_EXPANDS: readonly string[] = ['all', 'unreadAndLatest'] satisfies ThreadExpand[]
const QUOTE_FOLD_MODES: readonly string[] = ['always', 'conversationOnly', 'never'] satisfies QuoteFoldMode[]

function normalizeQuoteFoldMode(raw: unknown): QuoteFoldMode {
  if (raw === true) return 'always'
  if (raw === false) return 'never'
  return QUOTE_FOLD_MODES.includes(raw as string) ? (raw as QuoteFoldMode) : DEFAULT_APPEARANCE.foldQuotedReplies
}
const PREVIEW_LINES: readonly string[] = ['none', 'one', 'two', 'three'] satisfies PreviewLines[]
const TAG_INDICATORS: readonly string[] = ['dotAndName', 'dotOnly', 'hidden'] satisfies TagIndicatorStyle[]
const WEEK_STARTS: readonly string[] = ['monday', 'tuesday', 'wednesday', 'thursday', 'friday', 'saturday', 'sunday'] satisfies WeekStartsOn[]
const SIDEBAR_MOTIONS: readonly string[] = ['full', 'selection', 'off'] satisfies SidebarMotion[]
const SIDEBAR_FOLDER_STYLES: readonly string[] = ['standard', 'compact'] satisfies SidebarFolderStyle[]

function cachedFontSize(raw: unknown, min: number, max: number, fallback: number): number {
  return typeof raw === 'number' && Number.isInteger(raw) && raw >= min && raw <= max ? raw : fallback
}

function legacyFontSizes(preset: unknown): { ui: number; mail: number } {
  if (preset === 'small') return { ui: 15, mail: 13 }
  if (preset === 'large') return { ui: 17, mail: 16 }
  return { ui: INTERFACE_FONT_SIZE_DEFAULT, mail: MAIL_FONT_SIZE_DEFAULT }
}

/**
 * The core's `settings.json` is the source of truth; this copy only lets the
 * first frame render with the last known appearance before IPC answers.
 */
export function cachedAppearance(bootInstance?: string): AppearanceSettings {
  try {
    const key = instanceStorageKey('mailx.appearance', bootInstance)
    const value: unknown = JSON.parse(localStorage.getItem(key) ?? 'null')
    if (value && typeof value === 'object') {
      const cached = value as Record<string, unknown>
      if (bootInstance && !THEMES.includes(cached.theme as string)) return cachedAppearance()
      const legacy = legacyFontSizes(cached.fontSize)
      return {
        theme: THEMES.includes(cached.theme as string) ? (cached.theme as ThemeMode) : 'system',
        appIcon: cached.appIcon === 'light' ? 'light' : 'dark',
        windowTranslucency: cached.windowTranslucency !== false,
        accentColor: typeof cached.accentColor === 'string' ? cached.accentColor : '',
        interfaceFont: typeof cached.interfaceFont === 'string' ? cached.interfaceFont : '',
        mailFont: typeof cached.mailFont === 'string' ? cached.mailFont : '',
        mailTheme: MAIL_THEMES.includes(cached.mailTheme as string) ? (cached.mailTheme as MailTheme) : 'follow',
        interfaceFontSize: cachedFontSize(cached.interfaceFontSize, INTERFACE_FONT_SIZE_MIN, INTERFACE_FONT_SIZE_MAX, legacy.ui),
        mailFontSize: cachedFontSize(cached.mailFontSize, MAIL_FONT_SIZE_MIN, MAIL_FONT_SIZE_MAX, legacy.mail),
        attachmentDisplay: cached.attachmentDisplay === 'compact' || cached.attachmentDisplay === 'hover' ? cached.attachmentDisplay : 'full',
        attachmentPosition: ATTACHMENT_POSITIONS.includes(cached.attachmentPosition as string) ? (cached.attachmentPosition as AttachmentPosition) : DEFAULT_APPEARANCE.attachmentPosition,
        listDensity: LIST_DENSITIES.includes(cached.listDensity as string) ? (cached.listDensity as ListDensity) : 'default',
        listDividers: typeof cached.listDividers === 'boolean' ? cached.listDividers : DEFAULT_APPEARANCE.listDividers,
        showOfflineMarker: typeof cached.showOfflineMarker === 'boolean' ? cached.showOfflineMarker : DEFAULT_APPEARANCE.showOfflineMarker,
        previewLines: PREVIEW_LINES.includes(cached.previewLines as string) ? (cached.previewLines as PreviewLines) : 'one',
        mailboxLabel: MAILBOX_LABELS.includes(cached.mailboxLabel as string) ? (cached.mailboxLabel as MailboxLabel) : 'name',
        tagIndicator: TAG_INDICATORS.includes(cached.tagIndicator as string) ? (cached.tagIndicator as TagIndicatorStyle) : DEFAULT_APPEARANCE.tagIndicator,
        conversationMode: CONVERSATION_MODES.includes(cached.conversationMode as string) ? (cached.conversationMode as ConversationMode) : DEFAULT_APPEARANCE.conversationMode,
        threadOrder: THREAD_ORDERS.includes(cached.threadOrder as string) ? (cached.threadOrder as ThreadOrder) : DEFAULT_APPEARANCE.threadOrder,
        threadExpand: THREAD_EXPANDS.includes(cached.threadExpand as string) ? (cached.threadExpand as ThreadExpand) : DEFAULT_APPEARANCE.threadExpand,
        collapseLongThreads: typeof cached.collapseLongThreads === 'boolean' ? cached.collapseLongThreads : DEFAULT_APPEARANCE.collapseLongThreads,
        foldQuotedReplies: normalizeQuoteFoldMode(cached.foldQuotedReplies),
        groupByDate: typeof cached.groupByDate === 'boolean' ? cached.groupByDate : DEFAULT_APPEARANCE.groupByDate,
        weekStartsOn: WEEK_STARTS.includes(cached.weekStartsOn as string) ? (cached.weekStartsOn as WeekStartsOn) : DEFAULT_APPEARANCE.weekStartsOn,
        sidebarMotion: SIDEBAR_MOTIONS.includes(cached.sidebarMotion as string) ? (cached.sidebarMotion as SidebarMotion) : DEFAULT_APPEARANCE.sidebarMotion,
        sidebarFolderStyle: SIDEBAR_FOLDER_STYLES.includes(cached.sidebarFolderStyle as string) ? (cached.sidebarFolderStyle as SidebarFolderStyle) : DEFAULT_APPEARANCE.sidebarFolderStyle,
      }
    }
  } catch {
    // A corrupt cache only costs the first frame; the core answer replaces it.
  }
  if (bootInstance) return cachedAppearance()
  return { ...DEFAULT_APPEARANCE, theme: legacyTheme() ?? 'system' }
}

export function cacheAppearance(appearance: AppearanceSettings) {
  try { localStorage.setItem(appearanceCacheKey(), JSON.stringify(appearance)) } catch { /* Optional cache. */ }
}

export function legacyTheme(): ThemeMode | null {
  try {
    const value = localStorage.getItem(instanceStorageKey(LEGACY_THEME_KEY))
    return value === 'light' || value === 'dark' ? value : null
  } catch {
    return null
  }
}

export function clearLegacyTheme() {
  try { localStorage.removeItem(instanceStorageKey(LEGACY_THEME_KEY)) } catch { /* Optional cache. */ }
}

export function installCrossTabAppearanceSync(): () => void {
  if (typeof window === 'undefined') return () => undefined
  const onStorage = (event: StorageEvent) => {
    if (event.key !== appearanceCacheKey() || (event.storageArea && event.storageArea !== localStorage)) return
    applyAppearance(cachedAppearance())
  }
  window.addEventListener('storage', onStorage)
  return () => window.removeEventListener('storage', onStorage)
}
