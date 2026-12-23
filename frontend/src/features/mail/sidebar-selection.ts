// One temporary, non-interactive surface travels between the real selection
// backgrounds. At rest the buttons paint themselves, so scrolling, duplicate
// folder shortcuts, custom accents and drag targets retain their normal styles.
const TARGET = '[data-nav-target]'
const ACTIVE = TARGET + '[data-active]'
const STEP = 1000 / 60
const STEPS = 27 // 450 ms, including the spring's settling tail
const OMEGA = 2 * Math.PI / 0.42
const DAMPING = 0.84
const DECAY = OMEGA * DAMPING
const FREQUENCY = OMEGA * Math.sqrt(1 - DAMPING ** 2)

// Sample the damped spring up front. A busy mail view can then render without
// blocking the compositor, and reversing a press preserves its velocity.
function sample(time: number, distance: number, velocity: number) {
  const wave = FREQUENCY * time
  const decay = Math.exp(-DECAY * time)
  return decay * (distance * Math.cos(wave) + (velocity + DECAY * distance) * Math.sin(wave) / FREQUENCY)
}

function visible(row: HTMLElement) {
  if (!row.isConnected || row.closest('[inert], [hidden]')) return false
  const clip = row.closest('[data-sidebar="content"]')
  if (!clip) return true
  const box = row.getBoundingClientRect()
  const area = clip.getBoundingClientRect()
  return box.top >= area.top - 1 && box.bottom <= area.bottom + 1
}

// Switch ink briskly around the midpoint. Blending the ink and background
// over the same interval makes small text disappear halfway through.
function foreground(amount: number) {
  const ink = Math.max(0, Math.min(1, (amount - 0.42) * 14))
  return { color: `color-mix(in oklab, var(--primary-foreground) ${ink * 100}%, var(--sidebar-foreground))` }
}

function glide(root: HTMLElement, from: DOMRect, source: HTMLElement, destination: HTMLElement, velocity: number) {
  const origin = root.getBoundingClientRect()
  const to = destination.getBoundingClientRect()
  const sourceY = source.getBoundingClientRect().top - to.top
  const plate = document.createElement('div')
  plate.className = 'sidebar-glide'
  plate.setAttribute('aria-hidden', 'true')
  plate.style.width = to.width + 'px'
  plate.style.height = to.height + 'px'
  root.append(plate)
  root.setAttribute('data-gliding', '')
  const frames: Keyframe[] = []
  const positions: number[] = []
  const arriving: Keyframe[] = []
  const leaving: Keyframe[] = []
  const dy = from.top - to.top
  // Unlike a light selection tint, MailX's solid accent can obscure text on
  // intervening rows. Thin it while travelling and restore it as the ink flips.
  for (let i = 0; i <= STEPS; i++) {
    const t = i * STEP / 1000
    const scale = i === STEPS ? 0 : sample(t, 1, 0)
    const y = i === STEPS ? 0 : sample(t, dy, velocity)
    const x = to.left - origin.left + (from.left - to.left) * scale
    const w = 1 + (from.width / to.width - 1) * scale
    const h = 1 + (from.height / to.height - 1) * scale
    const approach = Math.max(0, 1 - Math.abs(y) / 23)
    const departure = Math.max(0, 1 - Math.abs(sourceY - y) / 23) * Math.max(0, 1 - i / 6)
    positions.push(y)
    frames.push({
      transform: `translate(${x}px, ${to.top - origin.top + y}px) scale(${w}, ${h})`,
      opacity: 0.22 + 0.78 * Math.max(approach, departure),
    })
    arriving.push(foreground(approach))
    leaving.push(foreground(departure))
  }
  const timing = { duration: STEP * (frames.length - 1), fill: 'forwards' as const }
  const slide = plate.animate(frames, timing)
  const animateInk = (row: HTMLElement, frames: Keyframe[]) => {
    const tools = row.parentElement?.querySelectorAll<HTMLElement>(
      ':scope > [data-sidebar="menu-badge"], :scope > [data-sidebar="menu-action"], :scope > .sidebar-row-tools',
    )
    return [row, ...Array.from(tools ?? [])].map(el => el.animate(frames, timing))
  }
  const colors = [...animateInk(destination, arriving), ...animateInk(source, leaving)]
  return {
    destination,
    plate,
    slide,
    velocity() {
      const i = Math.min(positions.length - 1, Math.round(Number(slide.currentTime) / STEP))
      return i > 0 ? (positions[i] - positions[i - 1]) * 1000 / STEP : velocity
    },
    cancel() {
      slide.cancel()
      colors.forEach(a => a.cancel())
      plate.remove()
      root.removeAttribute('data-gliding')
    },
  }
}

export function attachSelection(root: HTMLElement, signal: AbortSignal) {
  let selected = root.querySelector<HTMLElement>(ACTIVE)
  let pressed: HTMLElement | null = null
  let flight: ReturnType<typeof glide> | undefined
  let releaseFrame = 0

  function stop() {
    flight?.cancel()
    flight = undefined
  }
  function travel(to: HTMLElement | null) {
    if (flight?.destination === to) return
    const source = flight?.plate ?? selected
    if (!to || !source || source === to || !visible(to) || !visible(source)) return stop()
    const from = source.getBoundingClientRect()
    const speed = flight?.velocity() ?? 0
    const departure = flight?.destination ?? source
    stop()
    if (!from.height || !to.offsetHeight || !to.offsetWidth) return
    flight = glide(root, from, departure, to, speed)
    flight.slide.onfinish = () => {
      if (!pressed) stop()
    }
  }
  function sync() {
    const preferred = pressed ?? flight?.destination ?? selected
    const next = preferred?.isConnected && preferred.matches(ACTIVE) ? preferred : root.querySelector<HTMLElement>(ACTIVE)
    if (selected !== next) {
      travel(next)
      selected = next
    }
  }
  // Press is a visual preview only. The app still decides what a click,
  // keyboard shortcut, notification, or cancelled drag actually selects.
  root.addEventListener('pointerdown', event => {
    if (event.button || event.ctrlKey || event.pointerType === 'touch' || !(event.target instanceof Element)) return
    const row = event.target.closest<HTMLElement>(TARGET)
    if (!row) return
    cancelAnimationFrame(releaseFrame)
    pressed = row
    travel(row)
  }, { signal })
  function release() {
    if (!pressed) return
    sync()
    pressed = null
    if (flight?.destination !== selected) travel(selected)
    else if (flight?.slide.playState === 'finished') stop()
  }
  root.addEventListener('pointerout', event => {
    if (pressed && event.buttons && !pressed.contains(event.relatedTarget as Node | null)) release()
  }, { signal })
  root.addEventListener('pointercancel', release, { signal })
  window.addEventListener('pointerup', () => {
    if (pressed) releaseFrame = requestAnimationFrame(release)
  }, { signal })
  window.addEventListener('blur', release, { signal })
  const observer = new MutationObserver(sync)
  observer.observe(root, { subtree: true, attributes: true, attributeFilter: ['data-active'] })
  // The native selection always wins if the coordinate space changes.
  root.addEventListener('scroll', stop, { capture: true, signal })
  root.addEventListener('transitionstart', e => {
    if (e.propertyName === 'height' && (e.target as Element).matches('[data-slot="collapsible-content"]')) stop()
  }, { signal })
  window.addEventListener('resize', stop, { signal })
  signal.addEventListener('abort', () => {
    cancelAnimationFrame(releaseFrame)
    observer.disconnect()
    stop()
  })
}
