import { registerBodyInputHandler } from './body-height'
import { navigationInputBlocked } from './shortcuts'

export type MouseGesture = 'back' | 'forward' | 'previous' | 'next'
export type GestureTrace = { startX: number; startY: number; x: number; y: number }

// CSS pixels. Leave short drags and ambiguous diagonals to the context menu.
export function mouseGesture(dx: number, dy: number): MouseGesture | null {
  if (!Number.isFinite(dx) || !Number.isFinite(dy)) return null
  const x = Math.abs(dx)
  const y = Math.abs(dy)
  if (x >= 40 && x >= y * 1.5) return dx < 0 ? 'back' : 'forward'
  if (y >= 40 && y >= x * 1.5) return dy < 0 ? 'previous' : 'next'
  return null
}

function eligible(event: MouseEvent) {
  return event.button === 2 && !event.shiftKey && !event.altKey && !event.ctrlKey && !event.metaKey
    && !navigationInputBlocked(event)
}

// Only the transient overlay changes on mousemove. Do not re-render the list
// or the reader, and never intercept the mouseup that completes the gesture.
export function createGesturePreview(label: (direction: MouseGesture) => string | null) {
  const ns = 'http://www.w3.org/2000/svg'
  let overlay: HTMLDivElement | undefined
  let line: SVGPolylineElement
  let badge: HTMLDivElement
  let points: string[] = []
  function clear() {
    if (!overlay) return
    overlay.remove()
    overlay = undefined
    points = []
  }
  return (trace: GestureTrace | null) => {
    if (!trace) return clear()
    const { startX, startY, x, y } = trace
    const dx = x - startX
    const dy = y - startY
    if (Math.hypot(dx, dy) < 7) return clear()
    const direction = mouseGesture(dx, dy)
    const hint = direction && label(direction)
    if (direction && !hint) return clear()
    if (!overlay) {
      overlay = document.createElement('div')
      overlay.className = 'mail-gesture'
      overlay.setAttribute('aria-hidden', 'true')
      const svg = document.createElementNS(ns, 'svg')
      const dot = document.createElementNS(ns, 'circle')
      dot.setAttribute('cx', String(startX))
      dot.setAttribute('cy', String(startY))
      dot.setAttribute('r', '5')
      line = document.createElementNS(ns, 'polyline')
      points.push(startX + ',' + startY)
      svg.append(dot, line)
      badge = document.createElement('div')
      overlay.append(svg, badge)
      document.body.append(overlay)
    }
    // Bound the path even for a long press with a high polling rate mouse.
    if (points.length >= 256) points = points.filter((_, i) => i % 2 === 0)
    points.push(x + ',' + y)
    line.setAttribute('points', points.join(' '))
    badge.hidden = !hint
    if (!hint) return
    if (badge.textContent !== hint) badge.textContent = hint
    badge.style.left = Math.max(8, Math.min(innerWidth - 8 - badge.offsetWidth, x - badge.offsetWidth)) + 'px'
    badge.style.top = (y + 24 + badge.offsetHeight <= innerHeight ? y + 16 : y - 16 - badge.offsetHeight) + 'px'
  }
}

export function listenForMouseGestures(run: (dx: number, dy: number) => boolean, preview?: (trace: GestureTrace | null) => void) {
  let start: { x: number; y: number; fromBody?: boolean } | null = null
  let suppressMenu = false
  let pendingRelease: number | undefined
  function clearReleaseTimer() {
    window.clearTimeout(pendingRelease)
    pendingRelease = undefined
  }
  function reset() {
    clearReleaseTimer()
    preview?.(null)
    start = null
    suppressMenu = false
  }
  function cancelWithEscape() {
    reset()
    // Windows still dispatches contextmenu on release after Escape.
    suppressMenu = true
    return true
  }
  function keydown(event: KeyboardEvent) {
    if (!start || event.key !== 'Escape') return reset()
    event.preventDefault()
    event.stopImmediatePropagation()
    cancelWithEscape()
  }
  // A press in the sandbox never bubbles to this window. Remember it before
  // the first move, even if the pointer immediately crosses into the list.
  const stopBody = registerBodyInputHandler({
    onGesturePreview(trace, begin) {
      if (begin && trace) {
        reset()
        if (!navigationInputBlocked()) start = { x: trace.startX, y: trace.startY, fromBody: true }
        return
      }
      if (!start?.fromBody) return
      if (!trace || navigationInputBlocked()) return reset()
      preview?.(trace)
    },
    onGestureEscape: () => !!start?.fromBody && cancelWithEscape(),
    onGestureRelease: (x, y) => suppressMenu || (!!start?.fromBody && finish(x, y, !navigationInputBlocked())),
  })
  function move(event: MouseEvent) {
    if (!start) return
    // WebView2 may deliver a hover in the list before the captured frame's
    // queued release. A hover is not a cancellation or a second release.
    if (start.fromBody && event.buttons === 0) {
      pendingRelease ??= window.setTimeout(reset, 250)
      return
    }
    if (event.buttons !== 2 || navigationInputBlocked(event)) return reset()
    preview?.({ startX: start.x, startY: start.y, x: event.clientX, y: event.clientY })
  }
  function down(event: MouseEvent) {
    reset()
    if (eligible(event) && (event.buttons & ~2) === 0) {
      start = { x: event.clientX, y: event.clientY }
    }
  }
  function finish(x: number, y: number, allowed: boolean) {
    const from = start
    if (!from) return false
    clearReleaseTimer()
    start = null
    preview?.(null)
    suppressMenu = allowed && run(x - from.x, y - from.y)
    return suppressMenu
  }
  function up(event: MouseEvent) {
    if (finish(event.clientX, event.clientY, eligible(event))) event.preventDefault()
  }
  function context(event: MouseEvent) {
    // Windows sends contextmenu after mouseup. Never let it reach the newly
    // restored row. A new press or a keyboard menu request clears the latch.
    if (suppressMenu && event.button === 2) {
      event.preventDefault()
      event.stopImmediatePropagation()
    }
    reset()
  }
  window.addEventListener('mousedown', down, true)
  window.addEventListener('mousemove', move, true)
  document.addEventListener('mouseleave', reset)
  window.addEventListener('mouseup', up, true)
  window.addEventListener('contextmenu', context, true)
  window.addEventListener('blur', reset)
  window.addEventListener('keydown', keydown, true)
  window.addEventListener('pointercancel', reset, true)
  return () => {
    stopBody()
    reset()
    document.removeEventListener('mouseleave', reset)
    window.removeEventListener('mousemove', move, true)
    window.removeEventListener('mousedown', down, true)
    window.removeEventListener('mouseup', up, true)
    window.removeEventListener('contextmenu', context, true)
    window.removeEventListener('blur', reset)
    window.removeEventListener('keydown', keydown, true)
    window.removeEventListener('pointercancel', reset, true)
  }
}
