import themeScript from '../../../../desktop/src/body_protocol/theme.js?raw'
import { describe, expect, it } from 'vitest'

function evaluateThemeScript(html: string, options: {
  viewportWidth?: number
  widthsById?: Record<string, number>
} = {}): boolean {
  const viewportWidth = options.viewportWidth ?? 600
  const widthsById = options.widthsById ?? {}
  const iframe = document.createElement('iframe')
  document.body.appendChild(iframe)
  try {
    const win = iframe.contentWindow as (Window & typeof globalThis) | null
    const doc = iframe.contentDocument
    if (!win || !doc) throw new Error('iframe window/document unavailable')

    Object.defineProperty(win.Element.prototype, 'clientWidth', {
      configurable: true,
      get(this: Element) {
        if (this === doc.documentElement) return viewportWidth
        return widthsById[this.id] ?? viewportWidth
      },
    })
    Object.defineProperty(win.HTMLElement.prototype, 'offsetWidth', {
      configurable: true,
      get(this: HTMLElement) {
        if (this.id && this.id in widthsById) return widthsById[this.id]
        return viewportWidth
      },
    })

    // Mirror MailX's base document styles so inherited light background/text match real renders.
    const baseStyle = doc.createElement('style')
    baseStyle.textContent = [
      'html{background:rgb(255, 255, 255);color:rgb(0, 0, 0)}',
      'details.mailx-quote>summary{background:rgb(236, 239, 241);color:rgb(95, 99, 104)}',
      '.mailx-blocked-image{background-color:rgba(100, 116, 139, 0.08);color:rgb(100, 116, 139)}',
    ].join('')
    doc.head.appendChild(baseStyle)

    doc.body.innerHTML = `<div class="mailx-page">${html}</div>`
    win.eval(themeScript)
    return doc.documentElement.classList.contains('mailx-original-dark')
  } finally {
    iframe.remove()
  }
}

describe('body original dark theme detection (theme.js)', () => {
  it('preserves originally dark HTML email templates with dark wide canvas and readable light text', () => {
    const kept = evaluateThemeScript(`
      <div id="mail-body" class="mailx-body" style="background-color: rgb(9, 9, 11); color: rgb(228, 228, 231);">
        <div id="card" style="background-color: rgb(15, 15, 18); padding: 24px;">
          <h1 style="color: rgb(250, 250, 250);">Sign in to your workspace</h1>
          <p>Use the one-time button below to continue signing in.</p>
          <span id="cta" style="background-color: rgb(121, 46, 229); color: rgb(255, 255, 255);">Continue</span>
        </div>
      </div>
    `, { widthsById: { card: 320, cta: 120 } })
    expect(kept).toBe(true)
  })

  it('keeps standard dark-mode inversion for white emails containing dark buttons or dark callout blocks', () => {
    const kept = evaluateThemeScript(`
      <div id="mail-body" class="mailx-body" style="background-color: rgb(255, 255, 255); color: rgb(24, 24, 27);">
        <p>Weekly product update with mostly white canvas text.</p>
        <div id="dark-banner" style="background-color: rgb(9, 9, 11); color: rgb(250, 250, 250);">
          <p>Featured dark callout block inside a light newsletter.</p>
        </div>
      </div>
    `, { widthsById: { 'dark-banner': 560 } })
    expect(kept).toBe(false)
  })

  it('ignores collapsed details.mailx-quote history (including direct bare text), host summary pills, nested details, and blocked-image placeholders', () => {
    const kept = evaluateThemeScript(`
      <div id="mail-body" class="mailx-body" style="background-color: rgb(9, 9, 11); color: rgb(228, 228, 231);">
        <div>收到，谢谢！</div>
        <span class="mailx-blocked-image" data-blocked-remote="0">
          <span class="mailx-blocked-image__alt">Long remote image description that should not skew text ratio</span>
        </span>
        <details class="mailx-quote" style="background-color: rgb(255, 255, 255); color: rgb(0, 0, 0);">
          <summary>显示引用内容</summary>
          -----Original Message----- bare text directly under details
          <blockquote style="background-color: rgb(255, 255, 255); color: rgb(0, 0, 0);">
            <p>On Monday, Alice wrote a very long previous message on a light background with lots of text that is currently collapsed and hidden from the reader until expanded.</p>
            <details open>
              <p>Nested open details inside a closed details must remain hidden.</p>
            </details>
          </blockquote>
        </details>
        <details style="background-color: rgb(255, 255, 255); color: rgb(0, 0, 0);">
          Bare text inside a closed details without summary must also stay hidden.
        </details>
      </div>
    `)
    expect(kept).toBe(true)
  })

  it('counts expanded details[open] content so visible light blocks still flip to standard dark inversion', () => {
    const kept = evaluateThemeScript(`
      <div id="mail-body" class="mailx-body" style="background-color: rgb(9, 9, 11); color: rgb(228, 228, 231);">
        <div>Hi</div>
        <details open style="background-color: rgb(255, 255, 255); color: rgb(0, 0, 0);">
          <summary>Visible light section</summary>
          <p>This expanded section is visibly rendered on a white background with black text and dominates the visible text weight.</p>
        </details>
      </div>
    `)
    expect(kept).toBe(false)
  })

  it('resists document- and form-level DOM clobbering and non-HTMLElement SVG nodes', () => {
    const kept = evaluateThemeScript(`
      <div id="mail-body" class="mailx-body" style="background-color: rgb(9, 9, 11); color: rgb(228, 228, 231);">
        <img name="body" alt="">
        <form name="createTreeWalker"><input name="classList"></form>
        <form id="classList" name="classList">
          <input name="parentElement">
          <input name="offsetWidth">
          <input name="tagName">
          <input name="firstChild">
          <p style="color: rgb(250, 250, 250);">Security verification notice for your dark-themed account.</p>
        </form>
        <svg viewBox="0 0 100 20"><text style="color: rgb(250, 250, 250);">Badge</text></svg>
      </div>
    `)
    expect(kept).toBe(true)
  })
})
