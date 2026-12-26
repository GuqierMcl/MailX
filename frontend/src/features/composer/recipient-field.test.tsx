import { createEvent, fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { useState } from 'react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { Toaster } from '@/components/ui/toast'
import { TooltipProvider } from '@/components/ui/tooltip'
import { MOD_KEY } from '@/features/mail/shortcuts'
import { parseRecipients, type Recipient } from './address-parse'
import { RecipientField, type RecipientRow } from './recipient-field'

function Harness({ initial = [], row, onMove }: { initial?: Recipient[]; row?: RecipientRow; onMove?: (index: number, to: RecipientRow) => void }) {
  const [value, setValue] = useState<Recipient[]>(initial)
  return (
    <TooltipProvider delay={0}>
      <RecipientField label="收件人" value={value} onChange={setValue} row={row} onMove={onMove} />
      <output aria-label="addresses">{value.map((item) => `${item.valid ? '' : '!'}${item.address}`).join('|')}</output>
      <button type="button">elsewhere</button>
      <Toaster />
    </TooltipProvider>
  )
}

const addresses = () => screen.getByLabelText('addresses').textContent

describe('recipient chips', () => {
  it('commits on Enter, comma, semicolon and blur', async () => {
    render(<Harness />)
    const input = screen.getByRole('combobox', { name: '收件人' })
    await userEvent.type(input, 'a@x.com{Enter}')
    await userEvent.type(input, 'b@x.com,')
    await userEvent.type(input, 'c@x.com;')
    await userEvent.type(input, 'd@x.com')
    await userEvent.click(screen.getByRole('button', { name: 'elsewhere' }))
    expect(addresses()).toBe('a@x.com|b@x.com|c@x.com|d@x.com')
    expect(input).toHaveValue('')
  })

  it('splits a pasted "Name <a@b>, c@d" list into chips with names', async () => {
    render(<Harness />)
    await userEvent.click(screen.getByRole('combobox', { name: '收件人' }))
    await userEvent.paste('Zhang San <zs@example.com>, li@example.org')
    expect(addresses()).toBe('zs@example.com|li@example.org')
    expect(screen.getByText('Zhang San')).toBeInTheDocument()
  })

  it('removes the last chip on Backspace in an empty input, but not while typing', async () => {
    render(<Harness initial={[{ name: null, address: 'a@x.com', valid: true }, { name: null, address: 'b@x.com', valid: true }]} />)
    const input = screen.getByRole('combobox', { name: '收件人' })
    await userEvent.type(input, 'q{Backspace}')
    expect(addresses()).toBe('a@x.com|b@x.com')
    await userEvent.keyboard('{Backspace}')
    expect(addresses()).toBe('a@x.com')
  })

  it('shows an invalid address as an error chip that can be edited or removed', async () => {
    render(<Harness />)
    const input = screen.getByRole('combobox', { name: '收件人' })
    await userEvent.type(input, 'nope{Enter}')
    expect(addresses()).toBe('!nope')
    const chip = screen.getByRole('button', { name: '地址无效：nope，点击修改' })
    expect(chip.parentElement).toHaveAttribute('data-invalid')
    expect(input).toHaveAttribute('aria-invalid', 'true')
    await userEvent.click(chip)
    expect(addresses()).toBe('')
    expect(input).toHaveValue('nope')
    await userEvent.type(input, '{Enter}')
    await userEvent.click(screen.getByRole('button', { name: '移除 nope' }))
    expect(addresses()).toBe('')
  })

  it('ignores duplicates', async () => {
    render(<Harness />)
    const input = screen.getByRole('combobox', { name: '收件人' })
    await userEvent.type(input, 'a@x.com{Enter}A@X.com{Enter}')
    expect(addresses()).toBe('a@x.com')
  })
})

describe('chip names, tooltip and menu', () => {
  const zhang = { name: '张三', address: 'zs@example.com', valid: true }

  it('shows the name, with the full name and address in a tooltip', async () => {
    render(<Harness initial={[zhang, { name: null, address: 'li@example.org', valid: true }]} />)
    expect(screen.getByRole('button', { name: '张三' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'li@example.org' })).toBeInTheDocument()
    await userEvent.hover(screen.getByRole('button', { name: '张三' }))
    expect(await screen.findByText('张三 <zs@example.com>')).toBeInTheDocument()
  })

  it('offers moving to the other two rows, copying the address and removing it', async () => {
    const onMove = vi.fn()
    const writeText = vi.fn(async () => undefined)
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true })
    render(<Harness initial={[zhang]} row="cc" onMove={onMove} />)
    fireEvent.contextMenu(screen.getByRole('button', { name: '张三' }))
    const menu = await screen.findByRole('menu')
    const items = Array.from(menu.querySelectorAll('[role=menuitem]')).map((item) => item.textContent)
    expect(items).toEqual(['移到收件人', '移到密送', '复制地址', '移除'])
    await userEvent.click(screen.getByRole('menuitem', { name: '移到密送' }))
    expect(onMove).toHaveBeenCalledWith(0, 'bcc')

    fireEvent.contextMenu(screen.getByRole('button', { name: '张三' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '复制地址' }))
    expect(writeText).toHaveBeenCalledWith('zs@example.com')

    fireEvent.contextMenu(screen.getByRole('button', { name: '张三' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '移除' }))
    await waitFor(() => expect(addresses()).toBe(''))
  })

  it('has no move items outside the composer rows', async () => {
    render(<Harness initial={[zhang]} />)
    fireEvent.contextMenu(screen.getByRole('button', { name: '张三' }))
    const menu = await screen.findByRole('menu')
    expect(Array.from(menu.querySelectorAll('[role=menuitem]')).map((item) => item.textContent)).toEqual(['复制地址', '移除'])
  })
})

