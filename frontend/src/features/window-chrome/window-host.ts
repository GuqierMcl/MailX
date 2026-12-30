import { invoke } from '@tauri-apps/api/core'
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'
import type { ApiResult } from '@/generated/accounts'
import { onDesktopShell, supports } from '@/lib/host'

export type WindowPlatform = 'macos' | 'windows' | 'linux'
export type WindowButton = 'minimize' | 'maximize' | 'close'
export type WindowAction = 'minimize' | 'toggleMaximize' | 'toggleFullscreen' | 'close' | 'startDragging' | 'titleBarDoubleClick'

export type WindowState = { maximized: boolean; fullscreen: boolean; focused: boolean }

export type WindowChrome = {
  platform: WindowPlatform
  /** Controls drawn before the title content (GTK layouts may put them on the left). */
  leading: WindowButton[]
  /** Controls drawn after the title content. */
  trailing: WindowButton[]
  state: WindowState
  /** Whether the window supports translucency, independent of user preference. */
  translucent: boolean
}

/** The window behind the title bar: the desktop host, or a dev preview in the browser. */
export interface WindowHost {
  readonly preview?: boolean
  getChrome(): Promise<WindowChrome>
  perform(action: WindowAction): void
  onStateChange(listener: (state: WindowState) => void): () => void
}

const STATE_EVENT = 'mailx://window-state'

// Each webview has its own material. Tauri recreates the native view on every
// set_effects call, so don't touch it for unrelated appearance changes.
let lastTranslucency: boolean | undefined

export function syncWindowTheme(theme: 'system' | 'light' | 'dark', translucent: boolean) {
  if (!onDesktopShell()) return
  const changeMaterial = supports('windowTranslucency') && lastTranslucency !== translucent
  if (changeMaterial) lastTranslucency = translucent
  const args = changeMaterial ? { theme, windowTranslucency: translucent } : { theme }
  const retryMaterial = () => {
    if (changeMaterial && lastTranslucency === translucent) lastTranslucency = undefined
  }
  invoke<ApiResult<null>>('window_set_theme', args).then((result) => {
    if (!result?.ok) retryMaterial()
  }).catch(retryMaterial)
}

export function createDesktopWindowHost(): WindowHost | null {
  // The preview fills in for this in a browser; there is no IPC to reach.
  if (!onDesktopShell()) return null
  return {
    async getChrome() {
      const result = await invoke<ApiResult<WindowChrome>>('window_get_chrome')
      if (result.ok === false) throw new Error(result.error.code)
      return result.data
    },
    perform(action) {
      // A failed window gesture has nothing useful to show; the window simply stays as it is.
      invoke('window_perform', { action }).catch(() => undefined)
    },
    onStateChange(listener) {
      let disposed = false
      let unlisten: (() => void) | undefined
      getCurrentWebviewWindow()
        .listen<WindowState>(STATE_EVENT, (event) => listener(event.payload))
        .then((stop) => (disposed ? stop() : (unlisten = stop)), () => undefined)
      return () => {
        disposed = true
        unlisten?.()
      }
    },
  }
}

const PREVIEW_BUTTONS: Record<WindowPlatform, WindowButton[]> = {
  macos: [],
  windows: ['minimize', 'maximize', 'close'],
  linux: ['minimize', 'maximize', 'close'],
}

/** Draws another platform's controls in the browser, e.g. `?titlebar=windows`. Gestures only flip local state. */
export function createPreviewWindowHost(platform: WindowPlatform, onClose?: () => void): WindowHost {
  let state: WindowState = { maximized: false, fullscreen: false, focused: true }
  const listeners = new Set<(state: WindowState) => void>()
  return {
    preview: true,
    getChrome: async () => ({
      platform,
      leading: [],
      trailing: PREVIEW_BUTTONS[platform],
      state,
      translucent: false,
    }),
    perform(action) {
      if (action === 'close') { onClose?.(); return }
      if (action === 'toggleFullscreen') {
        state = { ...state, fullscreen: !state.fullscreen }
        listeners.forEach((listener) => listener(state))
        return
      }
      if (action !== 'toggleMaximize' && action !== 'titleBarDoubleClick') return
      state = { ...state, maximized: !state.maximized }
      listeners.forEach((listener) => listener(state))
    },
    onStateChange(listener) {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
  }
}

/** `?platform=windows` (or the older `?titlebar=windows`) previews that platform's window controls. */
export function previewPlatformFromUrl(search: string): WindowPlatform | null {
  const params = new URLSearchParams(search)
  const platform = params.get('platform') ?? params.get('titlebar')
  return platform === 'macos' || platform === 'windows' || platform === 'linux' ? platform : null
}
