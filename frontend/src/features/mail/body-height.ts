/**
 * Global message bus and feedback-loop guard for isolated body iframes.
 *
 * One `window` listener dispatches validated `{ type: 'mailx:body-*' }`
 * messages by `event.source` so large conversations do not attach per-card
 * global listeners, and never relies on a document capability token in postMessage.
 */

import { instanceStorageKey } from '@/lib/instance-storage'
import type { BodyImageSource } from '@/lib/mailx-client'
import type { GestureTrace } from './mouse-gestures'

export const MIN_AUTO_HEIGHT = 48
export const MAX_AUTO_HEIGHT = 16_000
export const FALLBACK_AUTO_HEIGHT = 400
export const AUTOSIZE_TIMEOUT_MS = 1500
/** Feedback-loop constant-step drift must occur within this window to trip (avoids locking on slow multi-image loads). */
export const DRIFT_WINDOW_MS = 2000
const MAX_MENU_SELECTION_CHARS = 1_000_000
const MAX_IMAGE_ALT_CHARS = 200
const MAX_GALLERY_IMAGES = 50
const MAX_HYDRATE_SLOTS = 200
const MAX_HEIGHT_CACHE_ENTRIES = 240
const ALLOWED_HYDRATED_DATA_URL_RE = /^data:image\/(png|jpeg|gif|webp|avif|bmp|x-icon);base64,/i

function hasControlChar(value: string): boolean {
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i)
    if (code < 0x20 || code === 0x7f) return true
  }
  return false
}

const bodyHeightCaches = new WeakMap<object, { storageKey: string; heights: Map<string, number> }>()

/**
 * Measured heights also live here, so a message reopened after a restart is
 * shown at its last height at once instead of behind a mask while it is
 * measured again. Keys hold only opaque message ids and the variant.
 */
const HEIGHT_STORAGE_KEY = 'mailx.bodyHeights.v1'
const MAX_STORED_KEY_LENGTH = 256

function storedHeights(storageKey: string): Map<string, number> {
  const heights = new Map<string, number>()
  try {
    const value: unknown = JSON.parse(localStorage.getItem(storageKey) ?? '[]')
    if (!Array.isArray(value)) return heights
    for (const entry of value.slice(-MAX_HEIGHT_CACHE_ENTRIES)) {
      if (!Array.isArray(entry) || entry.length !== 2) continue
      const [key, height] = entry as unknown[]
      if (typeof key !== 'string' || key.length === 0 || key.length > MAX_STORED_KEY_LENGTH || hasControlChar(key)) continue
      if (typeof height !== 'number' || !Number.isFinite(height) || height < MIN_AUTO_HEIGHT || height > MAX_AUTO_HEIGHT) continue
      heights.set(key, Math.ceil(height))
    }
  } catch {
    // Unreadable or unavailable storage: start with nothing remembered.
  }
  return heights
}

function storeHeights(storageKey: string, heights: Map<string, number>) {
  try {
    localStorage.setItem(storageKey, JSON.stringify([...heights]))
  } catch {
    // Full or unavailable storage: keep remembering in memory only.
  }
}

function cacheForClient(client: object) {
  let cache = bodyHeightCaches.get(client)
  if (!cache) {
    const storageKey = instanceStorageKey(HEIGHT_STORAGE_KEY)
    cache = { storageKey, heights: storedHeights(storageKey) }
    bodyHeightCaches.set(client, cache)
  }
  return cache
}

export function bodyHeightCacheKey(
  emailId: string,
  translation?: string,
  bilingualStyle?: string,
  foldQuotedReplies = true,
): string {
  const base = bilingualStyle
    ? `${emailId}:${translation ?? 'orig'}:bilingual:${bilingualStyle}`
    : `${emailId}:${translation ?? 'orig'}`
  return foldQuotedReplies ? base : `${base}:expanded`
}

export function getCachedBodyHeight(client: object, key: string): number | null {
  const { heights: cache } = cacheForClient(client)
  const cached = cache.get(key)
  if (cached === undefined) return null
  // Refresh LRU order.
  cache.delete(key)
  cache.set(key, cached)
  return cached
}

