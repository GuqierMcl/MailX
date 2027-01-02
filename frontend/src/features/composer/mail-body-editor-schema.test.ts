import { Editor } from '@tiptap/core'
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import type { DraftAttachmentSummary } from '@/generated/accounts'
import { filterClipboardHtml, mailEditorOptions } from './mail-body-editor-schema'
import { extractSignatureBlock } from './draft-html'
import { InlineImageController } from './inline-image'
import {
  MAIL_COLORS, MAIL_FONT_SIZES, MAIL_FONTS, MAIL_HIGHLIGHTS,
  type MailColor, type MailFont, type MailFontSize, type MailHighlight, type MailTextAlign,
} from './mail-body-format'
import { selectionMarkState } from './mail-body-format-extensions'

const editors: Editor[] = []
beforeAll(() => {
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList
  Range.prototype.getBoundingClientRect = () => new DOMRect()
})
afterEach(() => { editors.splice(0).forEach((editor) => editor.destroy()) })

function engine(content = '<p></p>') {
  const editor = new Editor({ ...mailEditorOptions(), content })
  editors.push(editor)
  return editor
}

function key(editor: Editor, value: string, modifiers: KeyboardEventInit = {}) {
  const event = new KeyboardEvent('keydown', { key: value, bubbles: true, cancelable: true, ...modifiers })
  editor.view.dom.dispatchEvent(event)
  return event
}

function typeText(editor: Editor, text: string) {
  for (const character of text) {
    const { from, to } = editor.state.selection
    const handled = editor.view.someProp('handleTextInput', (handler) => handler(editor.view, from, to, character, () => editor.state.tr.insertText(character, from, to)))
    if (!handled) editor.view.dispatch(editor.state.tr.insertText(character, from, to))
  }
}

