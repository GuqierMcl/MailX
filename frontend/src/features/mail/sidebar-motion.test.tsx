import { StarIcon } from '@hugeicons/core-free-icons'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import type { SidebarMotion } from '@/generated/accounts'
import { fireEvent, render, screen, waitFor } from '@/test/render'
import { SidebarIcon } from './sidebar-icon'
import { useSidebarMotion } from './sidebar-motion'

type View = 'Inbox' | 'Starred' | 'Sent'
function Navigation({ disabled = false, mode = 'full', active = 'Inbox', duplicate = false, sortable = false }: {
  disabled?: boolean
  mode?: SidebarMotion
  active?: View | null
  duplicate?: boolean
  sortable?: boolean
}) {
  const ref = useSidebarMotion(disabled, mode)
  return (
    <div data-slot="nav-rail">
      <nav ref={ref}>
        {active && <button data-rail-item="" data-nav-target="" data-active={active === 'Inbox' || undefined}>Inbox</button>}
        <button data-sidebar="menu-button" data-nav-target="" data-active={active === 'Starred' || undefined}>
          <SidebarIcon icon={StarIcon} /><span>Starred</span>
        </button>
        <button data-rail-item="" data-nav-target="" data-nav-sortable={sortable || undefined} data-active={active === 'Sent' || undefined}>Sent</button>
        {duplicate && <button data-nav-target="" data-active={active === 'Inbox' || undefined}>Pinned inbox</button>}
        <button data-rail-item="">Settings</button>
        <div data-slot="collapsible-content" />
      </nav>
    </div>
  )
}

// jsdom has neither layout nor Web Animations. Drive only the plate's
// completion callback, leaving native DOM events and observation intact.
type Slide = { cancel: ReturnType<typeof vi.fn>; onfinish?: () => void; currentTime: number }
const slides: Slide[] = []
const nextFrame = () => new Promise(requestAnimationFrame)

beforeEach(() => {
  slides.length = 0
  vi.stubGlobal('matchMedia', () => ({ matches: true }))
  Object.defineProperty(Element.prototype, 'animate', {
    configurable: true,
    value(this: Element) {
      const animation = { currentTime: 0, cancel: vi.fn() }
      if (this.matches('.sidebar-glide')) slides.push(animation)
      return animation
    },
  })
  vi.spyOn(HTMLElement.prototype, 'offsetHeight', 'get').mockReturnValue(32)
  vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockReturnValue(160)
  vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function (this: Element) {
    if (this.matches('svg')) return new DOMRect(8, 36, 16, 16)
    if (this.matches('span')) return new DOMRect(44, 36, 80, 16)
    const y = this.textContent === 'Starred' ? 36 : this.textContent === 'Sent' ? 72 : 0
    return new DOMRect(0, y, 160, 32)
  })
})

afterEach(() => {
  vi.unstubAllGlobals()
  Reflect.deleteProperty(Element.prototype, 'animate')
})

it('plays once per mouse entry, including when moving between the label and glyph', async () => {
  render(<Navigation />)
  const label = screen.getByText('Starred')
  const svg = screen.getByRole('button', { name: 'Starred' }).querySelector('svg')!
  fireEvent.pointerOver(label, { pointerType: 'touch' })
  expect(svg).not.toHaveClass('nav-play')
  fireEvent.pointerOver(label, { pointerType: 'mouse' })
  expect(svg).toHaveClass('nav-play')
  await waitFor(() => expect(svg).not.toHaveClass('nav-play'))
  fireEvent.pointerOver(svg, { pointerType: 'mouse' })
  expect(svg).not.toHaveClass('nav-play')
  fireEvent.pointerOver(screen.getByText('Inbox'))
  fireEvent.pointerOver(label)
  expect(svg).toHaveClass('nav-play')
})

it('previews a navigation press without changing selection or intercepting actions', () => {
  const { rerender } = render(<Navigation />)
  const nav = screen.getByRole('navigation')
  fireEvent.pointerDown(screen.getByText('Settings'))
  expect(nav).not.toHaveAttribute('data-gliding')
  fireEvent.pointerDown(screen.getByText('Starred'))
  expect(nav).toHaveAttribute('data-gliding')
  expect(screen.getByText('Inbox')).toHaveAttribute('data-active')
  expect(nav.querySelectorAll('.sidebar-glide')).toHaveLength(1)
  fireEvent.pointerCancel(screen.getByText('Starred'))
  expect(nav.querySelectorAll('.sidebar-glide')).toHaveLength(1)
  rerender(<Navigation disabled />)
  expect(nav.querySelector('.sidebar-glide')).toBeNull()
  fireEvent.pointerDown(screen.getByText('Starred'))
  expect(nav).not.toHaveAttribute('data-gliding')
})

it('commits a click without restarting the preview and restores native backgrounds after landing', async () => {
  const { rerender } = render(<Navigation />)
  const star = screen.getByText('Starred')
  fireEvent.pointerDown(star)
  fireEvent.pointerUp(star)
  rerender(<Navigation active="Starred" />)
  await nextFrame()
  expect(slides).toHaveLength(1)
  slides[0].onfinish!()
  expect(star.closest('button')).toHaveAttribute('data-active')
  expect(document.querySelector('[data-gliding], [data-glide-endpoint], .sidebar-glide')).toBeNull()
})