export function rememberBodyHeight(client: object, key: string, height: number): void {
  if (!Number.isFinite(height) || height < MIN_AUTO_HEIGHT) return
  const { storageKey, heights: cache } = cacheForClient(client)
  const normalized = Math.min(MAX_AUTO_HEIGHT, Math.ceil(height))
  const unchanged = cache.get(key) === normalized
  if (cache.has(key)) cache.delete(key)
  cache.set(key, normalized)
  while (cache.size > MAX_HEIGHT_CACHE_ENTRIES) {
    const oldest = cache.keys().next().value
    if (oldest === undefined) break
    cache.delete(oldest)
  }
  if (!unchanged && key.length <= MAX_STORED_KEY_LENGTH) storeHeights(storageKey, cache)
}

export function clearBodyHeightCache(client: object): void {
  const cache = bodyHeightCaches.get(client)
  cache?.heights.clear()
  try {
    localStorage.removeItem(cache?.storageKey ?? instanceStorageKey(HEIGHT_STORAGE_KEY))
  } catch {
    // Unavailable storage: clearing memory is enough.
  }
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

export type BodyContextMenuLink = {
  kind: 'link' | 'action'
  index: number
}

export type BodyImageGalleryItem = {
  source: BodyImageSource
  alt: string
}

export type BodyContextMenuImage = {
  source: BodyImageSource
  alt: string
  loaded: boolean
  /** Too large to show: only its original file can be saved. */
  oversized?: boolean
  gallery?: BodyImageGalleryItem[]
  activeIndex?: number
}

export type BodyContextMenuPayload = {
  x: number
  y: number
  selection: string
  link: BodyContextMenuLink | null
  image: BodyContextMenuImage | null
  blockedRemoteIndex: number | null
}

export type BodyImageOpenPayload = {
  activeIndex: number
  items: BodyImageGalleryItem[]
}

export type BodyNavigationDirection = 'back' | 'forward'

export type BodyForwardedKeyPayload = {
  key: string
  shiftKey: boolean
  altKey: boolean
  metaKey: boolean
  ctrlKey: boolean
}

export type BodyInputHandler = {
  onGesturePreview?: (trace: GestureTrace | null, begin?: boolean) => void
  onGestureEscape?: () => boolean
  onGestureRelease?: (x: number, y: number) => boolean
  onNavigate?: (direction: BodyNavigationDirection) => void
  onKey?: (payload: BodyForwardedKeyPayload) => void
}

export type HydratableBodyImageSource = Exclude<BodyImageSource, { kind: 'data' }>

export type EmbeddedBodyImageSource = Extract<BodyImageSource, { kind: 'part' | 'partIndex' }>

export type BodyHydrateSlot = {
  slotId: number
  source: HydratableBodyImageSource
}

export type BodyFrameHandlers = {
  gestureRect?: () => DOMRect | undefined
  onHeight?: (payload: BodyHeightPayload) => void
  onFocus?: () => void
  onLinkClick?: (payload: BodyContextMenuLink) => void
  onLinkMenu?: (payload: BodyLinkMenuPayload) => void
  onContextMenu?: (payload: BodyContextMenuPayload) => void
  onDismissMenu?: () => void
  onImageOpen?: (payload: BodyImageOpenPayload) => void
  /** Asked for the original of an embedded image that is too large to show. */
  onImageSave?: (source: EmbeddedBodyImageSource) => void
  onHydrateSlots?: (slots: BodyHydrateSlot[]) => void
  onSubresourceError?: (slot: BodyHydrateSlot) => void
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

export function postBodySelectAll(target: Window | null | undefined) {
  try {
    target?.postMessage({ type: 'mailx:body-select-all' }, '*')
  } catch {
    // Frame may already be detached.
  }
}

export function postBodyCollectImages(target: Window | null | undefined) {
  try {
    target?.postMessage({ type: 'mailx:body-collect-images' }, '*')
  } catch {
    // Frame may already be detached.
  }
}

export function postBodyHydrateImage(
  target: Window | null | undefined,
  slotId: number,
  dataUrl: string,
) {
  if (!Number.isSafeInteger(slotId) || slotId < 0 || slotId >= MAX_HYDRATE_SLOTS || !ALLOWED_HYDRATED_DATA_URL_RE.test(dataUrl)) {
    return
  }
  try {
    target?.postMessage({ type: 'mailx:body-hydrate-image', slotId, dataUrl }, '*')
  } catch {
    // Frame may already be detached.
  }
}

const handlers = new WeakMap<MessageEventSource, BodyFrameHandlers>()
const registeredEntries = new Set<BodyFrameHandlers>()
const extraMenuDismissers = new Set<() => void>()
const bodyInputHandlers = new Set<BodyInputHandler>()
let tracingFrame: BodyFrameHandlers | null = null
const suppressFrameMenu = new WeakSet<BodyFrameHandlers>()

function clearFrameTrace(entry: BodyFrameHandlers) {
  if (tracingFrame !== entry) return
  tracingFrame = null
  for (const handler of bodyInputHandlers) handler.onGesturePreview?.(null)
}
let legacyWebviewNoticeDismissed = false
const legacyWebviewNoticeListeners = new Set<() => void>()

export function isLegacyWebviewNoticeDismissed(): boolean {
  return legacyWebviewNoticeDismissed
}

export function dismissLegacyWebviewNotice(): void {
  if (legacyWebviewNoticeDismissed) return
  legacyWebviewNoticeDismissed = true
  for (const listener of legacyWebviewNoticeListeners) listener()
}

export function subscribeLegacyWebviewNotice(listener: () => void): () => void {
  legacyWebviewNoticeListeners.add(listener)
  return () => {
    legacyWebviewNoticeListeners.delete(listener)
  }
}

export function resetLegacyWebviewNoticeForTests(): void {
  legacyWebviewNoticeDismissed = false
  for (const listener of legacyWebviewNoticeListeners) listener()
}

const ALLOWED_UNMODIFIED_FORWARDED_KEYS = new Set([
  'Escape', 'Delete', 'Backspace',
  'j', 'k', 'o', 'e', 'b', 'l', 'v', 's', 'u', 'r', 'a', 'f',
  'J', 'K', 'O', 'E', 'B', 'L', 'V', 'S', 'U', 'R', 'A', 'F',
])
const ALLOWED_SHIFT_OPTIONAL_FORWARDED_KEYS = new Set(['/', '?', '#'])

function isAllowedForwardedKey(payload: BodyForwardedKeyPayload): boolean {
  const { key, shiftKey, altKey, metaKey, ctrlKey } = payload
  if ((key === 'p' || key === 'P') && !shiftKey && !altKey && metaKey !== ctrlKey) {
    return true
  }
  if (ctrlKey) return false
  if (key === 'ArrowLeft' || key === 'ArrowRight') {
    return altKey && !metaKey && !shiftKey
  }
  if (key === '[' || key === ']') {
    return metaKey && !altKey && !shiftKey
  }
  if (altKey || metaKey) return false
  if (ALLOWED_SHIFT_OPTIONAL_FORWARDED_KEYS.has(key)) return true
  return !shiftKey && ALLOWED_UNMODIFIED_FORWARDED_KEYS.has(key)
}

export function registerBodyInputHandler(handler: BodyInputHandler): () => void {
  bodyInputHandlers.add(handler)
  return () => {
    bodyInputHandlers.delete(handler)
  }
}

export function registerBodyMenuDismisser(dismiss: () => void): () => void {
  extraMenuDismissers.add(dismiss)
  return () => {
    extraMenuDismissers.delete(dismiss)
  }
}

export function dismissAllBodyMenus(except?: (() => void) | BodyFrameHandlers) {
  for (const candidate of registeredEntries) {
    if (candidate !== except) candidate.onDismissMenu?.()
  }
  for (const dismiss of extraMenuDismissers) {
    if (dismiss !== except) dismiss()
  }
}

function parseImageGalleryItem(candidate: unknown): BodyImageGalleryItem | null {
  if (!candidate || typeof candidate !== 'object') return null
  const record = candidate as Record<string, unknown>
  const alt = typeof record.alt === 'string' ? record.alt.slice(0, MAX_IMAGE_ALT_CHARS) : ''
  if (record.kind === 'part' && typeof record.cid === 'string' && record.cid.length > 0 && !hasControlChar(record.cid)) {
    return { source: { kind: 'part', cid: record.cid }, alt }
  }
  if (
    (record.kind === 'partIndex' || record.kind === 'remote' || record.kind === 'data')
    && typeof record.index === 'number'
    && Number.isSafeInteger(record.index)
    && record.index >= 0
  ) {
    return { source: { kind: record.kind, index: record.index }, alt }
  }
  return null
}

function parseImageGallery(rawItems: unknown): BodyImageGalleryItem[] {
  if (!Array.isArray(rawItems) || rawItems.length === 0) return []
  const items: BodyImageGalleryItem[] = []
  for (const candidate of rawItems.slice(0, MAX_GALLERY_IMAGES)) {
    const parsed = parseImageGalleryItem(candidate)
    if (parsed) items.push(parsed)
  }
  return items
}

function parseContextMenuLink(raw: unknown): BodyContextMenuLink | null {
  if (!raw || typeof raw !== 'object') return null
  const record = raw as Record<string, unknown>
  if (
    (record.kind === 'link' || record.kind === 'action')
    && typeof record.index === 'number'
    && Number.isSafeInteger(record.index)
    && record.index >= 0
  ) {
    return { kind: record.kind, index: record.index }
  }
  return null
}

function parseHydratableSource(raw: unknown): HydratableBodyImageSource | null {
  if (!raw || typeof raw !== 'object') return null
  const record = raw as Record<string, unknown>
  if (record.kind === 'part' && typeof record.cid === 'string' && record.cid.length > 0 && !hasControlChar(record.cid)) {
    return { kind: 'part', cid: record.cid }
  }
  if (
    (record.kind === 'partIndex' || record.kind === 'remote')
    && typeof record.index === 'number'
    && Number.isSafeInteger(record.index)
    && record.index >= 0
  ) {
    return { kind: record.kind, index: record.index }
  }
  return null
}

function parseHydrateSlot(raw: unknown): BodyHydrateSlot | null {
  if (!raw || typeof raw !== 'object') return null
  const record = raw as Record<string, unknown>
  const slotId = record.slotId
  if (typeof slotId !== 'number' || !Number.isSafeInteger(slotId) || slotId < 0 || slotId >= MAX_HYDRATE_SLOTS) {
    return null
  }
  const source = parseHydratableSource(record.source)
  if (!source) return null
  return { slotId, source }
}

function parseContextMenuImage(raw: unknown): BodyContextMenuImage | null {
  const base = parseImageGalleryItem(raw)
  if (!base) return null
  const record = raw as Record<string, unknown>
  const loaded = record.loaded !== false
  const gallery = parseImageGallery(record.gallery)
  const rawIndex = typeof record.activeIndex === 'number' && Number.isSafeInteger(record.activeIndex) ? record.activeIndex : 0
  return {
    source: base.source,
    alt: base.alt,
    loaded,
    ...(!loaded && record.oversized === true ? { oversized: true } : {}),
    ...(gallery.length > 0 ? { gallery, activeIndex: Math.min(Math.max(rawIndex, 0), gallery.length - 1) } : {}),
  }
}

function onWindowMessage(event: MessageEvent) {
  // Desktop body frames have opaque origins. The registered source identifies the iframe.
  if (event.origin !== 'null' || !event.source) return
  const entry = handlers.get(event.source)
  if (!entry) return
  const data = event.data as Record<string, unknown> | null
  if (!data || typeof data !== 'object') return
  if (data.type === 'mailx:body-gesture') {
    const { startX, startY, x, y } = data
    const rect = entry.gestureRect?.()
    // WebView2 can keep delivering events to the captured body outside its
    // bounds. Only the press has to be inside the frame.
    const px = rect && typeof x === 'number' ? rect.left + x : NaN
    const py = rect && typeof y === 'number' ? rect.top + y : NaN
    const inWindow = px >= 0 && py >= 0 && px <= window.innerWidth && py <= window.innerHeight
    if (data.end === true) {
      if (tracingFrame !== entry) return
      if (data.release === true && inWindow) {
        for (const handler of bodyInputHandlers) {
          if (handler.onGestureRelease?.(px, py)) {
            suppressFrameMenu.add(entry)
            break
          }
        }
      }
      return clearFrameTrace(entry)
    }
    if (!rect || !inWindow || typeof startX !== 'number' || typeof startY !== 'number'
      || !Number.isFinite(startX) || !Number.isFinite(startY)
      || startX < 0 || startY < 0 || startX > rect.width || startY > rect.height) return
    const begin = data.begin === true
    if (begin) {
      if (x !== startX || y !== startY) return
      suppressFrameMenu.delete(entry)
      if (tracingFrame) clearFrameTrace(tracingFrame)
      tracingFrame = entry
    } else if (tracingFrame !== entry) return
    for (const handler of bodyInputHandlers) {
      handler.onGesturePreview?.({ startX: rect.left + startX, startY: rect.top + startY, x: px, y: py }, begin)
    }
    return
  }
  if (data.type === 'mailx:body-focus') {
    entry.onFocus?.()
    return
  }
  if (data.type === 'mailx:body-dismiss-menu') {
    dismissAllBodyMenus()
    return
  }
  if (data.type === 'mailx:body-navigate') {
    const direction = data.direction
    if (direction !== 'back' && direction !== 'forward') return
    for (const inputHandler of bodyInputHandlers) {
      inputHandler.onNavigate?.(direction)
    }
    return
  }
  if (data.type === 'mailx:body-key') {
    const key = data.key
    if (typeof key !== 'string') return
    const payload: BodyForwardedKeyPayload = {
      key,
      shiftKey: data.shiftKey === true,
      altKey: data.altKey === true,
      metaKey: data.metaKey === true,
      ctrlKey: data.ctrlKey === true,
    }
    if (!isAllowedForwardedKey(payload)) return
    if (key === 'Escape' && tracingFrame === entry) {
      for (const handler of bodyInputHandlers) {
        if (handler.onGestureEscape?.()) {
          suppressFrameMenu.add(entry)
          return
        }
      }
    }
    for (const inputHandler of bodyInputHandlers) {
      inputHandler.onKey?.(payload)
    }
    return
  }
  if (data.type === 'mailx:body-link-click') {
    const link = parseContextMenuLink(data)
    if (!link) return
    dismissAllBodyMenus()
    entry.onLinkClick?.(link)
    return
  }
  if (data.type === 'mailx:body-context-menu') {
    const x = data.x
    const y = data.y
    if (typeof x !== 'number' || !Number.isFinite(x) || typeof y !== 'number' || !Number.isFinite(y)) return
    if (suppressFrameMenu.delete(entry) && data.fromGesture === true) return
    const selection = typeof data.selection === 'string' ? data.selection.slice(0, MAX_MENU_SELECTION_CHARS) : ''
    const link = parseContextMenuLink(data.link)
    const image = parseContextMenuImage(data.image)
    const rawBlocked = data.blockedRemoteIndex
    const blockedRemoteIndex = typeof rawBlocked === 'number' && Number.isSafeInteger(rawBlocked) && rawBlocked >= 0
      ? rawBlocked
      : null
    dismissAllBodyMenus(entry)
    entry.onContextMenu?.({ x, y, selection, link, image, blockedRemoteIndex })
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
    dismissAllBodyMenus(entry)
    if (entry.onLinkMenu) {
      entry.onLinkMenu({ kind, index, x, y, selection })
    } else {
      entry.onContextMenu?.({ x, y, selection, link: { kind, index }, image: null, blockedRemoteIndex: null })
    }
    return
  }
  if (data.type === 'mailx:body-image-open') {
    const items = parseImageGallery(data.items)
    if (items.length === 0) return
    const rawIndex = typeof data.activeIndex === 'number' && Number.isSafeInteger(data.activeIndex) ? data.activeIndex : 0
    const activeIndex = Math.min(Math.max(rawIndex, 0), items.length - 1)
    entry.onImageOpen?.({ activeIndex, items })
    return
  }
  if (data.type === 'mailx:body-image-save') {
    const source = parseHydratableSource(data.source)
    if (source && source.kind !== 'remote') entry.onImageSave?.(source)
    return
  }
  if (data.type === 'mailx:body-hydrate-slots') {
    if (!Array.isArray(data.slots)) return
    const slots: BodyHydrateSlot[] = []
    for (const candidate of data.slots.slice(0, MAX_HYDRATE_SLOTS)) {
      const parsed = parseHydrateSlot(candidate)
      if (parsed) slots.push(parsed)
    }
    entry.onHydrateSlots?.(slots)
    return
  }
  if (data.type === 'mailx:body-subresource-error') {
    const slot = parseHydrateSlot(data)
    if (slot) entry.onSubresourceError?.(slot)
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
    clearFrameTrace(entry)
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

/** Maximum container width delta (px) attributable to a vertical scrollbar gutter toggle. */
const MAX_SCROLLBAR_SWING_PX = 32

/**
 * Guards an auto-sized iframe against layout feedback loops:
 * 1. Ignores <=1px sub-pixel jitter.
 * 2. Detects A <-> B oscillation (e.g. scrollbar or media query toggling) and
 *    locks at the larger of the two values.
 * 3. Detects rapid constant-step monotonic runaway drift (8 consecutive samples
 *    within `DRIFT_WINDOW_MS`) and locks without false-triggering on slow
 *    multi-image loads.
 * 4. Unlocks on genuine container width change (`noteWidthChange`) so
 *    window/pane resizing cleanly re-measures, while preserving history and any
 *    active lock across narrow A <-> B scrollbar-gutter width bounces.
 */
export function createHeightGuard(now: () => number = () => Date.now()) {
  let history: { height: number; at: number }[] = []
  let widths: { width: number; at: number }[] = []
  let current: number | null = null
  let locked = false

  return {
    reset() {
      history = []
      widths = []
      current = null
      locked = false
    },
    noteWidthChange(nextWidth?: number, prevWidth?: number) {
      const ts = now()
      if (
        typeof nextWidth === 'number'
        && Number.isFinite(nextWidth)
        && typeof prevWidth === 'number'
        && Number.isFinite(prevWidth)
      ) {
        widths = widths.filter((item) => ts - item.at <= DRIFT_WINDOW_MS)
        if (widths.length === 0) {
          widths.push({ width: prevWidth, at: ts })
        }
        const delta = Math.abs(nextWidth - prevWidth)
        const revisited = widths
          .slice(0, -1)
          .some((item) => Math.abs(item.width - nextWidth) <= 1.5)
        widths.push({ width: nextWidth, at: ts })
        if (widths.length > 8) widths.shift()
        const minW = Math.min(...widths.map((item) => item.width))
        const maxW = Math.max(...widths.map((item) => item.width))
        const spanW = maxW - minW
        if (delta <= MAX_SCROLLBAR_SWING_PX && spanW <= MAX_SCROLLBAR_SWING_PX && revisited) {
          return
        }
        if (delta > MAX_SCROLLBAR_SWING_PX || spanW > MAX_SCROLLBAR_SWING_PX) {
          widths = [{ width: nextWidth, at: ts }]
        }
      } else {
        widths = []
      }
      locked = false
      history = current !== null ? [{ height: current, at: ts }] : []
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

      // Check A -> B -> A -> B -> A -> B oscillation (3 full cycles, <=1px rounding tolerance).
      if (history.length >= 6) {
        const tail = history.slice(-6).map((item) => item.height)
        const [a, b, c, d, e, f] = tail
        if (
          Math.abs(a - c) <= 1
          && Math.abs(c - e) <= 1
          && Math.abs(b - d) <= 1
          && Math.abs(d - f) <= 1
          && Math.abs(a - b) > 1
        ) {
          const settled = Math.max(a, b, c, d, e, f)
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
