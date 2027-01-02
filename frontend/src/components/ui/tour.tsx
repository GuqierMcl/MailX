import { useCallback, useId, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from 'react'
import { createPortal } from 'react-dom'
import { HugeiconsIcon } from '@hugeicons/react'
import { Cancel01Icon } from '@hugeicons/core-free-icons'
import { useTranslation } from 'react-i18next'
import { Button } from './button'

export type TourTarget = RefObject<HTMLElement | null>

type Props = {
  step: string
  wide?: boolean
  title: string
  children: ReactNode
  footer: ReactNode
  target?: TourTarget
  end?: TourTarget
  interactive?: boolean
  onClose: () => void
}

// Keep the card inside the active dialog's focus scope, including in nested dialogs.
export function Tour(props: Props) {
  const [root, setRoot] = useState<HTMLElement | null>(null)
  const attach = useCallback((node: HTMLSpanElement | null) => {
    if (node) setRoot(node.closest<HTMLElement>('[data-slot="dialog-content"]') ?? node.parentElement)
  }, [])
  return <><span hidden ref={attach} />{root && createPortal(<Layer {...props} root={root} />, root)}</>
}

// Disable entire branches outside the current targets, including keyboard access.
// Leave portalled calendars and lists to the existing Base UI focus manager.
function restrict(root: HTMLElement, allowed: HTMLElement[]) {
  const hidden: HTMLElement[] = []
  function visit(parent: HTMLElement) {
    for (const child of parent.children) {
      if (!(child instanceof HTMLElement) || child.hasAttribute('inert') || allowed.includes(child)) continue
      if (allowed.some(node => child.contains(node))) visit(child)
      else {
        child.setAttribute('inert', '')
        hidden.push(child)
      }
    }
  }
  visit(root)
  const changes = new MutationObserver(() => visit(root))
  changes.observe(root, { childList: true, subtree: true })
  function block(event: Event) {
    if (allowed.some(node => event.target instanceof Node && node.contains(event.target))) return
    event.preventDefault()
    event.stopPropagation()
  }
  root.addEventListener('click', block, true)
  root.addEventListener('submit', block, true)
  return () => {
    changes.disconnect()
    root.removeEventListener('click', block, true)
    root.removeEventListener('submit', block, true)
    for (const node of hidden) node.removeAttribute('inert')
  }
}

function visibleBounds(node: HTMLElement, root: HTMLElement) {
  const rect = node.getBoundingClientRect()
  let { top, bottom, left, right } = rect
  for (let parent = node.parentElement; parent && parent !== root; parent = parent.parentElement) {
    if (getComputedStyle(parent).overflowY === 'visible') continue
    const box = parent.getBoundingClientRect()
    top = Math.max(top, box.top)
    bottom = Math.min(bottom, box.bottom)
    left = Math.max(left, box.left)
    right = Math.min(right, box.right)
  }
  return { top, bottom, left, right }
}

function position(root: HTMLElement, layer: HTMLElement, hole: HTMLElement, card: HTMLElement, nodes: HTMLElement[]) {
  layer.style.top = root.scrollTop + 'px'
  layer.style.height = root.clientHeight + 'px'
  const bounds = layer.getBoundingClientRect()
  const boxes = nodes.map(node => visibleBounds(node, root)).filter(b => b.bottom > b.top && b.right > b.left)
  const pad = 10
  const gap = 12
  const highlightPaddingX = 12
  const highlightPaddingY = 5
  const top = Math.max(2, Math.min(...boxes.map(b => b.top)) - bounds.top - highlightPaddingY)
  const bottom = Math.min(bounds.height - 2, Math.max(...boxes.map(b => b.bottom)) - bounds.top + highlightPaddingY)
  const left = Math.max(2, Math.min(...boxes.map(b => b.left)) - bounds.left - highlightPaddingX)
  const right = Math.min(bounds.width - 2, Math.max(...boxes.map(b => b.right)) - bounds.left + highlightPaddingX)
  const active = top < bottom && left < right
  const centered = nodes.length === 0
  Object.assign(hole.style, active ? { left: left + 'px', top: top + 'px', width: right - left + 'px', height: bottom - top + 'px' }
    : { left: '0', top: '0', width: '0', height: '0' })
  const { offsetHeight: h, offsetWidth: w } = card
  const clamp = (n: number, max: number) => Math.max(pad, Math.min(n, max - pad))
  let x = (bounds.width - w) / 2
  let y = centered ? (bounds.height - h) / 2 : bounds.height - h - pad
  let side = ''
  const narrow = window.matchMedia('(max-width: 47.999rem)').matches
  if (active && !narrow) {
    x = clamp((left + right - w) / 2, bounds.width - w)
    if (bottom + gap + h + pad <= bounds.height) { y = bottom + gap; side = 'bottom' }
    else if (top >= pad + h + gap) { y = top - h - gap; side = 'top' }
    else if (left >= pad + w + gap || right + gap + w + pad <= bounds.width) {
      x = left >= pad + w + gap ? left - w - gap : right + gap
      y = clamp((top + bottom - h) / 2, bounds.height - h)
    }
  }
  if (active && !narrow && !side && x < right && x + w > left && y < bottom + gap && y + h > top) {
    y = top > bounds.height - bottom ? pad : bounds.height - h - pad
  }
  card.dataset.side = side
  card.style.setProperty('--tour-arrow', Math.max(18, Math.min(w - 18, (left + right) / 2 - x)) + 'px')
  card.style.left = x + 'px'
  card.style.top = y + 'px'
}

function Layer({ root, target, end, interactive, step, wide, title, children, footer, onClose }: Props & { root: HTMLElement }) {
  const { t } = useTranslation('common')
  const titleId = useId()
  const layer = useRef<HTMLDivElement>(null)
  const hole = useRef<HTMLDivElement>(null)
  const card = useRef<HTMLDivElement>(null)
  const content = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    const overlay = layer.current!
    const panel = card.current!
    const cutout = hole.current!
    const nodes = [target?.current, end?.current].filter((node): node is HTMLElement => !!node && root.contains(node))
    const restore = restrict(root, interactive ? [overlay, ...nodes] : [overlay])
    if (content.current) {
      content.current.scrollTop = 0
      if (target) content.current.style.maxHeight = 'min(48dvh, 21rem)'
      else content.current.style.removeProperty('max-height')
    }
    panel.focus({ preventScroll: true })
    function reveal() {
      root.style.setProperty('--tour-height', (panel.offsetHeight + 28) + 'px')
      nodes[0]?.scrollIntoView?.({ block: 'center', inline: 'nearest', behavior: 'instant' })
      nodes[1]?.scrollIntoView?.({ block: 'nearest', inline: 'nearest', behavior: 'instant' })
    }
    reveal()
    let frame = 0
    function measure() {
      frame = 0
      position(root, overlay, cutout, panel, nodes)
    }
    function schedule() { if (!frame) frame = requestAnimationFrame(measure) }
    measure()
    const resize = new ResizeObserver(entries => {
      if (entries.some(entry => entry.target === root || entry.target === panel)) reveal()
      schedule()
    })
    root.addEventListener('animationend', schedule)
    for (const node of [root, panel, ...nodes]) resize.observe(node)
    root.addEventListener('scroll', schedule, true)
    window.addEventListener('resize', schedule)
    return () => {
      restore()
      cancelAnimationFrame(frame)
      resize.disconnect()
      root.style.removeProperty('--tour-height')
      root.removeEventListener('animationend', schedule)
      root.removeEventListener('scroll', schedule, true)
      window.removeEventListener('resize', schedule)
    }
  }, [root, step, target, end, interactive])
  return <div ref={layer} className="pointer-events-none absolute inset-x-0 top-0 z-40 overflow-hidden rounded-[inherit]">
    <div ref={hole} aria-hidden className="absolute rounded-lg shadow-[0_0_0_200vmax_rgb(0_0_0/0.46)] ring-2 ring-primary" />
    <div ref={card} role="region" aria-labelledby={titleId} tabIndex={-1} data-slot="tour" data-wide={wide || undefined}
      className="group/tour pointer-events-auto absolute w-[min(20.5rem,calc(100%-1.25rem))] data-wide:w-[min(26rem,calc(100%-1.25rem))] rounded-xl bg-popover text-popover-foreground shadow-xl ring-1 ring-foreground/10 outline-none">
      <span aria-hidden className="absolute left-(--tour-arrow) hidden size-3 -translate-x-1/2 rotate-45 bg-popover group-data-[side=bottom]/tour:-top-1.5 group-data-[side=bottom]/tour:block group-data-[side=top]/tour:-bottom-1.5 group-data-[side=top]/tour:block" />
      <div ref={content} className="relative max-h-[min(70dvh,36rem,calc(100dvh-6rem))] space-y-3 overflow-auto overscroll-contain p-4 text-sm leading-relaxed wrap-anywhere">
        <div className="flex items-start justify-between gap-2">
          <h3 id={titleId} aria-live="polite" className="font-semibold">{title}</h3>
          <Button type="button" className="-mt-1 -me-1" size="icon-sm" variant="ghost" aria-label={t('close')} onClick={onClose}>
            <HugeiconsIcon icon={Cancel01Icon} aria-hidden />
          </Button>
        </div>
        {children}
        {footer}
      </div>
    </div>
  </div>
}
