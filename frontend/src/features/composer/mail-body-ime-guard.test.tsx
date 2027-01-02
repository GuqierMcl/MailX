import { fireEvent } from '@testing-library/react'
import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest'

// Isolated Windows WebView2 (Chromium) UA test: prosemirror-view caches browser
// flags at module load time, so we stub navigator before importing the editor.
beforeAll(() => {
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList
  Range.prototype.getBoundingClientRect = () => new DOMRect()
  document.elementFromPoint = () => null
})

afterEach(() => {
  document.body.innerHTML = ''
  vi.restoreAllMocks()
})

describe('MailImeCompositionGuard under Windows Chromium / WebView2 UA', () => {
  it('blocks chromeKludge and chFrom Selection.collapse during TSF two-step Backspace updates', async () => {
    vi.resetModules()
    Object.defineProperty(window.navigator, 'userAgent', {
      value: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36 Edg/130.0.0.0',
      configurable: true,
    })
    Object.defineProperty(window.navigator, 'platform', { value: 'Win32', configurable: true })
    Object.defineProperty(window.navigator, 'vendor', { value: 'Google Inc.', configurable: true })

    const { Editor } = await import('@tiptap/core')
    const { mailEditorOptions } = await import('./mail-body-editor-schema')

    const mount = document.createElement('div')
    document.body.appendChild(mount)
    const options = mailEditorOptions()
    const runTwoStepBackspace = async (withGuard: boolean) => {
      const extensions = withGuard
        ? options.extensions
        : (options.extensions ?? []).filter((ext) => ext.name !== 'mailImeCompositionGuard')
      const editor = new Editor({
        ...options,
        extensions,
        element: mount,
        content: '<p></p>',
      })
      const originalCollapse = Selection.prototype.collapse
      const collapseSpy = vi.spyOn(Selection.prototype, 'collapse')
      const extendSpy = vi.spyOn(Selection.prototype, 'extend')
      const addRangeSpy = vi.spyOn(Selection.prototype, 'addRange')
      const placeCaret = (node: Node, offset: number) => {
        const sel = window.getSelection()
        if (sel) originalCollapse.call(sel, node, offset)
      }
      try {
        editor.view.dom.focus()
        fireEvent.compositionStart(editor.view.dom)
        collapseSpy.mockClear()
        extendSpy.mockClear()
        addRangeSpy.mockClear()

        const paragraph = editor.view.dom.querySelector('p')!
        const preeditNode = document.createTextNode('ni hao')
        paragraph.replaceChildren(preeditNode)
        placeCaret(preeditNode, preeditNode.length)
        await Promise.resolve()

        // TSF two-step Backspace: empty the paragraph (triggers chromeKludge forceSelUpdate),
        // then insert shortened "ni ha" with transient caret at offset 0 (chFrom).
        paragraph.replaceChildren()
        placeCaret(paragraph, 0)
        await Promise.resolve()

        const shortenedNode = document.createTextNode('ni ha')
        paragraph.replaceChildren(shortenedNode)
        placeCaret(shortenedNode, 0)
        await Promise.resolve()

        const calls = {
          collapse: collapseSpy.mock.calls.length,
          extend: extendSpy.mock.calls.length,
          addRange: addRangeSpy.mock.calls.length,
          html: editor.getHTML(),
        }

        // Verify post-composition reconciliation works cleanly when guarded.
        shortenedNode.nodeValue = '你好'
        placeCaret(shortenedNode, shortenedNode.length)
        fireEvent.compositionEnd(editor.view.dom)
        await new Promise((resolve) => setTimeout(resolve, 40))

        return { ...calls, finalHtml: editor.getHTML(), composingAfter: editor.view.composing }
      } finally {
        collapseSpy.mockRestore()
        extendSpy.mockRestore()
        addRangeSpy.mockRestore()
        editor.destroy()
      }
    }

    // Control check: without MailImeCompositionGuard, Windows Chromium prosemirror-view
    // actually calls Selection.collapse mid-composition (proving the test is not a false green).
    const unguarded = await runTwoStepBackspace(false)
    expect(unguarded.collapse).toBeGreaterThan(0)

    // With MailImeCompositionGuard, zero DOM selection writes occur during composition.
    const guarded = await runTwoStepBackspace(true)
    expect(guarded.collapse).toBe(0)
    expect(guarded.extend).toBe(0)
    expect(guarded.addRange).toBe(0)
    expect(guarded.html).toBe('<p>ni ha</p>')
    expect(guarded.finalHtml).toBe('<p>你好</p>')
    expect(guarded.composingAfter).toBe(false)
  })
})