const ALPHA: Recipient = { name: null, address: 'alpha@example.test', valid: true }
const BETA: Recipient = { name: 'Beta', address: 'beta@example.test', valid: true }
const GAMMA: Recipient = { name: '伽马', address: 'gamma@example.test', valid: true }
const DELTA: Recipient = { name: null, address: 'delta@example.test', valid: true }

function mockClipboard(writeText = vi.fn(async () => undefined)) {
  Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true })
  return writeText
}

afterEach(() => {
  Object.defineProperty(navigator, 'clipboard', { value: undefined, configurable: true })
})

function boxRect(left: number, top: number, width: number, height: number): DOMRect {
  return { x: left, y: top, left, top, width, height, right: left + width, bottom: top + height, toJSON: () => ({}) } as DOMRect
}

/** jsdom has no layout: give the chips a single row (80px wide, 10px apart) and the row its box. */
function layoutChips(count: number, areaWidth = 1000) {
  const area = document.querySelector('[data-slot="recipient-chips"]') as HTMLElement
  const chips = Array.from(document.querySelectorAll<HTMLElement>('[data-recipient-chip]'))
  expect(chips).toHaveLength(count)
  vi.spyOn(area, 'getBoundingClientRect').mockReturnValue(boxRect(0, 0, areaWidth, 32))
  chips.forEach((chip, index) => {
    vi.spyOn(chip, 'getBoundingClientRect').mockReturnValue(boxRect(index * 90, 4, 80, 20))
  })
  return { area, chips }
}

const mouse = { pointerId: 1, pointerType: 'mouse', isPrimary: true } as const

function press(target: Element, x: number, y: number, init: Partial<PointerEventInit> = {}) {
  fireEvent.pointerDown(target, { ...mouse, button: 0, buttons: 1, clientX: x, clientY: y, ...init })
}

function move(x: number, y: number, init: Partial<PointerEventInit> = {}) {
  fireEvent.pointerMove(window, { ...mouse, buttons: 1, clientX: x, clientY: y, ...init })
}

function release(x: number, y: number, init: Partial<PointerEventInit> = {}) {
  fireEvent.pointerUp(window, { ...mouse, button: 0, clientX: x, clientY: y, ...init })
}

function sweep(from: [number, number], to: [number, number], target: Element, init: Partial<PointerEventInit> = {}) {
  press(target, from[0], from[1], init)
  move(to[0], to[1], init)
  release(to[0], to[1], init)
}

const selectedIndexes = () => Array.from(document.querySelectorAll<HTMLElement>('[data-recipient-chip][data-selected]'))
  .map((chip) => Number(chip.dataset.index))