describe('heading, alignment and palette mail schema', () => {
  it('supports three heading levels through shortcuts and Markdown input rules', () => {
    const editor = engine('<p>Title</p>')
    for (const level of [1, 2, 3] as const) {
      expect(key(editor, String(level), { ctrlKey: true, altKey: true }).defaultPrevented).toBe(true)
      expect(editor.getHTML()).toBe(`<h${level}>Title</h${level}>`)
    }
    expect(editor.commands.setHeading({ level: 4 })).toBe(false)
    expect(editor.commands.setParagraph()).toBe(true)
    expect(editor.getHTML()).toBe('<p>Title</p>')
    for (const level of [1, 2, 3]) {
      editor.commands.setContent('<p></p>')
      editor.commands.setTextSelection(1)
      typeText(editor, `${'#'.repeat(level)} 标题`)
      expect(editor.getHTML()).toBe(`<h${level}>标题</h${level}>`)
    }
  })

  it('only imports h1–h3 as heading nodes and excludes unsupported heading levels', () => {
    const editor = engine('<h1>One</h1><h2>Two</h2><h3>Three</h3><h4>Four</h4><h5>Five</h5><h6>Six</h6>')
    expect(editor.getHTML()).toBe('<h1>One</h1><h2>Two</h2><h3>Three</h3><p>Four</p><p>Five</p><p>Six</p>')
  })

  it('aligns all selected paragraphs and headings including nested list/quote content, with left represented by no attribute', () => {
    const editor = engine('<h2>Title</h2><p>Body</p><ul><li><p>Item</p></li></ul><blockquote><p>Quote</p></blockquote>')
    editor.commands.selectAll()
    expect(editor.commands.setMailTextAlign('center')).toBe(true)
    expect(editor.getHTML()).toBe('<h2 data-align="center">Title</h2><p data-align="center">Body</p><ul><li><p data-align="center">Item</p></li></ul><blockquote><p data-align="center">Quote</p></blockquote>')
    expect(editor.commands.setMailTextAlign('right')).toBe(true)
    expect(editor.getHTML()).not.toContain('center')
    expect(editor.getHTML().match(/data-align="right"/g)).toHaveLength(4)
    expect(editor.commands.setMailTextAlign('justify' as MailTextAlign)).toBe(false)
    expect(editor.commands.setMailTextAlign('left')).toBe(true)
    expect(editor.getHTML()).not.toContain('data-align')
    editor.commands.setTextSelection(2)
    editor.commands.setMailTextAlign('center')
    expect(editor.commands.unsetMailTextAlign()).toBe(true)
    expect(editor.getHTML()).not.toContain('data-align')
  })

  it('keeps alignment when switching a single paragraph to a heading and never binds alignment shortcuts', () => {
    const editor = engine('<p data-align="right">Text</p>')
    editor.commands.setTextSelection(2)
    editor.commands.setHeading({ level: 2 })
    expect(editor.getHTML()).toBe('<h2 data-align="right">Text</h2>')
    for (const character of ['L', 'E', 'R']) {
      expect(key(editor, character, { ctrlKey: true, shiftKey: true }).defaultPrevented).toBe(false)
    }
    expect(editor.getHTML()).toBe('<h2 data-align="right">Text</h2>')
  })

  it('preserves pending typing marks when alignment changes and respects an explicit clear-format chain', () => {
    const editor = engine()
    editor.chain().toggleBold().setMailColor('red').setMailHighlight('yellow').run()
    editor.commands.setMailTextAlign('center')
    editor.commands.insertContent('Text')
    expect(editor.getHTML()).toBe('<p data-align="center"><strong><span data-color="red"><mark data-highlight="yellow">Text</mark></span></strong></p>')
    editor.chain().unsetAllMarks().command(({ tr }) => { tr.setStoredMarks([]); return true }).unsetMailTextAlign().run()
    editor.commands.insertContent(' plain')
    expect(editor.getHTML()).toBe('<p><strong><span data-color="red"><mark data-highlight="yellow">Text</mark></span></strong> plain</p>')
  })

  it('layers palette color and highlight with existing marks and removes each independently', () => {
    const editor = engine('<p><strong><a href="https://example.com">Text</a></strong></p>')
    editor.commands.selectAll()
    expect(editor.commands.setMailColor('red')).toBe(true)
    expect(editor.commands.setMailHighlight('yellow')).toBe(true)
    expect(editor.getAttributes('mailColor')).toEqual({ color: 'red' })
    expect(editor.getAttributes('mailHighlight')).toEqual({ highlight: 'yellow' })
    const html = editor.getHTML()
    expect(html).toContain('<span data-color="red">')
    expect(html).toContain('<mark data-highlight="yellow">')
    expect(html).toContain('<strong>')
    expect(html).toContain('<a href="https://example.com">')
    expect(html).not.toContain('style=')
    expect(editor.commands.unsetMailColor()).toBe(true)
    expect(editor.getHTML()).not.toContain('<span')
    expect(editor.getHTML()).toContain('data-highlight="yellow"')
    expect(editor.commands.unsetMailHighlight()).toBe(true)
    expect(editor.getHTML()).not.toContain('<mark')
    expect(editor.getHTML()).toContain('<strong>')
  })

  it('round-trips every fixed color and highlight using named data attributes only', () => {
    const editor = engine('<p>Text</p>')
    editor.commands.selectAll()
    for (const { name } of MAIL_COLORS) {
      expect(editor.commands.setMailColor(name)).toBe(true)
      const html = `<p><span data-color="${name}">Text</span></p>`
      expect(editor.getHTML()).toBe(html)
      expect(engine(html).getHTML()).toBe(html)
    }
    editor.commands.unsetMailColor()
    for (const { name } of MAIL_HIGHLIGHTS) {
      expect(editor.commands.setMailHighlight(name)).toBe(true)
      const html = `<p><mark data-highlight="${name}">Text</mark></p>`
      expect(editor.getHTML()).toBe(html)
      expect(engine(html).getHTML()).toBe(html)
    }
  })

  it('rejects arbitrary colors and unsupported highlight names at both command and parse boundaries', () => {
    const editor = engine('<p><span data-color="#ff0000">CSS</span><span data-color="RED">Case</span><mark data-highlight="orange">Orange</mark><span style="color:red">Style</span><mark>Default</mark></p><p data-align="justify">Align</p>')
    expect(editor.getHTML()).toBe('<p>CSSCaseOrangeStyleDefault</p><p>Align</p>')
    editor.commands.selectAll()
    expect(editor.commands.setMailColor('#ff0000' as MailColor)).toBe(false)
    expect(editor.commands.setMailHighlight('orange' as MailHighlight)).toBe(false)
    expect(editor.commands.setMailTextAlign('justify' as MailTextAlign)).toBe(false)
    expect(editor.getHTML()).not.toMatch(/data-|style=/)
  })

  it('clears color, highlight and alignment while preserving heading block type', () => {
    const editor = engine('<h2 data-align="center"><strong><span data-color="blue"><mark data-highlight="yellow">Title</mark></span></strong></h2>')
    editor.commands.selectAll()
    editor.chain().unsetAllMarks().unsetMailTextAlign().run()
    expect(editor.getHTML()).toBe('<h2>Title</h2>')
  })

  it('keeps controlled MailX palette attributes and hex colors on paste while stripping arbitrary external CSS', () => {
    const editor = engine()
    editor.view.pasteHTML(
      '<h2 data-align="center" style="color:red;text-align:right" class="bad">Title</h2>'
      + '<p data-align="right"><span data-color="red" data-font="serif" data-size="20" style="color:blue;font-family:Georgia;font-size:20px">Red</span>'
      + '<mark data-highlight="yellow">Yellow</mark>'
      + '<span style="color:#dc2626;background-color:#fef08a">PaletteHex</span>'
      + '<span style="color:#123456;background-color:#abcdef">ArbitraryHex</span></p>'
      + '<p data-align="justify" align="right">No alignment</p>'
      + '<div data-align="center">Container</div>'
      + '<blockquote data-align="right"><p>Quote</p></blockquote>'
      + '<p data-color="purple" data-highlight="blue" data-align="left">No attributes</p>',
      new Event('paste') as ClipboardEvent,
    )
    const html = editor.getHTML()
    expect(html).toContain('<h2 data-align="center">Title</h2>')
    expect(html).toContain('<p data-align="right">')
    expect(html).toContain('data-color="red"')
    expect(html).toContain('data-font="serif"')
    expect(html).toContain('data-size="20"')
    expect(html).toContain('>Red<')
    expect(html).toContain('<mark data-highlight="yellow">Yellow</mark>')
    expect(html).toContain('PaletteHex')
    expect(html).toMatch(/<span data-color="red"><mark data-highlight="yellow">PaletteHex<\/mark><\/span>|<mark data-highlight="yellow"><span data-color="red">PaletteHex<\/span><\/mark>/)
    expect(html).toContain('ArbitraryHex</p>')
    expect(html).toContain('<p>No alignment</p><p>Container</p><blockquote><p>Quote</p></blockquote><p>No attributes</p>')
    expect(html).not.toMatch(/style=|class=|#123456|#abcdef|purple/)
  })

  it('round-trips every safe font family and discrete font size without inline styles', () => {
    const editor = engine('<p>Text</p>')
    editor.commands.selectAll()
    for (const { name } of MAIL_FONTS) {
      expect(editor.commands.setMailFont(name)).toBe(true)
      const html = `<p><span data-font="${name}">Text</span></p>`
      expect(editor.getHTML()).toBe(html)
      expect(engine(html).getHTML()).toBe(html)
    }
    expect(MAIL_FONTS.some((font) => font.name === 'fangsong')).toBe(true)
    for (const custom of ['family:FangSong_GB2312', 'family:华文仿宋', 'family:FZFangSong-Z02'] as const) {
      expect(editor.commands.setMailFont(custom)).toBe(true)
      const html = `<p><span data-font="${custom}">Text</span></p>`
      expect(editor.getHTML()).toBe(html)
      expect(engine(html).getHTML()).toBe(html)
    }
    editor.commands.unsetMailFont()
    for (const { name } of MAIL_FONT_SIZES) {
      expect(editor.commands.setMailSize(name)).toBe(true)
      const html = `<p><span data-size="${name}">Text</span></p>`
      expect(editor.getHTML()).toBe(html)
      expect(engine(html).getHTML()).toBe(html)
    }
    expect(editor.commands.setMailFont('Comic Sans' as MailFont)).toBe(false)
    expect(editor.commands.setMailFont('family:FangSong;color:red' as MailFont)).toBe(false)
    expect(editor.commands.setMailFont('family:url(https://evil.invalid)' as MailFont)).toBe(false)
    expect(editor.commands.setMailFont('family:inherit' as MailFont)).toBe(false)
    expect(editor.commands.setMailSize('99' as MailFontSize)).toBe(false)
    const rejected = engine('<p><span data-font="PingFang SC" data-size="99">Safe</span><span data-font="family:FangSong;color:red">Bad</span><span data-font="serif" data-size="18" data-color="blue">Styled</span></p>')
    expect(rejected.getHTML()).toContain('Safe')
    expect(rejected.getHTML()).toContain('Bad')
    expect(rejected.getHTML()).not.toContain('PingFang')
    expect(rejected.getHTML()).not.toContain('FangSong;color:red')
    expect(rejected.getHTML()).not.toContain('99')
    expect(rejected.getHTML()).toContain('data-font="serif"')
    expect(rejected.getHTML()).toContain('data-size="18"')
    expect(rejected.getHTML()).toContain('data-color="blue"')
  })

  it('reports uniform vs mixed font and size across selections', () => {
    const editor = engine('<p><span data-font="serif" data-size="12">One</span><span data-font="mono" data-size="20">Two</span></p>')
    editor.commands.setTextSelection({ from: 1, to: 4 })
    expect(selectionMarkState(editor, 'mailFont', 'font')).toEqual({ value: 'serif', mixed: false })
    expect(selectionMarkState(editor, 'mailSize', 'size')).toEqual({ value: '12', mixed: false })
    editor.commands.setTextSelection({ from: 1, to: 7 })
    expect(selectionMarkState(editor, 'mailFont', 'font')).toEqual({ value: '', mixed: true })
    expect(selectionMarkState(editor, 'mailSize', 'size')).toEqual({ value: '', mixed: true })
    editor.commands.setTextSelection({ from: 5, to: 7 })
    expect(selectionMarkState(editor, 'mailFont', 'font')).toEqual({ value: 'mono', mixed: false })
    expect(selectionMarkState(editor, 'mailSize', 'size')).toEqual({ value: '20', mixed: false })
  })

  it('preserves valid data-indent on paragraphs and headings while rejecting out-of-range or list-nested indent', () => {
    const editor = engine()
    editor.view.pasteHTML(
      '<h2 data-indent="6">Six</h2><p data-indent="1" style="margin-left:40px">One</p><p data-indent="0">Zero</p><p data-indent="7">Seven</p><p data-indent="2em">Unit</p><ul><li><p data-indent="2">InList</p></li></ul>',
      new Event('paste') as ClipboardEvent,
    )
    expect(editor.getHTML()).toBe('<h2 data-indent="6">Six</h2><p data-indent="1">One</p><p>Zero</p><p>Seven</p><p>Unit</p><ul><li><p>InList</p></li></ul>')
    expect(editor.getHTML()).not.toContain('style=')
  })

  it('preserves a first-line indent on paragraphs only, rejecting other values and list-nested paragraphs', () => {
    const editor = engine()
    // The heading keeps the pasted paragraphs from merging into the empty one.
    editor.view.pasteHTML(
      '<h2>Heading</h2><p data-first-indent="1">First</p><p data-first-indent="2">Two</p><p data-first-indent="">Empty</p><p data-first-indent="1" data-align="center">Centered</p><ul><li><p data-first-indent="1">InList</p></li></ul>',
      new Event('paste') as ClipboardEvent,
    )
    expect(editor.getHTML()).toBe('<h2>Heading</h2><p data-first-indent="1">First</p><p>Two</p><p>Empty</p><p data-align="center" data-first-indent="1">Centered</p><ul><li><p>InList</p></li></ul>')
  })
})

describe('signature block authoring mode', () => {
  it('keeps the source mode attribute across a parse and render round trip', () => {
    const editor = engine('<div data-mailx-signature="sig-1" data-mailx-signature-mode="source"><p>Hi</p></div>')
    const html = editor.getHTML()
    expect(html).toContain('data-mailx-signature="sig-1"')
    expect(html).toContain('data-mailx-signature-mode="source"')
  })

  it('treats a missing mode attribute as visual and does not add one', () => {
    const editor = engine('<div data-mailx-signature="sig-1"><p>Hi</p></div>')
    const html = editor.getHTML()
    expect(html).toContain('data-mailx-signature="sig-1"')
    expect(html).not.toContain('data-mailx-signature-mode')
  })
})

const SOURCE_SIGNATURE_HTML = '<table border="1" cellpadding="4" width="100%"><tbody><tr><td style="color:#2563eb;font-family:Inter">你好</td><td><font color="red">Red</font></td></tr></tbody></table><p><img src="cid:logo@x.test" alt="Logo" width="60"></p>'
const sourceBlock = (id = 'sig-1') => `<div data-mailx-signature="${id}" data-mailx-signature-mode="source">${SOURCE_SIGNATURE_HTML}</div>`

function sourceEngine(content: string, images: InlineImageController | null = null) {
  const editor = new Editor({ ...mailEditorOptions(images), content })
  editors.push(editor)
  return editor
}

describe('source signature atom', () => {
  it('parses a source block as one read-only atom and keeps its markup verbatim', () => {
    const editor = sourceEngine(sourceBlock())
    const node = editor.state.doc.firstChild!
    expect(node.type.name).toBe('sourceSignatureBlock')
    expect(node.attrs).toMatchObject({ signatureId: 'sig-1', mode: 'source', html: SOURCE_SIGNATURE_HTML })
    // Opening a draft and saving it again must not rewrite the signature.
    expect(editor.getHTML()).toBe(sourceBlock())

    const dom = editor.view.dom.querySelector<HTMLElement>('div[data-mailx-signature-mode="source"]')!
    expect(dom.contentEditable).toBe('false')
    expect(dom.querySelector('table')?.getAttribute('border')).toBe('1')
    // The displayed copy applies styles through the CSSOM (the packaged app's CSP blocks the style
    // attribute), which normalizes their text; getHTML above still serializes the original markup.
    const cell = dom.querySelector<HTMLElement>('td')!
    expect(cell.style.color).toBe('rgb(37, 99, 235)')
    expect(cell.style.fontFamily).toBe('Inter')
    expect(dom.querySelector('font')?.getAttribute('color')).toBe('red')
  })

  it('keeps a source block intact when other text is typed around it', () => {
    const editor = sourceEngine(`${sourceBlock()}<p>Body</p>`)
    editor.commands.setTextSelection(editor.state.doc.content.size - 1)
    editor.commands.insertContent('!')
    expect(editor.getHTML()).toBe(`${sourceBlock()}<p>Body!</p>`)
  })

  it('deletes the whole block at once and leaves the rest of the body', () => {
    const editor = sourceEngine(`${sourceBlock()}<p>After</p>`)
    editor.commands.setNodeSelection(0)
    expect(editor.state.selection.$from.nodeAfter?.type.name).toBe('sourceSignatureBlock')
    editor.commands.deleteSelection()
    expect(editor.getHTML()).toBe('<p>After</p>')
  })

  it('replaces the block as a whole when another signature is applied', () => {
    const editor = sourceEngine(`${sourceBlock('sig-1')}<p>Body</p>`)
    const next = `<div data-mailx-signature="sig-2" data-mailx-signature-mode="source"><p>New</p></div>`
    editor.commands.setContent(`${next}<p>Body</p>`, { emitUpdate: false })
    expect(editor.getHTML()).toBe(`${next}<p>Body</p>`)
  })

  it('never lets the editable signature rule claim a source block', () => {
    const source = engine(sourceBlock())
    expect(source.state.doc.firstChild!.type.name).toBe('sourceSignatureBlock')
    for (const editable of ['<div data-mailx-signature="sig-1"><p>Hi</p></div>', '<div data-mailx-signature="sig-1" data-mailx-signature-mode="visual"><p>Hi</p></div>']) {
      expect(engine(editable).state.doc.firstChild!.type.name).toBe('signatureBlock')
    }
  })
})

describe('table clipboard paste normalization', () => {
  it('preserves pasted data tables with colspan/rowspan/header/alignment while unwrapping layout tables and stripping style attributes', () => {
    const editor = engine()
    editor.view.pasteHTML(
      concatHtml(
        '<table role="presentation"><tr><td><p>外层营销壳</p>',
        '<table border="0"><caption>对账单</caption><thead><tr><td align="center">项目</td><td style="text-align:right">金额</td></tr></thead>',
        '<tbody><tr><td><span style="font-weight:700;color:red">云服务</span></td><td colspan="2" style="background-color:#eff6ff;text-align:right">¥200</td></tr></tbody></table>',
        '</td></tr></table>',
      ),
      new Event('paste') as ClipboardEvent,
    )
    const html = editor.getHTML()
    expect(html).toContain('<p>外层营销壳</p>')
    expect(html).toContain('<p><strong>对账单</strong></p>')
    expect(html).toContain('<table><tbody>')
    expect(html).toContain('<th><p data-align="center">项目</p></th>')
    expect(html).toContain('<th><p data-align="right">金额</p></th>')
    expect(html).toContain('<td><p><strong>云服务</strong></p></td>')
    expect(html).toContain('<td colspan="2" data-bg="blue"><p data-align="right">¥200</p></td>')
    expect(html).not.toContain('style=')
    expect(html).not.toContain('role=')
  })
})

function concatHtml(...parts: string[]) {
  return parts.join('')
}

describe('source signature images', () => {
  beforeEach(() => {
    URL.createObjectURL = vi.fn(() => 'blob:signature-logo') as unknown as typeof URL.createObjectURL
    URL.revokeObjectURL = vi.fn() as unknown as typeof URL.revokeObjectURL
  })

  it('shows a cid image from the draft attachments inside the read-only block', async () => {
    const attachment: DraftAttachmentSummary = { id: 'att-1', fileName: 'logo.png', mediaType: 'image/png', size: 4, origin: 'user', inline: true, contentId: 'logo@x.test', fromTemplate: false }
    const images = new InlineImageController()
    const loadPreview = vi.fn().mockResolvedValue(new ArrayBuffer(4))
    images.setLoader(loadPreview)
    images.update([attachment])
    const editor = sourceEngine(sourceBlock(), images)
    await vi.waitFor(() => {
      expect(editor.view.dom.querySelector<HTMLImageElement>('.mail-source-signature img')?.getAttribute('src')).toBe('blob:signature-logo')
    })
    expect(loadPreview).toHaveBeenCalledWith('att-1')
    // The preview URL never leaks into the saved HTML.
    expect(editor.getHTML()).toContain('src="cid:logo@x.test"')
  })
})

describe('styled horizontal rules', () => {
  it('keeps the length, colour and thickness of a rule pasted from a mail client', () => {
    const editor = engine()
    editor.view.pasteHTML(
      '<p>before</p><hr color="#b5c4df" size="1" align="left" style="height: 1px; width: 210px; color: rgb(0, 0, 0); background-color: rgb(181, 196, 223); border-color: rgb(181, 196, 223);"><p>after</p>',
      new Event('paste') as ClipboardEvent,
    )
    expect(editor.getHTML()).toBe('<p>before</p><hr data-rule-color="#b5c4df" data-rule-width="210px" data-rule-height="1px"><p>after</p>')
    // The displayed line applies its own width and colour through the CSSOM, since the
    // packaged app's CSP blocks the style attribute.
    const rule = editor.view.dom.querySelector<HTMLHRElement>('hr')!
    expect(rule.style.width).toBe('210px')
    expect(rule.style.borderTopWidth).toBe('1px')
    expect(rule.style.borderTopColor).toBe('rgb(181, 196, 223)')
    expect(rule.style.marginLeft).toBe('')
  })

  it('keeps a bare rule bare and leaves the toolbar rule unstyled', () => {
    const editor = engine('<p></p>')
    editor.view.pasteHTML('<hr class="bad" style="border: 5px dotted red">', new Event('paste') as ClipboardEvent)
    expect(editor.getHTML()).toBe('<hr>')
    editor.commands.setContent('<p>Text</p>')
    editor.commands.setTextSelection(2)
    expect(editor.commands.setHorizontalRule()).toBe(true)
    expect(editor.getHTML()).toContain('<hr>')
    expect(editor.getHTML()).not.toContain('data-rule')
  })

  it('round-trips stored rule attributes and centres or right-aligns a shortened rule', () => {
    const editor = engine('<hr data-rule-color="#B5C4DF" data-rule-width="50%" data-rule-height="2px" data-align="center"><hr data-rule-width="210px" data-align="right">')
    expect(editor.getHTML()).toBe('<hr data-rule-color="#b5c4df" data-rule-width="50%" data-rule-height="2px" data-align="center"><hr data-rule-width="210px" data-align="right">')
    const [centred, right] = Array.from(editor.view.dom.querySelectorAll<HTMLHRElement>('hr'))
    expect(centred.style.marginLeft).toBe('auto')
    expect(centred.style.marginRight).toBe('auto')
    expect(centred.style.borderTopWidth).toBe('2px')
    expect(right.style.marginLeft).toBe('auto')
    expect(right.style.marginRight).toBe('')
  })

  it('drops rule styling the schema does not allow', () => {
    const editor = engine('<hr data-rule-color="red;position:fixed" data-rule-width="9000px" data-rule-height="99px" data-align="left">')
    expect(editor.getHTML()).toBe('<hr>')
  })

  it('keeps a styled divider when it is copied and pasted inside the editor', () => {
    const editor = engine('<p>before</p><hr data-rule-color="#b5c4df" data-rule-width="210px" data-rule-height="1px"><p>after</p>')
    const copied = editor.getHTML()
    editor.commands.setContent('<p></p>')
    editor.view.pasteHTML(copied, new Event('paste') as ClipboardEvent)
    expect(editor.getHTML()).toContain('<hr data-rule-color="#b5c4df" data-rule-width="210px" data-rule-height="1px">')
  })

  it('reads alignment from the margin shorthand of a copied rule', () => {
    const editor = engine()
    editor.view.pasteHTML(
      '<hr style="border:none;border-top:1px solid #b5c4df;width:50%;margin:12px auto">',
      new Event('paste') as ClipboardEvent,
    )
    expect(editor.getHTML()).toBe('<hr data-rule-color="#b5c4df" data-rule-width="50%" data-rule-height="1px" data-align="center">')
  })

  it('falls back past invalid style values and ignores transparent colours', () => {
    const editor = engine()
    editor.view.pasteHTML(
      '<hr style="height:0;border-top:2px solid rgb(181, 196, 223);width:auto;border-color:transparent;background-color:#123456">',
      new Event('paste') as ClipboardEvent,
    )
    expect(editor.getHTML()).toBe('<hr data-rule-color="#123456" data-rule-height="2px">')
    editor.commands.setContent('<p></p>')
    editor.view.pasteHTML(
      '<hr style="border-top-color:rgba(0, 0, 0, 0);background-color:rgb(1, 2, 3);height:1.5px">',
      new Event('paste') as ClipboardEvent,
    )
    expect(editor.getHTML()).toContain('<hr data-rule-color="#010203" data-rule-height="2px">')
  })

  it('keeps the exact visual signature block innerHTML with the default divider across round-trip', () => {
    const inner = '<hr data-rule-color="#b5c4df" data-rule-width="210px" data-rule-height="1px"><p>Alice</p>'
    const editor = engine(`<p></p><p></p><div data-mailx-signature="sig-1" data-mailx-signature-mode="visual">${inner}</div>`)
    const extracted = extractSignatureBlock(editor.getHTML())
    expect(extracted?.signatureId).toBe('sig-1')
    expect(extracted?.innerHtml).toBe(inner)
  })

  it('keeps a plain sent rule bare and reads four-value centred margins', () => {
    const editor = engine()
    editor.view.pasteHTML(
      '<hr style="border:none;border-top:1px solid #d1d5db;margin:12px 0">',
      new Event('paste') as ClipboardEvent,
    )
    expect(editor.getHTML()).toBe('<hr>')
    editor.commands.setContent('<p></p>')
    editor.view.pasteHTML(
      '<hr style="border-top:1px solid #b5c4df;width:50%;margin:12px auto 12px auto">',
      new Event('paste') as ClipboardEvent,
    )
    expect(editor.getHTML()).toContain('data-align="center"')
  })

  it('inserts a horizontal rule when typing --- in a paragraph', () => {
    const editor = engine('<p></p>')
    editor.commands.setTextSelection(1)
    typeText(editor, '---')
    expect(editor.getHTML()).toContain('<hr>')
  })
})

describe('rich HTML block atom', () => {
  it('preserves rich HTML block markup and reapplies inline styles through CSSOM', () => {
    const html = '<p>Intro</p><div data-mailx-html-block=""><table width="100%"><tbody><tr><td style="color: rgb(37, 99, 235); padding: 8px">Card</td></tr></tbody></table></div><p>Outro</p>'
    const editor = engine(html)
    const saved = editor.getHTML()
    expect(saved).toContain('<div data-mailx-html-block="">')
    expect(saved).toContain('Card')
    const cell = editor.view.dom.querySelector<HTMLTableCellElement>('.mail-rich-html-block td')!
    expect(cell.style.color).toBe('rgb(37, 99, 235)')
    expect(cell.style.padding).toBe('8px')
  })

  it('strips data-mailx-html-block when pasted from clipboard', () => {
    const filtered = filterClipboardHtml('<div data-mailx-html-block=""><p style="color:#ff0000">Pasted</p></div>')
    expect(filtered).not.toContain('data-mailx-html-block')
    expect(filtered).not.toContain('style=')
    expect(filtered).toContain('Pasted')
  })
})
