import { fireEvent, render, screen, within } from '@/test/render'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ImageLightbox } from './image-lightbox'

type Item = { id: string; label: string }

const oneImage: Item[] = [{ id: 'img-1', label: 'photo.png' }]

let restoreObjectUrl: (() => void) | null = null

beforeEach(() => {
  const originalCreate = URL.createObjectURL
  const originalRevoke = URL.revokeObjectURL
  let next = 0
  URL.createObjectURL = vi.fn(() => `blob:lightbox-${++next}`) as unknown as typeof URL.createObjectURL
  URL.revokeObjectURL = vi.fn() as unknown as typeof URL.revokeObjectURL
  restoreObjectUrl = () => {
    if (originalCreate) URL.createObjectURL = originalCreate
    else Reflect.deleteProperty(URL, 'createObjectURL')
    if (originalRevoke) URL.revokeObjectURL = originalRevoke
    else Reflect.deleteProperty(URL, 'revokeObjectURL')
  }
})

afterEach(() => {
  restoreObjectUrl?.()
  restoreObjectUrl = null
})

function renderLightbox(items: Item[] = oneImage) {
  const loadBytes = vi.fn(async () => new Uint8Array([1, 2, 3]).buffer)
  render(<ImageLightbox open onOpenChange={vi.fn()} items={items} loadBytes={loadBytes} />)
  return { loadBytes }
}

async function openImage(items: Item[] = oneImage) {
  const { loadBytes } = renderLightbox(items)
  const img = await screen.findByRole('img', { name: items[0].label })
  // jsdom has no layout: expose a fitted 400×300 image inside a 400×300 frame
  // centred at (300, 200) so anchoring and pan bounds are deterministic.
  Object.defineProperty(img, 'offsetWidth', { configurable: true, value: 400 })
  Object.defineProperty(img, 'offsetHeight', { configurable: true, value: 300 })
  const frame = img.parentElement
  if (!frame) throw new Error('missing frame')
  frame.getBoundingClientRect = () => ({
    x: 100, y: 50, left: 100, top: 50, width: 400, height: 300, right: 500, bottom: 350,
    toJSON: () => ({}),
  }) as DOMRect
  fireEvent.load(img)
  return { img, frame, stage: frame.parentElement, dialog: screen.getByRole('dialog'), loadBytes }
}

