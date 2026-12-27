import { useCallback, useEffect, useEffectEvent, useRef, useState } from 'react'
import type { MouseEvent as ReactMouseEvent, PointerEvent as ReactPointerEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  ArrowLeft01Icon,
  ArrowRight01Icon,
  Cancel01Icon,
  Download04Icon,
  RefreshIcon,
  ZoomInIcon,
  ZoomOutIcon,
} from '@hugeicons/core-free-icons'
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { ErrorNotice } from '@/components/error-notice'
import { Spinner } from '@/components/ui/spinner'
import { useDelayedFlag } from '@/hooks/use-delayed-flag'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { cn } from '@/lib/utils'

export type LightboxImageItem = {
  id: string
  label: string
  canSave?: boolean
}

const MIN_ZOOM = 0.5
const MAX_ZOOM = 4
// Discrete button/keyboard stops. One zoom-in press from 100% reaches 200%
// (the minimum useful magnification for dense mail images); wheel and pinch
// remain continuous between stops up to 400%.
const ZOOM_STOPS = [0.5, 0.75, 1, 2, 3, 4] as const
// Mouse wheels report pixels, lines or pages depending on OS / browser / device.
// Normalise every mode to roughly the same travel per notch before applying zoom.
const WHEEL_LINE_HEIGHT = 32
const WHEEL_PAGE_HEIGHT = 400
const WHEEL_DELTA_LIMIT = 200
const WHEEL_ZOOM_SPEED = 0.002

type LightboxView = { zoom: number; x: number; y: number }

const RESET_VIEW: LightboxView = { zoom: 1, x: 0, y: 0 }

type StageGeometry = {
  centerX: number
  centerY: number
  width: number
  height: number
  imageWidth: number
  imageHeight: number
}

type Point = { x: number; y: number }

function clampZoom(value: number): number {
  if (!Number.isFinite(value)) return 1
  // Keep sub-percent precision so many small trackpad/wheel steps accumulate
  // instead of rounding back to the previous value on every event.
  return Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, Math.round(value * 10000) / 10000))
}

function wheelZoomFactor(event: WheelEvent): number {
  const unit = event.deltaMode === 1 ? WHEEL_LINE_HEIGHT : event.deltaMode === 2 ? WHEEL_PAGE_HEIGHT : 1
  const delta = Math.max(-WHEEL_DELTA_LIMIT, Math.min(WHEEL_DELTA_LIMIT, event.deltaY * unit))
  if (delta === 0) return 1
  // Exponential steps keep zooming in and out symmetric around the current zoom.
  return Math.exp(-delta * WHEEL_ZOOM_SPEED)
}

function measureGeometry(frame: HTMLElement | null, img: HTMLImageElement | null): StageGeometry | null {
  if (!frame || !img) return null
  const rect = frame.getBoundingClientRect()
  const width = frame.clientWidth > 0 ? frame.clientWidth : rect.width
  const height = frame.clientHeight > 0 ? frame.clientHeight : rect.height
  const imageWidth = img.offsetWidth
  const imageHeight = img.offsetHeight
  if (width <= 0 || height <= 0 || rect.width <= 0 || rect.height <= 0 || imageWidth <= 0 || imageHeight <= 0) {
    return null
  }
  return {
    centerX: rect.left + rect.width / 2,
    centerY: rect.top + rect.height / 2,
    width,
    height,
    imageWidth,
    imageHeight,
  }
}

function canPanGeometry(geometry: StageGeometry, zoom: number): boolean {
  if (zoom <= 1) return false
  return geometry.imageWidth * zoom > geometry.width || geometry.imageHeight * zoom > geometry.height
}

function clampView(view: LightboxView, geometry: StageGeometry): LightboxView {
  const maxX = Math.max(0, (geometry.imageWidth * view.zoom - geometry.width) / 2)
  const maxY = Math.max(0, (geometry.imageHeight * view.zoom - geometry.height) / 2)
  const x = Math.max(-maxX, Math.min(maxX, view.x))
  const y = Math.max(-maxY, Math.min(maxY, view.y))
  if (x === view.x && y === view.y) return view
  return { zoom: view.zoom, x, y }
}

