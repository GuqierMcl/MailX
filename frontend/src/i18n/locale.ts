import { refreshInterfaceFont } from '@/lib/appearance'
import { instanceStorageKey } from '@/lib/instance-storage'
import { ensureLocaleLoaded, i18n, isLocaleLoaded } from './index'

// Canonical UI language order: zh-CN, en, zh-TW, ja (future: ko).
export const SUPPORTED_LOCALES = ['zh-CN', 'en', 'zh-TW', 'ja'] as const
export type SupportedLocale = (typeof SUPPORTED_LOCALES)[number]
export type LanguagePreference = 'system' | SupportedLocale

export const LOCALE_LABELS: Record<SupportedLocale, string> = {
  'zh-CN': '简体中文',
  en: 'English',
  'zh-TW': '繁體中文',
  ja: '日本語',
}

export const LOCALE_SHORT_LABELS: Record<SupportedLocale, string> = {
  'zh-CN': '简中',
  en: 'EN',
  'zh-TW': '繁中',
  ja: '日本語',
}

const CACHE_KEY = 'mailx.language'

export function isSupportedLocale(value: unknown): value is SupportedLocale {
  return typeof value === 'string' && (SUPPORTED_LOCALES as readonly string[]).includes(value)
}

export function systemLocale(languages: readonly string[] = navigator.languages): SupportedLocale {
  const cleaned = (languages[0] ?? '').trim().split(/[.@]/)[0].replaceAll('_', '-').toLowerCase()
  const parts = cleaned.split('-')
  const primary = parts[0] ?? ''
  if (primary === 'zh') {
    const rest = parts.slice(1)
    if (rest.includes('hant')) return 'zh-TW'
    if (rest.includes('hans')) return 'zh-CN'
    return rest.some((part) => part === 'tw' || part === 'hk' || part === 'mo') ? 'zh-TW' : 'zh-CN'
  }
  if (primary === 'ja') return 'ja'
  return 'en'
}

export function cachedLanguage(bootInstance?: string): { language: LanguagePreference; effectiveLocale: SupportedLocale } {
  try {
    const cached: unknown = JSON.parse(localStorage.getItem(instanceStorageKey(CACHE_KEY, bootInstance)) ?? 'null')
    if (cached && typeof cached === 'object') {
      const { language, effectiveLocale } = cached as Record<string, unknown>
      if ((language === 'system' || isSupportedLocale(language)) && isSupportedLocale(effectiveLocale)) {
        return { language, effectiveLocale }
      }
    }
  } catch { /* A first-frame cache is optional. The host remains authoritative. */ }
  if (bootInstance) return cachedLanguage()
  return { language: 'system', effectiveLocale: systemLocale() }
}

let requestedLocale: SupportedLocale = 'zh-CN'

function loadAndCommitLanguage(locale: SupportedLocale, preference?: LanguagePreference): Promise<void> | undefined {
  requestedLocale = locale
  if (preference) {
    try { localStorage.setItem(instanceStorageKey(CACHE_KEY), JSON.stringify({ language: preference, effectiveLocale: locale })) } catch { /* Optional cache. */ }
  }
  const commit = () => {
    if (requestedLocale !== locale) return
    if (i18n.language !== locale) void i18n.changeLanguage(locale)
    document.documentElement.lang = locale
    refreshInterfaceFont()
  }
  if (isLocaleLoaded(locale)) {
    commit()
    return undefined
  }
  return ensureLocaleLoaded(locale)
    .catch(() => undefined)
    .then(commit)
}

export function applyLanguage(locale: SupportedLocale, preference?: LanguagePreference): void {
  void loadAndCommitLanguage(locale, preference)
}

export function initializeLanguage(bootInstance?: string): Promise<void> | undefined {
  return loadAndCommitLanguage(cachedLanguage(bootInstance).effectiveLocale)
}

export function installCrossTabLanguageSync(): () => void {
  if (typeof window === 'undefined') return () => undefined
  const onStorage = (event: StorageEvent) => {
    if (event.key !== instanceStorageKey(CACHE_KEY) || (event.storageArea && event.storageArea !== localStorage)) return
    applyLanguage(cachedLanguage().effectiveLocale)
  }
  window.addEventListener('storage', onStorage)
  return () => window.removeEventListener('storage', onStorage)
}