it.each(['pointerout', 'blur'])('returns to the actual selection on %s', event => {
  render(<Navigation />)
  const star = screen.getByText('Starred')
  fireEvent.pointerDown(star)
  fireEvent.pointerOut(star, { buttons: 1, relatedTarget: star.closest('button') })
  expect(slides).toHaveLength(1)
  if (event === 'blur') fireEvent.blur(window)
  else fireEvent.pointerOut(star, { buttons: 1, relatedTarget: document.body })
  expect(slides).toHaveLength(2)
  expect(slides[0].cancel).toHaveBeenCalledOnce()
  slides[1].onfinish!()
  expect(screen.getByText('Inbox')).toHaveAttribute('data-active')
  expect(document.querySelector('.sidebar-glide')).toBeNull()
})

it('retargets a moving selection and ignores late completion of the old animation', async () => {
  const { rerender } = render(<Navigation />)
  rerender(<Navigation active="Starred" />)
  await Promise.resolve()
  slides[0].currentTime = 80
  rerender(<Navigation active="Sent" />)
  await Promise.resolve()
  expect(slides[0].cancel).toHaveBeenCalledOnce()
  slides[0].onfinish!()
  expect(screen.getByText('Sent')).toHaveAttribute('data-glide-endpoint')
  expect(document.querySelectorAll('.sidebar-glide')).toHaveLength(1)
  slides[1].onfinish!()
  expect(document.querySelector('.sidebar-glide')).toBeNull()
})

it('tracks an already-active row mounted asynchronously and drops detached targets', async () => {
  const { rerender } = render(<Navigation active={null} />)
  rerender(<Navigation />)
  await Promise.resolve()
  fireEvent.pointerDown(screen.getByText('Starred'))
  expect(screen.getByText('Inbox')).toHaveAttribute('data-glide-endpoint')
  fireEvent.pointerCancel(screen.getByText('Starred'))
  rerender(<Navigation active={null} />)
  await Promise.resolve()
  expect(document.querySelector('.sidebar-glide')).toBeNull()
})

it('anchors on the pressed active copy without sliding between copies or blanking the other one', async () => {
  render(<Navigation duplicate />)
  const pinned = screen.getByText('Pinned inbox')
  fireEvent.pointerDown(pinned)
  fireEvent.pointerUp(pinned)
  expect(slides).toHaveLength(0)
  fireEvent.pointerDown(screen.getByText('Sent'))
  await Promise.resolve()
  expect(slides).toHaveLength(1)
  expect(pinned).toHaveAttribute('data-glide-endpoint')
  expect(screen.getByText('Inbox')).not.toHaveAttribute('data-glide-endpoint')
})

it('waits for actual selection before moving to a sortable folder', async () => {
  const { rerender } = render(<Navigation sortable />)
  const row = screen.getByText('Sent')
  fireEvent.pointerDown(row)
  expect(slides).toHaveLength(0)
  fireEvent.pointerUp(row)
  rerender(<Navigation sortable active="Sent" />)
  await nextFrame()
  expect(slides).toHaveLength(1)
  expect(row).toHaveAttribute('data-glide-endpoint')
})

it.each(['scroll', 'collapse', 'resize', 'separator'])('abandons the preview on %s, including a pending release', async change => {
  render(<Navigation />)
  const nav = screen.getByRole('navigation')
  fireEvent.pointerDown(screen.getByText('Sent'))
  expect(nav).toHaveAttribute('data-gliding')
  fireEvent.pointerUp(screen.getByText('Sent'))
  if (change === 'scroll') fireEvent.scroll(nav.firstElementChild!)
  if (change === 'resize') fireEvent.resize(window)
  if (change === 'separator') nav.parentElement!.setAttribute('data-resizing', 'true')
  if (change === 'collapse') {
    const start = new Event('transitionstart', { bubbles: true })
    Object.defineProperty(start, 'propertyName', { value: 'height' })
    fireEvent(nav.querySelector('[data-slot="collapsible-content"]')!, start)
  }
  await nextFrame()
  expect(slides).toHaveLength(1)
  expect(nav).not.toHaveAttribute('data-gliding')
})

it('ignores context clicks, control-clicks and touch presses', () => {
  render(<Navigation />)
  const row = screen.getByText('Sent')
  fireEvent.pointerDown(row, { button: 2 })
  fireEvent.pointerDown(row, { ctrlKey: true })
  fireEvent.pointerDown(row, { pointerType: 'touch' })
  expect(slides).toHaveLength(0)
})

it('falls back to native actions without Web Animations', () => {
  Reflect.deleteProperty(Element.prototype, 'animate')
  render(<Navigation />)
  const row = screen.getByText('Starred')
  fireEvent.pointerOver(row)
  fireEvent.pointerDown(row)
  expect(document.querySelector('.nav-play, [data-lit], [data-gliding], [data-sidebar-motion]')).toBeNull()
})