const marquee = () => document.querySelector('[data-slot="recipient-marquee"]') as HTMLElement
const hint = () => document.querySelector('[data-slot="recipient-selection-hint"]') as HTMLElement | null

describe('marquee selection', () => {
  it('sweeps the chips a drag from blank space intersects and copies them as address text', async () => {
    const writeText = mockClipboard()
    render(<Harness initial={[ALPHA, BETA, GAMMA]} />)
    const { area } = layoutChips(3)

    sweep([300, 12], [100, 12], area)

    expect(selectedIndexes()).toEqual([1, 2])
    expect(screen.getByRole('button', { name: 'Beta' })).toHaveAttribute('aria-pressed', 'true')
    expect(screen.getByRole('button', { name: 'alpha@example.test' })).toHaveAttribute('aria-pressed', 'false')
    expect(hint()).toHaveTextContent(`已选 2 个地址 · ${MOD_KEY}+C 复制 · Esc 取消`)
    expect(marquee().style.display).toBe('none')

    const input = screen.getByRole('combobox', { name: '收件人' })
    expect(input).toHaveFocus()
    fireEvent.keyDown(input, { key: 'c', metaKey: true })
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('Beta <beta@example.test>, 伽马 <gamma@example.test>'))
  })

  it('grows the selection as the sweep continues', () => {
    render(<Harness initial={[ALPHA, BETA, GAMMA, DELTA]} />)
    const { area } = layoutChips(4)

    press(area, 380, 12)
    move(100, 12)
    expect(selectedIndexes()).toEqual([1, 2, 3])
    expect(marquee().style.display).toBe('block')
    move(20, 12)
    expect(selectedIndexes()).toEqual([0, 1, 2, 3])
    move(325, 12)
    expect(selectedIndexes()).toEqual([3])
    release(325, 12)
    expect(marquee().style.display).toBe('none')
    expect(selectedIndexes()).toEqual([3])
  })

  it('keeps the selection when a Shift sweep starts from blank space and adds to it', () => {
    render(<Harness initial={[ALPHA, BETA, GAMMA]} />)
    const { area } = layoutChips(3)
    fireEvent.click(screen.getByRole('button', { name: 'alpha@example.test' }), { shiftKey: true })
    expect(selectedIndexes()).toEqual([0])

    sweep([300, 12], [190, 12], area, { shiftKey: true })
    expect(selectedIndexes()).toEqual([0, 2])
  })

  it('ignores a click on blank space for the marquee and clears the selection instead', () => {
    render(<Harness initial={[ALPHA, BETA]} />)
    const { area } = layoutChips(2)
    const input = screen.getByRole('combobox', { name: '收件人' })
    input.focus()
    fireEvent.keyDown(input, { key: 'a', metaKey: true })
    expect(selectedIndexes()).toEqual([0, 1])

    input.blur()
    press(area, 500, 12)
    release(500, 12)
    expect(selectedIndexes()).toEqual([])
    expect(hint()).toBeNull()
    expect(marquee().style.display).toBe('none')
    expect(input).toHaveFocus()
  })

  it('cancels an active sweep on Escape and hides the marquee', () => {
    render(<Harness initial={[ALPHA, BETA, GAMMA]} />)
    const { area } = layoutChips(3)
    press(area, 300, 12)
    move(10, 12)
    expect(selectedIndexes()).toEqual([0, 1, 2])
    expect(marquee().style.display).toBe('block')

    fireEvent.keyDown(window, { key: 'Escape' })
    expect(selectedIndexes()).toEqual([])
    expect(marquee().style.display).toBe('none')
    // Moves after Escape must not bring the sweep back; the release only tidies up.
    move(10, 12)
    expect(selectedIndexes()).toEqual([])
    release(10, 12)
    expect(selectedIndexes()).toEqual([])
  })

  it('does not sweep on touch input, so scrolling and tap-to-edit stay native', async () => {
    render(<Harness initial={[ALPHA, BETA]} />)
    const { area } = layoutChips(2)
    fireEvent.pointerDown(area, { pointerId: 9, pointerType: 'touch', button: 0, isPrimary: true, clientX: 300, clientY: 12 })
    fireEvent.pointerMove(window, { pointerId: 9, pointerType: 'touch', clientX: 10, clientY: 12 })
    fireEvent.pointerUp(window, { pointerId: 9, pointerType: 'touch', clientX: 10, clientY: 12 })
    expect(selectedIndexes()).toEqual([])
    expect(marquee().style.display).toBe('none')

    await userEvent.click(screen.getByRole('button', { name: 'Beta' }))
    expect(screen.getByRole('combobox', { name: '收件人' })).toHaveValue('Beta <beta@example.test>')
  })

  it('handles an empty row without a marquee, selection or copy', () => {
    const writeText = mockClipboard()
    render(<Harness />)
    const area = document.querySelector('[data-slot="recipient-chips"]') as HTMLElement
    vi.spyOn(area, 'getBoundingClientRect').mockReturnValue(boxRect(0, 0, 400, 32))
    sweep([300, 12], [10, 12], area)
    const input = screen.getByRole('combobox', { name: '收件人' })
    expect(input).toHaveFocus()
    expect(marquee().style.display).toBe('none')
    fireEvent.keyDown(input, { key: 'a', metaKey: true })
    fireEvent.keyDown(input, { key: 'c', metaKey: true })
    expect(writeText).not.toHaveBeenCalled()
    expect(hint()).toBeNull()
  })
})

