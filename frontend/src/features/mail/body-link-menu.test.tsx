import bodyProtocolRs from '../../../../desktop/src/body_protocol.rs?raw'
import { act, render, screen, waitFor } from '@/test/render'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { testClient } from '@/features/accounts/test-fixtures'

let throwMenu = false

vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true, convertFileSrc: () => 'mailx-body://localhost/' }))
vi.mock('./body-context-menu', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./body-context-menu')>()
  return {
    ...actual,
    BodyContextMenu(props: Parameters<typeof actual.BodyContextMenu>[0]) {
      if (throwMenu) throw new Error('synthetic body context menu render failure')
      return actual.BodyContextMenu(props)
    },
  }
})

import { BodyDocument } from './body-document'
import { PlainBodySurface } from './body-context-menu'
import { BodyMenuActionsContext, type BodyMenuActions } from './body-context-menu-context'

function loadLinkMenuScript(): string {
  const match = bodyProtocolRs.match(/pub\(crate\) const LINK_MENU_SCRIPT: &str = "((?:[^"\\]|\\.)*)";/)
  if (!match) throw new Error('LINK_MENU_SCRIPT not found in desktop/src/body_protocol.rs')
  return JSON.parse(`"${match[1]}"`) as string
}

function loadAutosizeScript(): string {
  const match = bodyProtocolRs.match(/pub\(crate\) const AUTOSIZE_SCRIPT: &str = "((?:[^"\\]|\\.)*)";/)
  if (!match) throw new Error('AUTOSIZE_SCRIPT not found in desktop/src/body_protocol.rs')
  return JSON.parse(`"${match[1]}"`) as string
}

afterEach(() => {
  throwMenu = false
  vi.restoreAllMocks()
})

