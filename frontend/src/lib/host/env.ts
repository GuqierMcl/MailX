import { isTauri } from '@tauri-apps/api/core'

/** Which application shell is rendering this bundle. */
export type HostKind = 'desktop' | 'browser'

/** How the UI reaches its data; independent of the shell (a desktop dev build may use synthetic data). */
export type TransportKind = 'ipc' | 'http' | 'mock'

export type HostOs = 'macos' | 'windows' | 'linux'

const tauri = isTauri()

/**
 * The browser build talks to `mailx-server`. During `vite dev` a plain browser
 * gets synthetic data unless it asked for the real backend.
 */
export const webTransport = !tauri && (!import.meta.env.DEV || import.meta.env.VITE_MAILX_BACKEND === 'http')

/** Synthetic data: every dev browser without `VITE_MAILX_BACKEND=http`, and a seeded desktop dev app. */
export const mockTransport = import.meta.env.DEV && !webTransport && (!tauri || Boolean(import.meta.env.VITE_MAILX_SEED))

export const transport: TransportKind = webTransport ? 'http' : mockTransport ? 'mock' : 'ipc'
export const host: HostKind = tauri ? 'desktop' : 'browser'

/**
 * The shell and transport *right now*. The constants above are the boot-time
 * answer and are what the app is wired up with; this exists for the reading
 * pane, which already tracks runtime state (`getActiveWebBodyOrigin`), so that
 * a decision is never frozen by import order.
 */
export function currentHost(): HostKind {
  return isTauri() ? 'desktop' : 'browser'
}

/**
 * Whether the native bridge exists. Distinct from a capability: a development
 * browser on synthetic data advertises desktop-like capabilities so the desktop
 * UI can be previewed, but it has no IPC to call.
 */
export function onDesktopShell(): boolean {
  return isTauri()
}

export function currentTransport(): TransportKind {
  if (isTauri()) return import.meta.env.DEV && import.meta.env.VITE_MAILX_SEED ? 'mock' : 'ipc'
  if (!import.meta.env.DEV || import.meta.env.VITE_MAILX_BACKEND === 'http') return 'http'
  return 'mock'
}

function detectOs(): HostOs {
  const nav = globalThis.navigator as (Navigator & { userAgentData?: { platform?: string } }) | undefined
  if (!nav) return 'linux'
  // Chromium exposes a coarse platform name; every other engine only has the UA strings.
  const signal = `${nav.userAgentData?.platform ?? ''} ${nav.platform ?? ''} ${nav.userAgent ?? ''}`
  if (/mac|iphone|ipod|ipad/i.test(signal)) return 'macos'
  if (/win/i.test(signal)) return 'windows'
  return 'linux'
}

/** The operating system this page runs on; drives shortcut labels and window affordances. */
export const os: HostOs = detectOs()
export const isMac = os === 'macos'

/** Which synthetic dataset: `?seed=` in a browser, `VITE_MAILX_SEED` in the desktop dev app. */
export function mockSeed(search = window.location.search): string | null {
  return tauri ? import.meta.env.VITE_MAILX_SEED || null : new URLSearchParams(search).get('seed')
}
