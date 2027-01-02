import { useSyncExternalStore } from 'react'

export const NOW_CEREMONY_KEY = 'mailx.now.ceremony'
const CEREMONY_PREF_EVENT = 'mailx:now-ceremony-change'

function parseEnabled(raw: string | null): boolean {
  return raw !== 'off'
}

export function readFestiveCeremonyEnabled(): boolean {
  try {
    return parseEnabled(globalThis.localStorage?.getItem(NOW_CEREMONY_KEY) ?? null)
  } catch {
    return true
  }
}

export function writeFestiveCeremonyEnabled(enabled: boolean): void {
  try {
    globalThis.localStorage?.setItem(NOW_CEREMONY_KEY, enabled ? 'on' : 'off')
  } catch {
    // Storage unavailable; keep working cleanly in memory.
  }
  globalThis.dispatchEvent?.(new Event(CEREMONY_PREF_EVENT))
}

function subscribeCeremonyPref(callback: () => void): () => void {
  if (typeof window === 'undefined') return () => undefined
  const onStorage = (event: StorageEvent) => {
    if (event.key === null || event.key === NOW_CEREMONY_KEY) callback()
  }
  window.addEventListener(CEREMONY_PREF_EVENT, callback)
  window.addEventListener('storage', onStorage)
  return () => {
    window.removeEventListener(CEREMONY_PREF_EVENT, callback)
    window.removeEventListener('storage', onStorage)
  }
}

/** Reactive device-local preference for festive greeting ceremonies (default: enabled). */
export function useFestiveCeremonyEnabled(): [boolean, (enabled: boolean) => void] {
  const enabled = useSyncExternalStore(subscribeCeremonyPref, readFestiveCeremonyEnabled, () => true)
  return [enabled, writeFestiveCeremonyEnabled]
}
