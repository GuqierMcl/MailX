import '@testing-library/jest-dom/vitest'
import { cleanup, configure } from '@testing-library/react'
import { afterEach, vi } from 'vitest'
import { i18n } from '@/i18n'
import { resetGaveUp } from '@/features/mail/preview-gave-up'
import { testViewport } from './viewport'

// Whole-workbench and lazy editor mounts can take 1.5–4 s under 2-vCPU CI contention;
// keep Testing Library's findBy/waitFor headroom aligned with vitest's 15 s testTimeout.
configure({ asyncUtilTimeout: 5000 })

afterEach(async () => {
  cleanup()
  document.querySelectorAll('[id^="dnd-kit-"]').forEach((node) => node.remove())
  resetGaveUp()
  localStorage.clear()
  sessionStorage.clear()
  document.documentElement.className = ''
  document.documentElement.removeAttribute('style')
  testViewport.width = 400
  testViewport.height = 10000
  await i18n.changeLanguage('zh-CN')
})

Object.defineProperty(window, 'matchMedia', {
  writable: true,
  value: vi.fn().mockImplementation((query: string) => ({
    matches: false, media: query, onchange: null,
    addListener: vi.fn(), removeListener: vi.fn(), addEventListener: vi.fn(), removeEventListener: vi.fn(), dispatchEvent: vi.fn(),
  })),
})

class TestResizeObserver {
  observe() {}
  unobserve() {}
  disconnect() {}
}
vi.stubGlobal('ResizeObserver', TestResizeObserver)
Element.prototype.scrollIntoView = vi.fn()
Element.prototype.getAnimations = vi.fn(() => [])
Range.prototype.getBoundingClientRect ??= () => new DOMRect()
Range.prototype.getClientRects ??= () => [] as unknown as DOMRectList

// jsdom has no layout. Scroll-area viewports report a large box so virtualized lists
// render every row of a small dataset; other elements keep reporting nothing.
const isViewport = (element: Element) => element.getAttribute('data-slot') === 'scroll-area-viewport'
for (const [property, size] of [['offsetHeight', 'height'], ['clientHeight', 'height'], ['offsetWidth', 'width'], ['clientWidth', 'width']] as const) {
  Object.defineProperty(HTMLElement.prototype, property, {
    configurable: true,
    get(this: HTMLElement) {
      return isViewport(this) ? testViewport[size] : 0
    },
  })
}
const baseRect = Element.prototype.getBoundingClientRect
Element.prototype.getBoundingClientRect = function (this: Element) {
  // Prevent react-resizable-panels' document capture pointerdown from treating
  // jsdom (0, 0) clicks on panel inputs as hits on an expanded separator rect.
  if (this.getAttribute('data-slot') === 'resizable-handle') {
    const { width, height } = testViewport
    return { x: width, y: 0, top: 0, left: width, right: width, bottom: height, width: 0, height, toJSON: () => ({}) }
  }
  if (!isViewport(this)) return baseRect.call(this)
  const { width, height } = testViewport
  return { x: 0, y: 0, top: 0, left: 0, right: width, bottom: height, width, height, toJSON: () => ({}) }
}