it('lights the icon and label separately and resumes after a press without replaying the icon', async () => {
  const { rerender } = render(<Navigation />)
  const row = screen.getByRole('button', { name: 'Starred' })
  const intensity = (part: string) => parseFloat(row.style.getPropertyValue('--lamp-' + part))
  fireEvent.pointerOver(row, { clientX: 14 })
  await waitFor(() => expect(intensity('icon')).toBeGreaterThan(intensity('label')))
  await waitFor(() => expect(row.querySelector('.nav-play')).toBeNull())
  fireEvent.pointerDown(row)
  expect(row).not.toHaveAttribute('data-lit')
  fireEvent.pointerCancel(row)
  fireEvent.pointerMove(row, { clientX: 92 })
  expect(row.querySelector('.nav-play')).toBeNull()
  await waitFor(() => expect(intensity('label')).toBeGreaterThan(intensity('icon')))
  rerender(<Navigation disabled />)
  expect(row).not.toHaveAttribute('data-lit')
  expect(row.style.getPropertyValue('--lamp-label')).toBe('')
})

it('cleans up cancelled icon animations and aborts pending hover work on drag', async () => {
  const { rerender } = render(<Navigation />)
  const svg = document.querySelector('svg')!
  vi.spyOn(svg, 'getAnimations').mockImplementation(() => [
    { finished: Promise.reject(new DOMException('Cancelled', 'AbortError')) } as Animation,
  ])
  fireEvent.pointerOver(svg)
  await waitFor(() => expect(svg).not.toHaveClass('nav-play'))
  expect(svg.getAnimations).toHaveBeenCalledOnce()
  fireEvent.pointerOver(screen.getByText('Settings'))
  fireEvent.pointerOver(svg)
  expect(svg).toHaveClass('nav-play')
  rerender(<Navigation disabled />)
  await nextFrame()
  expect(svg).not.toHaveClass('nav-play')
  expect(svg.getAnimations).toHaveBeenCalledOnce()
})

it('reaches the same brightness after equal time at 60, 120 and 240 Hz', () => {
  const frames = new Map<number, FrameRequestCallback>()
  let id = 0
  vi.spyOn(performance, 'now').mockReturnValue(0)
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => {
    frames.set(++id, callback)
    return id
  })
  vi.stubGlobal('cancelAnimationFrame', (key: number) => frames.delete(key))
  const samples = [60, 120, 240].map(hz => {
    const { unmount } = render(<Navigation />)
    const row = screen.getByRole('button', { name: 'Starred' })
    fireEvent.pointerOver(row, { clientX: 70 })
    for (let i = 1; i <= hz / 10; i++) {
      const callbacks = [...frames.values()]
      frames.clear()
      callbacks.forEach(callback => callback(i * 1000 / hz))
    }
    const strength = parseFloat(row.style.getPropertyValue('--lamp-label'))
    unmount()
    return strength
  })
  expect(samples[0]).toBeGreaterThan(82)
  expect(samples[0]).toBeLessThan(100)
  expect(new Set(samples).size).toBe(1)
})

it('disables hover icon motion and cursor lighting in selection mode while keeping sliding selection', () => {
  const { rerender } = render(<Navigation mode="selection" />)
  const nav = screen.getByRole('navigation')
  const row = screen.getByRole('button', { name: 'Starred' })
  const svg = row.querySelector('svg')!

  expect(nav).not.toHaveAttribute('data-sidebar-motion')
  fireEvent.pointerOver(row, { pointerType: 'mouse', clientX: 20 })
  expect(svg).not.toHaveClass('nav-play')
  expect(row).not.toHaveAttribute('data-lit')
  expect(row.style.getPropertyValue('--lamp-icon')).toBe('')

  fireEvent.pointerDown(row)
  expect(nav).toHaveAttribute('data-gliding')
  expect(nav.querySelectorAll('.sidebar-glide')).toHaveLength(1)

  rerender(<Navigation mode="off" />)
  expect(nav).not.toHaveAttribute('data-gliding')
  expect(nav.querySelector('.sidebar-glide')).toBeNull()
  fireEvent.pointerDown(row)
  expect(nav).not.toHaveAttribute('data-gliding')
})

it('cleans up active hover state immediately when switching live from full to selection or off', async () => {
  const { rerender } = render(<Navigation mode="full" />)
  const nav = screen.getByRole('navigation')
  const row = screen.getByRole('button', { name: 'Starred' })
  const svg = row.querySelector('svg')!

  expect(nav).toHaveAttribute('data-sidebar-motion')
  fireEvent.pointerOver(row, { pointerType: 'mouse', clientX: 20 })
  expect(svg).toHaveClass('nav-play')
  expect(row).toHaveAttribute('data-lit')

  rerender(<Navigation mode="selection" />)
  expect(nav).not.toHaveAttribute('data-sidebar-motion')
  expect(svg).not.toHaveClass('nav-play')
  expect(row).not.toHaveAttribute('data-lit')
  expect(row.style.getPropertyValue('--lamp-label')).toBe('')
})
