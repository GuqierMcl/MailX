import { i18n } from '@/i18n'
import { createRef, lazy, StrictMode, Suspense } from 'react'
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { Editor } from '@tiptap/core'
import { NodeSelection } from '@tiptap/pm/state'
import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest'
import { TooltipProvider } from '@/components/ui/tooltip'
import type { MailxClient } from '@/lib/mailx-client'
import MailBodyEditor, { type MailBodyEditorHandle } from './mail-body-editor'
import { allowedMailLink, clipboardMayContainFiles, mailEditorOptions } from './mail-body-editor-schema'

const editors: Editor[] = []
beforeAll(() => {
  // jsdom has no layout. ProseMirror asks ranges for caret rectangles when
  // restoring focus or scrolling a selection after a formatting command.
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList
  Range.prototype.getBoundingClientRect = () => new DOMRect()
  document.elementFromPoint = () => null
})
afterEach(() => {
  editors.splice(0).forEach((editor) => editor.destroy())
  void i18n.changeLanguage('zh-CN')
})

function engine(content = '<p></p>') {
  const editor = new Editor({ ...mailEditorOptions(), content })
  editors.push(editor)
  return editor
}

function typeText(editor: Editor, text: string) {
  for (const character of text) {
    const { from, to } = editor.state.selection
    const handled = editor.view.someProp('handleTextInput', (handler) => handler(editor.view, from, to, character, () => editor.state.tr.insertText(character, from, to)))
    if (!handled) editor.view.dispatch(editor.state.tr.insertText(character, from, to))
  }
}

function key(editor: Editor, value: string, modifiers: KeyboardEventInit = {}) {
  const event = new KeyboardEvent('keydown', { key: value, bubbles: true, cancelable: true, ...modifiers })
  editor.view.dom.dispatchEvent(event)
  return event
}

function press(editor: Editor, value: string, modifiers: KeyboardEventInit = {}) {
  let event: KeyboardEvent | null = null
  act(() => {
    event = key(editor, value, modifiers)
  })
  return event!
}

function textEnd(editor: Editor, text: string) {
  let end = -1
  editor.state.doc.descendants((node, pos) => {
    if (node.isText && node.textContent?.includes(text)) {
      end = pos + node.textContent.indexOf(text) + text.length
      return false
    }
  })
  if (end < 0) throw new Error(`text not found: ${text}`)
  return end
}

