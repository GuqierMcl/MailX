import { isTauri } from '@tauri-apps/api/core'

/**
 * True when running in a browser against `mailx-server` (`PROD && !isTauri()`,
 * or explicitly opted in during `vite dev` via `VITE_MAILX_BACKEND=http`).
 */
export const webBackend =
  !isTauri() && (!import.meta.env.DEV || import.meta.env.VITE_MAILX_BACKEND === 'http')

/**
 * The mock backend in a development build. A plain browser in dev/test gets it
 * unless `VITE_MAILX_BACKEND=http` is set; the desktop dev app gets it only when
 * `VITE_MAILX_SEED` is set. Production builds never enable `mockBackend`.
 */
export const mockBackend =
  import.meta.env.DEV && !webBackend && (!isTauri() || Boolean(import.meta.env.VITE_MAILX_SEED))

/** Which synthetic dataset: `?seed=` in a browser, `VITE_MAILX_SEED` in the desktop dev app. */
export function mockSeed(search = window.location.search): string | null {
  return isTauri() ? import.meta.env.VITE_MAILX_SEED || null : new URLSearchParams(search).get('seed')
}