describe('selecting chips without blank space', () => {
  it('toggles with Shift+click, and a plain click still edits the chip', () => {
    render(<Harness initial={[ALPHA, BETA, GAMMA]} />)
    const alpha = screen.getByRole('button', { name: 'alpha@example.test' })
    const beta = screen.getByRole('button', { name: 'Beta' })
    const input = screen.getByRole('combobox', { name: '收件人' })

    fireEvent.click(alpha, { shiftKey: true })
    fireEvent.click(beta, { shiftKey: true })
    expect(selectedIndexes()).toEqual([0, 1])
    expect(addresses()).toBe('alpha@example.test|beta@example.test|gamma@example.test')
    expect(input).toHaveValue('')

    fireEvent.click(alpha, { shiftKey: true })
    expect(selectedIndexes()).toEqual([1])

    fireEvent.click(beta)
    expect(input).toHaveValue('Beta <beta@example.test>')
    expect(addresses()).toBe('alpha@example.test|gamma@example.test')
    expect(hint()).toBeNull()
  })

  it('selects with a Shift+click through the pointer path and sweeps from a selected chip instead of editing it', async () => {
    render(<Harness initial={[ALPHA, BETA, GAMMA]} />)
    const { chips } = layoutChips(3)
    const alpha = screen.getByRole('button', { name: 'alpha@example.test' })
    const input = screen.getByRole('combobox', { name: '收件人' })

    press(alpha, 40, 12, { shiftKey: true })
    release(40, 12, { shiftKey: true })
    fireEvent.click(alpha, { shiftKey: true })
    expect(alpha).toHaveAttribute('aria-pressed', 'true')
    expect(input).toHaveValue('')

    press(alpha, 40, 12)
    move(260, 12)
    release(260, 12)
    fireEvent.click(alpha)
    expect(chips.map((chip) => chip.hasAttribute('data-selected'))).toEqual([true, true, true])
    expect(input).toHaveValue('')
    expect(addresses()).toBe('alpha@example.test|beta@example.test|gamma@example.test')
  })

  it('keeps a chip selected when a Shift+drag starts and releases over the same chip', () => {
    render(<Harness initial={[ALPHA, BETA, GAMMA]} />)
    layoutChips(3)
    const alpha = screen.getByRole('button', { name: 'alpha@example.test' })

    press(alpha, 10, 12, { shiftKey: true })
    move(70, 12, { shiftKey: true })
    release(70, 12, { shiftKey: true })
    // Real browsers synthesize a click with shiftKey when pointerdown and pointerup share the same chip.
    fireEvent.click(alpha, { shiftKey: true })
    expect(selectedIndexes()).toEqual([0])
    expect(alpha).toHaveAttribute('aria-pressed', 'true')
  })

  it('toggles individual chips with Cmd/Ctrl+click without editing them', () => {
    render(<Harness initial={[ALPHA, BETA, GAMMA]} />)
    const alpha = screen.getByRole('button', { name: 'alpha@example.test' })
    const gamma = screen.getByRole('button', { name: '伽马' })
    const input = screen.getByRole('combobox', { name: '收件人' })

    fireEvent.click(alpha, { metaKey: true })
    fireEvent.click(gamma, { ctrlKey: true })
    expect(selectedIndexes()).toEqual([0, 2])
    expect(input).toHaveValue('')
    expect(addresses()).toBe('alpha@example.test|beta@example.test|gamma@example.test')

    fireEvent.click(alpha, { ctrlKey: true })
    expect(selectedIndexes()).toEqual([2])
  })

  it('removes only the selected chips on Backspace or Delete instead of the unselected tail', () => {
    render(<Harness initial={[ALPHA, BETA, GAMMA]} />)
    const { area } = layoutChips(3)
    const input = screen.getByRole('combobox', { name: '收件人' })

    // Sweep ALPHA and BETA (leaving GAMMA unselected); focus lands on the empty input.
    sweep([160, 12], [10, 12], area)
    expect(selectedIndexes()).toEqual([0, 1])
    expect(input).toHaveFocus()

    fireEvent.keyDown(input, { key: 'Backspace' })
    expect(addresses()).toBe('gamma@example.test')
    expect(selectedIndexes()).toEqual([])
    expect(hint()).toBeNull()

    // Deleting via Delete while focus is on a chip removes the selected chip and focuses the input.
    const gamma = screen.getByRole('button', { name: '伽马' })
    gamma.focus()
    fireEvent.keyDown(gamma, { key: ' ', code: 'Space', shiftKey: true })
    expect(selectedIndexes()).toEqual([0])
    fireEvent.keyDown(gamma, { key: 'Delete' })
    expect(addresses()).toBe('')
    expect(input).toHaveFocus()
  })

  it('clears the selection on outside pointerdown or moving focus outside the row', () => {
    render(<Harness initial={[ALPHA, BETA]} />)
    const input = screen.getByRole('combobox', { name: '收件人' })
    const elsewhere = screen.getByRole('button', { name: 'elsewhere' })

    input.focus()
    fireEvent.keyDown(input, { key: 'a', metaKey: true })
    expect(selectedIndexes()).toEqual([0, 1])
    expect(hint()).not.toBeNull()

    fireEvent.pointerDown(elsewhere, { ...mouse, button: 0, buttons: 1 })
    expect(selectedIndexes()).toEqual([])
    expect(hint()).toBeNull()

    input.focus()
    fireEvent.keyDown(input, { key: 'a', metaKey: true })
    expect(selectedIndexes()).toEqual([0, 1])
    fireEvent.blur(input, { relatedTarget: elsewhere })
    expect(selectedIndexes()).toEqual([])
    expect(hint()).toBeNull()
  })

  it('lets the keyboard select chips with Shift+Space and copy them, and Escape clears without leaking to window', async () => {
    const writeText = mockClipboard()
    render(<Harness initial={[ALPHA, BETA, GAMMA]} />)
    const beta = screen.getByRole('button', { name: 'Beta' })
    beta.focus()

    fireEvent.keyDown(beta, { key: ' ', code: 'Space', shiftKey: true })
    expect(beta).toHaveAttribute('aria-pressed', 'true')
    expect(screen.getByRole('combobox', { name: '收件人' })).toHaveValue('')
    expect(hint()).not.toBeNull()

    fireEvent.keyDown(beta, { key: 'c', metaKey: true })
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('Beta <beta@example.test>'))

    const windowEsc = vi.fn()
    window.addEventListener('keydown', windowEsc)
    try {
      fireEvent.keyDown(beta, { key: 'Escape' })
    } finally {
      window.removeEventListener('keydown', windowEsc)
    }
    expect(beta).toHaveAttribute('aria-pressed', 'false')
    expect(hint()).toBeNull()
    expect(windowEsc).not.toHaveBeenCalled()

    fireEvent.keyDown(beta, { key: ' ', code: 'Space', shiftKey: true })
    fireEvent.keyDown(beta, { key: ' ', code: 'Space', shiftKey: true })
    expect(beta).toHaveAttribute('aria-pressed', 'false')
  })

  it('lets the input keep its own select-all when there is typed text', () => {
    render(<Harness initial={[ALPHA, BETA]} />)
    const input = screen.getByRole('combobox', { name: '收件人' })
    fireEvent.change(input, { target: { value: 'typed' } })
    const event = createEvent.keyDown(input, { key: 'a', metaKey: true })
    fireEvent(input, event)
    expect(event.defaultPrevented).toBe(false)
    expect(selectedIndexes()).toEqual([])
  })
})