/** Zoom around a viewport point (cursor, pinch midpoint or viewport center). */
function zoomViewAt(view: LightboxView, nextZoom: number, anchor: Point, geometry: StageGeometry): LightboxView {
  const zoom = clampZoom(nextZoom)
  if (zoom === view.zoom) return view
  const ratio = zoom / view.zoom
  const x = anchor.x - geometry.centerX - (anchor.x - geometry.centerX - view.x) * ratio
  const y = anchor.y - geometry.centerY - (anchor.y - geometry.centerY - view.y) * ratio
  return clampView({ zoom, x, y }, geometry)
}

function panView(view: LightboxView, dx: number, dy: number, geometry: StageGeometry): LightboxView {
  if (view.zoom <= 1) return view
  return clampView({ ...view, x: view.x + dx, y: view.y + dy }, geometry)
}

function eventAnchor(event: { clientX?: number; clientY?: number }, geometry: StageGeometry): Point {
  const x = typeof event.clientX === 'number' && Number.isFinite(event.clientX) ? event.clientX : geometry.centerX
  const y = typeof event.clientY === 'number' && Number.isFinite(event.clientY) ? event.clientY : geometry.centerY
  return { x, y }
}

function pointerDistance(pointers: Map<number, Point>): number | null {
  if (pointers.size < 2) return null
  const [a, b] = Array.from(pointers.values())
  return Math.hypot(a.x - b.x, a.y - b.y)
}

const OVERVIEW_MAX_WIDTH = 132
const OVERVIEW_MAX_HEIGHT = 96

type OverviewMetrics = {
  imageWidth: number
  imageHeight: number
  frameWidth: number
  frameHeight: number
}

function roundOverview(value: number): number {
  return Math.round(value * 100) / 100
}

function canPanMetrics(metrics: OverviewMetrics, zoom: number): boolean {
  if (zoom <= 1) return false
  return metrics.imageWidth * zoom > metrics.frameWidth || metrics.imageHeight * zoom > metrics.frameHeight
}

/** Maps the zoomed viewport onto a thumbnail of the full image. */
function overviewLayout(metrics: OverviewMetrics, view: LightboxView) {
  if (!canPanMetrics(metrics, view.zoom)) return null
  const scale = Math.min(OVERVIEW_MAX_WIDTH / metrics.imageWidth, OVERVIEW_MAX_HEIGHT / metrics.imageHeight)
  const width = roundOverview(Math.max(1, metrics.imageWidth * scale))
  const height = roundOverview(Math.max(1, metrics.imageHeight * scale))
  const visibleWidth = Math.min(metrics.imageWidth, metrics.frameWidth / view.zoom)
  const visibleHeight = Math.min(metrics.imageHeight, metrics.frameHeight / view.zoom)
  const centerX = metrics.imageWidth / 2 - view.x / view.zoom
  const centerY = metrics.imageHeight / 2 - view.y / view.zoom
  const left = Math.min(metrics.imageWidth - visibleWidth, Math.max(0, centerX - visibleWidth / 2))
  const top = Math.min(metrics.imageHeight - visibleHeight, Math.max(0, centerY - visibleHeight / 2))
  return {
    width,
    height,
    viewport: {
      left: roundOverview((left / metrics.imageWidth) * width),
      top: roundOverview((top / metrics.imageHeight) * height),
      width: roundOverview((visibleWidth / metrics.imageWidth) * width),
      height: roundOverview((visibleHeight / metrics.imageHeight) * height),
    },
  }
}

/**
 * In-app lightbox for validated raster images (attachments and inline body images).
 * Decodes bytes via `URL.createObjectURL(new Blob([bytes]))` under `img-src blob:`
 * and always revokes object URLs on item change or unmount.
 *
 * Zoom input mirrors what each platform delivers:
 * - Chromium / WebView2 / Firefox trackpad pinch: `wheel` with `ctrlKey` (page zoom prevented).
 * - WebKit / WKWebView / Safari trackpad pinch: proprietary `gesture*` events.
 * - Firefox / Windows mouse wheels: pixel, line or page `deltaMode` values.
 * - Touch screens: two-pointer pinch and one-pointer pan via Pointer Events.
 */
