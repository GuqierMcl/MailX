export type FloatingBounds = {
  x: number
  y: number
  width: number
  height: number
}

export type ResizeEdge = 'n' | 's' | 'e' | 'w' | 'nw' | 'ne' | 'sw' | 'se'

const DEFAULT_WIDTH = 560
const DEFAULT_HEIGHT = 540
const MIN_WIDTH = 400
const MIN_HEIGHT = 360
const EDGE_MARGIN = 12
const DOCK_RIGHT = 20
const DOCK_BOTTOM = 16

export function safeFloatingTopMargin(hasWindowChrome: boolean) {
  return hasWindowChrome ? 36 : EDGE_MARGIN
}

export function floatingViewportSize() {
  if (typeof window === 'undefined') return { width: 1280, height: 800 }
  return {
    width: Math.max(window.innerWidth || 1280, 320),
    height: Math.max(window.innerHeight || 800, 320),
  }
}

export function clampFloatingBounds(
  bounds: FloatingBounds,
  viewport: { width: number; height: number },
  hasWindowChrome: boolean,
): FloatingBounds {
  const topMargin = safeFloatingTopMargin(hasWindowChrome)
  const maxWidth = Math.max(280, viewport.width - EDGE_MARGIN * 2)
  const maxHeight = Math.max(260, viewport.height - topMargin - EDGE_MARGIN)
  const minWidth = Math.min(MIN_WIDTH, maxWidth)
  const minHeight = Math.min(MIN_HEIGHT, maxHeight)
  const width = Math.min(Math.max(bounds.width, minWidth), maxWidth)
  const height = Math.min(Math.max(bounds.height, minHeight), maxHeight)
  const maxX = Math.max(EDGE_MARGIN, viewport.width - width - EDGE_MARGIN)
  const maxY = Math.max(topMargin, viewport.height - height - EDGE_MARGIN)
  const x = Math.min(Math.max(bounds.x, EDGE_MARGIN), maxX)
  const y = Math.min(Math.max(bounds.y, topMargin), maxY)
  return { x: Math.round(x), y: Math.round(y), width: Math.round(width), height: Math.round(height) }
}

export function defaultFloatingBounds(
  viewport: { width: number; height: number },
  hasWindowChrome: boolean,
): FloatingBounds {
  return clampFloatingBounds(
    {
      x: viewport.width - DEFAULT_WIDTH - DOCK_RIGHT,
      y: viewport.height - DEFAULT_HEIGHT - DOCK_BOTTOM,
      width: DEFAULT_WIDTH,
      height: DEFAULT_HEIGHT,
    },
    viewport,
    hasWindowChrome,
  )
}

export function resizeFloatingBounds(
  origin: FloatingBounds,
  edge: ResizeEdge,
  dx: number,
  dy: number,
  viewport: { width: number; height: number },
  hasWindowChrome: boolean,
): FloatingBounds {
  const topMargin = safeFloatingTopMargin(hasWindowChrome)
  const maxWidth = Math.max(280, viewport.width - EDGE_MARGIN * 2)
  const maxHeight = Math.max(260, viewport.height - topMargin - EDGE_MARGIN)
  const minWidth = Math.min(MIN_WIDTH, maxWidth)
  const minHeight = Math.min(MIN_HEIGHT, maxHeight)

  let left = origin.x
  let top = origin.y
  let right = origin.x + origin.width
  let bottom = origin.y + origin.height

  if (edge.includes('w')) {
    const nextLeft = Math.min(Math.max(origin.x + dx, EDGE_MARGIN), right - minWidth)
    left = Math.max(nextLeft, right - maxWidth)
  }
  if (edge.includes('e')) {
    const nextRight = Math.max(Math.min(right + dx, viewport.width - EDGE_MARGIN), left + minWidth)
    right = Math.min(nextRight, left + maxWidth)
  }
  if (edge.includes('n')) {
    const nextTop = Math.min(Math.max(origin.y + dy, topMargin), bottom - minHeight)
    top = Math.max(nextTop, bottom - maxHeight)
  }
  if (edge.includes('s')) {
    const nextBottom = Math.max(Math.min(bottom + dy, viewport.height - EDGE_MARGIN), top + minHeight)
    bottom = Math.min(nextBottom, top + maxHeight)
  }

  return clampFloatingBounds(
    { x: left, y: top, width: right - left, height: bottom - top },
    viewport,
    hasWindowChrome,
  )
}
