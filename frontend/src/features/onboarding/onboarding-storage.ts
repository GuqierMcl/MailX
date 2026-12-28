import { host } from '@/lib/host'
import { instanceStorageKey } from '@/lib/instance-storage'

export const ONBOARDING_COMPLETED_KEY = 'mailx.onboarding.completed'
const WEB_POST_SETUP_ONBOARDING_KEY = 'mailx.web.postSetupOnboarding'

export function isOnboardingCompleted(instanceId?: string | null): boolean {
  try {
    return localStorage.getItem(instanceStorageKey(ONBOARDING_COMPLETED_KEY, instanceId)) === '1'
  } catch {
    return false
  }
}

export function markOnboardingCompleted(instanceId?: string | null): void {
  try {
    localStorage.setItem(instanceStorageKey(ONBOARDING_COMPLETED_KEY, instanceId), '1')
  } catch {
    // Storage may be unavailable in restricted contexts; onboarding falls back to account count.
  }
}

/**
 * Records that the browser tab just finished the Web instance owner setup
 * wizard so `Workbench` skips the redundant Welcome act and lands straight on
 * connecting the first mailbox.
 */
export function setPendingWebPostSetupOnboarding(instanceId: string | null): void {
  if (!instanceId) return
  try {
    sessionStorage.setItem(WEB_POST_SETUP_ONBOARDING_KEY, instanceId)
  } catch {
    // Ignore storage failures in restricted contexts.
  }
}

export function hasPendingWebPostSetupOnboarding(instanceId: string | null): boolean {
  try {
    return !!instanceId && sessionStorage.getItem(WEB_POST_SETUP_ONBOARDING_KEY) === instanceId
  } catch {
    return false
  }
}

export function clearPendingWebPostSetupOnboarding(instanceId: string | null): void {
  if (!hasPendingWebPostSetupOnboarding(instanceId)) return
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
