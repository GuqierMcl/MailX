// Sidebar gestures inspired by yetone/magpie (MIT), implemented with MailX icons.
import { useLayoutEffect, useRef } from 'react'
import type { SidebarMotion } from '@/generated/accounts'
import { attachSelection } from './sidebar-selection'
import './sidebar-motion.css'

const ROW = '[data-sidebar="menu-button"], [data-rail-item]'

// Let the whole gesture finish, even if the pointer has already crossed into
// the next row. Child paths can have different durations and start delays.
function play(icon: SVGSVGElement, signal: AbortSignal) {
  if (icon.classList.contains('nav-play')) return
  icon.classList.add('nav-play')
  requestAnimationFrame(async () => {
    if (signal.aborted) return
    const runs = icon.getAnimations?.({ subtree: true }) ?? []
    await Promise.allSettled(runs.map(a => a.finished))
    if (!signal.aborted) icon.classList.remove('nav-play')
  })
}

function attachHover(root: HTMLElement, signal: AbortSignal) {
  const fine = window.matchMedia('(hover: hover) and (pointer: fine) and (forced-colors: none)')
  let frame = 0
  let lastTime = 0
  let over: HTMLElement | null = null
  let resumeLight = false
  let x = 0
  let target = 0
  // Measure each part once per entry. Keep text as ordinary, opaque glyphs
  // so its currentColor stroke and the account-name fade continue to work.
  const illuminated = new Map<HTMLElement, { strength: number; label?: DOMRect; icon?: DOMRect }>()

  function clear(row: HTMLElement) {
    illuminated.delete(row)
    row.removeAttribute('data-lit')
    row.style.removeProperty('--lamp-label')
    row.style.removeProperty('--lamp-icon')
  }

  function ink(box: DOMRect, strength: number) {
    const distance = Math.max(0, box.left - x, x - box.right)
    return (82 + 18 * strength * Math.max(0, 1 - distance / 36)).toFixed(1) + '%'
  }

  function draw(now: number) {
    frame = 0
    // Preserve the 60 Hz response at any refresh rate.
    const steps = Math.max(0, now - lastTime) * 60 / 1000
    lastTime = now
    const rise = 1 - 0.78 ** steps
    const decay = 0.9 ** steps
    x += (target - x) * rise
    let pending = Math.abs(target - x) > 0.3
    for (const [row, light] of illuminated) {
      const current = row === over
      const strength = current ? light.strength + (1 - light.strength) * rise : light.strength * decay
      if (!row.isConnected || row.hasAttribute('data-active') || (!current && strength < 0.01)) {
        clear(row)
        continue
      }
      if (light.label) row.style.setProperty('--lamp-label', ink(light.label, strength))
      if (light.icon) row.style.setProperty('--lamp-icon', ink(light.icon, strength))
      light.strength = strength
      if (current ? strength < 0.998 : strength >= 0.01) pending = true
    }
    if (pending && illuminated.size) frame = requestAnimationFrame(draw)
  }

  function move(event: PointerEvent) {
    if (!fine.matches || event.pointerType === 'touch' || (event.buttons && event.type !== 'pointerleave')) return
    const row = event.type !== 'pointerleave' && event.target instanceof Element ? event.target.closest<HTMLElement>(ROW) : null
    target = event.clientX
    const entered = row !== over
    if (!over) x = target
    over = row
    if (row && (entered || resumeLight)) {
      resumeLight = false
      const icon = row.querySelector<SVGSVGElement>(':scope > [data-nav-icon]')
      if (entered && icon) play(icon, signal)
      if (!row.matches('[data-active], [data-nav-muted]') && !illuminated.has(row)) {
        const label = row.hasAttribute('data-rail-item') ? null
          : row.querySelector<HTMLElement>(':scope > [data-nav-icon] + span, :scope > .sidebar-account-name')
        if (label || icon) {
          illuminated.set(row, { strength: 0, icon: icon?.getBoundingClientRect(), label: label?.getBoundingClientRect() })
          row.setAttribute('data-lit', '')
        }
      }
    }
    if (illuminated.size && !frame) {
      lastTime = performance.now()
      frame = requestAnimationFrame(draw)
    }
  }
  root.setAttribute('data-sidebar-motion', '')
  root.addEventListener('pointerover', move, { signal })
  root.addEventListener('pointermove', move, { signal })
  root.addEventListener('pointerleave', move, { signal })
  root.addEventListener('pointerdown', () => {
    // Resume the light on the next move without treating a click as another icon entry.
    if (over) clear(over)
    resumeLight = true
  }, { signal })
  signal.addEventListener('abort', () => {
    cancelAnimationFrame(frame)
    illuminated.forEach((_, row) => clear(row))
    root.removeAttribute('data-sidebar-motion')
    root.querySelectorAll('[data-nav-icon].nav-play').forEach(icon => icon.classList.remove('nav-play'))
  })
}

/** One set of delegated listeners per mounted sidebar, including dynamic folders. */
export function useSidebarMotion(disabled: boolean, mode: SidebarMotion = 'full') {
  const root = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    const element = root.current
    if (!element || disabled || mode === 'off' || !element.animate) return
    const controller = new AbortController()
    if (mode === 'full') attachHover(element, controller.signal)
    attachSelection(element, controller.signal)
    return () => controller.abort()
  }, [disabled, mode])
  return root
}