describe('body link menu resilience and host script behavior', () => {
  it('keeps the email body readable and reports ui failure when BodyContextMenu throws', async () => {
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => undefined)
    throwMenu = true
    const client = testClient()
    client.prepareBody.mockResolvedValue({ documentToken: 'token-1' })

    render(<BodyDocument client={client} emailId="one" />)

    const iframe = await screen.findByTitle('邮件 HTML 正文')
    expect(iframe).toHaveAttribute('src', 'mailx-body://localhost/document/one?token=token-1')
    await waitFor(() => expect(client.reportUiFailure).toHaveBeenCalledWith('readingPane'))
    errorSpy.mockRestore()
  })

  it('keeps plain-text email readable and reports ui failure when BodyContextMenu throws inside PlainBodySurface', async () => {
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => undefined)
    const client = testClient()
    const throwingActions = {} as BodyMenuActions
    Object.defineProperty(throwingActions, 'summary', {
      get() {
        throw new Error('synthetic plain body menu failure')
      },
    })

    render(
      <BodyMenuActionsContext value={throwingActions}>
        <PlainBodySurface client={client} resetKey="plain-1">
          <pre>Hello plain world</pre>
        </PlainBodySurface>
      </BodyMenuActionsContext>,
    )

    expect(screen.getByText('Hello plain world')).toBeInTheDocument()
    await waitFor(() => expect(client.reportUiFailure).toHaveBeenCalledWith('readingPane'))
    errorSpy.mockRestore()
  })

  it('intercepts contextmenu across the body, handles composite link/image/data/blocked hits, select-all, and resists DOM clobbering', () => {
    const script = loadLinkMenuScript()
    const posted: { msg: Record<string, unknown>; target: string }[] = []
    const iframe = document.createElement('iframe')
    document.body.appendChild(iframe)
    try {
      const win = iframe.contentWindow as (Window & typeof globalThis) | null
      const doc = iframe.contentDocument
      if (!win || !doc) throw new Error('iframe window/document unavailable')

      Object.defineProperty(win, 'parent', {
        configurable: true,
        value: {
          postMessage(msg: Record<string, unknown>, target: string) {
            posted.push({ msg, target })
          },
        },
      })
      win.Element.prototype.getBoundingClientRect = function (this: Element) {
        if (this.id === 'mac-action') {
          return { left: 50, top: 80, right: 150, bottom: 100, width: 100, height: 20, x: 50, y: 80, toJSON: () => ({}) }
        }
        return { left: 10, top: 20, right: 110, bottom: 40, width: 100, height: 20, x: 10, y: 20, toJSON: () => ({}) }
      }

      // Execute the host script before untrusted body markup exists, mirroring <head> placement.
      win.eval(script)

      doc.body.innerHTML = `
        <div class="mailx-page">
          <form name="parent"><input name="postMessage"></form>
          <a id="URL" name="URL">clobber</a>
          <p id="plain">Plain text</p>
          <a id="win-link" href="http://mailx-body.localhost/link/email-secret-id/2?token=secret-token-123"><span>Win Link</span></a>
          <a id="banner-link" href="mailx-body://localhost/link/email-secret-id/5?token=secret-token-123"><img id="banner" src="mailx-body://localhost/remote/email-secret-id/3?token=secret-token-123" alt="Banner"></a>
          <a id="mac-action" href="mailx-body://localhost/action/email-secret-id/0?token=secret-token-123">Tomorrow 3pm</a>
          <a id="external" href="https://evil.example/link/email-secret-id/0?token=secret">External</a>
          <img id="inline-data" src="data:image/png;base64,iVBORw0KGgo=" data-inline-image="1" alt="Inline">
          <span id="blocked-card" class="mailx-blocked-image" data-blocked-remote="4"><span id="blocked-label" class="mailx-blocked-image__label">Promo</span></span>
        </div>
      `

      // 1. Plain text right-click IS prevented and posts unified mailx:body-context-menu with null object hits.
      const plainEv = new win.MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 5, clientY: 5 })
      doc.getElementById('plain')!.dispatchEvent(plainEv)
      expect(plainEv.defaultPrevented).toBe(true)
      expect(posted[0]).toEqual({
        msg: { type: 'mailx:body-context-menu', x: 5, y: 5, selection: '', link: null, image: null, blockedRemoteIndex: null },
        target: '*',
      })

      // 2. Right-clicking a nested text node inside a Windows /link/ anchor prevents native menu
      //    and posts only kind/index/coords/selection — never token or emailId.
      const spanText = doc.querySelector('#win-link span')!.firstChild!
      const winEv = new win.MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 35, clientY: 28 })
      spanText.dispatchEvent(winEv)
      expect(winEv.defaultPrevented).toBe(true)
      expect(posted[1]).toEqual({
        msg: { type: 'mailx:body-context-menu', x: 35, y: 28, selection: '', link: { kind: 'link', index: 2 }, image: null, blockedRemoteIndex: null },
        target: '*',
      })

      // 3. Right-clicking an <img> inside <a> reports BOTH link and image while preserving cursor coordinates.
      const bannerEv = new win.MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 200, clientY: 260 })
      doc.getElementById('banner')!.dispatchEvent(bannerEv)
      expect(bannerEv.defaultPrevented).toBe(true)
      expect(posted[2]).toEqual({
        msg: {
          type: 'mailx:body-context-menu',
          x: 200,
          y: 260,
          selection: '',
          link: { kind: 'link', index: 5 },
          image: { kind: 'remote', index: 3, alt: 'Banner', loaded: false, gallery: null, activeIndex: 0 },
          blockedRemoteIndex: null,
        },
        target: '*',
      })

      // 4. Keyboard Shift+F10 (0, 0) on /action/ anchor falls back to the anchor's bounding rect.
      const kbEv = new win.MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 0, clientY: 0 })
      doc.getElementById('mac-action')!.dispatchEvent(kbEv)
      expect(kbEv.defaultPrevented).toBe(true)
      expect(posted[3]).toEqual({
        msg: { type: 'mailx:body-context-menu', x: 66, y: 90, selection: '', link: { kind: 'action', index: 0 }, image: null, blockedRemoteIndex: null },
        target: '*',
      })

      // 5. Non-mailx-body link is prevented and reports link: null.
      const extEv = new win.MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 12, clientY: 12 })
      doc.getElementById('external')!.dispatchEvent(extEv)
      expect(extEv.defaultPrevented).toBe(true)
      expect(posted[4]).toEqual({
        msg: { type: 'mailx:body-context-menu', x: 12, y: 12, selection: '', link: null, image: null, blockedRemoteIndex: null },
        target: '*',
      })

      // 6. Inline data:image/* with data-inline-image reports { kind: 'data', index } without leaking the data URI.
      const dataEv = new win.MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 44, clientY: 55 })
      doc.getElementById('inline-data')!.dispatchEvent(dataEv)
      expect(dataEv.defaultPrevented).toBe(true)
      expect(posted[5]).toEqual({
        msg: {
          type: 'mailx:body-context-menu',
          x: 44,
          y: 55,
          selection: '',
          link: null,
          image: { kind: 'data', index: 1, alt: 'Inline', loaded: false, gallery: null, activeIndex: 0 },
          blockedRemoteIndex: null,
        },
        target: '*',
      })

      // 7. Blocked remote image placeholder reports blockedRemoteIndex.
      const blockedEv = new win.MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 88, clientY: 99 })
      doc.getElementById('blocked-label')!.dispatchEvent(blockedEv)
      expect(blockedEv.defaultPrevented).toBe(true)
      expect(posted[6]).toEqual({
        msg: {
          type: 'mailx:body-context-menu',
          x: 88,
          y: 99,
          selection: '',
          link: null,
          image: null,
          blockedRemoteIndex: 4,
        },
        target: '*',
      })

      // 8. mailx:body-select-all selects the contents of .mailx-page when posted by parentWin.
      win.dispatchEvent(new win.MessageEvent('message', { source: win.parent as unknown as Window, data: { type: 'mailx:body-select-all' } }))
      const selected = win.getSelection?.()?.toString() ?? ''
      expect(selected).toContain('Plain text')
      expect(selected).toContain('Win Link')

      // 9. Right-click pointerdown does not dismiss; left-click pointerdown, Escape, and scroll dismiss.
      doc.dispatchEvent(new win.MouseEvent('pointerdown', { button: 2 }))
      expect(posted).toHaveLength(7)
      doc.dispatchEvent(new win.MouseEvent('pointerdown', { button: 0 }))
      doc.dispatchEvent(new win.KeyboardEvent('keydown', { key: 'Escape' }))
      win.dispatchEvent(new win.Event('scroll'))
      expect(posted.slice(7)).toEqual([
        { msg: { type: 'mailx:body-dismiss-menu' }, target: '*' },
        { msg: { type: 'mailx:body-dismiss-menu' }, target: '*' },
        { msg: { type: 'mailx:body-dismiss-menu' }, target: '*' },
      ])

      // 10. No posted message ever leaks documentToken, emailId, or raw data:image URIs.
      const serialized = JSON.stringify(posted)
      expect(serialized).not.toContain('secret-token-123')
      expect(serialized).not.toContain('email-secret-id')
      expect(serialized).not.toContain('data:image/png')
    } finally {
      iframe.remove()
    }
  })

  it('keeps BodyLinkMenu working normally when no render error occurs', async () => {
    const client = testClient()
    client.prepareBody.mockResolvedValue({ documentToken: 'token-ok' })
    render(<BodyDocument client={client} emailId="one" />)
    const iframe = await screen.findByTitle('邮件 HTML 正文') as HTMLIFrameElement
    act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null',
        source: iframe.contentWindow,
        data: { type: 'mailx:body-link-menu', kind: 'link', index: 0, x: 10, y: 10, selection: '' },
      }))
    })
    expect(await screen.findByRole('menuitem', { name: '复制链接' })).toBeInTheDocument()
  })

  it('intercepts clicks on standalone >=64x64 mailx-body images without leaking tokens, ignoring linked or tiny images', () => {
    const script = loadLinkMenuScript()
    const posted: { msg: Record<string, unknown>; target: string }[] = []
    const iframe = document.createElement('iframe')
    document.body.appendChild(iframe)
    try {
      const win = iframe.contentWindow as (Window & typeof globalThis) | null
      const doc = iframe.contentDocument
      if (!win || !doc) throw new Error('iframe window/document unavailable')

      Object.defineProperty(win, 'parent', {
        configurable: true,
        value: {
          postMessage(msg: Record<string, unknown>, target: string) {
            posted.push({ msg, target })
          },
        },
      })
      win.Element.prototype.getBoundingClientRect = function (this: Element) {
        if (this.id === 'pixel') {
          return { left: 0, top: 0, right: 1, bottom: 1, width: 1, height: 1, x: 0, y: 0, toJSON: () => ({}) }
        }
        return { left: 0, top: 0, right: 160, bottom: 100, width: 160, height: 100, x: 0, y: 0, toJSON: () => ({}) }
      }

      Object.defineProperty(win.HTMLImageElement.prototype, 'complete', {
        configurable: true,
        get(this: HTMLImageElement) {
          return this.hasAttribute('data-w')
        },
      })
      Object.defineProperty(win.HTMLImageElement.prototype, 'naturalWidth', {
        configurable: true,
        get(this: HTMLImageElement) {
          return Number(this.getAttribute('data-w') ?? 0)
        },
      })
      Object.defineProperty(win.HTMLImageElement.prototype, 'naturalHeight', {
        configurable: true,
        get(this: HTMLImageElement) {
          return Number(this.getAttribute('data-h') ?? 0)
        },
      })

      win.eval(script)

      doc.body.innerHTML = `
        <img id="hero" data-w="320" data-h="200" src="mailx-body://localhost/part/secret-mail/cid-hero?token=secret-tok" alt="Hero">
        <a id="linked" href="mailx-body://localhost/link/secret-mail/0?token=secret-tok">
          <img id="linked-img" data-w="320" data-h="200" src="mailx-body://localhost/remote/secret-mail/0?token=secret-tok" alt="Linked">
        </a>
        <img id="pixel" data-w="1" data-h="1" src="mailx-body://localhost/remote/secret-mail/1?token=secret-tok" alt="Tracker">
        <img id="remote-ok" data-w="400" data-h="300" src="http://mailx-body.localhost/remote/secret-mail/2?token=secret-tok" alt="Photo">
        <img id="data-ok" data-w="240" data-h="180" data-inline-image="0" src="data:image/png;base64,AAAA" alt="Chart">
      `

      // 1. Standalone >= 64x64 image posts mailx:body-image-open with full gallery, zero token/emailId.
      const heroClick = new win.MouseEvent('click', { bubbles: true, cancelable: true, button: 0 })
      doc.getElementById('hero')!.dispatchEvent(heroClick)
      expect(heroClick.defaultPrevented).toBe(true)
      expect(posted).toEqual([{
        msg: {
          type: 'mailx:body-image-open',
          activeIndex: 0,
          items: [
            { kind: 'part', cid: 'cid-hero', alt: 'Hero' },
            { kind: 'remote', index: 2, alt: 'Photo' },
            { kind: 'data', index: 0, alt: 'Chart' },
          ],
        },
        target: '*',
      }])

      // 2. Image wrapped in <a href> posts mailx:body-link-click so the link click wins over the lightbox.
      const linkedClick = new win.MouseEvent('click', { bubbles: true, cancelable: true, button: 0 })
      doc.getElementById('linked-img')!.dispatchEvent(linkedClick)
      expect(linkedClick.defaultPrevented).toBe(true)
      expect(posted).toHaveLength(2)
      expect(posted[1]).toEqual({
        msg: { type: 'mailx:body-link-click', kind: 'link', index: 0 },
        target: '*',
      })

      // 3. 1x1 tracking pixel is ignored.
      const pixelClick = new win.MouseEvent('click', { bubbles: true, cancelable: true, button: 0 })
      doc.getElementById('pixel')!.dispatchEvent(pixelClick)
      expect(pixelClick.defaultPrevented).toBe(false)
      expect(posted).toHaveLength(2)

      // 4. Serialized messages never leak documentToken or emailId.
      const serialized = JSON.stringify(posted)
      expect(serialized).not.toContain('secret-tok')
      expect(serialized).not.toContain('secret-mail')
    } finally {
      iframe.remove()
    }
  })

  it('asks for the original of an oversized embedded image by click, Enter, Space and context menu', () => {
    const script = loadLinkMenuScript()
    const posted: Record<string, unknown>[] = []
    const iframe = document.createElement('iframe')
    document.body.appendChild(iframe)
    try {
      const win = iframe.contentWindow as (Window & typeof globalThis) | null
      const doc = iframe.contentDocument
      if (!win || !doc) throw new Error('iframe window/document unavailable')
      Object.defineProperty(win, 'parent', {
        configurable: true,
        value: { postMessage: (msg: Record<string, unknown>) => { posted.push(msg) } },
      })
      win.eval(script)
      doc.body.innerHTML = `
        <span id="by-cid" class="mailx-blocked-image mailx-oversized-image" data-oversized-cid="photo@example.invalid" role="button" tabindex="0"><span class="mailx-blocked-image__alt">Reason <span id="save" class="mailx-oversized-image__save">Save</span></span></span>
        <span id="by-index" class="mailx-blocked-image mailx-oversized-image" data-oversized-part="4" role="button" tabindex="0">Reason</span>
        <a id="link" href="mailx-body://localhost/link/mail/0?token=secret"><span id="linked" class="mailx-blocked-image mailx-oversized-image" data-oversized-cid="linked@example.invalid" role="img">Reason</span></a>
        <span id="fake" class="mailx-blocked-image mailx-oversized-image" role="button">Forged by the sender</span>
      `
      const press = (id: string, key: string, init: KeyboardEventInit = {}) => {
        const event = new win.KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...init })
        doc.getElementById(id)!.dispatchEvent(event)
        return event.defaultPrevented
      }
      const click = (id: string, init: MouseEventInit = {}) => {
        const event = new win.MouseEvent('click', { bubbles: true, cancelable: true, ...init })
        // The anchor's own navigation is not under test.
        doc.getElementById(id)!.addEventListener('click', (ev) => { if (!ev.defaultPrevented) { posted.push({ untouched: id }); ev.preventDefault() } }, { once: true })
        doc.getElementById(id)!.dispatchEvent(event)
      }
      const cid = { type: 'mailx:body-image-save', source: { kind: 'part', cid: 'photo@example.invalid' } }
      const index = { type: 'mailx:body-image-save', source: { kind: 'partIndex', index: 4 } }

      click('save')
      expect(posted.splice(0)).toEqual([cid])
      click('by-index')
      expect(posted.splice(0)).toEqual([index])
      expect(press('by-cid', 'Enter')).toBe(true)
      expect(press('by-index', ' ')).toBe(true)
      expect(posted.splice(0)).toEqual([cid, index])
      // A held key neither repeats the request nor scrolls the page.
      expect(press('by-cid', ' ', { repeat: true })).toBe(true)
      expect(posted.splice(0)).toEqual([])

      // Modified input, links and look-alikes keep their usual meaning (links open via mailx:body-link-click, not image-save).
      expect(press('by-cid', 'Enter', { ctrlKey: true })).toBe(false)
      expect(press('fake', 'Enter')).toBe(false)
      click('by-cid', { ctrlKey: true })
      click('linked')
      click('fake')
      expect(posted.splice(0)).toEqual([
        { untouched: 'by-cid' },
        { type: 'mailx:body-link-click', kind: 'link', index: 0 },
        { untouched: 'fake' },
      ])

      const menu = (id: string) => {
        doc.getElementById(id)!.dispatchEvent(new win.MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 9, clientY: 9 }))
        return posted.splice(0)[0]
      }
      expect(menu('save')).toMatchObject({
        type: 'mailx:body-context-menu',
        link: null,
        image: { kind: 'part', cid: 'photo@example.invalid', loaded: false, oversized: true },
        blockedRemoteIndex: null,
      })
      expect(menu('by-index')).toMatchObject({ image: { kind: 'partIndex', index: 4, loaded: false, oversized: true } })
      expect(menu('linked')).toMatchObject({
        link: { kind: 'link', index: 0 },
        image: { kind: 'part', cid: 'linked@example.invalid', oversized: true },
      })
      expect(menu('fake')).toMatchObject({ image: null })
      expect(JSON.stringify(posted)).not.toContain('secret')
    } finally {
      iframe.remove()
    }
  })

  it('forwards mouse Back/Forward, navigation keys, and empty-selection single-key shortcuts without hijacking selection or scrolling', () => {
    const script = loadLinkMenuScript()
    const posted: { msg: Record<string, unknown>; target: string }[] = []
    const iframe = document.createElement('iframe')
    document.body.appendChild(iframe)
    try {
      const win = iframe.contentWindow as (Window & typeof globalThis) | null
      const doc = iframe.contentDocument
      if (!win || !doc) throw new Error('iframe window/document unavailable')

      Object.defineProperty(win, 'parent', {
        configurable: true,
        value: {
          postMessage(msg: Record<string, unknown>, target: string) {
            posted.push({ msg, target })
          },
        },
      })

      const capture = vi.fn()
      win.Element.prototype.setPointerCapture = capture
      win.eval(script)
      doc.body.innerHTML = '<div class="mailx-page"><p id="para">Body content</p><input id="field" value="abc"></div>'

      const para = doc.getElementById('para')!
      const drag = (type: string, clientX: number) =>
        para.dispatchEvent(new win.MouseEvent(type, { bubbles: true, cancelable: true, button: 2, clientX, clientY: 50 }))
      const press = () => new win.PointerEvent('pointerdown', { button: 2, buttons: 2, pointerId: 9, bubbles: true })
      doc.getElementById('field')!.dispatchEvent(press())
      expect(capture).not.toHaveBeenCalled()
      para.dispatchEvent(press())
      expect(capture).toHaveBeenCalledWith(9)
      drag('mousedown', 125)
      expect(posted.pop()?.msg).toMatchObject({ type: 'mailx:body-gesture', begin: true, startX: 125, startY: 50 })
      para.dispatchEvent(new win.MouseEvent('mousemove', { bubbles: true, buttons: 2, clientX: 60, clientY: 55 }))
      expect(posted.pop()?.msg).toMatchObject({ type: 'mailx:body-gesture', startX: 125, startY: 50, x: 60, y: 55 })
      doc.dispatchEvent(new win.MouseEvent('mouseleave', { buttons: 2 }))
      para.dispatchEvent(new win.MouseEvent('mousemove', { bubbles: true, buttons: 2, clientX: -80, clientY: 50 }))
      expect(posted.pop()?.msg).toMatchObject({ type: 'mailx:body-gesture', startX: 125, x: -80 })
      para.dispatchEvent(new win.PointerEvent('pointerup', { bubbles: true, button: 2, pointerId: 9, clientX: -100, clientY: 50 }))
      expect(posted.pop()?.msg).toEqual({ type: 'mailx:body-gesture', end: true, release: true, x: -100, y: 50 })
      drag('mouseup', -100)
      expect(posted).toHaveLength(0)
      doc.dispatchEvent(new win.MouseEvent('mouseleave'))
      drag('contextmenu', -100)
      expect(posted.pop()?.msg).toMatchObject({ type: 'mailx:body-context-menu', fromGesture: true })
      drag('contextmenu', 35)
      expect(posted.pop()?.msg).not.toHaveProperty('fromGesture')

      // A swipe starting at the very edge can leave before the first move.
      drag('mousedown', 2)
      expect(posted.pop()?.msg).toMatchObject({ type: 'mailx:body-gesture', begin: true, startX: 2 })
      doc.dispatchEvent(new win.MouseEvent('mouseleave', { buttons: 2 }))
      expect(posted).toHaveLength(0)
      doc.dispatchEvent(new win.KeyboardEvent('keydown', { key: 'Escape' }))
      expect(posted.pop()?.msg).toEqual({ type: 'mailx:body-gesture', end: true })
      expect(posted.pop()?.msg).toMatchObject({ type: 'mailx:body-key', key: 'Escape' })

      // 1. Side buttons 3 & 4 do not dismiss on pointerdown, prevent default on mousedown/auxclick/mouseup, and post navigate on mouseup.
      doc.dispatchEvent(new win.MouseEvent('pointerdown', { bubbles: true, cancelable: true, button: 3 }))
      doc.dispatchEvent(new win.MouseEvent('pointerdown', { bubbles: true, cancelable: true, button: 4 }))
      expect(posted).toHaveLength(0)

      const backDown = new win.MouseEvent('mousedown', { bubbles: true, cancelable: true, button: 3 })
      const backAux = new win.MouseEvent('auxclick', { bubbles: true, cancelable: true, button: 3 })
      const backUp = new win.MouseEvent('mouseup', { bubbles: true, cancelable: true, button: 3 })
      const fwdDown = new win.MouseEvent('mousedown', { bubbles: true, cancelable: true, button: 4 })
      const fwdUp = new win.MouseEvent('mouseup', { bubbles: true, cancelable: true, button: 4 })
      doc.dispatchEvent(backDown)
      doc.dispatchEvent(backAux)
      doc.dispatchEvent(backUp)
      doc.dispatchEvent(fwdDown)
      doc.dispatchEvent(fwdUp)
      expect(backDown.defaultPrevented).toBe(true)
      expect(backAux.defaultPrevented).toBe(true)
      expect(backUp.defaultPrevented).toBe(true)
      expect(fwdDown.defaultPrevented).toBe(true)
      expect(fwdUp.defaultPrevented).toBe(true)
      expect(posted).toEqual([
        { msg: { type: 'mailx:body-navigate', direction: 'back' }, target: '*' },
        { msg: { type: 'mailx:body-navigate', direction: 'forward' }, target: '*' },
      ])

      // 2. BrowserBack / BrowserForward, Alt+ArrowLeft/Right, and Meta+[/] forward cleanly without premature menu dismissal or auto-repeat.
      posted.length = 0
      const browserBack = new win.KeyboardEvent('keydown', { bubbles: true, cancelable: true, key: 'BrowserBack' })
      const browserBackRepeat = new win.KeyboardEvent('keydown', { bubbles: true, cancelable: true, key: 'BrowserBack', repeat: true })
      const altLeft = new win.KeyboardEvent('keydown', { bubbles: true, cancelable: true, key: 'ArrowLeft', altKey: true })
      const metaBracket = new win.KeyboardEvent('keydown', { bubbles: true, cancelable: true, key: ']', metaKey: true })
      doc.dispatchEvent(browserBack)
      doc.dispatchEvent(browserBackRepeat)
      doc.dispatchEvent(altLeft)
      doc.dispatchEvent(metaBracket)
      expect(browserBack.defaultPrevented).toBe(true)
      expect(browserBackRepeat.defaultPrevented).toBe(true)
      expect(altLeft.defaultPrevented).toBe(true)
      expect(metaBracket.defaultPrevented).toBe(true)
      expect(posted).toEqual([
        { msg: { type: 'mailx:body-navigate', direction: 'back' }, target: '*' },
        { msg: { type: 'mailx:body-key', key: 'ArrowLeft', shiftKey: false, altKey: true, metaKey: false, ctrlKey: false }, target: '*' },
        { msg: { type: 'mailx:body-key', key: ']', shiftKey: false, altKey: false, metaKey: true, ctrlKey: false }, target: '*' },
      ])

      // 3. Empty selection: Escape & whitelisted single-key shortcuts forward, while ArrowDown / Enter / Cmd+C stay native.
      posted.length = 0
      const esc = new win.KeyboardEvent('keydown', { bubbles: true, cancelable: true, key: 'Escape' })
      const escRepeat = new win.KeyboardEvent('keydown', { bubbles: true, cancelable: true, key: 'Escape', repeat: true })
      const archive = new win.KeyboardEvent('keydown', { bubbles: true, cancelable: true, key: 'e' })
      const archiveRepeat = new win.KeyboardEvent('keydown', { bubbles: true, cancelable: true, key: 'e', repeat: true })
      const nextRepeat = new win.KeyboardEvent('keydown', { bubbles: true, cancelable: true, key: 'j', repeat: true })
      const arrowDown = new win.KeyboardEvent('keydown', { bubbles: true, cancelable: true, key: 'ArrowDown' })
      const enter = new win.KeyboardEvent('keydown', { bubbles: true, cancelable: true, key: 'Enter' })
      const copy = new win.KeyboardEvent('keydown', { bubbles: true, cancelable: true, key: 'c', ctrlKey: true })
      doc.dispatchEvent(esc)
      doc.dispatchEvent(escRepeat)
      doc.dispatchEvent(archive)
      doc.dispatchEvent(archiveRepeat)
      doc.dispatchEvent(nextRepeat)
      doc.dispatchEvent(arrowDown)
      doc.dispatchEvent(enter)
      doc.dispatchEvent(copy)
      expect(archive.defaultPrevented).toBe(true)
      expect(arrowDown.defaultPrevented).toBe(false)
      expect(enter.defaultPrevented).toBe(false)
      expect(copy.defaultPrevented).toBe(false)
      expect(posted).toEqual([
        { msg: { type: 'mailx:body-key', key: 'Escape', shiftKey: false, altKey: false, metaKey: false, ctrlKey: false }, target: '*' },
        { msg: { type: 'mailx:body-key', key: 'e', shiftKey: false, altKey: false, metaKey: false, ctrlKey: false }, target: '*' },
        { msg: { type: 'mailx:body-key', key: 'j', shiftKey: false, altKey: false, metaKey: false, ctrlKey: false }, target: '*' },
      ])

      // 4. Text input targets are never forwarded.
      posted.length = 0
      const inputArchive = new win.KeyboardEvent('keydown', { bubbles: true, cancelable: true, key: 'e' })
      doc.getElementById('field')!.dispatchEvent(inputArchive)
      expect(inputArchive.defaultPrevented).toBe(false)
      expect(posted).toHaveLength(0)

      // 5. Non-empty selection suppresses Escape and single-key mailx:body-key (Escape still dismisses menu).
      posted.length = 0
      const sel = win.getSelection()!
      sel.selectAllChildren(doc.getElementById('para')!)
      const selectedArchive = new win.KeyboardEvent('keydown', { bubbles: true, cancelable: true, key: 'e' })
      const selectedEsc = new win.KeyboardEvent('keydown', { bubbles: true, cancelable: true, key: 'Escape' })
      doc.dispatchEvent(selectedArchive)
      doc.dispatchEvent(selectedEsc)
      expect(selectedArchive.defaultPrevented).toBe(false)
      expect(posted).toEqual([{ msg: { type: 'mailx:body-dismiss-menu' }, target: '*' }])
    } finally {
      iframe.remove()
    }
  })

  it('hydrates unloaded mailx-body images via closure-private WeakMap while preserving lightbox and context menu descriptors', () => {
    const script = loadLinkMenuScript()
    const posted: { msg: Record<string, unknown>; target: string }[] = []
    const iframe = document.createElement('iframe')
    document.body.appendChild(iframe)
    try {
      const win = iframe.contentWindow as (Window & typeof globalThis) | null
      const doc = iframe.contentDocument
      if (!win || !doc) throw new Error('iframe window/document unavailable')

      Object.defineProperty(win, 'parent', {
        configurable: true,
        value: {
          postMessage(msg: Record<string, unknown>, target: string) {
            posted.push({ msg, target })
          },
        },
      })
      win.Element.prototype.getBoundingClientRect = function (this: Element) {
        return { left: 0, top: 0, right: 200, bottom: 140, width: 200, height: 140, x: 0, y: 0, toJSON: () => ({}) }
      }
      Object.defineProperty(win.HTMLImageElement.prototype, 'complete', {
        configurable: true,
        get(this: HTMLImageElement) {
          return (this.getAttribute('src') ?? '').startsWith('data:image/') || this.hasAttribute('data-loaded')
        },
      })
      Object.defineProperty(win.HTMLImageElement.prototype, 'naturalWidth', {
        configurable: true,
        get(this: HTMLImageElement) {
          return this.complete ? 240 : 0
        },
      })
      Object.defineProperty(win.HTMLImageElement.prototype, 'naturalHeight', {
        configurable: true,
        get(this: HTMLImageElement) {
          return this.complete ? 160 : 0
        },
      })

      win.eval(script)

      doc.body.innerHTML = `
        <img id="cid-img" src="http://mailx-body.localhost/part/secret-mail/logo%40cid?token=secret-tok" alt="Logo">
        <img id="partidx-img" src="http://mailx-body.localhost/partindex/secret-mail/4?token=secret-tok" alt="Diagram">
        <img id="remote-img" src="http://mailx-body.localhost/remote/secret-mail/2?token=secret-tok" alt="Banner">
        <img id="loaded-img" data-loaded="1" src="http://mailx-body.localhost/remote/secret-mail/9?token=secret-tok" alt="AlreadyLoaded">
        <img id="data-img" data-inline-image="0" src="data:image/png;base64,AAAA" alt="InlineData">
      `

      // 1. mailx:body-collect-images collects only unloaded part/partIndex/remote slots without writing data-* attributes.
      win.dispatchEvent(new win.MessageEvent('message', {
        source: win.parent as unknown as Window,
        data: { type: 'mailx:body-collect-images' },
      }))
      expect(posted).toEqual([{
        msg: {
          type: 'mailx:body-hydrate-slots',
          slots: [
            { slotId: 0, source: { kind: 'part', cid: 'logo@cid' } },
            { slotId: 1, source: { kind: 'partIndex', index: 4 } },
            { slotId: 2, source: { kind: 'remote', index: 2 } },
          ],
        },
        target: '*',
      }])
      const cidImg = doc.getElementById('cid-img') as HTMLImageElement
      const remoteImg = doc.getElementById('remote-img') as HTMLImageElement
      expect([...cidImg.attributes].map((a) => a.name).filter((n) => n.startsWith('data-'))).toEqual([])

      // 2. Non-passive-raster URLs (including SVG) and invalid slotIds are ignored; valid raster data URLs update src.
      win.dispatchEvent(new win.MessageEvent('message', {
        source: win.parent as unknown as Window,
        data: { type: 'mailx:body-hydrate-image', slotId: 0, dataUrl: 'javascript:alert(1)' },
      }))
      win.dispatchEvent(new win.MessageEvent('message', {
        source: win.parent as unknown as Window,
        data: { type: 'mailx:body-hydrate-image', slotId: 0, dataUrl: 'data:image/svg+xml;base64,PHN2Zy8+' },
      }))
      expect(cidImg.getAttribute('src')).toContain('http://mailx-body.localhost/part/')

      win.dispatchEvent(new win.MessageEvent('message', {
        source: win.parent as unknown as Window,
        data: { type: 'mailx:body-hydrate-image', slotId: 0, dataUrl: 'data:image/png;base64,iVBORw0KGgo=' },
      }))
      win.dispatchEvent(new win.MessageEvent('message', {
        source: win.parent as unknown as Window,
        data: { type: 'mailx:body-hydrate-image', slotId: 2, dataUrl: 'data:image/jpeg;base64,/9j/4AAQ' },
      }))
      expect(cidImg.getAttribute('src')).toBe('data:image/png;base64,iVBORw0KGgo=')
      expect(remoteImg.getAttribute('src')).toBe('data:image/jpeg;base64,/9j/4AAQ')

      // 3. After src becomes data:image/..., context menu and lightbox click still report the original part/remote descriptors via WeakMap.
      posted.length = 0
      const ctxEv = new win.MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 30, clientY: 40 })
      remoteImg.dispatchEvent(ctxEv)
      expect(posted[0]).toEqual({
        msg: {
          type: 'mailx:body-context-menu',
          x: 30,
          y: 40,
          selection: '',
          link: null,
          image: {
            kind: 'remote',
            index: 2,
            alt: 'Banner',
            loaded: true,
            gallery: [
              { kind: 'part', cid: 'logo@cid', alt: 'Logo' },
              { kind: 'remote', index: 2, alt: 'Banner' },
              { kind: 'remote', index: 9, alt: 'AlreadyLoaded' },
              { kind: 'data', index: 0, alt: 'InlineData' },
            ],
            activeIndex: 1,
          },
          blockedRemoteIndex: null,
        },
        target: '*',
      })

      posted.length = 0
      const clickEv = new win.MouseEvent('click', { bubbles: true, cancelable: true, button: 0 })
      cidImg.dispatchEvent(clickEv)
      expect(clickEv.defaultPrevented).toBe(true)
      expect(posted).toEqual([{
        msg: {
          type: 'mailx:body-image-open',
          activeIndex: 0,
          items: [
            { kind: 'part', cid: 'logo@cid', alt: 'Logo' },
            { kind: 'remote', index: 2, alt: 'Banner' },
            { kind: 'remote', index: 9, alt: 'AlreadyLoaded' },
            { kind: 'data', index: 0, alt: 'InlineData' },
          ],
        },
        target: '*',
      }])

      // 4. Error on an unregistered bound <img> posts mailx:body-subresource-error once without leaking tokens.
      posted.length = 0
      const lateImg = doc.createElement('img')
      lateImg.setAttribute('src', 'http://mailx-body.localhost/part/secret-mail/late?token=secret-tok')
      doc.body.appendChild(lateImg)
      lateImg.dispatchEvent(new win.Event('error'))
      lateImg.dispatchEvent(new win.Event('error'))
      expect(posted).toEqual([{
        msg: {
          type: 'mailx:body-subresource-error',
          slotId: 3,
          source: { kind: 'part', cid: 'late' },
        },
        target: '*',
      }])

      const serialized = JSON.stringify(posted)
      expect(serialized).not.toContain('secret-tok')
      expect(serialized).not.toContain('secret-mail')
    } finally {
      iframe.remove()
    }
  })

  it('intercepts primary, Cmd/Ctrl, and middle clicks on bound /link/ and /action/ anchors without leaking tokens', () => {
    const script = loadLinkMenuScript()
    const posted: { msg: Record<string, unknown>; target: string }[] = []
    const iframe = document.createElement('iframe')
    document.body.appendChild(iframe)
    try {
      const win = iframe.contentWindow as (Window & typeof globalThis) | null
      const doc = iframe.contentDocument
      if (!win || !doc) throw new Error('iframe window/document unavailable')

      Object.defineProperty(win, 'parent', {
        configurable: true,
        value: {
          postMessage(msg: Record<string, unknown>, target: string) {
            posted.push({ msg, target })
          },
        },
      })

      win.eval(script)
      doc.body.innerHTML = `
        <div class="mailx-page">
          <a id="cta-btn" href="http://mailx-body.localhost/link/secret-mail/7?token=secret-tok" style="display:inline-block;padding:10px 20px">
            <span id="cta-label">Verify account</span>
          </a>
          <a id="action-link" href="mailx-body://localhost/action/secret-mail/2?token=secret-tok">Tomorrow 10:00</a>
          <a id="external-link" href="https://evil.example/link/secret-mail/0?token=secret-tok">External</a>
        </div>
      `

      // 1. Primary click on nested text node inside a CTA button anchor prevents native navigation and posts mailx:body-link-click.
      const labelText = doc.getElementById('cta-label')!.firstChild!
      const primaryEv = new win.MouseEvent('click', { bubbles: true, cancelable: true, button: 0 })
      labelText.dispatchEvent(primaryEv)
      expect(primaryEv.defaultPrevented).toBe(true)

      // 2. Cmd+Click and Ctrl+Click on bound link also post mailx:body-link-click instead of getting swallowed by sandbox.
      const cmdEv = new win.MouseEvent('click', { bubbles: true, cancelable: true, button: 0, metaKey: true })
      const ctrlEv = new win.MouseEvent('click', { bubbles: true, cancelable: true, button: 0, ctrlKey: true })
      doc.getElementById('cta-btn')!.dispatchEvent(cmdEv)
      doc.getElementById('cta-btn')!.dispatchEvent(ctrlEv)
      expect(cmdEv.defaultPrevented).toBe(true)
      expect(ctrlEv.defaultPrevented).toBe(true)

      // 3. Middle-click (auxclick button 1) on /link/ posts mailx:body-link-click, while /action/ is ignored on middle-click.
      const midLinkEv = new win.MouseEvent('auxclick', { bubbles: true, cancelable: true, button: 1 })
      const midActionEv = new win.MouseEvent('auxclick', { bubbles: true, cancelable: true, button: 1 })
      doc.getElementById('cta-label')!.dispatchEvent(midLinkEv)
      doc.getElementById('action-link')!.dispatchEvent(midActionEv)
      expect(midLinkEv.defaultPrevented).toBe(true)
      expect(midActionEv.defaultPrevented).toBe(false)

      // 4. Primary click on /action/ posts { kind: 'action', index: 2 }.
      const actionEv = new win.MouseEvent('click', { bubbles: true, cancelable: true, button: 0 })
      doc.getElementById('action-link')!.dispatchEvent(actionEv)
      expect(actionEv.defaultPrevented).toBe(true)

      // 5. Shift+Click, Alt+Click, and non-mailx-body links are not intercepted.
      const shiftEv = new win.MouseEvent('click', { bubbles: true, cancelable: true, button: 0, shiftKey: true })
      const altEv = new win.MouseEvent('click', { bubbles: true, cancelable: true, button: 0, altKey: true })
      const extEv = new win.MouseEvent('click', { bubbles: true, cancelable: true, button: 0 })
      doc.getElementById('cta-btn')!.dispatchEvent(shiftEv)
      doc.getElementById('cta-btn')!.dispatchEvent(altEv)
      doc.getElementById('external-link')!.dispatchEvent(extEv)
      expect(shiftEv.defaultPrevented).toBe(false)
      expect(altEv.defaultPrevented).toBe(false)
      expect(extEv.defaultPrevented).toBe(false)

      expect(posted).toEqual([
        { msg: { type: 'mailx:body-link-click', kind: 'link', index: 7 }, target: '*' },
        { msg: { type: 'mailx:body-link-click', kind: 'link', index: 7 }, target: '*' },
        { msg: { type: 'mailx:body-link-click', kind: 'link', index: 7 }, target: '*' },
        { msg: { type: 'mailx:body-link-click', kind: 'link', index: 7 }, target: '*' },
        { msg: { type: 'mailx:body-link-click', kind: 'action', index: 2 }, target: '*' },
      ])
      const serialized = JSON.stringify(posted)
      expect(serialized).not.toContain('secret-tok')
      expect(serialized).not.toContain('secret-mail')
    } finally {
      iframe.remove()
    }
  })

  it('defers mailx:body-focus across primary pointerdown so card activation does not shift link targets mid-click', () => {
    vi.useFakeTimers()
    const script = loadAutosizeScript()
    const posted: Record<string, unknown>[] = []
    const iframe = document.createElement('iframe')
    document.body.appendChild(iframe)
    try {
      const win = iframe.contentWindow as (Window & typeof globalThis) | null
      const doc = iframe.contentDocument
      if (!win || !doc) throw new Error('iframe window/document unavailable')

      Object.defineProperty(win, 'parent', {
        configurable: true,
        value: {
          postMessage(msg: Record<string, unknown>) {
            posted.push(msg)
          },
        },
      })

      doc.body.innerHTML = '<div class="mailx-page"><a id="btn" href="#">Button</a></div>'
      win.eval(script)
      const focusMessages = () => posted.filter((msg) => msg.type === 'mailx:body-focus')
      expect(focusMessages()).toHaveLength(0)

      // Primary pointerdown + synchronous window.focus during mousedown must NOT post focus before click completes.
      doc.getElementById('btn')!.dispatchEvent(new win.MouseEvent('pointerdown', { bubbles: true, button: 0 }))
      win.dispatchEvent(new win.Event('focus'))
      expect(focusMessages()).toHaveLength(0)

      // pointerup schedules focus after the synchronous mouseup/click turn.
      win.dispatchEvent(new win.MouseEvent('pointerup', { bubbles: true, button: 0 }))
      expect(focusMessages()).toHaveLength(0)
      vi.advanceTimersByTime(0)
      expect(focusMessages()).toHaveLength(1)

      // Middle-click pointerdown also defers focus until pointerup so auxclick targets do not shift.
      doc.getElementById('btn')!.dispatchEvent(new win.MouseEvent('pointerdown', { bubbles: true, button: 1 }))
      win.dispatchEvent(new win.Event('focus'))
      expect(focusMessages()).toHaveLength(1)
      win.dispatchEvent(new win.MouseEvent('pointerup', { bubbles: true, button: 1 }))
      vi.advanceTimersByTime(0)
      expect(focusMessages()).toHaveLength(2)

      // pointercancel and window.blur clear pDown without posting mailx:body-focus (avoiding focus theft on drag/scroll).
      doc.getElementById('btn')!.dispatchEvent(new win.MouseEvent('pointerdown', { bubbles: true, button: 0 }))
      doc.dispatchEvent(new win.Event('pointercancel'))
      vi.advanceTimersByTime(0)
      expect(focusMessages()).toHaveLength(2)

      doc.getElementById('btn')!.dispatchEvent(new win.MouseEvent('pointerdown', { bubbles: true, button: 0 }))
      win.dispatchEvent(new win.Event('blur'))
      vi.advanceTimersByTime(0)
      expect(focusMessages()).toHaveLength(2)

      // Side navigation buttons do not steal focus; keyboard focus and right-click pointerdown still post immediately.
      doc.getElementById('btn')!.dispatchEvent(new win.MouseEvent('pointerdown', { bubbles: true, button: 3 }))
      expect(focusMessages()).toHaveLength(2)
      win.dispatchEvent(new win.Event('focus'))
      expect(focusMessages()).toHaveLength(3)
      doc.getElementById('btn')!.dispatchEvent(new win.MouseEvent('pointerdown', { bubbles: true, button: 2 }))
      expect(focusMessages()).toHaveLength(4)
    } finally {
      vi.useRealTimers()
      iframe.remove()
    }
  })

  it('reports one settled height per frame width when percentage-width content keeps widening on rescale', () => {
    const script = loadAutosizeScript()
    const heights: number[] = []
    const iframe = document.createElement('iframe')
    document.body.appendChild(iframe)
    try {
      const win = iframe.contentWindow as (Window & typeof globalThis) | null
      const doc = iframe.contentDocument
      if (!win || !doc) throw new Error('iframe window/document unavailable')

      // `width:100%` plus 20px side padding always overflows its container by 40px.
      // The reading pane shows a 15px scrollbar once the reported height exceeds it.
      const paneHeight = 552
      const wide = 298
      const narrow = 283
      let frameWidth = wide
      const rootWidth = () => parseFloat(doc.querySelector<HTMLElement>('.mailx-page')?.style.width || '') || frameWidth
      const rootHeight = () => 118 + Math.round((435 * wide) / rootWidth())

      Object.defineProperty(win, 'parent', {
        configurable: true,
        value: {
          postMessage(msg: Record<string, unknown>) {
            if (msg.type === 'mailx:body-height') heights.push(msg.height as number)
          },
        },
      })
      const define = (name: string, get: (this: Element) => number) => {
        Object.defineProperty(win.Element.prototype, name, { configurable: true, get })
      }
      define('clientWidth', function () { return this === doc.documentElement ? frameWidth : rootWidth() })
      define('scrollWidth', () => rootWidth() + 40)
      define('scrollHeight', function () { return this === doc.documentElement ? 0 : rootHeight() })
      define('clientHeight', () => 0)
      win.Element.prototype.getBoundingClientRect = function () {
        const height = rootHeight() * (frameWidth / rootWidth())
        return { left: 0, top: 0, right: frameWidth, bottom: height, width: frameWidth, height, x: 0, y: 0, toJSON: () => ({}) }
      }
      const frames: FrameRequestCallback[] = []
      win.requestAnimationFrame = (callback) => frames.push(callback)
      let notifyResize = () => undefined as void
      win.ResizeObserver = class {
        constructor(callback: ResizeObserverCallback) { notifyResize = () => callback([], this as unknown as ResizeObserver) }
        observe() {}
        unobserve() {}
        disconnect() {}
      } as unknown as typeof ResizeObserver

      doc.body.style.margin = '0'
      doc.body.innerHTML = '<div class="mailx-page"><div style="width:100%;padding:0 20px">Body</div></div>'
      win.eval(script)

      const reportedAt = new Map<number, Set<number>>()
      const collect = () => {
        const reports = heights.splice(0)
        if (reports.length === 0) return false
        const seen = reportedAt.get(frameWidth) ?? new Set<number>()
        reports.forEach((height) => seen.add(height))
        reportedAt.set(frameWidth, seen)
        frameWidth = reports[reports.length - 1] > paneHeight ? narrow : wide
        return true
      }
      collect()
      let lastChange = 0
      for (let frame = 1; frame <= 60; frame += 1) {
        notifyResize()
        frames.splice(0).forEach((callback) => callback(0))
        if (collect()) lastChange = frame
      }

      expect([...reportedAt].map(([width, seen]) => [width, seen.size])).toEqual([[wide, 1], [narrow, 1]])
      expect(frameWidth).toBe(narrow)
      expect(lastChange).toBeLessThan(5)
    } finally {
      iframe.remove()
    }
  })

  it('intercepts Ctrl+P and Cmd+P inside the body frame and forwards mailx:body-key to parent', () => {
    const script = loadLinkMenuScript()
    const posted: { msg: Record<string, unknown>; target: string }[] = []
    const iframe = document.createElement('iframe')
    document.body.appendChild(iframe)
    try {
      const win = iframe.contentWindow as (Window & typeof globalThis) | null
      const doc = iframe.contentDocument
      if (!win || !doc) throw new Error('iframe window/document unavailable')

      Object.defineProperty(win, 'parent', {
        configurable: true,
        value: {
          postMessage(msg: Record<string, unknown>, target: string) {
            posted.push({ msg, target })
          },
        },
      })

      doc.body.innerHTML = '<div class="mailx-page"><p id="para">Body</p></div>'
      win.eval(script)

      const ctrlP = new win.KeyboardEvent('keydown', { key: 'p', ctrlKey: true, bubbles: true, cancelable: true })
      const cmdP = new win.KeyboardEvent('keydown', { key: 'P', metaKey: true, bubbles: true, cancelable: true })
      const bothModP = new win.KeyboardEvent('keydown', { key: 'p', ctrlKey: true, metaKey: true, bubbles: true, cancelable: true })
      doc.getElementById('para')!.dispatchEvent(ctrlP)
      doc.getElementById('para')!.dispatchEvent(cmdP)
      doc.getElementById('para')!.dispatchEvent(bothModP)

      expect(ctrlP.defaultPrevented).toBe(true)
      expect(cmdP.defaultPrevented).toBe(true)
      expect(bothModP.defaultPrevented).toBe(false)
      expect(posted).toEqual([
        { msg: { type: 'mailx:body-key', key: 'p', shiftKey: false, altKey: false, metaKey: false, ctrlKey: true }, target: '*' },
        { msg: { type: 'mailx:body-key', key: 'p', shiftKey: false, altKey: false, metaKey: true, ctrlKey: false }, target: '*' },
      ])
    } finally {
      iframe.remove()
    }
  })
})
