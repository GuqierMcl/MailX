import type { BrowserSource } from './auth-api'

export function deviceName(source: Pick<BrowserSource, 'browser' | 'os'>, fallback: string) {
  return [source.browser, source.os].filter(Boolean).join(' · ') || fallback
}