export function ImageLightbox<T extends LightboxImageItem>({
  open,
  onOpenChange,
  items,
  initialIndex = 0,
  loadBytes,
  onSaveItem,
  loadingPercent = null,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  items: T[]
  initialIndex?: number
  loadBytes: (item: T) => Promise<ArrayBuffer>
  onSaveItem?: (item: T) => void | Promise<void>
  loadingPercent?: number | null
}) {
  useTranslation()
  const safeInitial = items.length > 0 ? Math.min(Math.max(initialIndex, 0), items.length - 1) : 0
  const [index, setIndex] = useState(safeInitial)
  const [view, setView] = useState<LightboxView>(RESET_VIEW)
  const [saving, setSaving] = useState(false)
  const [panning, setPanning] = useState(false)
  const [overview, setOverview] = useState<{ key: string; metrics: OverviewMetrics } | null>(null)
  const [openCount, setOpenCount] = useState(open ? 1 : 0)
  const [navCount, setNavCount] = useState(0)
  const [displayed, setDisplayed] = useState<{ openCount: number; key: string; label: string; url: string } | null>(null)
  const [failure, setFailure] = useState<{ key: string; message: string } | null>(null)

  const stageRef = useRef<HTMLDivElement | null>(null)
  const stageListenersCleanupRef = useRef<(() => void) | null>(null)
  const frameRef = useRef<HTMLDivElement>(null)
  const imgRef = useRef<HTMLImageElement>(null)
  const activeUrlRef = useRef<string | null>(null)
  const pointersRef = useRef(new Map<number, Point>())
  const pinchDistanceRef = useRef<number | null>(null)
  const dragRef = useRef<{ pointerId: number; x: number; y: number } | null>(null)
  const overviewRef = useRef<HTMLSpanElement | null>(null)
  const overviewDragRef = useRef<number | null>(null)

  const [prevOpen, setPrevOpen] = useState(open)
  const [prevInitial, setPrevInitial] = useState(safeInitial)
  if (open !== prevOpen || (open && safeInitial !== prevInitial)) {
    setPrevOpen(open)
    setPrevInitial(safeInitial)
    setPanning(false)
    if (open) {
      setOpenCount((count) => count + 1)
      setIndex(safeInitial)
      setView(RESET_VIEW)
    }
  }

  const clampedIndex = items.length > 0 ? Math.min(Math.max(index, 0), items.length - 1) : 0
  const current = open ? items[clampedIndex] ?? null : null
  const currentId = current?.id ?? null
  const requestKey = open && currentId ? `${openCount}:${navCount}:${currentId}` : null
  const activeDisplayed = open && displayed?.openCount === openCount ? displayed : null
  const activeError = requestKey && failure?.key === requestKey ? failure : null
  const isCurrentReady = Boolean(requestKey && activeDisplayed?.key === requestKey)
  const isPendingNew = Boolean(requestKey && !isCurrentReady && !activeError)
  const showDelayedSpinner = useDelayedFlag(isPendingNew, 120, 0)
  const showSpinner = isPendingNew && (showDelayedSpinner || loadingPercent != null)
  const zoom = view.zoom

  const loadCurrentTarget = useEffectEvent(() => {
    if (!current) return null
    return {
      openCount,
      label: current.label,
      promise: loadBytes(current),
    }
  })

  useEffect(() => {
    if (open) return
    if (activeUrlRef.current) {
      URL.revokeObjectURL(activeUrlRef.current)
      activeUrlRef.current = null
    }
  }, [open])

  useEffect(() => () => {
    if (activeUrlRef.current) {
      URL.revokeObjectURL(activeUrlRef.current)
      activeUrlRef.current = null
    }
  }, [])

  useEffect(() => {
    if (!requestKey) return
    const target = loadCurrentTarget()
    if (!target) return
    const pointers = pointersRef.current
    let active = true
    void target.promise.then(
      (bytes) => {
        const nextUrl = URL.createObjectURL(new Blob([bytes]))
        if (!active) {
          URL.revokeObjectURL(nextUrl)
          return
        }
        const previousUrl = activeUrlRef.current
        activeUrlRef.current = nextUrl
        setFailure(null)
        setDisplayed({ openCount: target.openCount, key: requestKey, label: target.label, url: nextUrl })
        if (previousUrl && previousUrl !== nextUrl) {
          URL.revokeObjectURL(previousUrl)
        }
      },
      (cause: unknown) => {
        if (!active) return
        if (activeUrlRef.current) {
          URL.revokeObjectURL(activeUrlRef.current)
          activeUrlRef.current = null
        }
        setDisplayed(null)
        setFailure({ key: requestKey, message: errorText(cause) })
      },
    )
    return () => {
      active = false
      pointers.clear()
      dragRef.current = null
      pinchDistanceRef.current = null
      overviewDragRef.current = null
    }
  }, [requestKey])

  const measureOverview = useCallback(() => {
    const geometry = measureGeometry(frameRef.current, imgRef.current)
    if (!geometry || !requestKey) return
    setOverview((prev) => {
      if (
        prev?.key === requestKey
        && prev.metrics.imageWidth === geometry.imageWidth
        && prev.metrics.imageHeight === geometry.imageHeight
        && prev.metrics.frameWidth === geometry.width
        && prev.metrics.frameHeight === geometry.height
      ) {
        return prev
      }
      return {
        key: requestKey,
        metrics: {
          imageWidth: geometry.imageWidth,
          imageHeight: geometry.imageHeight,
          frameWidth: geometry.width,
          frameHeight: geometry.height,
        },
      }
    })
    setView((prev) => clampView(prev, geometry))
  }, [requestKey])

  useEffect(() => {
    if (!open || !isCurrentReady) return
    const frame = frameRef.current
    const img = imgRef.current
    if (!frame || !img) return
    const observer = new ResizeObserver(measureOverview)
    observer.observe(frame)
    observer.observe(img)
    return () => {
      observer.disconnect()
    }
  }, [open, isCurrentReady, measureOverview])

  const clearPointers = useCallback(() => {
    pointersRef.current.clear()
    dragRef.current = null
    pinchDistanceRef.current = null
    overviewDragRef.current = null
    setPanning(false)
  }, [])

  const hasMultiple = items.length > 1
  const goPrev = useCallback(() => {
    if (items.length <= 1) return
    clearPointers()
    setView(RESET_VIEW)
    setNavCount((count) => count + 1)
    setIndex((curr) => (curr - 1 + items.length) % items.length)
  }, [items.length, clearPointers])

  const goNext = useCallback(() => {
    if (items.length <= 1) return
    clearPointers()
    setView(RESET_VIEW)
    setNavCount((count) => count + 1)
    setIndex((curr) => (curr + 1) % items.length)
  }, [items.length, clearPointers])

  const zoomByStep = useCallback((direction: 1 | -1) => {
    const geometry = measureGeometry(frameRef.current, imgRef.current)
    setView((prev) => {
      const epsilon = 0.001
      const nextZoom = direction > 0
        ? ZOOM_STOPS.find((stop) => stop > prev.zoom + epsilon) ?? MAX_ZOOM
        : [...ZOOM_STOPS].reverse().find((stop) => stop < prev.zoom - epsilon) ?? MIN_ZOOM
      if (nextZoom === prev.zoom) return prev
      if (!geometry) return { zoom: nextZoom, x: 0, y: 0 }
      return zoomViewAt(prev, nextZoom, { x: geometry.centerX, y: geometry.centerY }, geometry)
    })
  }, [])

  const resetView = useCallback(() => {
    clearPointers()
    setView(RESET_VIEW)
  }, [clearPointers])

  const toggleZoom = useCallback(() => {
    const geometry = measureGeometry(frameRef.current, imgRef.current)
    setView((prev) => {
      const nextZoom = prev.zoom === 1 ? 2 : 1
      if (!geometry) return nextZoom === 1 ? RESET_VIEW : { zoom: nextZoom, x: 0, y: 0 }
      return zoomViewAt(prev, nextZoom, { x: geometry.centerX, y: geometry.centerY }, geometry)
    })
  }, [])

  // Attach the native, non-passive wheel/gesture listeners through a callback
  // ref so they bind as soon as the portal content mounts (and always on the
  // live stage element). React's synthetic onWheel is passive, which would let
  // the WebView zoom the whole page or scroll the dialog instead.
  const bindStage = useCallback((node: HTMLDivElement | null) => {
    stageListenersCleanupRef.current?.()
    stageListenersCleanupRef.current = null
    stageRef.current = node
    if (!node) {
      pointersRef.current.clear()
      dragRef.current = null
      pinchDistanceRef.current = null
      overviewDragRef.current = null
      return
    }

    let gestureScale = 1
    let gestureActive = false

    const onWheel = (event: WheelEvent) => {
      // A trackpad pinch or Ctrl+wheel must never zoom the whole page, even
      // while the image is still loading or when vertical delta is zero.
      if (event.ctrlKey && event.cancelable) event.preventDefault()
      if (event.deltaY === 0) return
      if (!imgRef.current) return
      const geometry = measureGeometry(frameRef.current, imgRef.current)
      if (!geometry) return
      // Always stop page zoom / dialog scroll for wheel input over the image stage.
      if (event.cancelable) event.preventDefault()
      // Safari / WebKit sends both gesture events and plain ctrl+wheel on some
      // versions; do not apply the same pinch twice.
      if (gestureActive && event.ctrlKey) return
      const factor = wheelZoomFactor(event)
      if (factor === 1) return
      const anchor = eventAnchor(event, geometry)
      setView((prev) => zoomViewAt(prev, prev.zoom * factor, anchor, geometry))
    }

    const onGestureStart = (event: Event) => {
      gestureActive = true
      gestureScale = 1
      if (event.cancelable) event.preventDefault()
    }

    const onGestureChange = (event: Event) => {
      if (event.cancelable) event.preventDefault()
      const gesture = event as Event & { scale?: number; clientX?: number; clientY?: number }
      const scale = typeof gesture.scale === 'number' && Number.isFinite(gesture.scale) ? gesture.scale : null
      if (!scale || scale <= 0) return
      const factor = scale / gestureScale
      gestureScale = scale
      if (factor === 1) return
      const geometry = measureGeometry(frameRef.current, imgRef.current)
      if (!geometry) return
      const anchor = eventAnchor(gesture, geometry)
      setView((prev) => zoomViewAt(prev, prev.zoom * factor, anchor, geometry))
    }

    const onGestureEnd = (event: Event) => {
      gestureActive = false
      gestureScale = 1
      if (event.cancelable) event.preventDefault()
    }

    node.addEventListener('wheel', onWheel, { passive: false })
    node.addEventListener('gesturestart', onGestureStart, { passive: false })
    node.addEventListener('gesturechange', onGestureChange, { passive: false })
    node.addEventListener('gestureend', onGestureEnd, { passive: false })
    stageListenersCleanupRef.current = () => {
      node.removeEventListener('wheel', onWheel)
      node.removeEventListener('gesturestart', onGestureStart)
      node.removeEventListener('gesturechange', onGestureChange)
      node.removeEventListener('gestureend', onGestureEnd)
    }
  }, [])

  useEffect(() => {
    if (!open) return
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.metaKey || event.ctrlKey || event.altKey) return
      if (event.key === 'ArrowLeft') {
        event.preventDefault()
        goPrev()
      } else if (event.key === 'ArrowRight') {
        event.preventDefault()
        goNext()
      } else if (event.key === '+' || event.key === '=') {
        event.preventDefault()
        zoomByStep(1)
      } else if (event.key === '-') {
        event.preventDefault()
        zoomByStep(-1)
      } else if (event.key === '0') {
        event.preventDefault()
        resetView()
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [open, goPrev, goNext, zoomByStep, resetView])

  const handlePointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return
    if (event.target instanceof Element && event.target.closest('button')) return
    if (!imgRef.current) return
    const stage = stageRef.current
    if (!stage) return
    pointersRef.current.set(event.pointerId, { x: event.clientX, y: event.clientY })
    try {
      stage.setPointerCapture?.(event.pointerId)
    } catch {
      // Older WebViews can reject capture when the pointer is already released.
    }
    if (pointersRef.current.size === 1) {
      const geometry = measureGeometry(frameRef.current, imgRef.current)
      if (geometry ? canPanGeometry(geometry, view.zoom) : view.zoom > 1) {
        dragRef.current = { pointerId: event.pointerId, x: event.clientX, y: event.clientY }
        setPanning(true)
      }
    } else if (pointersRef.current.size === 2) {
      dragRef.current = null
      setPanning(false)
      pinchDistanceRef.current = pointerDistance(pointersRef.current)
    }
  }

  const handlePointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const pointers = pointersRef.current
    const previousPoint = pointers.get(event.pointerId)
    if (!previousPoint) return
    pointers.set(event.pointerId, { x: event.clientX, y: event.clientY })
    const geometry = measureGeometry(frameRef.current, imgRef.current)
    if (!geometry) return
    if (pointers.size >= 2) {
      const [a, b] = Array.from(pointers.values())
      const distance = Math.hypot(a.x - b.x, a.y - b.y)
      const previousDistance = pinchDistanceRef.current
      pinchDistanceRef.current = distance
      if (!previousDistance || previousDistance <= 0 || distance <= 0) return
      const factor = distance / previousDistance
      if (factor === 1) return
      const anchor = { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 }
      setView((prev) => zoomViewAt(prev, prev.zoom * factor, anchor, geometry))
      return
    }
    const drag = dragRef.current
    if (!drag || drag.pointerId !== event.pointerId) return
    const dx = event.clientX - drag.x
    const dy = event.clientY - drag.y
    drag.x = event.clientX
    drag.y = event.clientY
    if (dx === 0 && dy === 0) return
    setView((prev) => panView(prev, dx, dy, geometry))
  }

  const handlePointerEnd = (event: ReactPointerEvent<HTMLDivElement>) => {
    const pointers = pointersRef.current
    const wasPinching = pointers.size >= 2
    if (!pointers.delete(event.pointerId)) return
    if (dragRef.current?.pointerId === event.pointerId) {
      dragRef.current = null
      setPanning(false)
    }
    if (pointers.size < 2) {
      pinchDistanceRef.current = null
    } else {
      pinchDistanceRef.current = pointerDistance(pointers)
    }
    // Keep panning with the remaining finger after lifting one of two touches.
    if (wasPinching && pointers.size === 1) {
      const geometry = measureGeometry(frameRef.current, imgRef.current)
      if (geometry ? canPanGeometry(geometry, view.zoom) : view.zoom > 1) {
        const [remainingId, remaining] = Array.from(pointers.entries())[0]
        dragRef.current = { pointerId: remainingId, x: remaining.x, y: remaining.y }
        setPanning(true)
      }
    }
  }

  const handleDoubleClick = (event: ReactMouseEvent<HTMLDivElement>) => {
    if (event.target instanceof Element && event.target.closest('button')) return
    if (!imgRef.current) return
    toggleZoom()
  }

  const bindOverview = useCallback((node: HTMLSpanElement | null) => {
    overviewRef.current = node
    if (!node) overviewDragRef.current = null
  }, [])

  const updateViewFromOverview = (clientX: number, clientY: number) => {
    const node = overviewRef.current
    const geometry = measureGeometry(frameRef.current, imgRef.current)
    if (!node || !geometry) return
    const rect = node.getBoundingClientRect()
    if (rect.width <= 0 || rect.height <= 0) return
    const nx = Math.min(1, Math.max(0, (clientX - rect.left) / rect.width))
    const ny = Math.min(1, Math.max(0, (clientY - rect.top) / rect.height))
    const targetX = nx * geometry.imageWidth
    const targetY = ny * geometry.imageHeight
    setView((prev) => {
      if (prev.zoom <= 1) return prev
      const x = (geometry.imageWidth / 2 - targetX) * prev.zoom
      const y = (geometry.imageHeight / 2 - targetY) * prev.zoom
      return clampView({ ...prev, x, y }, geometry)
    })
  }

  const handleOverviewPointerDown = (event: ReactPointerEvent<HTMLButtonElement>) => {
    if (event.button !== 0) return
    event.stopPropagation()
    overviewDragRef.current = event.pointerId
    try {
      event.currentTarget.setPointerCapture?.(event.pointerId)
    } catch {
      // Older WebViews can reject capture when the pointer is already released.
    }
    updateViewFromOverview(event.clientX, event.clientY)
  }

  const handleOverviewPointerMove = (event: ReactPointerEvent<HTMLButtonElement>) => {
    if (overviewDragRef.current !== event.pointerId) return
    event.stopPropagation()
    updateViewFromOverview(event.clientX, event.clientY)
  }

  const handleOverviewPointerEnd = (event: ReactPointerEvent<HTMLButtonElement>) => {
    event.stopPropagation()
    if (overviewDragRef.current === event.pointerId) overviewDragRef.current = null
  }

  const handleOverviewDoubleClick = (event: ReactMouseEvent<HTMLButtonElement>) => {
    event.stopPropagation()
  }

  const handleSave = async () => {
    if (!current || !onSaveItem || saving) return
    setSaving(true)
    try {
      await onSaveItem(current)
    } finally {
      setSaving(false)
    }
  }

  const transformed = view.zoom !== 1 || view.x !== 0 || view.y !== 0
  const activeMetrics = isCurrentReady && overview?.key === requestKey ? overview.metrics : null
  const canPan = activeMetrics ? canPanMetrics(activeMetrics, view.zoom) : view.zoom > 1
  const overviewView = activeMetrics ? overviewLayout(activeMetrics, view) : null

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        showCloseButton={false}
        className="flex h-[min(86vh,780px)] w-[min(92vw,1040px)] max-w-none flex-col gap-0 overflow-hidden bg-background/95 p-0 backdrop-blur-md sm:max-w-none"
      >
        <DialogTitle className="sr-only">
          {current?.label || t('mail:imagePreviewTitle')}
        </DialogTitle>

        {/* Quiet top control bar */}
        <div className="flex h-12 shrink-0 items-center justify-between gap-3 px-4">
          <div className="flex min-w-0 items-center gap-2 text-sm">
            <span className={cn('truncate font-medium', current?.label && 'select-text')} title={current?.label}>
              {current?.label || t('mail:imagePreviewTitle')}
            </span>
            {hasMultiple && (
              <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                {clampedIndex + 1} / {items.length}
              </span>
            )}
          </div>
          <div className="flex shrink-0 items-center gap-1">
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={t('mail:zoomOut')}
              title={t('mail:zoomOut')}
              disabled={zoom <= MIN_ZOOM}
              onClick={() => zoomByStep(-1)}
            >
              <HugeiconsIcon icon={ZoomOutIcon} className="size-4" />
            </Button>
            <button
              type="button"
              aria-label={t('mail:resetZoom')}
              title={t('mail:resetZoom')}
              onClick={resetView}
              className="min-w-11 rounded-md px-1.5 py-1 text-center text-xs text-muted-foreground tabular-nums transition-colors hover:bg-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none"
            >
              {Math.round(zoom * 100)}%
            </button>
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={t('mail:zoomIn')}
              title={t('mail:zoomIn')}
              disabled={zoom >= MAX_ZOOM}
              onClick={() => zoomByStep(1)}
            >
              <HugeiconsIcon icon={ZoomInIcon} className="size-4" />
            </Button>
            {zoom !== 1 && (
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                aria-label={t('mail:resetZoom')}
                title={t('mail:resetZoom')}
                onClick={resetView}
              >
                <HugeiconsIcon icon={RefreshIcon} className="size-3.5" />
              </Button>
            )}
            {current?.canSave && onSaveItem && (
              <Button
                type="button"
                variant="ghost"
                size="sm"
                className="ml-1 h-7 gap-1.5 px-2.5 text-xs"
                disabled={saving}
                onClick={() => void handleSave()}
              >
                <HugeiconsIcon icon={Download04Icon} className="size-3.5" />
                <span>{t('mail:save')}</span>
              </Button>
            )}
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              className="ml-1"
              aria-label={t('mail:closeImagePreview')}
              title={t('mail:closeImagePreview')}
              onClick={() => onOpenChange(false)}
            >
              <HugeiconsIcon icon={Cancel01Icon} className="size-4" />
            </Button>
          </div>
        </div>

        {/* Viewport stage: wheel, trackpad pinch, touch pinch and drag-to-pan */}
        <div
          ref={bindStage}
          onPointerDown={handlePointerDown}
          onPointerMove={handlePointerMove}
          onPointerUp={handlePointerEnd}
          onPointerCancel={handlePointerEnd}
          onLostPointerCapture={handlePointerEnd}
          onDoubleClick={handleDoubleClick}
          className="relative min-h-0 flex-1 touch-none overflow-hidden bg-muted/30"
        >
          {hasMultiple && (
            <>
              <Button
                type="button"
                variant="secondary"
                size="icon"
                aria-label={t('mail:previousImage')}
                title={t('mail:previousImage')}
                onClick={goPrev}
                className="absolute top-1/2 left-3 z-10 size-9 -translate-y-1/2 rounded-full shadow-sm"
              >
                <HugeiconsIcon icon={ArrowLeft01Icon} className="size-4" />
              </Button>
              <Button
                type="button"
                variant="secondary"
                size="icon"
                aria-label={t('mail:nextImage')}
                title={t('mail:nextImage')}
                onClick={goNext}
                className="absolute top-1/2 right-3 z-10 size-9 -translate-y-1/2 rounded-full shadow-sm"
              >
                <HugeiconsIcon icon={ArrowRight01Icon} className="size-4" />
              </Button>
            </>
          )}

          <div ref={frameRef} className="absolute inset-6 flex items-center justify-center">
            {activeError ? (
              <ErrorNotice layout="centered" message={t('mail:imageLoadFailed')} detail={activeError.message} />
            ) : activeDisplayed ? (
              <>
                <img
                  ref={imgRef}
                  src={activeDisplayed.url}
                  alt={activeDisplayed.label || t('mail:imagePreviewTitle')}
                  draggable={false}
                  onLoad={measureOverview}
                  onError={() => {
                    if (requestKey && activeDisplayed.key === requestKey) {
                      setFailure({ key: requestKey, message: t('mail:unsupportedImageFormat') })
                    }
                  }}
                  style={transformed
                    ? { transform: `translate3d(${view.x}px, ${view.y}px, 0) scale(${view.zoom})` }
                    : undefined}
                  className={cn(
                    'max-h-full max-w-full rounded-md object-contain shadow-sm select-none',
                    canPan
                      ? panning ? 'cursor-grabbing' : 'cursor-grab'
                      : view.zoom > 1 ? 'cursor-zoom-out' : 'cursor-zoom-in',
                  )}
                />
                {showSpinner && (
                  <div role="status" aria-label={t('mail:loadingImage')} className="pointer-events-none absolute inset-0 flex flex-col items-center justify-center gap-2 bg-background/25 backdrop-blur-[1px]">
                    <Spinner className="size-6 text-muted-foreground" />
                    {loadingPercent != null && (
                      <span className="text-xs text-muted-foreground tabular-nums select-none">{loadingPercent}%</span>
                    )}
                  </div>
                )}
              </>
            ) : showSpinner ? (
              <div role="status" aria-label={t('mail:loadingImage')} className="flex flex-col items-center justify-center gap-2">
                <Spinner className="size-6 text-muted-foreground" />
                {loadingPercent != null && (
                  <span className="text-xs text-muted-foreground tabular-nums select-none">{loadingPercent}%</span>
                )}
              </div>
            ) : null}
          </div>

          {isCurrentReady && activeDisplayed && overviewView && (
            <button
              type="button"
              tabIndex={-1}
              aria-label={t('mail:imageOverview')}
              title={t('mail:imageOverview')}
              onPointerDown={handleOverviewPointerDown}
              onPointerMove={handleOverviewPointerMove}
              onPointerUp={handleOverviewPointerEnd}
              onPointerCancel={handleOverviewPointerEnd}
              onLostPointerCapture={handleOverviewPointerEnd}
              onDoubleClick={handleOverviewDoubleClick}
              className="absolute right-4 bottom-4 z-20 cursor-crosshair touch-none rounded-lg bg-background/90 p-1 shadow-lg ring-1 ring-foreground/10 backdrop-blur focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
            >
              <span
                ref={bindOverview}
                className="relative block overflow-hidden rounded-[4px] bg-muted"
                style={{ width: overviewView.width, height: overviewView.height }}
              >
                <img
                  src={activeDisplayed.url}
                  alt=""
                  aria-hidden="true"
                  draggable={false}
                  className="pointer-events-none h-full w-full select-none object-contain"
                />
                <span
                  data-lightbox-overview-viewport=""
                  className="pointer-events-none absolute border border-primary bg-primary/10"
                  style={{
                    left: overviewView.viewport.left,
                    top: overviewView.viewport.top,
                    width: overviewView.viewport.width,
                    height: overviewView.viewport.height,
                    boxShadow: '0 0 0 9999px rgb(0 0 0 / 0.35)',
                  }}
                />
              </span>
            </button>
          )}
        </div>
      </DialogContent>
    </Dialog>
  )
}
