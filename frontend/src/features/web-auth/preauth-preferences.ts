import type { ThemeMode } from '@/generated/accounts'
import type { SupportedLocale } from '@/i18n/locale'

const PREAUTH_LANGUAGE_KEY = 'mailx.preauth.language'
const PREAUTH_THEME_KEY = 'mailx.preauth.theme'

export function normalizeUrlLocale(raw: string | null | undefined): SupportedLocale | null {
  if (!raw) return null
  const normalized = raw.trim().replaceAll('_', '-').toLowerCase()
  if (normalized === 'en' || normalized.startsWith('en-')) return 'en'
  if (normalized === 'zh' || normalized.startsWith('zh-')) return 'zh-CN'
  return null
}

export function recordPreauthLanguage(locale: SupportedLocale): void {
  try {
    sessionStorage.setItem(PREAUTH_LANGUAGE_KEY, locale)
  } catch {
    // Restricted storage contexts keep the in-memory session state.
  }
}

export function consumePreauthLanguage(): SupportedLocale | null {
  try {
    const value = sessionStorage.getItem(PREAUTH_LANGUAGE_KEY)
    sessionStorage.removeItem(PREAUTH_LANGUAGE_KEY)
    return value === 'zh-CN' || value === 'en' ? value : null
  } catch {
    return null
  }
}

export function recordPreauthTheme(theme: ThemeMode): void {
  try {
    sessionStorage.setItem(PREAUTH_THEME_KEY, theme)
  } catch {
    // Restricted storage contexts keep the in-memory session state.
  }
}

export function consumePreauthTheme(): ThemeMode | null {
  try {
    const value = sessionStorage.getItem(PREAUTH_THEME_KEY)
    sessionStorage.removeItem(PREAUTH_THEME_KEY)
    return value === 'system' || value === 'light' || value === 'dark' ? value : null
  } catch {
    return null
  }
}
