/**
 * Global message bus and feedback-loop guard for auto-sized isolated body iframes.
 *
 * One `window` listener dispatches validated `{ type: 'mailx:body-height' }`
 * messages by `event.source` so large conversations do not attach per-card
 * global listeners, and never relies on a document capability token in postMessage.
 */

export const MIN_AUTO_HEIGHT = 48
export const MAX_AUTO_HEIGHT = 16_000
export const FALLBACK_AUTO_HEIGHT = 400
export const AUTOSIZE_TIMEOUT_MS = 1500
/** Feedback-loop constant-step drift must occur within this window to trip (avoids locking on slow multi-image loads). */
export const DRIFT_WINDOW_MS = 2000

export type BodyHeightPayload = {
  height: number
  clamped: boolean
}

export type BodyFrameHandlers = {
  onHeight: (payload: BodyHeightPayload) => void
  onFocus?: () => void
}

export function postBodyHeightAck(target: Window | null | undefined, overflow: 'hidden' | 'auto') {
  try {
    target?.postMessage({ type: 'mailx:body-height-ack', overflow }, '*')
  } catch {
    // Frame may already be detached.
  }
}

export function postBodyHeightProbe(target: Window | null | undefined) {
  try {
    target?.postMessage({ type: 'mailx:body-height-probe' }, '*')
  } catch {
    // Frame may already be detached.
  }
}

import { getActiveWebBodyOrigin } from '@/features/web-auth/auth-api'
import { webBackend } from '@/lib/dev-mock'

/**
 * Escape hatch to fall back to zero-script `sandbox=""` fixed-height cards
 * without code changes if a platform WebView issue is discovered.
 * In Web mode (`body_server.rs`), `script-src 'none'` is enforced by CSP, so
 * zero-script fixed/flex sizing is always used cleanly.
 */
export function isBodyAutosizeEnabled(): boolean {
  if (webBackend) {
    return false
  }
  if (typeof import.meta !== 'undefined' && import.meta.env?.VITE_MAILX_DISABLE_BODY_AUTOSIZE === '1') {
    return false
  }
  try {
    if (typeof window !== 'undefined' && window.localStorage?.getItem('mailx.disableBodyAutosize') === '1') {
      return false
    }
  } catch {
    // Ignore storage access errors in restricted environments.
  }
  return true
}

const handlers = new WeakMap<MessageEventSource, BodyFrameHandlers>()
let activeRegistrations = 0

function onWindowMessage(event: MessageEvent) {
  // Opaque sandbox (`sandbox="allow-scripts"` without `allow-same-origin`) reports `"null"`,
  // while isolated web body sandbox reports `getActiveWebBodyOrigin()`.
  const expectedWebOrigin = getActiveWebBodyOrigin()
  const originAllowed =
    event.origin === 'null' || (Boolean(expectedWebOrigin) && event.origin === expectedWebOrigin)
  if (!originAllowed || !event.source) return
  const entry = handlers.get(event.source)
  if (!entry) return
  const data = event.data as Record<string, unknown> | null
  if (!data || typeof data !== 'object') return
  if (data.type === 'mailx:body-focus') {
    entry.onFocus?.()
    return
  }
  if (data.type !== 'mailx:body-height') return
  const raw = data.height
  if (typeof raw !== 'number' || !Number.isFinite(raw) || raw < 0) return
  const clamped = data.clamped === true || raw > MAX_AUTO_HEIGHT
  const height = Math.min(MAX_AUTO_HEIGHT, Math.max(MIN_AUTO_HEIGHT, Math.ceil(raw)))
  entry.onHeight({ height, clamped })
}

export function registerBodyHeightListener(
  source: MessageEventSource,
  handler: ((payload: BodyHeightPayload) => void) | BodyFrameHandlers,
): () => void {
  const entry: BodyFrameHandlers = typeof handler === 'function' ? { onHeight: handler } : handler
  if (activeRegistrations === 0) {
    window.addEventListener('message', onWindowMessage)
  }
  activeRegistrations += 1
  handlers.set(source, entry)
  let released = false
  return () => {
    if (released) return
    released = true
    if (handlers.get(source) === entry) {
      handlers.delete(source)
    }
    activeRegistrations = Math.max(0, activeRegistrations - 1)
    if (activeRegistrations === 0) {
      window.removeEventListener('message', onWindowMessage)
    }
  }
}

export type HeightGuardResult =
  | { accept: false }
  | { accept: true; height: number; locked: boolean }

/**
 * Guards an auto-sized iframe against layout feedback loops:
 * 1. Ignores <=1px sub-pixel jitter.
 * 2. Detects A <-> B oscillation (e.g. scrollbar or media query toggling) and
 *    locks at the larger of the two values.
 * 3. Detects rapid constant-step monotonic runaway drift (8 consecutive samples
 *    within `DRIFT_WINDOW_MS`) and locks without false-triggering on slow
 *    multi-image loads.
 * 4. Unlocks on container width change (`noteWidthChange`) so window/pane
 *    resizing cleanly re-measures.
 */
export function createHeightGuard(now: () => number = () => Date.now()) {
  let history: { height: number; at: number }[] = []
  let current: number | null = null
  let locked = false

  return {
    reset() {
      history = []
      current = null
      locked = false
    },
    noteWidthChange() {
      locked = false
      history = current !== null ? [{ height: current, at: now() }] : []
    },
    isLocked() {
      return locked
    },
    accept(next: number): HeightGuardResult {
      if (locked) return { accept: false }
      if (current !== null && Math.abs(next - current) <= 1) return { accept: false }

      const ts = now()
      history.push({ height: next, at: ts })
      if (history.length > 12) history.shift()

      // Check A -> B -> A -> B -> A -> B oscillation (3 full cycles).
      if (history.length >= 6) {
        const tail = history.slice(-6).map((item) => item.height)
        const [a, b, c, d, e, f] = tail
        if (a === c && c === e && b === d && d === f && a !== b) {
          const settled = Math.max(a, b)
          current = settled
          locked = true
          return { accept: true, height: settled, locked: true }
        }
      }

      // Check rapid constant-step linear runaway growth within DRIFT_WINDOW_MS.
      if (history.length >= 8) {
        const tail = history.slice(-8)
        const span = tail[tail.length - 1].at - tail[0].at
        if (span <= DRIFT_WINDOW_MS) {
          const deltas: number[] = []
          let allPositive = true
          for (let i = 1; i < tail.length; i += 1) {
            const delta = tail[i].height - tail[i - 1].height
            if (delta <= 0) {
              allPositive = false
              break
            }
            deltas.push(delta)
          }
          if (allPositive) {
            const minDelta = Math.min(...deltas)
            const maxDelta = Math.max(...deltas)
            if (maxDelta - minDelta <= 4) {
              current = next
              locked = true
              return { accept: true, height: next, locked: true }
            }
          }
        }
      }

      current = next
      return { accept: true, height: next, locked: false }
    },
  }
}
