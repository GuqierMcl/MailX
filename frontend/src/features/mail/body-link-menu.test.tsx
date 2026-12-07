import bodyScriptRs from '../../../../core/src/mail/render/body_script.rs?raw'
import { act, render, screen, waitFor } from '@/test/render'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { testClient } from '@/features/accounts/test-fixtures'

let throwMenu = false

vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true, convertFileSrc: () => 'mailx-body://localhost/' }))
vi.mock('./body-link-menu', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./body-link-menu')>()
  return {
    ...actual,
    BodyLinkMenu(props: Parameters<typeof actual.BodyLinkMenu>[0]) {
      if (throwMenu) throw new Error('synthetic link menu render failure')
      return actual.BodyLinkMenu(props)
    },
  }
})

import { BodyDocument } from './body-document'

function loadLinkMenuScript(): string {
  // The script is shared by both hosts, so it lives in core rather than the
  // desktop protocol module.
  const match = bodyScriptRs.match(/pub const LINK_MENU_SCRIPT: &str = "((?:[^"\\]|\\.)*)";/)
  if (!match) throw new Error('LINK_MENU_SCRIPT not found in core/src/mail/render/body_script.rs')
  return JSON.parse(`"${match[1]}"`) as string
}

afterEach(() => {
  throwMenu = false
  vi.restoreAllMocks()
})

describe('body link menu resilience and host script behavior', () => {
  it('keeps the email body readable and reports ui failure when BodyLinkMenu throws', async () => {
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

  it('intercepts bound mailx-body links, resists DOM clobbering, and dismisses on non-link right-clicks', () => {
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
        <form name="parent"><input name="postMessage"></form>
        <a id="URL" name="URL">clobber</a>
        <p id="plain">Plain text</p>
        <a id="win-link" href="http://mailx-body.localhost/link/email-secret-id/2?token=secret-token-123"><span>Win Link</span></a>
        <a id="banner-link" href="mailx-body://localhost/link/email-secret-id/5?token=secret-token-123"><img id="banner" alt="Banner"></a>
        <a id="mac-action" href="mailx-body://localhost/action/email-secret-id/0?token=secret-token-123">Tomorrow 3pm</a>
        <a id="external" href="https://evil.example/link/email-secret-id/0?token=secret">External</a>
      `

      // 1. Plain text right-click is NOT prevented, and dismisses any open MailX link menu.
      const plainEv = new win.MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 5, clientY: 5 })
      doc.getElementById('plain')!.dispatchEvent(plainEv)
      expect(plainEv.defaultPrevented).toBe(false)
      expect(posted).toEqual([{ msg: { type: 'mailx:body-dismiss-menu' }, target: '*' }])

      // 2. Right-clicking a nested text node inside a Windows /link/ anchor prevents native menu
      //    and posts only kind/index/coords/selection — never token or emailId.
      const spanText = doc.querySelector('#win-link span')!.firstChild!
      const winEv = new win.MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 35, clientY: 28 })
      spanText.dispatchEvent(winEv)
      expect(winEv.defaultPrevented).toBe(true)
      expect(posted[1]).toEqual({
        msg: { type: 'mailx:body-link-menu', kind: 'link', index: 2, x: 35, y: 28, selection: '' },
        target: '*',
      })

      // 3. Right-clicking an <img> inside a narrow inline <a> preserves cursor coordinates (macOS origin).
      const bannerEv = new win.MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 200, clientY: 260 })
      doc.getElementById('banner')!.dispatchEvent(bannerEv)
      expect(bannerEv.defaultPrevented).toBe(true)
      expect(posted[2]).toEqual({
        msg: { type: 'mailx:body-link-menu', kind: 'link', index: 5, x: 200, y: 260, selection: '' },
        target: '*',
      })

      // 4. Keyboard Shift+F10 (0, 0) on /action/ anchor falls back to the anchor's bounding rect.
      const kbEv = new win.MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 0, clientY: 0 })
      doc.getElementById('mac-action')!.dispatchEvent(kbEv)
      expect(kbEv.defaultPrevented).toBe(true)
      expect(posted[3]).toEqual({
        msg: { type: 'mailx:body-link-menu', kind: 'action', index: 0, x: 66, y: 90, selection: '' },
        target: '*',
      })

      // 5. Non-mailx-body link is not prevented and dismisses any open MailX menu.
      const extEv = new win.MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 12, clientY: 12 })
      doc.getElementById('external')!.dispatchEvent(extEv)
      expect(extEv.defaultPrevented).toBe(false)
      expect(posted[4]).toEqual({ msg: { type: 'mailx:body-dismiss-menu' }, target: '*' })

      // 6. Right-click pointerdown does not dismiss; left-click pointerdown, Escape, and scroll dismiss.
      doc.dispatchEvent(new win.MouseEvent('pointerdown', { button: 2 }))
      expect(posted).toHaveLength(5)
      doc.dispatchEvent(new win.MouseEvent('pointerdown', { button: 0 }))
      doc.dispatchEvent(new win.KeyboardEvent('keydown', { key: 'Escape' }))
      win.dispatchEvent(new win.Event('scroll'))
      expect(posted.slice(5)).toEqual([
        { msg: { type: 'mailx:body-dismiss-menu' }, target: '*' },
        { msg: { type: 'mailx:body-dismiss-menu' }, target: '*' },
        { msg: { type: 'mailx:body-dismiss-menu' }, target: '*' },
      ])

      // 7. No posted message ever leaks documentToken or emailId.
      const serialized = JSON.stringify(posted)
      expect(serialized).not.toContain('secret-token-123')
      expect(serialized).not.toContain('email-secret-id')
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
})
