import { host } from '@/lib/host'

export const ONBOARDING_COMPLETED_KEY = 'mailx.onboarding.completed'
const WEB_POST_SETUP_ONBOARDING_KEY = 'mailx.web.postSetupOnboarding'

function completionKey(userId?: string | null): string {
  const trimmed = userId?.trim()
  return trimmed ? `${ONBOARDING_COMPLETED_KEY}.${trimmed}` : ONBOARDING_COMPLETED_KEY
}

export function isOnboardingCompleted(userId?: string | null): boolean {
  try {
    return localStorage.getItem(completionKey(userId)) === '1'
  } catch {
    return false
  }
}

export function markOnboardingCompleted(userId?: string | null): void {
  try {
    localStorage.setItem(completionKey(userId), '1')
  } catch {
    // Storage may be unavailable in restricted contexts; onboarding falls back to account count.
  }
}

/**
 * Records that the browser tab just finished the Web instance administrator setup
 * wizard so `Workbench` skips the redundant Welcome act and lands straight on
 * connecting the first mailbox.
 */
export function setPendingWebPostSetupOnboarding(): void {
  try {
    sessionStorage.setItem(WEB_POST_SETUP_ONBOARDING_KEY, '1')
  } catch {
    // Ignore storage failures in restricted contexts.
  }
}

export function hasPendingWebPostSetupOnboarding(): boolean {
  try {
    return sessionStorage.getItem(WEB_POST_SETUP_ONBOARDING_KEY) === '1'
  } catch {
    return false
  }
}

export function clearPendingWebPostSetupOnboarding(): void {
  try {
    sessionStorage.removeItem(WEB_POST_SETUP_ONBOARDING_KEY)
  } catch {
    // Ignore storage failures in restricted contexts.
  }
}

/** Dev/browser preview trigger (`?onboarding=1`) to inspect the full welcome guide on demand. */
export function hasOnboardingPreviewParam(search = typeof window !== 'undefined' ? window.location.search : ''): boolean {
  if (!import.meta.env.DEV && host === 'desktop') return false
  return new URLSearchParams(search).get('onboarding') === '1'
}
