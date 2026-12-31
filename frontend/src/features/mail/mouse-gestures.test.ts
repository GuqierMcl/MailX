import { fireEvent } from '@testing-library/react'
import { describe, expect, it, vi } from 'vitest'
import { createGesturePreview, listenForMouseGestures, mouseGesture } from './mouse-gestures'

describe('right-button gestures', () => {
  it('clears the trail on cancellation, ignores jitter and never navigates before release', () => {
    const run = vi.fn(() => true)
    const stop = listenForMouseGestures(run, createGesturePreview(dir => dir === 'back' ? '← Back' : null))
    try {
      for (const cancel of [() => fireEvent.blur(window), () => fireEvent.keyDown(document.body, { key: 'Escape' }), () => fireEvent.pointerCancel(document.body)]) {
        fireEvent.mouseDown(document.body, { button: 2, clientX: 105 })
        fireEvent.mouseMove(document.body, { buttons: 2, clientX: 100 })
        expect(document.querySelector('.mail-gesture')).toBeNull()
        fireEvent.mouseMove(document.body, { buttons: 2, clientX: 25 })
        expect(document.querySelector('.mail-gesture')).toHaveTextContent('← Back')
        cancel()
        expect(document.querySelector('.mail-gesture')).toBeNull()
        fireEvent.mouseUp(document.body, { button: 2, clientX: 25 })
      }
      expect(run).not.toHaveBeenCalled()
    } finally {
      stop()
    }
  })

  it('requires a clear direction and sufficient distance', () => {
    expect(mouseGesture(-40, 10)).toBe('back')
    expect(mouseGesture(80, -12)).toBe('forward')
    expect(mouseGesture(0, 55)).toBe('next')
    expect(mouseGesture(8, -60)).toBe('previous')
    expect(mouseGesture(-35, 0)).toBeNull()
    expect(mouseGesture(-75, 65)).toBeNull()
    expect(mouseGesture(Infinity, 0)).toBeNull()
  })

  it('suppresses only the context menu of a handled drag and cancels on blur, Escape or editing', () => {
    const run = vi.fn((x: number, y: number) => mouseGesture(x, y) === 'back')
    const stop = listenForMouseGestures(run)
    const input = document.createElement('textarea')
    document.body.append(input)
    const down = (target: HTMLElement = document.body) => fireEvent.mouseDown(target, { button: 2, clientX: 100 })
    const up = (x = 10) => fireEvent.mouseUp(document.body, { button: 2, clientX: x })
    const menu = () => fireEvent.contextMenu(document.body, { button: 2 })
    try {
      down()
      expect(up()).toBe(false)
      expect(menu()).toBe(false)
      down()
      expect(up(99)).toBe(true)
      expect(menu()).toBe(true)
      down()
      expect(up(155)).toBe(true)
      expect(menu()).toBe(true)
      run.mockClear()
      down(input)
      up()
      down()
      fireEvent.blur(window)
      up()
      down()
      fireEvent.keyDown(document.body, { key: 'Escape' })
      up()
      fireEvent.mouseDown(document.body, { button: 2, clientX: 100, shiftKey: true })
      up()
      expect(run).not.toHaveBeenCalled()
    } finally {
      stop()
      input.remove()
    }
  })
})
