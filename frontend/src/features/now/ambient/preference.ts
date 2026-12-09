import { useSyncExternalStore } from 'react'
import { DEFAULT_AMBIENT_SCENE_ID, isRegisteredAmbientScene } from './registry'
import type { AmbientMode } from './types'

export const NOW_AMBIENT_KEY = 'mailx.now.ambient'
export const NOW_AMBIENT_SCENE_KEY = 'mailx.now.ambientScene'
const MODE_EVENT = 'mailx:now-ambient-change'
const SCENE_EVENT = 'mailx:now-ambient-scene-change'

function parseMode(raw: string | null): AmbientMode {
  return raw === 'static' || raw === 'off' ? raw : 'full'
}

function parseScene(raw: string | null): string {
  return raw !== null && isRegisteredAmbientScene(raw) ? raw : DEFAULT_AMBIENT_SCENE_ID
}

export function readNowAmbient(): AmbientMode {
  try {
    return parseMode(globalThis.localStorage?.getItem(NOW_AMBIENT_KEY) ?? null)
  } catch {
    return 'full'
  }
}

export function writeNowAmbient(mode: AmbientMode) {
  try {
    globalThis.localStorage?.setItem(NOW_AMBIENT_KEY, mode)
  } catch {
    // Storage unavailable; keep working in memory for this session.
  }
  globalThis.dispatchEvent?.(new Event(MODE_EVENT))
}

export function readNowAmbientScene(): string {
  try {
    return parseScene(globalThis.localStorage?.getItem(NOW_AMBIENT_SCENE_KEY) ?? null)
  } catch {
    return DEFAULT_AMBIENT_SCENE_ID
  }
}

export function writeNowAmbientScene(scene: string) {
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
export function useNowAmbientMode(): [AmbientMode, (mode: AmbientMode) => void] {
  const mode = useSyncExternalStore<AmbientMode>(subscribeMode, readNowAmbient, () => 'full')
  return [mode, writeNowAmbient]
}

/** Reactive device-local preference for which registered ambient scene the Now page displays. */
export function useNowAmbientScene(): [string, (scene: string) => void] {
  const scene = useSyncExternalStore<string>(subscribeScene, readNowAmbientScene, () => DEFAULT_AMBIENT_SCENE_ID)
  return [scene, writeNowAmbientScene]
}
