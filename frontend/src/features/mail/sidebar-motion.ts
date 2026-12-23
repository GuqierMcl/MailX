import { useLayoutEffect, useRef } from 'react'
import { attachSelection } from './sidebar-selection'
import './sidebar-motion.css'

const ROW = '[data-sidebar="menu-button"], [data-rail-item]'

function rowAt(target: EventTarget | null) {
  return target instanceof Element ? target.closest<HTMLElement>(ROW) : null
}

// Let the whole gesture finish, even if the pointer has already crossed into
// the next row. Child paths can have different durations and start delays.
function play(icon: SVGSVGElement) {
  if (icon.classList.contains('nav-play')) return
  icon.classList.add('nav-play')
  requestAnimationFrame(() => {
    const runs = icon.getAnimations?.({ subtree: true }) ?? []
    void Promise.allSettled(runs.map(a => a.finished)).then(() => icon.classList.remove('nav-play'))
  })
}

function attachHover(root: HTMLElement, signal: AbortSignal) {
  const fine = window.matchMedia('(hover: hover) and (pointer: fine)')
  let frame = 0
  let over: HTMLElement | null = null
  let x = 0
  let target = 0
  // A hover changes only the ink, never the row geometry. Measure once on
  // entry instead of forcing layout after each custom property write.
  const illuminated = new Map<HTMLElement, { strength: number; labelX?: number; iconX?: number }>()

  function clear(row: HTMLElement) {
    illuminated.delete(row)
    row.removeAttribute('data-lit')
    for (const key of ['--lamp-x', '--lamp-strength', '--lamp-icon']) row.style.removeProperty(key)
  }

  function draw() {
    frame = 0
    x += (target - x) * 0.22
    let pending = Math.abs(target - x) > 0.3
    for (const [row, light] of illuminated) {
      const previous = light.strength
      const current = row === over
      const strength = current ? previous + (1 - previous) * 0.22 : previous * 0.9
      if (!row.isConnected || row.hasAttribute('data-active') || (!current && strength < 0.01)) {
        clear(row)
        continue
      }
      if (light.labelX !== undefined) row.style.setProperty('--lamp-x', (x - light.labelX).toFixed(1) + 'px')
      if (light.iconX !== undefined) {
        const d = Math.abs(x - light.iconX) / 36
        const heat = d < 0.12 ? 1 : d < 0.45 ? 1 - (d - 0.12) * 5 / 3 : Math.max(0, (1 - d) * 9 / 11)
        row.style.setProperty('--lamp-icon', (heat * 100).toFixed(1) + '%')
      }
      row.style.setProperty('--lamp-strength', (strength * 100).toFixed(1) + '%')
      light.strength = strength
      if (current ? strength < 0.998 : strength >= 0.01) pending = true
    }
    if (pending && illuminated.size) frame = requestAnimationFrame(draw)
  }

  function move(event: PointerEvent) {
    if (!fine.matches || event.pointerType === 'touch' || (event.buttons && event.type !== 'pointerleave')) return
    const row = event.type === 'pointerleave' ? null : rowAt(event.target)
    target = event.clientX
    if (row !== over) {
      if (!over) x = target
      over = row
      const icon = row?.querySelector<SVGSVGElement>('[data-nav-icon]')
      if (icon) play(icon)
      if (row && !row.hasAttribute('data-active')) {
        const label = row.querySelector<HTMLElement>('[data-nav-icon] + span, .sidebar-account-name')
        const box = icon?.getBoundingClientRect()
        if (label || box) {
          illuminated.set(row, {
            strength: illuminated.get(row)?.strength ?? 0,
            iconX: box && box.left + box.width / 2,
            labelX: label?.getBoundingClientRect().left,
          })
          row.setAttribute('data-lit', '')
        }
      }
    }
    if (illuminated.size && !frame) frame = requestAnimationFrame(draw)
  }
  root.addEventListener('pointerover', move, { signal })
  root.addEventListener('pointermove', move, { signal })
  root.addEventListener('pointerleave', move, { signal })
  root.addEventListener('pointerdown', () => {
    if (over) clear(over)
  }, { signal })
  signal.addEventListener('abort', () => {
    cancelAnimationFrame(frame)
    illuminated.forEach((_, row) => clear(row))
  })
}

/** One set of delegated listeners per mounted sidebar, including dynamic folders. */
export function useSidebarMotion(disabled: boolean) {
  const root = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    const element = root.current
    if (!element || disabled || !element.animate) return
    const controller = new AbortController()
    attachHover(element, controller.signal)
    attachSelection(element, controller.signal)
    return () => controller.abort()
  }, [disabled])
  return root
}
