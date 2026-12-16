import { afterEach, describe, expect, it } from 'vitest'
import {
  matchForwardedSingleKey,
  matchNavigationKey,
  matchShortcut,
  navigationInputBlocked,
  SHORTCUT_GROUPS,
  SHORTCUTS,
} from './shortcuts'

/** A keydown sent from `target` (the body by default), as the window listener sees it. */
function press(key: string, init: KeyboardEventInit = {}, target: Element = document.body) {
  let result: ReturnType<typeof matchShortcut> = null
  const listener = (event: KeyboardEvent) => { result = matchShortcut(event) }
  window.addEventListener('keydown', listener)
  target.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...init }))
  window.removeEventListener('keydown', listener)
  return result
}

function mount(html: string) {
  const host = document.createElement('div')
  host.innerHTML = html
  document.body.append(host)
  return host
}

afterEach(() => { document.body.innerHTML = '' })

describe('shortcut definitions', () => {
  it('give every single-key shortcut keys to match and every shortcut a group', () => {
    const groups = new Set(SHORTCUT_GROUPS.map((group) => group.id))
    for (const item of SHORTCUTS) {
      expect(groups.has(item.group)).toBe(true)
      expect(item.keys.length).toBeGreaterThan(0)
      expect(Boolean(item.match?.length)).toBe(item.singleKey)
    }
    const matched = SHORTCUTS.flatMap((item) => item.match ?? [])
    expect(new Set(matched).size).toBe(matched.length)
    const ids = SHORTCUTS.map((item) => item.id)
    expect(new Set(ids).size).toBe(ids.length)
  })
})

describe('matchShortcut', () => {
  it('maps keys by event.key, letters in either case', () => {
    expect(press('j')).toBe('next')
    expect(press('J')).toBe('next')
    expect(press('ArrowDown')).toBe('next')
    expect(press('k')).toBe('previous')
    expect(press('Enter')).toBe('open')
    expect(press('e')).toBe('archive')
    expect(press('Backspace')).toBe('delete')
    expect(press('Delete')).toBe('delete')
    expect(press('a')).toBe('replyAll')
    expect(press('x')).toBeNull()
  })

  it('accepts Shift only for symbols', () => {
    expect(press('#', { shiftKey: true })).toBe('delete')
    expect(press('?', { shiftKey: true })).toBe('help')
    expect(press('/', { shiftKey: true })).toBe('search')
    expect(press('E', { shiftKey: true })).toBeNull()
    expect(press('ArrowDown', { shiftKey: true })).toBeNull()
    expect(press('Enter', { shiftKey: true })).toBeNull()
  })

  it('ignores any other modifier', () => {
    for (const modifier of ['metaKey', 'ctrlKey', 'altKey'] as const) {
      expect(press('e', { [modifier]: true })).toBeNull()
      expect(press('r', { [modifier]: true })).toBeNull()
    }
  })

  it('ignores IME composition', () => {
    expect(press('e', { isComposing: true })).toBeNull()
    expect(press('e', { keyCode: 229 })).toBeNull()
  })

  it('ignores text entry of every kind', () => {
    const host = mount(`
      <input /><textarea></textarea><select><option>x</option></select>
      <div contenteditable="true"><span id="inner">x</span></div>
      <div contenteditable=""></div>
      <div role="textbox"></div><div role="combobox"></div><div role="searchbox"></div><div role="spinbutton"></div>
    `)
    for (const element of host.querySelectorAll('input, textarea, select, #inner, [contenteditable=""], [role]')) {
      expect(press('e', {}, element)).toBeNull()
    }
    expect(press('e', {}, mount('<div contenteditable="false"><span>x</span></div>').querySelector('span')!)).toBe('archive')
  })

  it('ignores keys anywhere inside a composer, including its buttons and the editor', () => {
    const host = mount(`
      <div data-slot="inline-composer"><section data-slot="composer">
        <button id="attach">附件</button><span id="chip" tabindex="0">li@example.org</span>
        <div class="ProseMirror" contenteditable="true"><p id="para">x</p></div>
      </section></div>
    `)
    for (const element of host.querySelectorAll('#attach, #chip, #para')) {
      for (const key of ['e', 'r', 'a', 'f', 'j', '#', '/', '?']) expect(press(key, {}, element)).toBeNull()
    }
  })

  it('ignores keys while a dialog, menu or popup is open', () => {
    for (const html of [
      '<div role="dialog" data-open></div>',
      '<div role="alertdialog" data-open></div>',
      '<div role="menu"></div>',
      '<div role="listbox"></div>',
    ]) {
      const layer = mount(html)
      expect(press('e')).toBeNull()
      layer.remove()
    }
    // A dialog that has finished closing no longer counts.
    mount('<div role="dialog" data-closed></div>')
    expect(press('e')).toBe('archive')
  })

  it('leaves Enter to focused controls and arrows to controls that use them', () => {
    const host = mount('<button>x</button><div role="tablist"><div role="tab">t</div></div><div role="separator" tabindex="0"></div>')
    expect(press('Enter', {}, host.querySelector('button')!)).toBeNull()
    expect(press('e', {}, host.querySelector('button')!)).toBe('archive')
    expect(press('ArrowDown', {}, host.querySelector('[role="tab"]')!)).toBeNull()
    expect(press('ArrowUp', {}, host.querySelector('[role="separator"]')!)).toBeNull()
    expect(press('ArrowDown', {}, host.querySelector('button')!)).toBe('next')
  })

  it('ignores a key press already handled', () => {
    const listener = (event: KeyboardEvent) => event.preventDefault()
    document.body.addEventListener('keydown', listener)
    expect(press('e')).toBeNull()
    document.body.removeEventListener('keydown', listener)
  })
})

