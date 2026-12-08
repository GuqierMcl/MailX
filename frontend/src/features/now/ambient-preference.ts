import { useSyncExternalStore } from 'react'
import type { DaySegment } from './greeting'

export type NowAmbientMode = 'full' | 'static' | 'off'
export type NowClassicScene = 'peaks' | 'window' | 'sea' | 'orbit'
export type NowSeason = 'spring' | 'summer' | 'autumn' | 'winter'
export type NowSeasonalScene = 'seasonal' | NowSeason | 'minimal'
export type NowConcreteScene = NowClassicScene | NowSeasonalScene
export type NowAmbientScene = 'auto' | NowClassicScene | NowSeasonalScene

export const NOW_AMBIENT_KEY = 'mailx.now.ambient'
export const NOW_AMBIENT_SCENE_KEY = 'mailx.now.ambientScene'
const MODE_EVENT = 'mailx:now-ambient-change'
const SCENE_EVENT = 'mailx:now-ambient-scene-change'

export const CLASSIC_AMBIENT_SCENES: readonly NowAmbientScene[] = ['auto', 'peaks', 'window', 'sea', 'orbit']
export const SEASONAL_AMBIENT_SCENES: readonly NowAmbientScene[] = ['seasonal', 'spring', 'summer', 'autumn', 'winter', 'minimal']
export const AMBIENT_SCENES: readonly NowAmbientScene[] = [...CLASSIC_AMBIENT_SCENES, ...SEASONAL_AMBIENT_SCENES]

const VALID_SCENES = new Set<string>(AMBIENT_SCENES)
const CLASSIC_SCENE_SET = new Set<string>(CLASSIC_AMBIENT_SCENES)
const CLASSIC_CONCRETE_SET = new Set<string>(['peaks', 'window', 'sea', 'orbit'])

const SOUTHERN_HEMISPHERE_PREFIXES = [
  'Australia/',
  'Pacific/Auckland',
  'Pacific/Fiji',
  'America/Sao_Paulo',
  'America/Argentina/',
  'America/Santiago',
  'America/Montevideo',
  'Africa/Johannesburg',
  'Antarctica/',
]

/** Reads the device's IANA time zone safely, falling back to `'UTC'`. */
export function localTimeZone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC'
  } catch {
    return 'UTC'
  }
}

function isSouthernHemisphere(timeZone: string): boolean {
  return SOUTHERN_HEMISPHERE_PREFIXES.some((prefix) => timeZone === prefix || timeZone.startsWith(prefix))
}

function monthInTimeZone(date: Date, timeZone: string): number {
  try {
    const parts = new Intl.DateTimeFormat('en-US', { timeZone, month: 'numeric' }).formatToParts(date)
    const month = Number(parts.find((part) => part.type === 'month')?.value)
    if (Number.isFinite(month) && month >= 1 && month <= 12) return month
  } catch {
    // Fall back to the local Date month if the runtime rejects a custom time zone.
  }
  return date.getMonth() + 1
}

/** Resolves the meteorological season for `date` in `timeZone`, flipping for the southern hemisphere. */
export function seasonForDate(date: Date, timeZone = localTimeZone()): NowSeason {
  const month = monthInTimeZone(date, timeZone)
  const northern: NowSeason = month >= 3 && month <= 5
    ? 'spring'
    : month >= 6 && month <= 8
      ? 'summer'
      : month >= 9 && month <= 11
        ? 'autumn'
        : 'winter'
  if (!isSouthernHemisphere(timeZone)) return northern
  switch (northern) {
    case 'spring': return 'autumn'
    case 'summer': return 'winter'
    case 'autumn': return 'spring'
    case 'winter': return 'summer'
  }
}

export function isClassicScene(scene: NowAmbientScene): scene is 'auto' | NowClassicScene {
  return CLASSIC_SCENE_SET.has(scene)
}

export function isClassicConcreteScene(scene: NowConcreteScene): scene is NowClassicScene {
  return CLASSIC_CONCRETE_SET.has(scene)
}

/** Maps each part of the day to its natural matching classic scene in automatic mode, keeping all explicit choices intact. */
export function resolveAmbientScene(scene: NowAmbientScene, segment: DaySegment): NowConcreteScene {
  if (scene !== 'auto') return scene
  switch (segment) {
    case 'earlyMorning': return 'peaks'
    case 'morning':
    case 'noon':
    case 'afternoon': return 'window'
    case 'evening': return 'sea'
    case 'night': return 'orbit'
  }
}

function parseMode(raw: string | null): NowAmbientMode {
  return raw === 'static' || raw === 'off' ? raw : 'full'
}

function parseScene(raw: string | null): NowAmbientScene {
  return raw !== null && VALID_SCENES.has(raw) ? (raw as NowAmbientScene) : 'auto'
}

export function readNowAmbient(): NowAmbientMode {
  try {
    return parseMode(globalThis.localStorage?.getItem(NOW_AMBIENT_KEY) ?? null)
  } catch {
    return 'full'
  }
}

export function writeNowAmbient(mode: NowAmbientMode) {
  try {
    globalThis.localStorage?.setItem(NOW_AMBIENT_KEY, mode)
  } catch {
    // Storage unavailable; keep working in memory for this session.
  }
  globalThis.dispatchEvent?.(new Event(MODE_EVENT))
}

export function readNowAmbientScene(): NowAmbientScene {
  try {
    return parseScene(globalThis.localStorage?.getItem(NOW_AMBIENT_SCENE_KEY) ?? null)
  } catch {
    return 'auto'
  }
}

export function writeNowAmbientScene(scene: NowAmbientScene) {
  try {
    globalThis.localStorage?.setItem(NOW_AMBIENT_SCENE_KEY, scene)
  } catch {
    // Storage unavailable; keep working in memory for this session.
  }
  globalThis.dispatchEvent?.(new Event(SCENE_EVENT))
}

function subscribe(key: string, eventName: string) {
  return (callback: () => void) => {
    if (typeof window === 'undefined') return () => undefined
    const onStorage = (event: StorageEvent) => {
      if (event.key === null || event.key === key) callback()
    }
    window.addEventListener(eventName, callback)
    window.addEventListener('storage', onStorage)
    return () => {
      window.removeEventListener(eventName, callback)
      window.removeEventListener('storage', onStorage)
    }
  }
}

const subscribeMode = subscribe(NOW_AMBIENT_KEY, MODE_EVENT)
const subscribeScene = subscribe(NOW_AMBIENT_SCENE_KEY, SCENE_EVENT)

/** Reactive device-local preference for the Now page's backdrop mode. */
export function useNowAmbientMode(): [NowAmbientMode, (mode: NowAmbientMode) => void] {
  const mode = useSyncExternalStore<NowAmbientMode>(subscribeMode, readNowAmbient, () => 'full')
  return [mode, writeNowAmbient]
}

/** Reactive device-local preference for which ambient scene the Now page displays. */
export function useNowAmbientScene(): [NowAmbientScene, (scene: NowAmbientScene) => void] {
  const scene = useSyncExternalStore<NowAmbientScene>(subscribeScene, readNowAmbientScene, () => 'auto')
  return [scene, writeNowAmbientScene]
}
