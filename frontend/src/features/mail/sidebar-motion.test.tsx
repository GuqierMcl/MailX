import { StarIcon } from '@hugeicons/core-free-icons'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { fireEvent, render, screen, waitFor } from '@/test/render'
import { SidebarIcon } from './sidebar-icon'
import { useSidebarMotion } from './sidebar-motion'

function Navigation({ disabled = false }: { disabled?: boolean }) {
  const ref = useSidebarMotion(disabled)
  return (
    <nav ref={ref}>
      <button data-rail-item="" data-nav-target="" data-active="">Inbox</button>
      <button data-rail-item="" data-nav-target=""><SidebarIcon icon={StarIcon} /><span>Starred</span></button>
      <button data-rail-item="">Settings</button>
    </nav>
  )
}

beforeEach(() => {
  vi.stubGlobal('matchMedia', () => ({ matches: true }))
  Object.defineProperty(Element.prototype, 'animate', {
    configurable: true,
    value: () => ({ currentTime: 0, cancel() {} }),
  })
  vi.spyOn(HTMLElement.prototype, 'offsetHeight', 'get').mockReturnValue(32)
  vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockReturnValue(160)
  vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function (this: Element) {
    return new DOMRect(0, this.textContent === 'Starred' ? 36 : 0, 160, 32)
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
