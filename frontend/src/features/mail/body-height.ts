/**
 * Global message bus and feedback-loop guard for isolated body iframes.
 *
 * One `window` listener dispatches validated `{ type: 'mailx:body-*' }`
 * messages by `event.source` so large conversations do not attach per-card
 * global listeners, and never relies on a document capability token in postMessage.
 */

import type { BodyImageSource } from '@/lib/mailx-client'

export const MIN_AUTO_HEIGHT = 48
export const MAX_AUTO_HEIGHT = 16_000
export const FALLBACK_AUTO_HEIGHT = 400
export const AUTOSIZE_TIMEOUT_MS = 1500
/** Feedback-loop constant-step drift must occur within this window to trip (avoids locking on slow multi-image loads). */
export const DRIFT_WINDOW_MS = 2000
const MAX_MENU_SELECTION_CHARS = 1_000_000
const MAX_IMAGE_ALT_CHARS = 200
const MAX_GALLERY_IMAGES = 50
const MAX_HEIGHT_CACHE_ENTRIES = 240

function hasControlChar(value: string): boolean {
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i)
    if (code < 0x20 || code === 0x7f) return true
  }
  return false
}

const bodyHeightCaches = new WeakMap<object, Map<string, number>>()

function cacheForClient(client: object): Map<string, number> {
  let cache = bodyHeightCaches.get(client)
  if (!cache) {
    cache = new Map<string, number>()
    bodyHeightCaches.set(client, cache)
  }
  return cache
}

export function bodyHeightCacheKey(emailId: string, translation?: string, bilingualStyle?: string): string {
  return bilingualStyle ? `${emailId}:${translation ?? 'orig'}:bilingual:${bilingualStyle}` : `${emailId}:${translation ?? 'orig'}`
}

export function getCachedBodyHeight(client: object, key: string): number | null {
  const cache = bodyHeightCaches.get(client)
  if (!cache) return null
  const cached = cache.get(key)
  if (cached === undefined) return null
  // Refresh LRU order.
  cache.delete(key)
  cache.set(key, cached)
  return cached
}

export function rememberBodyHeight(client: object, key: string, height: number): void {
  if (!Number.isFinite(height) || height < MIN_AUTO_HEIGHT) return
  const cache = cacheForClient(client)
  const normalized = Math.min(MAX_AUTO_HEIGHT, Math.ceil(height))
  if (cache.has(key)) cache.delete(key)
  cache.set(key, normalized)
  while (cache.size > MAX_HEIGHT_CACHE_ENTRIES) {
    const oldest = cache.keys().next().value
    if (oldest === undefined) break
    cache.delete(oldest)
  }
}

export function clearBodyHeightCache(client: object): void {
  bodyHeightCaches.get(client)?.clear()
}

export type BodyHeightPayload = {
  height: number
  clamped: boolean
}

export type BodyLinkMenuPayload = {
  kind: 'link' | 'action'
  index: number
  x: number
  y: number
  selection: string
}

export type BodyImageGalleryItem = {
  source: BodyImageSource
  alt: string
}

export type BodyImageOpenPayload = {
  activeIndex: number
  items: BodyImageGalleryItem[]
}

export type BodyFrameHandlers = {
  onHeight?: (payload: BodyHeightPayload) => void
  onFocus?: () => void
  onLinkMenu?: (payload: BodyLinkMenuPayload) => void
  onDismissMenu?: () => void
  onImageOpen?: (payload: BodyImageOpenPayload) => void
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

const handlers = new WeakMap<MessageEventSource, BodyFrameHandlers>()
const registeredEntries = new Set<BodyFrameHandlers>()

function onWindowMessage(event: MessageEvent) {
  // Desktop body frames have opaque origins. The registered source identifies the iframe.
  if (event.origin !== 'null' || !event.source) return
  const entry = handlers.get(event.source)
  if (!entry) return
  const data = event.data as Record<string, unknown> | null
  if (!data || typeof data !== 'object') return
  if (data.type === 'mailx:body-focus') {
    entry.onFocus?.()
    return
  }
  if (data.type === 'mailx:body-dismiss-menu') {
    for (const candidate of registeredEntries) {
      candidate.onDismissMenu?.()
    }
    return
  }
  if (data.type === 'mailx:body-link-menu') {
    const kind = data.kind
    const index = data.index
    const x = data.x
    const y = data.y
    if ((kind !== 'link' && kind !== 'action') || typeof index !== 'number' || !Number.isSafeInteger(index) || index < 0) return
    if (typeof x !== 'number' || !Number.isFinite(x) || typeof y !== 'number' || !Number.isFinite(y)) return
    const selection = typeof data.selection === 'string' ? data.selection.slice(0, MAX_MENU_SELECTION_CHARS) : ''
    for (const candidate of registeredEntries) {
      if (candidate !== entry) candidate.onDismissMenu?.()
    }
    entry.onLinkMenu?.({ kind, index, x, y, selection })
    return
  }
  if (data.type === 'mailx:body-image-open') {
    const rawItems = data.items
    if (!Array.isArray(rawItems) || rawItems.length === 0) return
    const items: BodyImageGalleryItem[] = []
    for (const candidate of rawItems.slice(0, MAX_GALLERY_IMAGES)) {
      if (!candidate || typeof candidate !== 'object') continue
      const record = candidate as Record<string, unknown>
      const alt = typeof record.alt === 'string' ? record.alt.slice(0, MAX_IMAGE_ALT_CHARS) : ''
      if (record.kind === 'part' && typeof record.cid === 'string' && record.cid.length > 0 && !hasControlChar(record.cid)) {
        items.push({ source: { kind: 'part', cid: record.cid }, alt })
      } else if (
        (record.kind === 'partIndex' || record.kind === 'remote')
        && typeof record.index === 'number'
        && Number.isSafeInteger(record.index)
        && record.index >= 0
      ) {
        items.push({ source: { kind: record.kind, index: record.index }, alt })
      }
    }
    if (items.length === 0) return
    const rawIndex = typeof data.activeIndex === 'number' && Number.isSafeInteger(data.activeIndex) ? data.activeIndex : 0
    const activeIndex = Math.min(Math.max(rawIndex, 0), items.length - 1)
    entry.onImageOpen?.({ activeIndex, items })
    return
  }
  if (data.type !== 'mailx:body-height') return
  const raw = data.height
  if (typeof raw !== 'number' || !Number.isFinite(raw) || raw < 0) return
  const clamped = data.clamped === true || raw > MAX_AUTO_HEIGHT
  const height = Math.min(MAX_AUTO_HEIGHT, Math.max(MIN_AUTO_HEIGHT, Math.ceil(raw)))
  entry.onHeight?.({ height, clamped })
}

export function registerBodyHeightListener(
  source: MessageEventSource,
  handler: ((payload: BodyHeightPayload) => void) | BodyFrameHandlers,
): () => void {
  const entry: BodyFrameHandlers = typeof handler === 'function' ? { onHeight: handler } : handler
  if (registeredEntries.size === 0) {
    window.addEventListener('message', onWindowMessage)
  }
  const previous = handlers.get(source)
  if (previous) registeredEntries.delete(previous)
  registeredEntries.add(entry)
  handlers.set(source, entry)
  let released = false
  return () => {
    if (released) return
    released = true
    registeredEntries.delete(entry)
    if (handlers.get(source) === entry) {
      handlers.delete(source)
    }
    if (registeredEntries.size === 0) {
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
