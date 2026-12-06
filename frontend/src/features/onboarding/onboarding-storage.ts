import { isTauri } from '@tauri-apps/api/core'

export const ONBOARDING_COMPLETED_KEY = 'mailx.onboarding.completed'

export function isOnboardingCompleted(): boolean {
  try {
    return localStorage.getItem(ONBOARDING_COMPLETED_KEY) === '1'
  } catch {
    return false
  }
}

export function markOnboardingCompleted(): void {
  try {
    localStorage.setItem(ONBOARDING_COMPLETED_KEY, '1')
  } catch {
    // Storage may be unavailable in restricted contexts; onboarding falls back to account count.
  }
}

/** Dev/browser preview trigger (`?onboarding=1`) to inspect the full welcome guide on demand. */
export function hasOnboardingPreviewParam(search = typeof window !== 'undefined' ? window.location.search : ''): boolean {
  if (!import.meta.env.DEV && isTauri()) return false
  return new URLSearchParams(search).get('onboarding') === '1'
}
