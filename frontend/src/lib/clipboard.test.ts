import { afterEach, describe, expect, it, vi } from 'vitest'
import { writeClipboardText } from './clipboard'

function stubClipboard(value: Partial<Clipboard> | undefined) {
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value })
}

describe('writeClipboardText', () => {
  it('skips a delayed fallback after a newer clipboard write', async () => {
    let deny!: () => void
    const writeText = vi.fn(async () => {})
      .mockImplementationOnce(() => new Promise<void>((_, reject) => { deny = reject }))
    stubClipboard({ writeText })
    const execCommand = vi.fn(() => true)
    Object.defineProperty(document, 'execCommand', { configurable: true, value: execCommand })
    const old = writeClipboardText('first')
    await expect(writeClipboardText('second')).resolves.toBe(true)
    deny()
    await expect(old).resolves.toBe(false)
    expect(execCommand).not.toHaveBeenCalled()
  })

  const originalClipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard')
  const originalExecCommand = Object.getOwnPropertyDescriptor(document, 'execCommand')

  afterEach(() => {
    document.body.replaceChildren()
    if (originalClipboard) Object.defineProperty(navigator, 'clipboard', originalClipboard)
    else Reflect.deleteProperty(navigator, 'clipboard')
    if (originalExecCommand) Object.defineProperty(document, 'execCommand', originalExecCommand)
    else Reflect.deleteProperty(document, 'execCommand')
  })

  it('uses navigator.clipboard.writeText when available', async () => {
    const writeText = vi.fn(async () => undefined)
    stubClipboard({ writeText })
    const execCommand = vi.fn(() => true)
    Object.defineProperty(document, 'execCommand', { configurable: true, value: execCommand })

    await expect(writeClipboardText('hello')).resolves.toBe(true)
    expect(writeText).toHaveBeenCalledWith('hello')
    expect(execCommand).not.toHaveBeenCalled()
  })

  it('falls back to execCommand copy when the Clipboard API is unavailable', async () => {
    stubClipboard(undefined)
    const execCommand = vi.fn((command: string) => command === 'copy')
    Object.defineProperty(document, 'execCommand', { configurable: true, value: execCommand })

    await expect(writeClipboardText('LAN copy')).resolves.toBe(true)
    expect(execCommand).toHaveBeenCalledWith('copy')
    expect(document.querySelector('textarea')).toBeNull()
  })

  it('reports failure when both paths are unavailable', async () => {
    stubClipboard(undefined)
    Object.defineProperty(document, 'execCommand', { configurable: true, value: undefined })

    await expect(writeClipboardText('hello')).resolves.toBe(false)
  })

  it.each([true, false])('restores the input selection when copy returns %s', async (result) => {
    stubClipboard(undefined)
    const dialog = document.createElement('dialog')
    const input = document.createElement('input')
    input.value = 'draft text'
    dialog.append(input)
    document.body.append(dialog)
    dialog.open = true
    input.focus()
    input.setSelectionRange(1, 6, 'backward')
    const execCommand = vi.fn(() => {
      expect(dialog.querySelector('textarea')).toBe(document.activeElement)
      input.setSelectionRange(0, 0)
      return result
    })
    Object.defineProperty(document, 'execCommand', { configurable: true, value: execCommand })

    await expect(writeClipboardText('address')).resolves.toBe(result)
    expect(execCommand).toHaveBeenCalledWith('copy')
    expect(document.activeElement).toBe(input)
    expect([input.selectionStart, input.selectionEnd, input.selectionDirection]).toEqual([1, 6, 'backward'])
    expect(document.querySelector('textarea')).toBeNull()
  })

  it('restores the focused button and document selection when both writes throw', async () => {
    stubClipboard({ writeText: vi.fn().mockRejectedValue(new Error('denied')) })
    const button = document.createElement('button')
    const text = document.createTextNode('message')
    document.body.append(button, text)
    button.focus()
    const selection = document.getSelection()!
    selection.setBaseAndExtent(text, 5, text, 1)
    const execCommand = vi.fn(() => {
      selection.removeAllRanges()
      throw new Error('unavailable')
    })
    Object.defineProperty(document, 'execCommand', { configurable: true, value: execCommand })

    await expect(writeClipboardText('address')).resolves.toBe(false)
    expect(execCommand).toHaveBeenCalledWith('copy')
    expect(document.activeElement).toBe(button)
    expect(selection.toString()).toBe('essa')
    expect([selection.anchorOffset, selection.focusOffset]).toEqual([5, 1])
    expect(document.querySelector('textarea')).toBeNull()
  })
})
