import { instanceStorageKey } from '@/lib/instance-storage'
import { i18n } from './index'

export type SupportedLocale = 'zh-CN' | 'en' | 'ja'
export type LanguagePreference = 'system' | SupportedLocale
const CACHE_KEY = 'mailx.language'

export function systemLocale(languages: readonly string[] = navigator.languages): SupportedLocale {
  const language = languages[0]?.replaceAll('_', '-').toLowerCase() ?? ''
  if (language === 'zh' || language.startsWith('zh-')) return 'zh-CN'
  if (language === 'ja' || language.startsWith('ja-')) return 'ja'
  return 'en'
}

export function cachedLanguage(bootInstance?: string): { language: LanguagePreference; effectiveLocale: SupportedLocale } {
  try {
    const cached: unknown = JSON.parse(localStorage.getItem(instanceStorageKey(CACHE_KEY, bootInstance)) ?? 'null')
    if (cached && typeof cached === 'object') {
      const { language, effectiveLocale } = cached as Record<string, unknown>
      if ((language === 'system' || language === 'zh-CN' || language === 'en' || language === 'ja') &&
          (effectiveLocale === 'zh-CN' || effectiveLocale === 'en' || effectiveLocale === 'ja')) return { language, effectiveLocale }
    }
  } catch { /* A first-frame cache is optional. The host remains authoritative. */ }
  if (bootInstance) return cachedLanguage()
  return { language: 'system', effectiveLocale: systemLocale() }
}

export function applyLanguage(locale: SupportedLocale, preference?: LanguagePreference) {
  if (i18n.language !== locale) void i18n.changeLanguage(locale)
  document.documentElement.lang = locale
  if (preference) {
    try { localStorage.setItem(instanceStorageKey(CACHE_KEY), JSON.stringify({ language: preference, effectiveLocale: locale })) } catch { /* Optional cache. */ }
  }
}

export function initializeLanguage(bootInstance?: string) {
  applyLanguage(cachedLanguage(bootInstance).effectiveLocale)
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