describe('copying a selection', () => {
  it('quotes RFC 5322 display names so the copied text pastes back as the same chips', async () => {
    const writeText = mockClipboard()
    const tricky: Recipient[] = [
      { name: 'Doe, Jo', address: 'jo@example.test', valid: true },
      { name: 'He said "hi, bye"', address: 'hb@example.test', valid: true },
      { name: 'A <B> (C)', address: 'ab@example.test', valid: true },
      { name: null, address: 'plain@example.test', valid: true },
    ]
    render(<Harness initial={tricky} />)
    const input = screen.getByRole('combobox', { name: '收件人' })
    input.focus()
    fireEvent.keyDown(input, { key: 'a', metaKey: true })

    fireEvent.keyDown(input, { key: 'c', metaKey: true })
    const expected = '"Doe, Jo" <jo@example.test>, "He said \\"hi, bye\\"" <hb@example.test>, "A <B> (C)" <ab@example.test>, plain@example.test'
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(expected))
    expect(parseRecipients(expected)).toEqual(tricky)
  })

  it('sweeps and copies very long addresses in full', async () => {
    const writeText = mockClipboard()
    const long = `${'a'.repeat(60)}@${'b'.repeat(60)}.example.test`
    render(<Harness initial={[{ name: null, address: long, valid: true }, BETA]} />)
    const { area } = layoutChips(2)
    sweep([300, 12], [10, 12], area)
    const input = screen.getByRole('combobox', { name: '收件人' })
    fireEvent.keyDown(input, { key: 'c', metaKey: true })
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(`${long}, Beta <beta@example.test>`))
  })

  it('sweeps and copies a few hundred recipients', async () => {
    const writeText = mockClipboard()
    const crowd: Recipient[] = Array.from({ length: 300 }, (_, index) => ({ name: null, address: `person${index}@example.test`, valid: true }))
    render(<Harness initial={crowd} />)
    const { area } = layoutChips(300, 300 * 90)
    sweep([300 * 90, 12], [0, 12], area)
    expect(selectedIndexes()).toHaveLength(300)
    const input = screen.getByRole('combobox', { name: '收件人' })
    fireEvent.keyDown(input, { key: 'c', metaKey: true })
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(crowd.map((item) => item.address).join(', ')))
  })

  it('offers copying the whole selection from a selected chip’s context menu', async () => {
    const writeText = mockClipboard()
    render(<Harness initial={[ALPHA, BETA, GAMMA]} row="to" onMove={vi.fn()} />)
    const input = screen.getByRole('combobox', { name: '收件人' })
    input.focus()
    fireEvent.keyDown(input, { key: 'a', metaKey: true })
    expect(hint()).not.toBeNull()
    fireEvent.contextMenu(screen.getByRole('button', { name: 'Beta' }))
    const menu = await screen.findByRole('menu')
    expect(hint()).not.toBeNull()
    expect(Array.from(menu.querySelectorAll('[role=menuitem]')).map((item) => item.textContent))
      .toEqual(['复制所选地址', '移到抄送', '移到密送', '复制地址', '移除'])
    await userEvent.click(screen.getByRole('menuitem', { name: '复制所选地址' }))
    expect(hint()).not.toBeNull()
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('alpha@example.test, Beta <beta@example.test>, 伽马 <gamma@example.test>'))
  })

  it('keeps the single-chip menu when only one chip is selected', async () => {
    render(<Harness initial={[ALPHA, BETA]} />)
    fireEvent.click(screen.getByRole('button', { name: 'Beta' }), { shiftKey: true })
    fireEvent.contextMenu(screen.getByRole('button', { name: 'Beta' }))
    const menu = await screen.findByRole('menu')
    expect(Array.from(menu.querySelectorAll('[role=menuitem]')).map((item) => item.textContent)).toEqual(['复制地址', '移除'])
  })

  it('shows a toast when copying the selection fails', async () => {
    Object.defineProperty(navigator, 'clipboard', { value: undefined, configurable: true })
    render(<Harness initial={[ALPHA, BETA]} />)
    const input = screen.getByRole('combobox', { name: '收件人' })
    input.focus()
    fireEvent.keyDown(input, { key: 'a', metaKey: true })
    fireEvent.keyDown(input, { key: 'c', metaKey: true })
    await waitFor(() => expect(document.querySelector('[data-type="error"]')).toHaveTextContent('无法复制所选地址'))
  })

  it('serves the native Copy command (Edit menu) with the selected address text', () => {
    render(<Harness initial={[ALPHA, BETA]} />)
    const input = screen.getByRole('combobox', { name: '收件人' })
    input.focus()
    fireEvent.keyDown(input, { key: 'a', metaKey: true })
    const setData = vi.fn()
    const event = createEvent.copy(input)
    Object.defineProperty(event, 'clipboardData', { value: { setData } })
    fireEvent(input, event)
    expect(event.defaultPrevented).toBe(true)
    expect(setData).toHaveBeenCalledWith('text/plain', 'alpha@example.test, Beta <beta@example.test>')
  })

  it('drops the selection when the recipients change', async () => {
    render(<Harness initial={[ALPHA, BETA]} />)
    const input = screen.getByRole('combobox', { name: '收件人' })
    input.focus()
    fireEvent.keyDown(input, { key: 'a', metaKey: true })
    expect(hint()).not.toBeNull()
    await userEvent.click(screen.getByRole('button', { name: '移除 beta@example.test' }))
    expect(hint()).toBeNull()
    expect(addresses()).toBe('alpha@example.test')
  })
})