describe('mail editor schema and clipboard', () => {
  it('keeps only supported formatting and strips active content, attributes, styles and images on paste', () => {
    const editor = engine()
    editor.view.pasteHTML('<h1>Heading</h1><p style="color:red;font-weight:bold" onclick="alert(1)">Plain <b class="bad">bold</b><i>italic</i><u>underlined</u><del>deleted</del><img src="https://tracker.invalid" onerror="alert(1)"></p><script>secret()</script><style>body{display:none}</style><svg><text>SVG</text></svg><iframe>iframe</iframe><ol start="3" class="bad"><li>third</li></ol><p><a href="javascript:alert(1)">bad</a> <a href="https://example.com" target="_blank" rel="opener" title="bad">safe</a></p>', new Event('paste') as ClipboardEvent)
    const html = editor.getHTML()
    expect(html).toContain('<h1>Heading</h1><p>Plain <strong>bold</strong><em>italic</em><u>underlined</u><s>deleted</s></p>')
    expect(html).toContain('<ol start="3"><li><p>third</p></li></ol>')
    expect(html).toContain('<a href="https://example.com">safe</a>')
    expect(html).not.toMatch(/style=|onclick=|class=|target=|rel=|title=|javascript:|img|secret|SVG|iframe/)
    expect(Object.keys(editor.schema.nodes).sort()).toEqual(['blockquote', 'bulletList', 'codeBlock', 'doc', 'hardBreak', 'heading', 'horizontalRule', 'inlineImage', 'listItem', 'orderedList', 'paragraph', 'richHtmlBlock', 'signatureBlock', 'sourceSignatureBlock', 'table', 'tableCell', 'tableHeader', 'tableRow', 'templateVariable', 'text'].sort())
  })

  it('explicitly pastes as plain text with separate paragraphs and no Markdown formatting', () => {
    const editor = engine()
    editor.view.pasteText('first\r\n\r\n**bold**\n_italic_\n- item\n> quote', new Event('paste') as ClipboardEvent)
    expect(editor.getHTML()).toBe('<p>first</p><p></p><p>**bold**</p><p>_italic_</p><p>- item</p><p>&gt; quote</p>')
  })

  it('preserves whitespace in pasted plain text', () => {
    const editor = engine()
    editor.view.pasteText('  A  B\tC\n  D', new Event('paste') as ClipboardEvent)
    expect(editor.getHTML()).toBe('<p>  A  B\tC</p><p>  D</p>')
  })

  it('automatically links typed and pasted URLs while rejecting other protocols', () => {
    const editor = engine()
    typeText(editor, 'https://example.com ')
    expect(editor.getHTML()).toContain('<a href="https://example.com">https://example.com</a>')
    editor.commands.setContent('<p></p>')
    const event = new Event('paste', { bubbles: true, cancelable: true })
    Object.defineProperty(event, 'clipboardData', { value: { getData: (type: string) => type === 'text/plain' ? 'see https://example.com/path and mailto:hello@example.com' : '' } })
    editor.view.dom.dispatchEvent(event)
    expect(editor.getHTML()).toContain('<a href="https://example.com/path">https://example.com/path</a>')
    expect(editor.getHTML()).toContain('<a href="mailto:hello@example.com">hello@example.com</a>')
    for (const href of ['javascript:alert(1)', 'data:text/html,hi', 'ftp://example.com', '//example.com', 'file:///tmp/test', 'https:\n//example.com', 'https://']) {
      expect(allowedMailLink(href)).toBe(false)
      expect(editor.commands.setLink({ href })).toBe(false)
    }
  })

  it('supports Markdown emphasis, list and quote input rules, and nesting', () => {
    const editor = engine()
    typeText(editor, '**normal** ')
    expect(editor.getHTML()).toBe('<p><strong>normal</strong> </p>')
    for (const [text, tag] of [['- ', 'ul'], ['* ', 'ul'], ['1. ', 'ol'], ['> ', 'blockquote']]) {
      editor.commands.setContent('<p></p>')
      editor.commands.setTextSelection(1)
      typeText(editor, text)
      expect(editor.getHTML()).toContain(`<${tag}>`)
    }
    typeText(editor, '> ')
    expect(editor.getHTML()).toContain('<blockquote><blockquote>')
    editor.commands.setContent('<ul><li><p>one</p></li><li><p>two</p></li></ul>')
    editor.commands.setTextSelection(10)
    expect(editor.commands.sinkListItem('listItem')).toBe(true)
    expect(editor.getHTML()).toBe('<ul><li><p>one</p><ul><li><p>two</p></li></ul></li></ul>')
  })

  it('leaves Mod+Enter for sending, keeps Shift+Enter and treats Enter as a new paragraph', () => {
    const editor = engine('<p>body</p>')
    editor.commands.setTextSelection(5)
    expect(key(editor, 'Enter', { ctrlKey: true }).defaultPrevented).toBe(false)
    expect(key(editor, 'Enter', { metaKey: true }).defaultPrevented).toBe(false)
    expect(editor.getHTML()).toBe('<p>body</p>')
    expect(key(editor, 'Enter', { shiftKey: true }).defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<p>body<br></p>')
    key(editor, 'Enter')
    expect(editor.getHTML()).toBe('<p>body<br></p><p></p>')
  })

  it('starts an unindented paragraph after Enter in indented paragraphs and headings', () => {
    const paragraph = engine('<p data-indent="2">Alpha</p>')
    paragraph.commands.setTextSelection(textEnd(paragraph, 'Alpha'))
    expect(key(paragraph, 'Enter').defaultPrevented).toBe(true)
    expect(paragraph.getHTML()).toBe('<p data-indent="2">Alpha</p><p></p>')
    expect(paragraph.state.selection.$from.parent.type.name).toBe('paragraph')
    expect(paragraph.state.selection.$from.parentOffset).toBe(0)
    expect(paragraph.state.selection.$from.parent.attrs.indent).toBeNull()

    paragraph.commands.undo()
    expect(paragraph.getHTML()).toBe('<p data-indent="2">Alpha</p>')
    paragraph.commands.redo()
    expect(paragraph.getHTML()).toBe('<p data-indent="2">Alpha</p><p></p>')

    const mid = engine('<p data-indent="3">AlphaBeta</p>')
    mid.commands.setTextSelection(textEnd(mid, 'Alpha'))
    expect(key(mid, 'Enter').defaultPrevented).toBe(true)
    expect(mid.getHTML()).toBe('<p data-indent="3">Alpha</p><p>Beta</p>')
    expect(mid.state.selection.$from.parentOffset).toBe(0)

    const heading = engine('<h2 data-indent="2">Title</h2>')
    heading.commands.setTextSelection(textEnd(heading, 'Title'))
    expect(key(heading, 'Enter').defaultPrevented).toBe(true)
    expect(heading.getHTML()).toBe('<h2 data-indent="2">Title</h2><p></p>')
    expect(heading.state.selection.$from.parent.type.name).toBe('paragraph')
    expect(heading.state.selection.$from.parent.attrs.indent).toBeNull()

    const headingMid = engine('<h2 data-indent="1">AlphaBeta</h2>')
    headingMid.commands.setTextSelection(textEnd(headingMid, 'Alpha'))
    expect(key(headingMid, 'Enter').defaultPrevented).toBe(true)
    expect(headingMid.getHTML()).toBe('<h2 data-indent="1">Alpha</h2><h2>Beta</h2>')
    expect(headingMid.state.selection.$from.parentOffset).toBe(0)

    const softBreak = engine('<p data-indent="2">Alpha</p>')
    softBreak.commands.setTextSelection(textEnd(softBreak, 'Alpha'))
    expect(key(softBreak, 'Enter', { shiftKey: true }).defaultPrevented).toBe(true)
    expect(softBreak.getHTML()).toBe('<p data-indent="2">Alpha<br></p>')
  })

  it('preserves indent at offset 0 on Enter, lifts empty indented blocks in blockquotes, and keeps storedMarks and valid attrs', () => {
    // Offset 0 in an indented paragraph inserts an unindented paragraph above and keeps caret in the original indented block.
    const paraStart = engine('<p data-indent="2">Alpha</p>')
    paraStart.commands.setTextSelection(1)
    expect(key(paraStart, 'Enter').defaultPrevented).toBe(true)
    expect(paraStart.getHTML()).toBe('<p></p><p data-indent="2">Alpha</p>')
    expect(paraStart.state.selection.$from.parent.type.name).toBe('paragraph')
    expect(paraStart.state.selection.$from.parentOffset).toBe(0)
    expect(paraStart.state.selection.$from.parent.attrs.indent).toBe(2)
    paraStart.commands.undo()
    expect(paraStart.getHTML()).toBe('<p data-indent="2">Alpha</p>')

    // Offset 0 in an indented heading keeps heading type, level, and indent on the original block.
    const headingStart = engine('<h2 data-indent="2">Title</h2>')
    headingStart.commands.setTextSelection(1)
    expect(key(headingStart, 'Enter').defaultPrevented).toBe(true)
    expect(headingStart.getHTML()).toBe('<p></p><h2 data-indent="2">Title</h2>')
    expect(headingStart.state.selection.$from.parent.type.name).toBe('heading')
    expect(headingStart.state.selection.$from.parent.attrs.level).toBe(2)
    expect(headingStart.state.selection.$from.parent.attrs.indent).toBe(2)
    expect(headingStart.state.selection.$from.parentOffset).toBe(0)
    headingStart.commands.undo()
    expect(headingStart.getHTML()).toBe('<h2 data-indent="2">Title</h2>')

    // Splitting at the end of an indented heading converts the new paragraph without leaking `level`.
    const headingEnd = engine('<h2 data-indent="2">Title</h2>')
    headingEnd.commands.setTextSelection(textEnd(headingEnd, 'Title'))
    expect(key(headingEnd, 'Enter').defaultPrevented).toBe(true)
    expect(headingEnd.getHTML()).toBe('<h2 data-indent="2">Title</h2><p></p>')
    expect('level' in headingEnd.state.selection.$from.parent.attrs).toBe(false)

    // Inline NodeSelection inside an indented block must not be mis-split or lose indent.
    const nodeSel = engine('<p data-indent="2">a<img src="cid:a@x.test">b</p>')
    let imagePos = -1
    nodeSel.state.doc.descendants((node, pos) => {
      if (node.type.name === 'inlineImage') {
        imagePos = pos
        return false
      }
    })
    expect(imagePos).toBeGreaterThan(0)
    nodeSel.view.dispatch(nodeSel.state.tr.setSelection(NodeSelection.create(nodeSel.state.doc, imagePos)))
    key(nodeSel, 'Enter')
    expect(nodeSel.getHTML()).toContain('data-indent="2"')

    // Empty indented paragraph inside a blockquote exits the blockquote cleanly with indent cleared.
    const emptyQuote = engine('<blockquote><p data-indent="2"></p></blockquote>')
    emptyQuote.commands.setTextSelection(2)
    expect(key(emptyQuote, 'Enter').defaultPrevented).toBe(true)
    expect(emptyQuote.getHTML()).toBe('<p></p>')
    expect(emptyQuote.state.selection.$from.depth).toBe(1)
    expect(emptyQuote.state.selection.$from.parent.attrs.indent).toBeNull()
    emptyQuote.commands.undo()
    expect(emptyQuote.getHTML()).toBe('<blockquote><p data-indent="2"></p></blockquote>')

    // Trailing empty indented paragraph in a blockquote exits cleanly without leaving a blank indented block.
    const trailingQuote = engine('<blockquote><p>Quoted</p><p data-indent="2"></p></blockquote>')
    trailingQuote.commands.setTextSelection(textEnd(trailingQuote, 'Quoted') + 2)
    expect(key(trailingQuote, 'Enter').defaultPrevented).toBe(true)
    expect(trailingQuote.getHTML()).toBe('<blockquote><p>Quoted</p></blockquote><p></p>')
    trailingQuote.commands.undo()
    expect(trailingQuote.getHTML()).toBe('<blockquote><p>Quoted</p><p data-indent="2"></p></blockquote>')

    // Top-level empty indented paragraph clears its indent in place in a single undo step.
    const emptyTop = engine('<p data-indent="2"></p>')
    emptyTop.commands.setTextSelection(1)
    expect(key(emptyTop, 'Enter').defaultPrevented).toBe(true)
    expect(emptyTop.getHTML()).toBe('<p></p>')
    expect(emptyTop.state.selection.$from.parent.attrs.indent).toBeNull()
    emptyTop.commands.undo()
    expect(emptyTop.getHTML()).toBe('<p data-indent="2"></p>')

    // Splitting an indented paragraph preserves active marks and pending storedMarks.
    const marked = engine('<p data-indent="2"><strong><span data-color="red">Alpha</span></strong></p>')
    marked.commands.setTextSelection(textEnd(marked, 'Alpha'))
    expect(key(marked, 'Enter').defaultPrevented).toBe(true)
    typeText(marked, 'Beta')
    expect(marked.getHTML()).toBe('<p data-indent="2"><strong><span data-color="red">Alpha</span></strong></p><p><strong><span data-color="red">Beta</span></strong></p>')

    const pendingMarks = engine('<p data-indent="2"></p>')
    pendingMarks.commands.setTextSelection(1)
    pendingMarks.commands.setBold()
    pendingMarks.commands.setMailColor('blue')
    expect(key(pendingMarks, 'Enter').defaultPrevented).toBe(true)
    typeText(pendingMarks, 'Typed')
    expect(pendingMarks.getHTML()).toBe('<p><strong><span data-color="blue">Typed</span></strong></p>')
  })

  it('keeps list Enter nesting and exits an empty list item into an unindented paragraph', () => {
    const editor = engine('<ul><li><p>one</p><ul><li><p>two</p></li></ul></li></ul>')
    editor.commands.setTextSelection(textEnd(editor, 'two'))
    expect(key(editor, 'Enter').defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<ul><li><p>one</p><ul><li><p>two</p></li><li><p></p></li></ul></li></ul>')
    expect(editor.getHTML()).not.toContain('data-indent')
    expect(editor.state.selection.$from.parent.type.name).toBe('paragraph')

    editor.commands.setContent('<ul><li><p>one</p></li></ul>')
    editor.commands.setTextSelection(textEnd(editor, 'one'))
    expect(key(editor, 'Enter').defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<ul><li><p>one</p></li><li><p></p></li></ul>')
    expect(key(editor, 'Enter').defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<ul><li><p>one</p></li></ul><p></p>')
    expect(editor.state.selection.$from.parent.type.name).toBe('paragraph')
    expect(editor.state.selection.$from.parent.attrs.indent).toBeNull()
  })

  it('does not inject a style element into the strict-CSP page', () => {
    engine()
    expect(document.querySelector('style[data-tiptap-style]')).toBeNull()
  })
})

function renderEditor(value = '<p>Hello</p>', readOnly = false, client?: MailxClient) {
  const onChange = vi.fn()
  const editorRef = createRef<MailBodyEditorHandle>()
  const component = (html: string, locked: boolean) => <TooltipProvider><MailBodyEditor client={client} value={html} onChange={onChange} readOnly={locked} editorRef={editorRef} /></TooltipProvider>
  const view = render(component(value, readOnly))
  return { onChange, editorRef, unmount: view.unmount, rerender: (html: string, locked = readOnly) => view.rerender(component(html, locked)) }
}

describe('MailBodyEditor', () => {
  it('preserves whitespace on initial load, equivalent save acknowledgment, reopening and external reload', async () => {
    const text = '  A  B\tC'
    const initial = renderEditor(`<p>${text}</p>`)
    const body = await screen.findByRole('textbox', { name: '正文' })
    expect(body.textContent).toBe(text)
    expect(initial.onChange).not.toHaveBeenCalled()
    act(() => initial.editorRef.current?.setSelection({ from: 1, to: text.length + 1 }))
    await userEvent.click(screen.getByRole('button', { name: '粗体' }))
    const saved = `<p><strong>${text}</strong></p>`
    expect(initial.onChange).toHaveBeenLastCalledWith(saved)
    act(() => initial.editorRef.current?.setSelection({ from: 3, to: 3 }))
    initial.rerender(`<p><b>${text}</b></p>`)
    expect(initial.editorRef.current?.getSelection()).toEqual({ from: 3, to: 3 })
    expect(screen.getByRole('button', { name: '撤销' })).toBeEnabled()
    expect(body.textContent).toBe(text)
    initial.unmount()
    const reopened = renderEditor(saved)
    expect((await screen.findByRole('textbox', { name: '正文' })).textContent).toBe(text)
    expect(reopened.onChange).not.toHaveBeenCalled()
    reopened.rerender('<p>  Updated  \ttext</p>')
    expect(screen.getByRole('textbox', { name: '正文' }).textContent).toBe('  Updated  \ttext')
  })

  it('mounts and focuses safely when lazily loaded under StrictMode', async () => {
    const LazyEditor = lazy(async () => ({ default: MailBodyEditor }))
    const onChange = vi.fn()
    const { rerender } = render(<StrictMode><TooltipProvider><Suspense fallback="Loading"><LazyEditor value="<p></p><blockquote><p>Original</p></blockquote>" onChange={onChange} /></Suspense></TooltipProvider></StrictMode>)
    const body = await screen.findByRole('textbox', { name: '正文' })
    await waitFor(() => expect(body).toHaveFocus())
    expect(window.getSelection()?.anchorOffset).toBe(0)
    expect(onChange).not.toHaveBeenCalled()
    rerender(<StrictMode><TooltipProvider><Suspense fallback="Loading"><LazyEditor value="<p>Locked</p>" onChange={onChange} readOnly /></Suspense></TooltipProvider></StrictMode>)
    expect(screen.getByRole('textbox', { name: '正文' })).toHaveAttribute('contenteditable', 'false')
  })

  it('keeps selection on toolbar formatting, updates pressed state, and supports undo/redo and clear formatting', async () => {
    const { onChange, editorRef } = renderEditor()
    await screen.findByRole('textbox', { name: '正文' })
    act(() => editorRef.current?.setSelection({ from: 1, to: 6 }))
    await userEvent.click(screen.getByRole('button', { name: '粗体' }))
    expect(onChange).toHaveBeenLastCalledWith('<p><strong>Hello</strong></p>')
    expect(screen.getByRole('button', { name: '粗体' })).toHaveAttribute('aria-pressed', 'true')
    expect(editorRef.current?.getSelection()).toEqual({ from: 1, to: 6 })
    await userEvent.click(screen.getByRole('button', { name: '撤销' }))
    expect(onChange).toHaveBeenLastCalledWith('<p>Hello</p>')
    await userEvent.click(screen.getByRole('button', { name: '重做' }))
    expect(onChange).toHaveBeenLastCalledWith('<p><strong>Hello</strong></p>')
    await userEvent.click(screen.getByRole('button', { name: '清除格式' }))
    expect(onChange).toHaveBeenLastCalledWith('<p>Hello</p>')
  })

  it('does not emit initial content and preserves the caret for an equivalent saved HTML value', async () => {
    const { onChange, editorRef, rerender } = renderEditor('<p><b>Hello</b></p>')
    await screen.findByRole('textbox', { name: '正文' })
    expect(onChange).not.toHaveBeenCalled()
    act(() => editorRef.current?.setSelection({ from: 3, to: 3 }))
    rerender('<p><strong>Hello</strong></p>')
    expect(editorRef.current?.getSelection()).toEqual({ from: 3, to: 3 })
    expect(onChange).not.toHaveBeenCalled()
    rerender('<p>Reloaded</p>')
    expect(screen.getByRole('textbox', { name: '正文' })).toHaveTextContent('Reloaded')
    expect(onChange).not.toHaveBeenCalled()
  })

  it('edits links with Mod+K, validates the protocol and removes links without navigation', async () => {
    const { onChange, editorRef } = renderEditor()
    const body = await screen.findByRole('textbox', { name: '正文' })
    act(() => editorRef.current?.setSelection({ from: 1, to: 6 }))
    fireEvent.keyDown(body, { key: 'k', ctrlKey: true })
    const address = screen.getByRole('textbox', { name: '链接地址' })
    expect(address).toHaveFocus()
    await userEvent.type(address, 'javascript:alert(1)')
    await userEvent.click(screen.getByRole('button', { name: '应用' }))
    expect(screen.getByRole('alert')).toHaveTextContent('http、https 或 mailto')
    expect(onChange).not.toHaveBeenCalled()
    await userEvent.clear(address)
    await userEvent.type(address, 'https://example.com')
    await userEvent.click(screen.getByRole('button', { name: '应用' }))
    expect(onChange).toHaveBeenLastCalledWith('<p><a href="https://example.com">Hello</a></p>')
    const open = vi.spyOn(window, 'open')
    await userEvent.click(within(body).getByRole('link', { name: 'Hello' }))
    expect(open).not.toHaveBeenCalled()
    expect(screen.getByRole('textbox', { name: '链接地址' })).toHaveValue('https://example.com')
    await userEvent.click(screen.getByRole('button', { name: '移除链接' }))
    expect(onChange).toHaveBeenLastCalledWith('<p>Hello</p>')
  })

  it('keeps locked drafts read-only including toolbar, shortcuts, link clicks and an already-open popup', async () => {
    const value = '<p><a href="https://example.com">Hello</a></p>'
    const { onChange, rerender } = renderEditor(value)
    const body = await screen.findByRole('textbox', { name: '正文' })
    fireEvent.keyDown(body, { key: 'k', ctrlKey: true })
    expect(screen.getByRole('dialog')).toBeInTheDocument()
    rerender(value, true)
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument()
    expect(body).toHaveAttribute('contenteditable', 'false')
    expect(body).toHaveAttribute('aria-readonly', 'true')
    expect(screen.getByRole('button', { name: '粗体' })).toBeDisabled()
    fireEvent.keyDown(body, { key: 'k', ctrlKey: true })
    const click = new MouseEvent('click', { bubbles: true, cancelable: true })
    within(body).getByRole('link').dispatchEvent(click)
    expect(click.defaultPrevented).toBe(true)
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument()
    expect(onChange).not.toHaveBeenCalled()
  })

  it('does not apply a link during IME composition or forward the send shortcut from its input', async () => {
    const { onChange, editorRef } = renderEditor()
    await screen.findByRole('textbox', { name: '正文' })
    act(() => editorRef.current?.setSelection({ from: 1, to: 6 }))
    await userEvent.click(screen.getByRole('button', { name: '链接' }))
    const address = screen.getByRole('textbox', { name: '链接地址' })
    await userEvent.type(address, 'https://example.com')
    const send = vi.fn()
    document.addEventListener('keydown', send)
    try {
      fireEvent.keyDown(address, { key: 'Enter', ctrlKey: true })
      fireEvent.keyDown(address, { key: 'Enter', metaKey: true })
      fireEvent.compositionStart(address)
      fireEvent.keyDown(address, { key: 'Enter', isComposing: true, keyCode: 229 })
      fireEvent.submit(address.closest('form')!)
      expect(onChange).not.toHaveBeenCalled()
      expect(send).not.toHaveBeenCalled()
      fireEvent.compositionEnd(address)
      await userEvent.click(screen.getByRole('button', { name: '应用' }))
      expect(onChange).toHaveBeenLastCalledWith('<p><a href="https://example.com">Hello</a></p>')
    } finally {
      document.removeEventListener('keydown', send)
    }
  })

  it('closes a stale link range when a conflict reload replaces the body', async () => {
    const { editorRef, rerender, onChange } = renderEditor()
    await screen.findByRole('textbox', { name: '正文' })
    act(() => editorRef.current?.setSelection({ from: 1, to: 6 }))
    await userEvent.click(screen.getByRole('button', { name: '链接' }))
    expect(screen.getByRole('dialog', { name: '编辑链接' })).toBeInTheDocument()
    rerender('<p>x</p>')
    expect(screen.queryByRole('dialog', { name: '编辑链接' })).not.toBeInTheDocument()
    expect(screen.getByRole('textbox', { name: '正文' })).toHaveTextContent('x')
    expect(onChange).not.toHaveBeenCalled()
  })

  it('changes toolbar and accessible text while preserving the body, selection and undo history', async () => {
    const { editorRef, onChange } = renderEditor()
    const body = await screen.findByRole('textbox', { name: '正文' })
    act(() => editorRef.current?.setSelection({ from: 1, to: 6 }))
    await userEvent.click(screen.getByRole('button', { name: '粗体' }))
    const html = body.innerHTML
    const selection = editorRef.current?.getSelection()
    onChange.mockClear()
    await act(async () => { await i18n.changeLanguage('en') })
    expect(screen.getByRole('textbox', { name: 'Message body' })).toBe(body)
    expect(body.innerHTML).toBe(html)
    expect(editorRef.current?.getSelection()).toEqual(selection)
    expect(screen.getByRole('button', { name: 'Undo' })).toBeEnabled()
    expect(screen.getByRole('button', { name: 'Bold' })).toBeInTheDocument()
    expect(onChange).not.toHaveBeenCalled()
  })

  it('keeps undo for equivalent save acknowledgments but drops local history after a conflict reload', async () => {
    const { editorRef, rerender, onChange } = renderEditor()
    const body = await screen.findByRole('textbox', { name: '正文' })
    act(() => editorRef.current?.setSelection({ from: 1, to: 6 }))
    await userEvent.click(screen.getByRole('button', { name: '粗体' }))
    rerender('<p><b>Hello</b></p>')
    expect(screen.getByRole('button', { name: '撤销' })).toBeEnabled()
    expect(editorRef.current?.getSelection()).toEqual({ from: 1, to: 6 })
    await userEvent.click(screen.getByRole('button', { name: '撤销' }))
    expect(onChange).toHaveBeenLastCalledWith('<p>Hello</p>')
    await userEvent.click(screen.getByRole('button', { name: '斜体' }))
    expect(screen.getByRole('button', { name: '撤销' })).toBeEnabled()
    onChange.mockClear()
    rerender('<p>Remote version</p>')
    expect(editorRef.current?.getSelection()).toEqual({ from: 1, to: 1 })
    expect(screen.getByRole('button', { name: '撤销' })).toBeDisabled()
    expect(screen.getByRole('button', { name: '重做' })).toBeDisabled()
    fireEvent.keyDown(body, { key: 'z', ctrlKey: true })
    expect(body).toHaveTextContent('Remote version')
    expect(onChange).not.toHaveBeenCalled()
  })

  it('provides a keyboard-operable more menu and Escape restores the editor', async () => {
    const { onChange, editorRef } = renderEditor()
    const body = await screen.findByRole('textbox', { name: '正文' })
    act(() => editorRef.current?.setSelection({ from: 1, to: 6 }))
    await userEvent.click(screen.getByRole('button', { name: '更多格式' }))
    const menu = screen.getByRole('menu', { name: '更多正文格式' })
    act(() => within(menu).getByRole('menuitem', { name: '左对齐' }).focus())
    await userEvent.keyboard('{ArrowRight}{Enter}')
    expect(onChange).toHaveBeenLastCalledWith('<p data-align="center">Hello</p>')
    expect(screen.queryByRole('menu')).not.toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '更多格式' }))
    await userEvent.keyboard('{Escape}')
    expect(screen.queryByRole('menu')).not.toBeInTheDocument()
    await waitFor(() => expect(body).toHaveFocus())
  })

  it('changes paragraph styles and alignment while clear formatting preserves the heading', async () => {
    const { onChange, editorRef } = renderEditor()
    const body = await screen.findByRole('textbox', { name: '正文' })
    act(() => editorRef.current?.setSelection({ from: 1, to: 6 }))
    await userEvent.click(screen.getByRole('button', { name: '段落样式：正文' }))
    expect(screen.getByRole('menuitemradio', { name: '正文' })).toHaveFocus()
    await userEvent.keyboard('{ArrowDown}{ArrowDown}{Enter}')
    expect(onChange).toHaveBeenLastCalledWith('<h2>Hello</h2>')
    expect(screen.getByRole('button', { name: '段落样式：标题 2' })).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '居中对齐' }))
    expect(onChange).toHaveBeenLastCalledWith('<h2 data-align="center">Hello</h2>')
    expect(screen.getByRole('button', { name: '居中对齐' })).toHaveAttribute('aria-pressed', 'true')
    await userEvent.click(screen.getByRole('button', { name: '粗体' }))
    await userEvent.click(screen.getByRole('button', { name: '清除格式' }))
    expect(onChange).toHaveBeenLastCalledWith('<h2>Hello</h2>')
    expect(body).toHaveFocus()
    await userEvent.click(screen.getByRole('button', { name: '段落样式：标题 2' }))
    await userEvent.keyboard('{Home}{Enter}')
    expect(onChange).toHaveBeenLastCalledWith('<p>Hello</p>')
  })

  it('operates palettes by keyboard, combines colors and restores the exact editor selection', async () => {
    const { onChange, editorRef } = renderEditor()
    const body = await screen.findByRole('textbox', { name: '正文' })
    const range = { from: 2, to: 5 }
    act(() => editorRef.current?.setSelection(range))
    await userEvent.click(screen.getByRole('button', { name: '文字颜色' }))
    expect(screen.getByRole('menuitemradio', { name: '自动' })).toHaveFocus()
    await userEvent.keyboard('{ArrowRight}{ArrowRight}{Enter}')
    expect(onChange).toHaveBeenLastCalledWith('<p>H<span data-color="red">ell</span>o</p>')
    expect(body).toHaveFocus()
    expect(editorRef.current?.getSelection()).toEqual(range)
    await userEvent.click(screen.getByRole('button', { name: '文字颜色' }))
    expect(screen.getByRole('menuitemradio', { name: '红色' })).toHaveAttribute('aria-checked', 'true')
    expect(screen.getByRole('menuitemradio', { name: '红色' })).toHaveFocus()
    await userEvent.keyboard('{Escape}')
    expect(editorRef.current?.getSelection()).toEqual(range)
    await userEvent.click(screen.getByRole('button', { name: '高亮' }))
    await userEvent.keyboard('{ArrowDown}{Enter}')
    expect(body.querySelector('mark')).toHaveAttribute('data-highlight', 'yellow')
    expect(body.querySelector('span[data-color="red"]')).toHaveTextContent('ell')
    expect(body.querySelector('[style]')).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: '高亮' }))
    await userEvent.click(screen.getByRole('menuitemradio', { name: '无' }))
    expect(body.querySelector('mark')).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: '文字颜色' }))
    await userEvent.click(screen.getByRole('menuitemradio', { name: '自动' }))
    expect(onChange).toHaveBeenLastCalledWith('<p>Hello</p>')
  })

  it('discards stale palette ranges on reload and makes new controls read-only with the draft', async () => {
    const { editorRef, rerender, onChange } = renderEditor()
    await screen.findByRole('textbox', { name: '正文' })
    act(() => editorRef.current?.setSelection({ from: 1, to: 6 }))
    await userEvent.click(screen.getByRole('button', { name: '文字颜色' }))
    rerender('<h3 data-align="right"><span data-color="blue">Remote</span></h3>')
    expect(screen.queryByRole('menu')).not.toBeInTheDocument()
    expect(screen.getByRole('button', { name: '段落样式：标题 3' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '右对齐' })).toHaveAttribute('aria-pressed', 'true')
    await userEvent.click(screen.getByRole('button', { name: '高亮' }))
    rerender('<h3 data-align="right"><span data-color="blue">Remote</span></h3>', true)
    expect(screen.queryByRole('menu')).not.toBeInTheDocument()
    for (const name of ['段落样式：标题 3', '文字颜色', '高亮', '左对齐', '居中对齐', '右对齐']) {
      expect(screen.getByRole('button', { name })).toBeDisabled()
    }
    expect(onChange).not.toHaveBeenCalled()
  })

  it('does not forward send shortcuts or composing Enter from a palette', async () => {
    const { onChange } = renderEditor()
    await screen.findByRole('textbox', { name: '正文' })
    await userEvent.click(screen.getByRole('button', { name: '文字颜色' }))
    const selected = screen.getByRole('menuitemradio', { name: '自动' })
    const send = vi.fn()
    document.addEventListener('keydown', send)
    try {
      fireEvent.keyDown(selected, { key: 'Enter', ctrlKey: true })
      fireEvent.keyDown(selected, { key: 'Enter', metaKey: true })
      fireEvent.keyDown(selected, { key: 'Enter', isComposing: true, keyCode: 229 })
      expect(send).not.toHaveBeenCalled()
      expect(onChange).not.toHaveBeenCalled()
      expect(screen.getByRole('menu', { name: '文字颜色' })).toBeInTheDocument()
    } finally {
      document.removeEventListener('keydown', send)
    }
  })


  it('keeps pending bold, color and highlight when formatting an empty heading before typing', async () => {
    const { editorRef } = renderEditor('<p></p>')
    const body = await screen.findByRole('textbox', { name: '正文' })
    act(() => editorRef.current?.setSelection({ from: 1, to: 1 }))
    await userEvent.click(screen.getByRole('button', { name: '粗体' }))
    await userEvent.click(screen.getByRole('button', { name: '文字颜色' }))
    await userEvent.click(screen.getByRole('menuitemradio', { name: '红色' }))
    expect(screen.getByRole('button', { name: '粗体' })).toHaveAttribute('aria-pressed', 'true')
    await userEvent.click(screen.getByRole('button', { name: '高亮' }))
    await userEvent.click(screen.getByRole('menuitemradio', { name: '黄色' }))
    expect(body).toHaveFocus()
    await userEvent.click(screen.getByRole('button', { name: '段落样式：正文' }))
    await userEvent.click(screen.getByRole('menuitemradio', { name: '标题 2' }))
    await userEvent.click(screen.getByRole('button', { name: '居中对齐' }))
    // Tiptap exposes its editor on the mounted DOM element. Dispatch the same
    // text-input transaction as the schema tests; jsdom has no native editing.
    act(() => typeText((body as HTMLElement & { editor: Editor }).editor, 'Text'))
    expect(body.querySelector('h2')).toHaveAttribute('data-align', 'center')
    expect(body.querySelector('strong')).toHaveTextContent('Text')
    expect(body.querySelector('[data-color="red"]')).toHaveTextContent('Text')
    expect(body.querySelector('[data-highlight="yellow"]')).toHaveTextContent('Text')
    await userEvent.click(screen.getByRole('button', { name: '清除格式' }))
    act(() => typeText((body as HTMLElement & { editor: Editor }).editor, ' plain'))
    expect(body.querySelector('h2')).not.toHaveAttribute('data-align')
    expect(body.querySelector('h2')?.lastChild?.nodeType).toBe(Node.TEXT_NODE)
    expect(body.querySelector('h2')?.lastChild?.textContent).toBe(' plain')
    expect(body.querySelector('strong')).toHaveTextContent('Text')
  })

  it('applies font family and font size, handles mixed selections, and clears them cleanly', async () => {
    const { onChange, editorRef } = renderEditor('<p>Hello World</p>')
    const body = await screen.findByRole('textbox', { name: '正文' })
    const first = { from: 1, to: 6 }
    act(() => editorRef.current?.setSelection(first))

    await userEvent.click(screen.getByRole('button', { name: '字体：默认' }))
    expect(screen.getByRole('textbox', { name: '搜索字体' })).toHaveFocus()
    await userEvent.keyboard('{ArrowDown}{ArrowDown}{Enter}')
    expect(onChange).toHaveBeenLastCalledWith('<p><span data-font="serif">Hello</span> World</p>')
    expect(body).toHaveFocus()
    expect(editorRef.current?.getSelection()).toEqual(first)
    expect(screen.getByRole('button', { name: '字体：衬线（宋体）' })).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '字号：默认' }))
    expect(screen.getByRole('menuitemradio', { name: '默认' })).toHaveFocus()
    await userEvent.click(screen.getByRole('menuitemradio', { name: '20px' }))
    expect(body.querySelector('span[data-font="serif"]')).not.toBeNull()
    expect(body.querySelector('span[data-size="20"]')).toHaveTextContent('Hello')
    expect(body.querySelector('[style]')).toBeNull()
    expect(screen.getByRole('button', { name: '字号：20px' })).toBeInTheDocument()

    // Selecting across formatted and default text reports mixed state with nothing checked.
    act(() => editorRef.current?.setSelection({ from: 1, to: 12 }))
    expect(screen.getByRole('button', { name: '字体：多种字体' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '字号：多种字号' })).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '字号：多种字号' }))
    expect(screen.queryByRole('menuitemradio', { checked: true })).not.toBeInTheDocument()
    await userEvent.keyboard('{Escape}')
    expect(body).toHaveFocus()

    await userEvent.click(screen.getByRole('button', { name: '清除格式' }))
    expect(onChange).toHaveBeenLastCalledWith('<p>Hello World</p>')
    expect(screen.getByRole('button', { name: '字体：默认' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '字号：默认' })).toBeInTheDocument()
  })

  it('searches and applies installed system fonts and supports manual font names when unavailable', async () => {
    const installedClient = {
      listSystemFonts: vi.fn().mockResolvedValue([
        { family: 'FangSong', label: 'FangSong' },
        { family: 'Bad(Font)', label: 'Bad(Font)' },
        { family: 'FangSong_GB2312', label: '仿宋_GB2312' },
        { family: 'STFangsong', label: '华文仿宋' },
        { family: 'FZFangSong-Z02', label: '方正仿宋_GBK' },
      ]),
    } as unknown as MailxClient

    const { onChange, editorRef, unmount } = renderEditor('<p>Hello World</p>', false, installedClient)
    const body = await screen.findByRole('textbox', { name: '正文' })
    act(() => editorRef.current?.setSelection({ from: 1, to: 6 }))

    await userEvent.click(screen.getByRole('button', { name: '字体：默认' }))
    const search = screen.getByRole('textbox', { name: '搜索字体' })
    expect(search).toHaveFocus()
    expect(await screen.findByRole('menuitemradio', { name: '仿宋_GB2312' })).toBeInTheDocument()
    // Disallowed CSS keywords and unsafe family names are filtered out so no dead item appears.
    expect(screen.queryByRole('menuitemradio', { name: 'FangSong' })).not.toBeInTheDocument()
    expect(screen.queryByRole('menuitemradio', { name: 'Bad(Font)' })).not.toBeInTheDocument()

    // Searching Chinese matches both the FangSong preset and installed FangSong faces.
    await userEvent.type(search, '仿宋')
    expect(screen.getByRole('menuitemradio', { name: '仿宋' })).toBeInTheDocument()
    expect(screen.getByRole('menuitemradio', { name: '仿宋_GB2312' })).toBeInTheDocument()
    expect(screen.getByRole('menuitemradio', { name: '华文仿宋' })).toBeInTheDocument()
    expect(screen.getByRole('menuitemradio', { name: '方正仿宋_GBK' })).toBeInTheDocument()
    expect(screen.queryByRole('menuitemradio', { name: '等宽' })).not.toBeInTheDocument()

    await userEvent.click(screen.getByRole('menuitemradio', { name: '仿宋_GB2312' }))
    expect(onChange).toHaveBeenLastCalledWith('<p><span data-font="family:FangSong_GB2312">Hello</span> World</p>')
    expect(screen.getByRole('button', { name: '字体：仿宋_GB2312' })).toBeInTheDocument()
    const styledSpan = body.querySelector('span[data-font="family:FangSong_GB2312"]') as HTMLElement | null
    expect(styledSpan).not.toBeNull()
    expect(styledSpan?.style.fontFamily).toContain('FangSong_GB2312')

    // Searching by English family name matches its localized Chinese label.
    await userEvent.click(screen.getByRole('button', { name: '字体：仿宋_GB2312' }))
    await userEvent.type(screen.getByRole('textbox', { name: '搜索字体' }), 'STFangsong')
    expect(screen.getByRole('menuitemradio', { name: '华文仿宋' })).toBeInTheDocument()
    await userEvent.click(screen.getByRole('menuitemradio', { name: '华文仿宋' }))
    expect(onChange).toHaveBeenLastCalledWith('<p><span data-font="family:STFangsong">Hello</span> World</p>')
    expect(screen.getByRole('button', { name: '字体：华文仿宋' })).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '清除格式' }))
    expect(onChange).toHaveBeenLastCalledWith('<p>Hello World</p>')
    unmount()

    // Hosts without installed font enumeration (e.g. Web) still allow typing a font name.
    const emptyClient = { listSystemFonts: vi.fn().mockResolvedValue([]) } as unknown as MailxClient
    const web = renderEditor('<p></p>', false, emptyClient)
    const webBody = await screen.findByRole('textbox', { name: '正文' })
    act(() => web.editorRef.current?.setSelection({ from: 1, to: 1 }))

    await userEvent.click(screen.getByRole('button', { name: '字体：默认' }))
    await userEvent.type(screen.getByRole('textbox', { name: '搜索字体' }), 'LXGW WenKai')
    const customOption = screen.getByRole('menuitemradio', { name: '使用“LXGW WenKai”' })
    await userEvent.click(customOption)
    act(() => typeText((webBody as HTMLElement & { editor: Editor }).editor, '仿宋'))
    expect(webBody.querySelector('span[data-font="family:LXGW WenKai"]')).toHaveTextContent('仿宋')
    expect(screen.getByRole('button', { name: '字体：LXGW WenKai' })).toBeInTheDocument()

    // Searching an already-active unlisted font does not duplicate it or match the internal prefix.
    await userEvent.click(screen.getByRole('button', { name: '字体：LXGW WenKai' }))
    const activeSearch = screen.getByRole('textbox', { name: '搜索字体' })
    await userEvent.type(activeSearch, 'LXGW WenKai')
    expect(screen.getAllByRole('menuitemradio', { checked: true })).toHaveLength(1)
    expect(screen.queryByRole('menuitemradio', { name: '使用“LXGW WenKai”' })).not.toBeInTheDocument()
    await userEvent.clear(activeSearch)
    await userEvent.type(activeSearch, 'family')
    expect(screen.queryByRole('menuitemradio', { name: 'LXGW WenKai' })).not.toBeInTheDocument()
    await userEvent.keyboard('{Escape}')

    await userEvent.click(screen.getByRole('button', { name: '清除格式' }))
    act(() => typeText((webBody as HTMLElement & { editor: Editor }).editor, ' plain'))
    expect(webBody.querySelector('p')?.lastChild?.nodeType).toBe(Node.TEXT_NODE)
    expect(webBody.querySelector('p')?.lastChild?.textContent).toBe(' plain')
  })

  it('keeps pending font and size on an empty caret and clears them via clear formatting', async () => {
    const { editorRef } = renderEditor('<p></p>')
    const body = await screen.findByRole('textbox', { name: '正文' })
    act(() => editorRef.current?.setSelection({ from: 1, to: 1 }))

    await userEvent.click(screen.getByRole('button', { name: '字体：默认' }))
    await userEvent.click(screen.getByRole('menuitemradio', { name: '等宽' }))
    await userEvent.click(screen.getByRole('button', { name: '字号：默认' }))
    await userEvent.click(screen.getByRole('menuitemradio', { name: '18px' }))
    act(() => typeText((body as HTMLElement & { editor: Editor }).editor, 'Code'))
    expect(body.querySelector('span[data-font="mono"]')).toHaveTextContent('Code')
    expect(body.querySelector('span[data-size="18"]')).toHaveTextContent('Code')

    await userEvent.click(screen.getByRole('button', { name: '清除格式' }))
    act(() => typeText((body as HTMLElement & { editor: Editor }).editor, ' plain'))
    expect(body.querySelector('p')?.lastChild?.nodeType).toBe(Node.TEXT_NODE)
    expect(body.querySelector('p')?.lastChild?.textContent).toBe(' plain')
  })

  it('supports inline code, attribute-free code blocks, dividers, and list indent/outdent', async () => {
    const { onChange, editorRef } = renderEditor('<p>run test</p>')
    const body = await screen.findByRole('textbox', { name: '正文' })
    const editor = (body as HTMLElement & { editor: Editor }).editor

    // Inline code via toolbar, and Mod+Alt+C must stay untouched for the composer Cc shortcut.
    act(() => editorRef.current?.setSelection({ from: 1, to: 9 }))
    expect(key(editor, 'c', { ctrlKey: true, altKey: true }).defaultPrevented).toBe(false)
    await userEvent.click(screen.getByRole('button', { name: '行内代码' }))
    expect(onChange).toHaveBeenLastCalledWith('<p><code>run test</code></p>')
    expect(screen.getByRole('button', { name: '行内代码' })).toHaveAttribute('aria-pressed', 'true')

    // Code block toggle produces clean <pre><code> without language classes.
    await userEvent.click(screen.getByRole('button', { name: '代码块' }))
    expect(onChange).toHaveBeenLastCalledWith('<pre><code>run test</code></pre>')
    expect(body.querySelector('pre code')?.attributes.length).toBe(0)
    await userEvent.click(screen.getByRole('button', { name: '代码块' }))
    expect(onChange).toHaveBeenLastCalledWith('<p>run test</p>')

    // Divider dialog: pick the full-width style, then apply it.
    await userEvent.click(screen.getByRole('button', { name: '分隔线' }))
    await userEvent.click(await screen.findByRole('radio', { name: '整行分隔线' }))
    expect(body.querySelector('hr')).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: '应用' }))
    expect(body.querySelector('hr')).not.toBeNull()
    expect(body.querySelector<HTMLHRElement>('hr')?.style.width).toBe('')
    expect(editor.getHTML()).not.toContain('data-rule-width')

    // Tab indents the plain paragraph without moving focus; inside a list it nests and Shift+Tab lifts.
    // On an unindented plain paragraph, Increase indent is enabled (for block indent) while Decrease indent starts disabled.
    act(() => {
      editor.commands.setContent('<ul><li><p>one</p></li><li><p>two</p></li></ul><p>plain</p>')
      editor.commands.setTextSelection(editor.state.doc.content.size - 2)
    })
    expect(press(editor, 'Tab').defaultPrevented).toBe(true)
    expect(editor.getHTML()).toContain('<p data-indent="1">plain</p>')
    expect(screen.getByRole('button', { name: '增加缩进' })).toBeEnabled()
    expect(screen.getByRole('button', { name: '减少缩进' })).toBeEnabled()
    expect(press(editor, 'Tab', { shiftKey: true }).defaultPrevented).toBe(true)
    expect(editor.getHTML()).toContain('<p>plain</p>')
    expect(screen.getByRole('button', { name: '减少缩进' })).toBeDisabled()

    // On the first item of a list, sinking is unavailable while lifting out of the list remains available.
    act(() => editor.commands.setTextSelection(3))
    expect(screen.getByRole('button', { name: '增加缩进' })).toBeDisabled()
    expect(screen.getByRole('button', { name: '减少缩进' })).toBeEnabled()

    act(() => editor.commands.setTextSelection(10))
    expect(screen.getByRole('button', { name: '增加缩进' })).toBeEnabled()
    expect(key(editor, 'Tab').defaultPrevented).toBe(true)
    expect(editor.getHTML()).toContain('<ul><li><p>one</p><ul><li><p>two</p></li></ul></li></ul>')
    expect(key(editor, 'Tab', { shiftKey: true }).defaultPrevented).toBe(true)
    expect(editor.getHTML()).toContain('<ul><li><p>one</p></li><li><p>two</p></li></ul>')

    await userEvent.click(screen.getByRole('button', { name: '增加缩进' }))
    expect(editor.getHTML()).toContain('<ul><li><p>one</p><ul><li><p>two</p></li></ul></li></ul>')
    await userEvent.click(screen.getByRole('button', { name: '减少缩进' }))
    expect(editor.getHTML()).toContain('<ul><li><p>one</p></li><li><p>two</p></li></ul>')

    // Code block keyboard ergonomics: ArrowUp inserts paragraph above a leading code block,
    // ArrowDown exits after the last code block, and Mod+E toggles inline code.
    act(() => {
      editor.commands.setContent('<pre><code>abc</code></pre>')
      editor.commands.setTextSelection(1)
    })
    expect(key(editor, 'ArrowUp').defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<p></p><pre><code>abc</code></pre>')
    act(() => editor.commands.setTextSelection(editor.state.doc.content.size - 1))
    expect(key(editor, 'ArrowDown').defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<p></p><pre><code>abc</code></pre><p></p>')
    act(() => {
      editor.commands.setContent('<p>inline</p>')
      editor.commands.setTextSelection({ from: 1, to: 7 })
    })
    expect(key(editor, 'e', { ctrlKey: true }).defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<p><code>inline</code></p>')
  })

  it('supports paragraph and heading block indentation via toolbar, shortcuts, Backspace, clear formatting, and list conversion', async () => {
    renderEditor('<p>First</p><h2>Heading</h2>')
    const body = await screen.findByRole('textbox', { name: '正文' })
    const editor = (body as HTMLElement & { editor: Editor }).editor

    // Indent paragraph up to max 6 levels via toolbar, then outdent back to 0.
    act(() => editor.commands.setTextSelection(2))
    expect(screen.getByRole('button', { name: '减少缩进' })).toBeDisabled()
    for (let level = 1; level <= 6; level++) {
      await userEvent.click(screen.getByRole('button', { name: '增加缩进' }))
      expect(body.querySelector('p')).toHaveAttribute('data-indent', String(level))
    }
    expect(screen.getByRole('button', { name: '增加缩进' })).toBeDisabled()
    expect(screen.getByRole('button', { name: '减少缩进' })).toBeEnabled()

    await userEvent.click(screen.getByRole('button', { name: '减少缩进' }))
    expect(body.querySelector('p')).toHaveAttribute('data-indent', '5')

    // Mod+] / Mod+[ indent and outdent headings too.
    act(() => editor.commands.setTextSelection(10))
    expect(key(editor, ']', { ctrlKey: true }).defaultPrevented).toBe(true)
    expect(body.querySelector('h2')).toHaveAttribute('data-indent', '1')
    expect(key(editor, '[', { ctrlKey: true }).defaultPrevented).toBe(true)
    expect(body.querySelector('h2')).not.toHaveAttribute('data-indent')

    // Backspace at offset 0 of an indented paragraph decreases indent by 1 level.
    act(() => {
      editor.commands.setContent('<p data-indent="2">Alpha</p>')
      editor.commands.setTextSelection(1)
    })
    expect(key(editor, 'Backspace').defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<p data-indent="1">Alpha</p>')
    expect(key(editor, 'Backspace').defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<p>Alpha</p>')

    // Clear formatting resets data-indent alongside data-align and marks.
    act(() => {
      editor.commands.setContent('<p data-align="center" data-indent="3"><strong>Styled</strong></p>')
      editor.commands.selectAll()
    })
    await userEvent.click(screen.getByRole('button', { name: '清除格式' }))
    expect(editor.getHTML()).toBe('<p>Styled</p>')

    // Converting an indented paragraph into a list strips data-indent from the inner paragraph.
    act(() => {
      editor.commands.setContent('<p data-indent="2">Item</p>')
      editor.commands.setTextSelection(2)
    })
    await userEvent.click(screen.getByRole('button', { name: '无序列表' }))
    expect(editor.getHTML()).toBe('<ul><li><p>Item</p></li></ul>')
  })

  it('indents and outdents paragraphs with Tab / Shift+Tab, including multi-paragraph selections and undo/redo', async () => {
    const { onChange, editorRef, rerender } = renderEditor('<p>First</p><p>Second</p>')
    const body = await screen.findByRole('textbox', { name: '正文' })
    const editor = (body as HTMLElement & { editor: Editor }).editor

    act(() => editorRef.current?.setSelection({ from: 2, to: 2 }))
    expect(press(editor, 'Tab').defaultPrevented).toBe(true)
    expect(onChange).toHaveBeenLastCalledWith('<p data-indent="1">First</p><p>Second</p>')
    expect(press(editor, 'Tab').defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<p data-indent="2">First</p><p>Second</p>')
    expect(press(editor, 'Tab', { shiftKey: true }).defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<p data-indent="1">First</p><p>Second</p>')

    // Each Tab / Shift+Tab is its own history step, so undo and redo move one level at a time.
    await userEvent.click(screen.getByRole('button', { name: '撤销' }))
    expect(editor.getHTML()).toBe('<p data-indent="2">First</p><p>Second</p>')
    await userEvent.click(screen.getByRole('button', { name: '重做' }))
    expect(editor.getHTML()).toBe('<p data-indent="1">First</p><p>Second</p>')

    // A multi-paragraph selection updates every selected block and clamps at zero.
    act(() => editorRef.current?.setSelection({ from: 2, to: 11 }))
    expect(press(editor, 'Tab').defaultPrevented).toBe(true)
    expect(onChange).toHaveBeenLastCalledWith('<p data-indent="2">First</p><p data-indent="1">Second</p>')
    expect(press(editor, 'Tab', { shiftKey: true }).defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<p data-indent="1">First</p><p>Second</p>')
    expect(press(editor, 'Tab', { shiftKey: true }).defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<p>First</p><p>Second</p>')
    expect(press(editor, 'Tab', { shiftKey: true }).defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<p>First</p><p>Second</p>')

    // Saved draft HTML reopens with the same controlled indentation.
    rerender('<p data-indent="1">First</p><p data-indent="2">Second</p>')
    expect(editor.getHTML()).toBe('<p data-indent="1">First</p><p data-indent="2">Second</p>')
  })

  it('nests and lifts list items with Tab / Shift+Tab without inserting tab characters', async () => {
    const { onChange, editorRef } = renderEditor('<ul><li><p>one</p></li><li><p>two</p></li></ul>')
    const body = await screen.findByRole('textbox', { name: '正文' })
    const editor = (body as HTMLElement & { editor: Editor }).editor

    // A top-level first item cannot nest further, but Tab still keeps focus in the editor.
    act(() => editorRef.current?.setSelection({ from: 3, to: 3 }))
    expect(press(editor, 'Tab').defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<ul><li><p>one</p></li><li><p>two</p></li></ul>')

    act(() => editorRef.current?.setSelection({ from: 10, to: 10 }))
    expect(press(editor, 'Tab').defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<ul><li><p>one</p><ul><li><p>two</p></li></ul></li></ul>')
    expect(editor.getText()).not.toContain('\t')
    expect(body.querySelector('li [data-indent]')).toBeNull()
    expect(press(editor, 'Tab', { shiftKey: true }).defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<ul><li><p>one</p></li><li><p>two</p></li></ul>')
    expect(onChange).toHaveBeenLastCalledWith('<ul><li><p>one</p></li><li><p>two</p></li></ul>')
  })

  it('indents code block lines with spaces instead of tab characters, handles empty lines symmetrically, and spans adjacent code blocks', () => {
    const editor = engine('<pre><code>alpha\nbeta</code></pre>')
    editor.commands.setTextSelection({ from: 1, to: 11 })
    expect(key(editor, 'Tab').defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<pre><code>  alpha\n  beta</code></pre>')
    expect(editor.getText()).not.toContain('\t')
    expect(key(editor, 'Tab', { shiftKey: true }).defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<pre><code>alpha\nbeta</code></pre>')
    editor.commands.setTextSelection(4)
    expect(key(editor, 'Tab').defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<pre><code>alp  ha\nbeta</code></pre>')

    // Single-line Shift+Tab strips 1 space, 2 spaces, or a tab.
    for (const prefix of [' ', '  ', '\t']) {
      editor.commands.setContent(`<pre><code>${prefix}line</code></pre>`)
      editor.commands.setTextSelection(textEnd(editor, 'line'))
      expect(key(editor, 'Tab', { shiftKey: true }).defaultPrevented).toBe(true)
      expect(editor.getHTML()).toBe('<pre><code>line</code></pre>')
    }

    // Single-line partial selection indents the line start without overwriting selected text.
    editor.commands.setContent('<pre><code>alpha</code></pre>')
    editor.commands.setTextSelection({ from: 2, to: 5 })
    expect(key(editor, 'Tab').defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<pre><code>  alpha</code></pre>')
    expect(key(editor, 'Tab', { shiftKey: true }).defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<pre><code>alpha</code></pre>')

    // Multi-line selection with leading, middle, and trailing empty lines skips empty lines symmetrically.
    editor.commands.setContent('<pre><code>\nalpha\n\nbeta\n</code></pre>')
    editor.commands.selectAll()
    expect(key(editor, 'Tab').defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<pre><code>\n  alpha\n\n  beta\n</code></pre>')
    expect(key(editor, 'Tab', { shiftKey: true }).defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<pre><code>\nalpha\n\nbeta\n</code></pre>')

    // Cross-adjacent code blocks indent and outdent atomically in one undo step.
    editor.commands.setContent('<pre><code>alpha\nbeta</code></pre><pre><code>gamma\ndelta</code></pre>')
    editor.commands.setTextSelection({ from: 7, to: 18 })
    expect(key(editor, 'Tab').defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<pre><code>alpha\n  beta</code></pre><pre><code>  gamma\ndelta</code></pre>')
    expect(key(editor, 'Tab', { shiftKey: true }).defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<pre><code>alpha\nbeta</code></pre><pre><code>gamma\ndelta</code></pre>')
    editor.commands.undo()
    expect(editor.getHTML()).toBe('<pre><code>alpha\n  beta</code></pre><pre><code>  gamma\ndelta</code></pre>')
  })

  it('handles mixed list and paragraph selections consistently regardless of nesting depth', () => {
    const single = engine('<ul><li><p>one</p></li><li><p>two</p></li></ul><p>plain</p>')
    single.commands.setTextSelection({ from: textEnd(single, 'two') - 1, to: textEnd(single, 'plain') })
    expect(key(single, 'Tab').defaultPrevented).toBe(true)
    expect(single.getHTML()).not.toContain('data-indent')

    const nested = engine('<ul><li><p>one</p><ul><li><p>two</p></li></ul></li></ul><p>plain</p>')
    nested.commands.setTextSelection({ from: textEnd(nested, 'two') - 1, to: textEnd(nested, 'plain') })
    expect(key(nested, 'Tab').defaultPrevented).toBe(true)
    expect(nested.getHTML()).not.toContain('data-indent')

    single.commands.setContent('<ul><li><p>one</p></li><li><p>two</p></li></ul><p data-indent="1">plain</p>')
    single.commands.setTextSelection({ from: textEnd(single, 'two') - 1, to: textEnd(single, 'plain') })
    expect(key(single, 'Tab', { shiftKey: true }).defaultPrevented).toBe(true)
    expect(single.getHTML()).toContain('<p data-indent="1">plain</p>')

    nested.commands.setContent('<ul><li><p>one</p><ul><li><p>two</p></li></ul></li></ul><p data-indent="1">plain</p>')
    nested.commands.setTextSelection({ from: textEnd(nested, 'two') - 1, to: textEnd(nested, 'plain') })
    expect(key(nested, 'Tab', { shiftKey: true }).defaultPrevented).toBe(true)
    expect(nested.getHTML()).toContain('<p data-indent="1">plain</p>')
  })

  it('ignores Tab during IME composition without calling preventDefault, including inside lists without compositionStart', async () => {
    const { onChange, editorRef } = renderEditor('<p>composition</p>')
    const body = await screen.findByRole('textbox', { name: '正文' })
    const editor = (body as HTMLElement & { editor: Editor }).editor
    act(() => editorRef.current?.setSelection({ from: 3, to: 3 }))

    // Without a preceding compositionStart, neither isComposing nor keyCode 229 may preventDefault().
    const composingTab = key(editor, 'Tab', { isComposing: true })
    expect(composingTab.defaultPrevented).toBe(false)
    const imeKeyCodeTab = key(editor, 'Tab', { keyCode: 229 })
    expect(imeKeyCodeTab.defaultPrevented).toBe(false)

    fireEvent.compositionStart(body)
    const midCompTab = key(editor, 'Tab', { isComposing: true, keyCode: 229 })
    expect(midCompTab.defaultPrevented).toBe(false)
    fireEvent.compositionEnd(body)
    expect(onChange).not.toHaveBeenCalled()
    expect(editor.getHTML()).toBe('<p>composition</p>')

    // Inside a list item, downstream ListItem keymap must also leave IME Tab un-prevented.
    act(() => {
      editor.commands.setContent('<ul><li><p>one</p></li><li><p>two</p></li></ul>')
      editor.commands.setTextSelection(textEnd(editor, 'two'))
    })
    expect(press(editor, 'Tab', { isComposing: true }).defaultPrevented).toBe(false)
    expect(press(editor, 'Tab', { keyCode: 229 }).defaultPrevented).toBe(false)
    expect(editor.getHTML()).toBe('<ul><li><p>one</p></li><li><p>two</p></li></ul>')
  })

  it('ignores modified Tab shortcuts and clamps max indent level 6 without moving focus', async () => {
    renderEditor('<p data-indent="6">Max</p>')
    const body = await screen.findByRole('textbox', { name: '正文' })
    const editor = (body as HTMLElement & { editor: Editor }).editor
    act(() => editor.commands.setTextSelection(2))

    expect(press(editor, 'Tab', { ctrlKey: true }).defaultPrevented).toBe(false)
    expect(press(editor, 'Tab', { metaKey: true }).defaultPrevented).toBe(false)
    expect(press(editor, 'Tab', { altKey: true }).defaultPrevented).toBe(false)
    expect(editor.getHTML()).toBe('<p data-indent="6">Max</p>')

    expect(press(editor, 'Tab').defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<p data-indent="6">Max</p>')
  })

  it('keeps table Shift+Tab at cell (0,0) and Tab row append at the last cell inside MailBodyEditor, and shows Tab in the full toolbar tooltip', async () => {
    renderEditor('<table><tbody><tr><th><p>A</p></th><th><p>B</p></th></tr><tr><td><p>C</p></td><td><p>D</p></td></tr></tbody></table>')
    const body = await screen.findByRole('textbox', { name: '正文' })
    const editor = (body as HTMLElement & { editor: Editor }).editor

    // Cell (0,0): Shift+Tab stays trapped without escaping or altering the table.
    act(() => editor.commands.setTextSelection(textEnd(editor, 'A')))
    expect(press(editor, 'Tab', { shiftKey: true }).defaultPrevented).toBe(true)
    expect(editor.state.doc.firstChild?.childCount).toBe(2)

    // Last cell (1,1): Tab appends a third row.
    act(() => editor.commands.setTextSelection(textEnd(editor, 'D')))
    expect(press(editor, 'Tab').defaultPrevented).toBe(true)
    expect(editor.state.doc.firstChild?.childCount).toBe(3)

    // On a plain paragraph in the composer, the Increase indent tooltip includes Tab.
    act(() => {
      editor.commands.setContent('<p>Hello</p>')
      editor.commands.setTextSelection(2)
    })
    await userEvent.hover(screen.getByRole('button', { name: '增加缩进' }))
    expect(await screen.findByText(/Tab/, { selector: '[data-slot=tooltip-content]' })).toBeInTheDocument()
  })

  it('keeps native Tab focus navigation on toolbar controls, locked drafts and non-composer editors', async () => {
    const { rerender } = renderEditor('<p>Hello</p>')
    const body = await screen.findByRole('textbox', { name: '正文' })
    const editor = (body as HTMLElement & { editor: Editor }).editor
    const toolbarTab = new KeyboardEvent('keydown', { key: 'Tab', bubbles: true, cancelable: true })
    screen.getByRole('button', { name: '粗体' }).dispatchEvent(toolbarTab)
    expect(toolbarTab.defaultPrevented).toBe(false)

    rerender('<p>Hello</p>', true)
    expect(press(editor, 'Tab').defaultPrevented).toBe(false)
    expect(editor.getHTML()).toBe('<p>Hello</p>')

    const nonComposer = new Editor({ ...mailEditorOptions(null, null, { tabIndent: false }), content: '<p>Hello</p>' })
    editors.push(nonComposer)
    nonComposer.commands.setTextSelection(2)
    expect(key(nonComposer, 'Tab').defaultPrevented).toBe(false)
    expect(key(nonComposer, 'Tab', { shiftKey: true }).defaultPrevented).toBe(false)
    expect(nonComposer.getHTML()).toBe('<p>Hello</p>')
  })

  it('toggles a first-line indent on paragraphs only, and clears it with Backspace or clear formatting', async () => {
    renderEditor('<p>First</p><h2>Heading</h2>')
    const body = await screen.findByRole('textbox', { name: '正文' })
    const editor = (body as HTMLElement & { editor: Editor }).editor

    act(() => editor.commands.setTextSelection(2))
    const toggle = screen.getByRole('button', { name: '首行缩进' })
    expect(toggle).toHaveAttribute('aria-pressed', 'false')
    await userEvent.click(toggle)
    expect(body.querySelector('p')).toHaveAttribute('data-first-indent', '1')
    expect(toggle).toHaveAttribute('aria-pressed', 'true')
    await userEvent.click(toggle)
    expect(body.querySelector('p')).not.toHaveAttribute('data-first-indent')

    // A heading takes no first-line indent.
    act(() => editor.commands.setTextSelection(10))
    expect(screen.getByRole('button', { name: '首行缩进' })).toBeDisabled()

    // Backspace at offset 0 removes the first-line indent before the block indent.
    act(() => {
      editor.commands.setContent('<p data-first-indent="1" data-indent="1">Alpha</p>')
      editor.commands.setTextSelection(1)
    })
    expect(key(editor, 'Backspace').defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<p data-indent="1">Alpha</p>')
    expect(key(editor, 'Backspace').defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<p>Alpha</p>')

    // Clear formatting resets it alongside the other block attributes.
    act(() => {
      editor.commands.setContent('<p data-first-indent="1"><strong>Styled</strong></p>')
      editor.commands.selectAll()
    })
    await userEvent.click(screen.getByRole('button', { name: '清除格式' }))
    expect(editor.getHTML()).toBe('<p>Styled</p>')
  })

  it('inserts a short light-blue divider, switches its length and changes its colour', async () => {
    renderEditor('<p>Hello</p>')
    const body = await screen.findByRole('textbox', { name: '正文' })
    const editor = (body as HTMLElement & { editor: Editor }).editor

    // Picking a style or colour only changes the draft; nothing is inserted until 应用.
    act(() => editor.commands.setTextSelection(3))
    await userEvent.click(screen.getByRole('button', { name: '分隔线' }))
    const shortChoice = await screen.findByRole('radio', { name: '短分隔线' })
    expect(shortChoice).toHaveAttribute('aria-checked', 'true')
    await userEvent.click(shortChoice)
    // Choosing an option moves focus with the selection, so only the checked item looks selected.
    fireEvent.click(screen.getByRole('radio', { name: '浅蓝' }))
    expect(screen.getByRole('radio', { name: '浅蓝' })).toHaveFocus()
    expect(body.querySelector('hr')).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: '应用' }))
    const rule = body.querySelector('hr')!
    // The line's own length and colour are applied through the CSSOM, not a style attribute.
    expect(rule.style.width).toBe('210px')
    expect(rule.style.borderTopColor).toBe('rgb(181, 196, 223)')
    expect(rule.style.borderTopWidth).toBe('1px')
    expect(editor.getHTML()).toContain('<hr data-rule-color="#b5c4df" data-rule-width="210px" data-rule-height="1px">')

    let rulePos = -1
    editor.state.doc.descendants((node, pos) => { if (node.type.name === 'horizontalRule') rulePos = pos })
    act(() => { editor.commands.setNodeSelection(rulePos) })
    await userEvent.click(screen.getByRole('button', { name: '分隔线' }))
    expect(await screen.findByRole('radio', { name: '短分隔线' })).toHaveAttribute('aria-checked', 'true')
    await userEvent.click(screen.getByRole('radio', { name: '整行分隔线' }))
    await userEvent.click(screen.getByRole('button', { name: '应用' }))
    expect(editor.getHTML()).toContain('data-rule-color="#b5c4df"')
    expect(editor.getHTML()).not.toContain('data-rule-width')
    expect(body.querySelector('hr')?.style.width).toBe('')

    // Switching to a preset colour or a custom colour updates the selected rule.
    await userEvent.click(screen.getByRole('button', { name: '分隔线' }))
    await userEvent.click(await screen.findByRole('radio', { name: '红色' }))
    await userEvent.click(screen.getByRole('button', { name: '应用' }))
    expect(editor.getHTML()).toContain('data-rule-color="#dc2626"')
    await userEvent.click(screen.getByRole('button', { name: '分隔线' }))
    fireEvent.change(await screen.findByLabelText('自定义颜色'), { target: { value: '#123456' } })
    await userEvent.click(screen.getByRole('button', { name: '应用' }))
    expect(editor.getHTML()).toContain('data-rule-color="#123456"')
    expect(body.querySelector('hr')?.style.borderTopColor).toBe('rgb(18, 52, 86)')
  })

  it('selects a divider by clicking it and changes it in place from the dialog', async () => {
    renderEditor('<p>Before</p><hr data-rule-color="#b5c4df" data-rule-width="210px" data-rule-height="1px"><p>After</p>')
    const body = await screen.findByRole('textbox', { name: '正文' })
    const editor = (body as HTMLElement & { editor: Editor }).editor

    fireEvent.mouseDown(body.querySelector('hr')!)
    expect(editor.isActive('horizontalRule')).toBe(true)

    await userEvent.click(screen.getByRole('button', { name: '分隔线' }))
    expect(await screen.findByRole('radio', { name: '短分隔线' })).toHaveAttribute('aria-checked', 'true')
    expect(screen.getByRole('radio', { name: '浅蓝' })).toHaveAttribute('aria-checked', 'true')
    await userEvent.click(screen.getByRole('radio', { name: '整行分隔线' }))
    fireEvent.change(screen.getByLabelText('自定义颜色'), { target: { value: '#000000' } })
    await userEvent.click(screen.getByRole('button', { name: '应用' }))

    // The existing line is updated rather than a second divider being added.
    expect(body.querySelectorAll('hr')).toHaveLength(1)
    expect(editor.getHTML()).toContain('data-rule-color="#000000"')
    expect(editor.getHTML()).not.toContain('data-rule-width')
  })

  it('detects clipboard file paste candidates while leaving rich HTML and plain text untouched', () => {
    const data = ({
      files = [] as File[],
      types = [] as string[],
      html = '',
      text = '',
    } = {}) => ({
      files,
      types,
      getData: (mime: string) => (mime === 'text/html' ? html : mime === 'text/plain' ? text : ''),
    }) as unknown as DataTransfer

    const png = new File([new Uint8Array([1, 2])], 'shot.png', { type: 'image/png' })
    const pdf = new File([new Uint8Array([3, 4])], 'report.pdf', { type: 'application/pdf' })

    expect(clipboardMayContainFiles(null, true)).toBe(false)
    // Rich HTML & spreadsheet table paste (even with preview image) stay HTML paste.
    expect(clipboardMayContainFiles(data({ html: '<p>Hello</p>', text: 'Hello' }), true)).toBe(false)
    expect(clipboardMayContainFiles(data({ files: [png], types: ['Files', 'text/html'], html: '<table><tr><td>1</td></tr></table>' }), true)).toBe(false)
    // Ordinary plain text stays synchronous text paste.
    expect(clipboardMayContainFiles(data({ types: ['text/plain'], text: 'plain text' }), true)).toBe(false)
    // Clipboard files, Files / text/uri-list types (even if Finder also populates text/plain filename) are detected.
    expect(clipboardMayContainFiles(data({ files: [pdf], types: ['Files'] }), false)).toBe(true)
    expect(clipboardMayContainFiles(data({ types: ['Files', 'text/plain'], text: 'report.pdf' }), false)).toBe(true)
    expect(clipboardMayContainFiles(data({ types: ['text/uri-list', 'text/plain'], text: 'report.pdf' }), false)).toBe(true)
    // Empty text/html + text/plain triggers OS clipboard check on desktop (Windows Explorer CF_HDROP), not on web.
    expect(clipboardMayContainFiles(data(), true)).toBe(true)
    expect(clipboardMayContainFiles(data(), false)).toBe(false)
  })

  it('routes file paste to onPasteClipboard without intercepting rich HTML or plain text paste', async () => {
    const onPasteClipboard = vi.fn()
    const onChange = vi.fn()
    render(<TooltipProvider><MailBodyEditor value="<p>Start</p>" onChange={onChange} onPasteClipboard={onPasteClipboard} /></TooltipProvider>)
    const body = await screen.findByRole('textbox', { name: '正文' })

    const plainEvent = new Event('paste', { bubbles: true, cancelable: true })
    Object.defineProperty(plainEvent, 'clipboardData', {
      value: { files: [], types: ['text/plain'], getData: (type: string) => (type === 'text/plain' ? ' hello' : '') },
    })
    act(() => { body.dispatchEvent(plainEvent) })
    expect(onPasteClipboard).not.toHaveBeenCalled()

    const htmlEvent = new Event('paste', { bubbles: true, cancelable: true })
    Object.defineProperty(htmlEvent, 'clipboardData', {
      value: {
        files: [new File([new Uint8Array([1])], 'table.png', { type: 'image/png' })],
        types: ['Files', 'text/html'],
        getData: (type: string) => (type === 'text/html' ? '<table><tr><td>A</td></tr></table>' : ''),
      },
    })
    act(() => { body.dispatchEvent(htmlEvent) })
    expect(onPasteClipboard).not.toHaveBeenCalled()

    const pdf = new File([new Uint8Array([1, 2, 3])], 'doc.pdf', { type: 'application/pdf' })
    const fileEvent = new Event('paste', { bubbles: true, cancelable: true })
    Object.defineProperty(fileEvent, 'clipboardData', {
      value: { files: [pdf], types: ['Files'], getData: () => '' },
    })
    act(() => { body.dispatchEvent(fileEvent) })
    expect(fileEvent.defaultPrevented).toBe(true)
    expect(onPasteClipboard).toHaveBeenCalledWith([pdf])
  })

  it('ignores Backspace, Delete, Enter, Escape, and Mod+K during IME composition without calling preventDefault', async () => {
    const cases = [
      { html: '<p data-indent="2" data-first-indent="1">ni hao</p>', pos: 1 },
      { html: '<ul><li><p>one</p></li></ul>', pos: 3 },
      { html: '<pre><code></code></pre>', pos: 1 },
      { html: '<table><tbody><tr><td><p>A</p></td></tr></tbody></table>', pos: 4 },
    ]
    const imeKeys: Array<[string, number]> = [
      ['Backspace', 8],
      ['Delete', 46],
      ['Enter', 13],
      ['Escape', 27],
    ]
    for (const sample of cases) {
      const editor = engine(sample.html)
      editor.commands.setTextSelection(sample.pos)
      for (const [keyName, nativeKeyCode] of imeKeys) {
        expect(key(editor, keyName, { isComposing: true, keyCode: nativeKeyCode }).defaultPrevented).toBe(false)
        expect(key(editor, keyName, { keyCode: 229 }).defaultPrevented).toBe(false)
      }
      fireEvent.compositionStart(editor.view.dom)
      for (const [keyName, nativeKeyCode] of imeKeys) {
        expect(key(editor, keyName, { isComposing: true, keyCode: nativeKeyCode }).defaultPrevented).toBe(false)
        expect(key(editor, keyName, { isComposing: true, keyCode: 229 }).defaultPrevented).toBe(false)
      }
      fireEvent.compositionEnd(editor.view.dom)
      expect(editor.getHTML()).toBe(sample.html)
    }

    // RichFragmentEditor schema (tables: false, tabIndent: false) inherits the same IME guard.
    const fragmentEditor = new Editor({ ...mailEditorOptions(null, null, { tables: false, tabIndent: false }), content: '<p data-indent="2">ni hao</p>' })
    editors.push(fragmentEditor)
    fragmentEditor.commands.setTextSelection(1)
    expect(key(fragmentEditor, 'Backspace', { isComposing: true, keyCode: 8 }).defaultPrevented).toBe(false)
    expect(fragmentEditor.getHTML()).toBe('<p data-indent="2">ni hao</p>')

    // Mod+K during composition must not open the link popup or preventDefault.
    const rendered = renderEditor('<p>link</p>')
    const body = await screen.findByRole('textbox', { name: '正文' })
    const mountedEditor = (body as HTMLElement & { editor: Editor }).editor
    act(() => {
      fireEvent.compositionStart(body)
    })
    expect(press(mountedEditor, 'k', { ctrlKey: true, isComposing: true, keyCode: 229 }).defaultPrevented).toBe(false)
    expect(screen.queryByRole('dialog')).toBeNull()
    act(() => { fireEvent.compositionEnd(body) })
    rendered.unmount()

    // A WebView composition-ending keydown (isComposing: false, keyCode: 229) must not trigger
    // Backspace/Enter editor commands, while a subsequent normal Backspace still works.
    const editor = engine('<p data-indent="2">ni hao</p>')
    editor.commands.setTextSelection(1)
    fireEvent.compositionStart(editor.view.dom)
    expect(key(editor, 'Backspace', { isComposing: false, keyCode: 229 }).defaultPrevented).toBe(false)
    expect(editor.getHTML()).toBe('<p data-indent="2">ni hao</p>')

    fireEvent.compositionStart(editor.view.dom)
    expect(key(editor, 'Enter', { isComposing: false, keyCode: 229 }).defaultPrevented).toBe(false)
    expect(editor.getHTML()).toBe('<p data-indent="2">ni hao</p>')

    expect(key(editor, 'Backspace', { isComposing: false, keyCode: 8 }).defaultPrevented).toBe(true)
    expect(editor.getHTML()).toBe('<p data-indent="1">ni hao</p>')
  })

  it('guards domSel.sync against Selection.collapse during active composition and reconciles on every exit path', async () => {
    const { onChange } = renderEditor('<p></p>')
    const body = await screen.findByRole('textbox', { name: '正文' })
    const editor = (body as HTMLElement & { editor: Editor }).editor
    act(() => { body.focus() })

    const domSel = (editor.view as unknown as { domSel?: { sync: (force?: boolean) => void; synced?: boolean } }).domSel
    expect(domSel).toBeDefined()
    expect(Object.prototype.hasOwnProperty.call(domSel, 'sync')).toBe(true)

    const originalCollapse = Selection.prototype.collapse
    const collapseSpy = vi.spyOn(Selection.prototype, 'collapse')
    const extendSpy = vi.spyOn(Selection.prototype, 'extend')
    const addRangeSpy = vi.spyOn(Selection.prototype, 'addRange')
    try {
      const placeCaret = (node: Node, offset: number) => {
        const sel = window.getSelection()
        if (sel) originalCollapse.call(sel, node, offset)
      }

      // 1. Even when starting composition with storedMarks (leaving cursorWrapper set
      // before the first updateStateInner), forced domSel.sync(true) must not call Selection.collapse.
      act(() => {
        editor.commands.setBold()
        fireEvent.compositionStart(body)
      })
      collapseSpy.mockClear()
      extendSpy.mockClear()
      addRangeSpy.mockClear()
      act(() => { domSel!.sync(true) })
      expect(editor.view.composing).toBe(true)
      expect(collapseSpy).not.toHaveBeenCalled()
      expect(extendSpy).not.toHaveBeenCalled()
      expect(addRangeSpy).not.toHaveBeenCalled()
      act(() => {
        fireEvent.compositionEnd(body)
        editor.commands.unsetBold()
      })
      await act(async () => { await new Promise((resolve) => setTimeout(resolve, 30)) })

      // 2. Plain-text Weasel/TSF Backspace two-step update plus forced selection sync
      // (chromeKludge forceSelUpdate=true and state.selection diverging from transient DOM caret at 0).
      act(() => { fireEvent.compositionStart(body) })
      collapseSpy.mockClear()
      extendSpy.mockClear()
      addRangeSpy.mockClear()

      const paragraph = body.querySelector('p')!
      const preeditNode = document.createTextNode('ni hao')
      paragraph.replaceChildren(preeditNode)
      placeCaret(preeditNode, preeditNode.length)
      await act(async () => { await Promise.resolve() })

      expect(press(editor, 'Backspace', { isComposing: true, keyCode: 229 }).defaultPrevented).toBe(false)
      paragraph.replaceChildren()
      placeCaret(paragraph, 0)
      await act(async () => { await Promise.resolve() })

      const shortenedNode = document.createTextNode('ni ha')
      paragraph.replaceChildren(shortenedNode)
      placeCaret(shortenedNode, 0)
      await act(async () => { await Promise.resolve() })

      // Explicitly force both a state-vs-DOM selection mismatch and domSel.sync(true) mid-composition;
      // without MailImeCompositionGuard this directly invokes Selection.prototype.collapse.
      act(() => {
        editor.commands.setTextSelection(6)
        domSel!.sync(true)
      })

      expect(editor.view.composing).toBe(true)
      expect(collapseSpy).not.toHaveBeenCalled()
      expect(extendSpy).not.toHaveBeenCalled()
      expect(addRangeSpy).not.toHaveBeenCalled()
      expect(editor.getHTML()).toBe('<p>ni ha</p>')

      // Commit final CJK text and end composition normally.
      shortenedNode.nodeValue = '你好'
      placeCaret(shortenedNode, shortenedNode.length)
      await act(async () => {
        fireEvent.compositionEnd(body)
        await new Promise((resolve) => setTimeout(resolve, 45))
      })

      expect(editor.view.composing).toBe(false)
      expect(editor.getHTML()).toBe('<p>你好</p>')
      expect(onChange).toHaveBeenLastCalledWith('<p>你好</p>')

      // Normal programmatic selection syncing resumes after composition ends.
      collapseSpy.mockClear()
      act(() => { editor.commands.setTextSelection(1) })
      expect(collapseSpy).toHaveBeenCalled()

      // 3. Missed compositionend followed by non-composing keydown releases deferredSync cleanly.
      act(() => {
        fireEvent.compositionStart(body)
        domSel!.sync(true)
      })
      expect(editor.view.composing).toBe(true)
      collapseSpy.mockClear()
      act(() => {
        key(editor, 'ArrowRight', { isComposing: false, keyCode: 39 })
      })
      expect(editor.view.composing).toBe(false)
      act(() => { editor.commands.setTextSelection(2) })
      expect(collapseSpy).toHaveBeenCalled()

      // 4. Pointer/contextmenu exit during composition also releases deferredSync cleanly.
      act(() => {
        fireEvent.compositionStart(body)
        domSel!.sync(true)
        fireEvent.contextMenu(body)
      })
      expect(editor.view.composing).toBe(false)
    } finally {
      collapseSpy.mockRestore()
      extendSpy.mockRestore()
      addRangeSpy.mockRestore()
    }
  })

  it('defers external value reloads and filled-variable highlight removal across compositionend, non-compositionend exits, and readOnly transitions', async () => {
    vi.useFakeTimers()
    try {
      const { onChange, rerender } = renderEditor('<p><span data-mailx-filled="">张三</span>，您好</p>')
      const body = screen.getByRole('textbox', { name: '正文' })
      const editor = (body as HTMLElement & { editor: Editor }).editor

      act(() => { fireEvent.compositionStart(body) })
      rerender('<p>external reload</p>')

      // While composing (and editable), external value reloads must not clobber the active composition.
      expect(editor.getHTML()).toBe('<p><span data-mailx-filled="" class="mail-filled-variable">张三</span>，您好</p>')

      // Even if the 1600ms filled-variable highlight timer fires mid-composition, marks stay untouched.
      act(() => { vi.advanceTimersByTime(1700) })
      expect(editor.getHTML()).toBe('<p><span data-mailx-filled="" class="mail-filled-variable">张三</span>，您好</p>')

      // Even if an edit fires while deferredExternalValue is pending before compositionend settles,
      // onChange must not echo superseded local text and erase the queued conflict reload.
      onChange.mockClear()
      act(() => {
        editor.view.dispatch(editor.state.tr.insertText('X', 1, 1))
      })
      expect(onChange).not.toHaveBeenCalled()

      // Once composition ends and ProseMirror settles, the deferred external value applies cleanly.
      act(() => {
        fireEvent.compositionEnd(body)
        vi.advanceTimersByTime(45)
      })
      expect(editor.getHTML()).toBe('<p>external reload</p>')

      // Non-compositionend exit (missed compositionend + non-composing keydown) also flushes
      // deferred external value reload and filled-variable highlight cleanup.
      rerender('<p><span data-mailx-filled="">李四</span></p>')
      act(() => {
        fireEvent.compositionStart(body)
        vi.advanceTimersByTime(1700)
      })
      expect(editor.getHTML()).toContain('data-mailx-filled')
      act(() => {
        key(editor, 'a', { isComposing: false, keyCode: 65 })
        vi.advanceTimersByTime(10)
      })
      expect(editor.view.composing).toBe(false)
      expect(editor.getHTML()).not.toContain('data-mailx-filled')

      // Locking (readOnly: true) mid-composition cleanly exits composition, applies deferred reload,
      // and unlocking retries any deferred filled-variable highlight cleanup.
      rerender('<p><span data-mailx-filled="">王五</span></p>')
      act(() => {
        fireEvent.compositionStart(body)
        vi.advanceTimersByTime(1700)
      })
      expect(editor.getHTML()).toContain('data-mailx-filled')
      rerender('<p><span data-mailx-filled="">王五</span></p>', true)
      expect(editor.view.composing).toBe(false)
      expect(editor.getHTML()).toContain('data-mailx-filled')
      rerender('<p><span data-mailx-filled="">王五</span></p>', false)
      expect(editor.getHTML()).toBe('<p>王五</p>')
      // Equivalent canonicalized HTML (e.g. <b> vs <strong>) arriving mid-composition must NOT
      // defer a fake reload or suppress onChange for subsequent edits in the same composition.
      rerender('<p><strong>hi</strong></p>')
      onChange.mockClear()
      act(() => { fireEvent.compositionStart(body) })
      rerender('<p><b>hi</b></p>')
      act(() => {
        editor.view.dispatch(editor.state.tr.insertText('!', 3, 3))
      })
      expect(onChange).toHaveBeenLastCalledWith('<p><strong>hi!</strong></p>')
      act(() => {
        fireEvent.compositionEnd(body)
        vi.advanceTimersByTime(45)
      })
      expect(editor.getHTML()).toBe('<p><strong>hi!</strong></p>')
    } finally {
      vi.useRealTimers()
    }
  })

})