function readTransform(img: HTMLElement) {
  const translate = /translate3d\((-?[\d.]+)px, (-?[\d.]+)px/.exec(img.style.transform)
  const scale = /scale\(([\d.]+)\)/.exec(img.style.transform)
  return {
    x: translate ? Number(translate[1]) : 0,
    y: translate ? Number(translate[2]) : 0,
    zoom: scale ? Number(scale[1]) : 1,
  }
}

function percentText(dialog: HTMLElement) {
  return within(dialog).getByText(/^\d+%$/).textContent
}

describe('image lightbox zoom and pan', () => {
  it('zooms with mouse wheel and trackpad pinch across wheel delta modes around the pointer', async () => {
    const { img, dialog } = await openImage()
    expect(percentText(dialog)).toBe('100%')

    // Windows/Linux mouse wheel notch: pixel delta, page scroll / browser zoom must be prevented.
    const allowed = fireEvent.wheel(img, { deltaY: -100, clientX: 400, clientY: 225, cancelable: true })
    expect(allowed).toBe(false)
    const afterWheel = readTransform(img)
    expect(afterWheel.zoom).toBeCloseTo(Math.exp(0.2), 3)
    // Zooming in at a point right/below centre moves the image toward the opposite side.
    expect(afterWheel.x).toBeLessThan(0)
    expect(afterWheel.y).toBeLessThan(0)
    expect(percentText(dialog)).toBe(`${Math.round(afterWheel.zoom * 100)}%`)

    // Firefox / Windows line-mode wheel (deltaMode = 1) zooms instead of being ignored.
    fireEvent.wheel(img, { deltaY: -3, deltaMode: 1, clientX: 300, clientY: 200, cancelable: true })
    const afterLine = readTransform(img)
    expect(afterLine.zoom).toBeGreaterThan(afterWheel.zoom)

    // Chromium / WebView2 trackpad pinch arrives as ctrl+wheel with small pixel deltas.
    const pinchAllowed = fireEvent.wheel(img, { deltaY: -50, ctrlKey: true, clientX: 300, clientY: 200, cancelable: true })
    expect(pinchAllowed).toBe(false)
    const afterPinch = readTransform(img)
    expect(afterPinch.zoom).toBeCloseTo(afterLine.zoom * Math.exp(0.1), 3)

    // Scrolling the other way zooms out and never drops below the minimum.
    for (let i = 0; i < 40; i += 1) {
      fireEvent.wheel(img, { deltaY: 200, clientX: 300, clientY: 200, cancelable: true })
    }
    expect(readTransform(img).zoom).toBe(0.5)
    expect(percentText(dialog)).toBe('50%')

    // Zooming in reaches at least 200% (the cap is 400%).
    for (let i = 0; i < 30; i += 1) {
      fireEvent.wheel(img, { deltaY: -200, clientX: 300, clientY: 200, cancelable: true })
    }
    expect(readTransform(img).zoom).toBe(4)
    expect(percentText(dialog)).toBe('400%')
  })

  it('supports WebKit gesture events for macOS WKWebView / Safari pinch without double-zooming', async () => {
    const { img, dialog } = await openImage()
    const gesture = (type: string, scale: number, clientX = 300, clientY = 200) => {
      const event = new Event(type, { bubbles: true, cancelable: true })
      Object.assign(event, { scale, clientX, clientY })
      fireEvent(img, event)
      return event
    }

    expect(gesture('gesturestart', 1).defaultPrevented).toBe(true)
    expect(gesture('gesturechange', 1.5).defaultPrevented).toBe(true)
    expect(readTransform(img).zoom).toBeCloseTo(1.5, 4)
    expect(percentText(dialog)).toBe('150%')

    // Some WebKit builds also synthesize ctrl+wheel during the same pinch.
    fireEvent.wheel(img, { deltaY: -50, ctrlKey: true, cancelable: true })
    expect(readTransform(img).zoom).toBeCloseTo(1.5, 4)

    gesture('gesturechange', 2)
    expect(readTransform(img).zoom).toBeCloseTo(2, 4)
    expect(percentText(dialog)).toBe('200%')
    expect(gesture('gestureend', 2).defaultPrevented).toBe(true)

    // After the pinch ends ctrl+wheel (or a mouse) can zoom again.
    fireEvent.wheel(img, { deltaY: -50, ctrlKey: true, cancelable: true })
    expect(readTransform(img).zoom).toBeGreaterThan(2)
  })

  it('drags a zoomed image within its bounds and re-centres at 100%', async () => {
    const { img, dialog } = await openImage()

    // At 100% a drag must not move the fitted image.
    fireEvent.pointerDown(img, { button: 0, pointerId: 1, clientX: 300, clientY: 200 })
    fireEvent.pointerMove(img, { pointerId: 1, clientX: 380, clientY: 260 })
    fireEvent.pointerUp(img, { pointerId: 1 })
    expect(readTransform(img)).toEqual({ x: 0, y: 0, zoom: 1 })
    expect(img.style.transform).toBe('')

    // Double-click anywhere on the stage toggles 100% ↔ 200%.
    fireEvent.doubleClick(img)
    expect(percentText(dialog)).toBe('200%')
    expect(readTransform(img)).toEqual({ x: 0, y: 0, zoom: 2 })

    fireEvent.pointerDown(img, { button: 0, pointerId: 2, clientX: 300, clientY: 200 })
    fireEvent.pointerMove(img, { pointerId: 2, clientX: 350, clientY: 230 })
    expect(readTransform(img)).toMatchObject({ x: 50, y: 30 })
    // Panning is clamped to the scaled image bounds (200, 150 at 200%).
    fireEvent.pointerMove(img, { pointerId: 2, clientX: 2000, clientY: 2000 })
    expect(readTransform(img)).toMatchObject({ x: 200, y: 150 })
    fireEvent.pointerUp(img, { pointerId: 2 })
    fireEvent.pointerMove(img, { pointerId: 2, clientX: 0, clientY: 0 })
    expect(readTransform(img)).toMatchObject({ x: 200, y: 150 })

    // Reset (keyboard 0 or the percentage button) re-centres the image.
    fireEvent.keyDown(window, { key: '0' })
    expect(readTransform(img)).toEqual({ x: 0, y: 0, zoom: 1 })
    expect(percentText(dialog)).toBe('100%')
  })

  it('pinches with two touch pointers on touch screens', async () => {
    const { img, dialog } = await openImage()
    fireEvent.pointerDown(img, { button: 0, pointerId: 10, clientX: 250, clientY: 200 })
    fireEvent.pointerDown(img, { button: 0, pointerId: 11, clientX: 350, clientY: 200 })
    fireEvent.pointerMove(img, { pointerId: 11, clientX: 450, clientY: 200 })
    expect(readTransform(img).zoom).toBeCloseTo(2, 4)
    expect(percentText(dialog)).toBe('200%')
    fireEvent.pointerUp(img, { pointerId: 11 })
    fireEvent.pointerUp(img, { pointerId: 10 })
  })

  it('shows a bottom-right overview minimap while zoomed and lets you jump by dragging it', async () => {
    const { img, dialog } = await openImage()
    expect(within(dialog).queryByRole('button', { name: '图片缩略图' })).not.toBeInTheDocument()

    fireEvent.doubleClick(img)
    expect(percentText(dialog)).toBe('200%')
    const overview = within(dialog).getByRole('button', { name: '图片缩略图' })
    const thumb = overview.firstElementChild as HTMLElement
    const viewport = overview.querySelector('[data-lightbox-overview-viewport]') as HTMLElement | null
    if (!viewport) throw new Error('missing overview viewport')

    // 200% centred: 200×150 of the 400×300 image visible; 128×96 thumbnail.
    expect(parseFloat(viewport.style.left)).toBeCloseTo(32, 1)
    expect(parseFloat(viewport.style.top)).toBeCloseTo(24, 1)
    expect(parseFloat(viewport.style.width)).toBeCloseTo(64, 1)
    expect(parseFloat(viewport.style.height)).toBeCloseTo(48, 1)
    expect(parseFloat(thumb.style.width)).toBeCloseTo(128, 1)
    expect(parseFloat(thumb.style.height)).toBeCloseTo(96, 1)

    thumb.getBoundingClientRect = () => ({
      x: 1000, y: 500, left: 1000, top: 500, width: 128, height: 96, right: 1128, bottom: 596,
      toJSON: () => ({}),
    }) as DOMRect
    fireEvent.pointerDown(overview, { button: 0, pointerId: 21, clientX: 1128, clientY: 596 })
    expect(readTransform(img)).toMatchObject({ x: -200, y: -150, zoom: 2 })
    expect(parseFloat(viewport.style.left)).toBeCloseTo(64, 1)
    expect(parseFloat(viewport.style.top)).toBeCloseTo(48, 1)
    fireEvent.pointerUp(overview, { pointerId: 21 })

    fireEvent.keyDown(window, { key: '0' })
    expect(within(dialog).queryByRole('button', { name: '图片缩略图' })).not.toBeInTheDocument()
  })

  it('reaches 200% and beyond from the controls, and resets zoom/pan on navigation', async () => {
    const { img, dialog } = await openImage([
      { id: 'img-1', label: 'photo.png' },
      { id: 'img-2', label: 'second.png' },
    ])

    const zoomIn = within(dialog).getByRole('button', { name: '放大' })
    fireEvent.click(zoomIn)
    expect(percentText(dialog)).toBe('200%')
    fireEvent.click(zoomIn)
    expect(percentText(dialog)).toBe('300%')
    fireEvent.click(zoomIn)
    expect(percentText(dialog)).toBe('400%')
    expect(zoomIn).toBeDisabled()
    const zoomOut = within(dialog).getByRole('button', { name: '缩小' })
    fireEvent.click(zoomOut)
    expect(percentText(dialog)).toBe('300%')
    fireEvent.click(zoomOut)
    expect(percentText(dialog)).toBe('200%')
    fireEvent.click(zoomOut)
    expect(percentText(dialog)).toBe('100%')
    fireEvent.click(zoomOut)
    expect(percentText(dialog)).toBe('75%')
    fireEvent.click(zoomOut)
    expect(percentText(dialog)).toBe('50%')
    expect(zoomOut).toBeDisabled()
    for (let i = 0; i < 5; i += 1) fireEvent.click(zoomIn)
    expect(percentText(dialog)).toBe('400%')

    fireEvent.pointerDown(img, { button: 0, pointerId: 3, clientX: 300, clientY: 200 })
    fireEvent.pointerMove(img, { pointerId: 3, clientX: 420, clientY: 260 })
    fireEvent.pointerUp(img, { pointerId: 3 })
    expect(readTransform(img).x).not.toBe(0)

    fireEvent.click(within(dialog).getByRole('button', { name: '下一张图片' }))
    const second = await screen.findByRole('img', { name: 'second.png' })
    expect(percentText(dialog)).toBe('100%')
    expect(second.style.transform).toBe('')
  })
})