describe('navigation shortcuts and input guards', () => {
  it('matches BrowserBack/Forward universally and platform-specific back/forward combos', () => {
    const base = { altKey: false, metaKey: false, ctrlKey: false, shiftKey: false }
    expect(matchNavigationKey({ ...base, key: 'BrowserBack' }, false)).toBe('back')
    expect(matchNavigationKey({ ...base, key: 'BrowserForward' }, true)).toBe('forward')
    expect(matchNavigationKey({ ...base, key: 'ArrowLeft', altKey: true }, false)).toBe('back')
    expect(matchNavigationKey({ ...base, key: 'ArrowRight', altKey: true }, false)).toBe('forward')
    expect(matchNavigationKey({ ...base, key: 'ArrowLeft', altKey: true }, true)).toBeNull()
    expect(matchNavigationKey({ ...base, key: '[', metaKey: true }, true)).toBe('back')
    expect(matchNavigationKey({ ...base, key: ']', metaKey: true }, true)).toBe('forward')
    expect(matchNavigationKey({ ...base, key: '[', metaKey: true }, false)).toBeNull()
    expect(matchNavigationKey({ ...base, key: '[', metaKey: true, shiftKey: true }, true)).toBeNull()
  })

  it('rejects modifiers and arrow/Enter keys in matchForwardedSingleKey', () => {
    expect(matchForwardedSingleKey({ key: 'e', shiftKey: false })).toBe('archive')
    expect(matchForwardedSingleKey({ key: 'e', shiftKey: false, ctrlKey: true })).toBeNull()
    expect(matchForwardedSingleKey({ key: 'e', shiftKey: false, metaKey: true })).toBeNull()
    expect(matchForwardedSingleKey({ key: 'e', shiftKey: false, altKey: true })).toBeNull()
    expect(matchForwardedSingleKey({ key: 'Enter', shiftKey: false })).toBeNull()
    expect(matchForwardedSingleKey({ key: 'ArrowDown', shiftKey: false })).toBeNull()
    expect(matchForwardedSingleKey({ key: '#', shiftKey: true })).toBe('delete')
    expect(matchForwardedSingleKey({ key: '?', shiftKey: true })).toBe('help')
  })

  it('blocks text fields, text nodes inside editable elements, IME composition, and open layers', () => {
    const host = mount('<input id="i" /><div contenteditable="true"><span id="ce">hello</span></div>')
    const input = host.querySelector('#i')!
    const textNode = host.querySelector('#ce')!.firstChild!
    expect(navigationInputBlocked({ target: input })).toBe(true)
    expect(navigationInputBlocked({ target: textNode })).toBe(true)
    expect(navigationInputBlocked({ isComposing: true })).toBe(true)
    expect(navigationInputBlocked({ keyCode: 229 })).toBe(true)
    expect(navigationInputBlocked({ defaultPrevented: true })).toBe(true)
    expect(navigationInputBlocked({ defaultPrevented: true }, { ignoreDefaultPrevented: true })).toBe(false)
    const menu = mount('<div role="menu"></div>')
    expect(navigationInputBlocked({ target: document.body })).toBe(true)
    menu.remove()
    expect(navigationInputBlocked({ target: document.body })).toBe(false)
  })
})