describe('selection across rows', () => {
  function TwoRows() {
    const [to, setTo] = useState<Recipient[]>([ALPHA, BETA])
    const [cc, setCc] = useState<Recipient[]>([GAMMA, DELTA])
    return (
      <TooltipProvider delay={0}>
        <RecipientField label="收件人" value={to} onChange={setTo} row="to" />
        <RecipientField label="抄送" value={cc} onChange={setCc} row="cc" />
        <Toaster />
      </TooltipProvider>
    )
  }

  const field = (label: string) => screen.getByRole('combobox', { name: label }).closest('[data-slot="recipient-field"]') as HTMLElement
  const selectedIn = (label: string) => Array.from(field(label).querySelectorAll<HTMLElement>('[data-recipient-chip][data-selected]'))
    .map((chip) => Number(chip.dataset.index))

  it('selects only the focused row with Cmd/Ctrl+A and copies that row', async () => {
    const writeText = mockClipboard()
    render(<TwoRows />)
    const to = screen.getByRole('combobox', { name: '收件人' })
    to.focus()
    fireEvent.keyDown(to, { key: 'a', metaKey: true })
    expect(selectedIn('收件人')).toEqual([0, 1])
    expect(selectedIn('抄送')).toEqual([])
    expect(within(field('收件人')).getByRole('button', { name: 'Beta' })).toHaveAttribute('aria-pressed', 'true')
    expect(within(field('抄送')).getByRole('button', { name: '伽马' })).toHaveAttribute('aria-pressed', 'false')

    fireEvent.keyDown(to, { key: 'c', metaKey: true })
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('alpha@example.test, Beta <beta@example.test>'))
  })

  it('keeps one selection at a time: selecting in Cc drops the To selection', async () => {
    const writeText = mockClipboard()
    render(<TwoRows />)
    const to = screen.getByRole('combobox', { name: '收件人' })
    const cc = screen.getByRole('combobox', { name: '抄送' })
    to.focus()
    fireEvent.keyDown(to, { key: 'a', metaKey: true })
    expect(selectedIn('收件人')).toEqual([0, 1])

    cc.focus()
    fireEvent.keyDown(cc, { key: 'a', metaKey: true })
    expect(selectedIn('收件人')).toEqual([])
    expect(selectedIn('抄送')).toEqual([0, 1])
    fireEvent.keyDown(cc, { key: 'c', metaKey: true })
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('伽马 <gamma@example.test>, delta@example.test'))
  })
})
