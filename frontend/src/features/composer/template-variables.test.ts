import { afterEach, describe, expect, it } from 'vitest'
import { Editor } from '@tiptap/core'
import { filterClipboardHtml, mailEditorOptions } from './mail-body-editor-schema'
import { hasVariable } from './ai/compose-ai'
import type { ActiveVariable, VariableHost } from './template-variable-node'
import { cleanFallback, pendingVariableCount, subjectForDisplay, subjectForStorage, templatePreviewText } from './template-variables'

const editors: Editor[] = []
afterEach(() => { editors.splice(0).forEach((editor) => editor.destroy()) })

function editor(content: string, host: VariableHost | null = null) {
  const made = new Editor({ ...mailEditorOptions(null, host), content })
  editors.push(made)
  return made
}

describe('template variables', () => {
  it('keeps known variables with their fallback and drops unknown ones', () => {
    const html = editor('<p>Hi <span data-mailx-var="recipientName" data-fallback="各位">x</span><span data-mailx-var="evil">y</span></p>').getHTML()
    expect(html).toContain('data-mailx-var="recipientName"')
    expect(html).toContain('data-fallback="各位"')
    expect(html).toContain('>收件人姓名<')
    expect(html).not.toContain('evil')
  })

  it('inserts, sets fallbacks, and fills in a chip as plain text', () => {
    const made = editor('<p>Hi </p>', { mode: 'template', onActivate: () => undefined })
    made.chain().focus('end').insertTemplateVariable('today').run()
    let pos = -1
    made.state.doc.descendants((node, at) => { if (node.type.name === 'templateVariable') pos = at })
    made.commands.setVariableFallback(pos, '  今天\n ')
    expect(made.getHTML()).toContain('data-fallback="今天"')
    made.commands.fillTemplateVariable(pos, '周一')
    expect(made.getHTML()).toBe('<p>Hi 周一</p>')
  })

  it('preserves text color marks when filling a colored variable chip', () => {
    const made = editor('<p>Hi <span data-color="red"><span data-mailx-var="recipientName">收件人姓名</span></span></p>', { mode: 'draft', onActivate: () => undefined })
    let pos = -1
    made.state.doc.descendants((node, at) => { if (node.type.name === 'templateVariable') pos = at })
    expect(pos).toBeGreaterThan(-1)
    made.commands.fillTemplateVariable(pos, '张三')
    expect(made.getHTML()).toBe('<p>Hi <span data-color="red">张三</span></p>')
  })

  it('Tab walks to the next chip waiting in a draft and reports it', () => {
    const picked: (ActiveVariable | null)[] = []
    const made = editor('<p><span data-mailx-var="recipientName">a</span> and <span data-mailx-var="recipientEmail">b</span></p>', { mode: 'draft', onActivate: (active) => picked.push(active) })
    made.commands.setTextSelection(0)
    expect(made.commands.selectNextTemplateVariable()).toBe(true)
    expect(picked.at(-1)?.key).toBe('recipientName')
    expect(made.commands.selectNextTemplateVariable()).toBe(true)
    expect(picked.at(-1)?.key).toBe('recipientEmail')
    // Past the last chip Tab is the browser's again.
    expect(made.commands.selectNextTemplateVariable()).toBe(false)
    expect(picked).toHaveLength(2)
  })

  it('keeps a filled value as text with its key, not as a chip', () => {
    const html = editor('<p><span data-mailx-var="recipientName" data-mailx-value="张三" data-fallback="各位">张三</span>，您好</p>').getHTML()
    expect(html).toContain('data-mailx-var="recipientName"')
    expect(html).toContain('data-mailx-value="张三"')
    expect(html).toContain('data-fallback="各位"')
    expect(html).not.toContain('data-mode="draft"')
    // Editable text, so typing inside it produces a different value the core then treats as the user's.
    const made = editor('<p><span data-mailx-var="recipientName" data-mailx-value="张三">张三</span></p>')
    made.commands.setTextSelection(2)
    made.view.dispatch(made.state.tr.insertText('张'))
    expect(made.getHTML()).toContain('data-mailx-value="张三"')
  })

  it('keeps a filled value as text and its highlight as a mark', () => {
    const html = editor('<p><span data-mailx-filled="">张三</span>，您好</p>').getHTML()
    expect(html).toBe('<p><span data-mailx-filled="" class="mail-filled-variable">张三</span>，您好</p>')
  })

  it('shows subjects in words and stores them as keys', () => {
    expect(subjectForDisplay('{{today}} 周报 {{recipientName}}')).toBe('{今天日期} 周报 {{recipientName}}')
    expect(subjectForStorage('{今天日期} 周报 {我的名字} {别的}')).toBe('{{today}} 周报 {{myName}} {别的}')
  })

  it('previews variables as names and counts the ones still waiting outside quotes', () => {
    expect(templatePreviewText('<p><span data-mailx-var="recipientName">x</span>您好</p><p>第二行</p>')).toBe('[收件人姓名]您好 第二行')
    const draft = '<p><span data-mailx-var="recipientName">x</span></p><div data-mailx-signature=""><p><span data-mailx-var="myName">y</span></p></div><blockquote><span data-mailx-var="today">z</span></blockquote>'
    expect(pendingVariableCount(draft)).toBe(1)
    // A filled value is not waiting for anything.
    expect(pendingVariableCount('<p><span data-mailx-var="recipientName" data-mailx-value="张三">张三</span><span data-mailx-var="recipientEmail">收件人邮箱</span></p>')).toBe(1)
    expect(cleanFallback('a'.repeat(200)).length).toBe(100)
  })

  it('keeps a copied chip a chip, and only for known variables', () => {
    const pasted = filterClipboardHtml('<p><span data-mailx-var="recipientName" data-fallback="各位" style="color:red" onclick="x()">x</span><span data-mailx-var="evil">y</span></p>')
    expect(pasted).toBe('<p><span data-mailx-var="recipientName" data-fallback="各位">x</span><span>y</span></p>')
  })

  it('tells the AI rewrite a range holds a variable', () => {
    const made = editor('<p>Hi <span data-mailx-var="recipientName">x</span>!</p><p>Plain</p>')
    expect(hasVariable(made.state.doc, { from: 0, to: 8 })).toBe(true)
    expect(hasVariable(made.state.doc, { from: 8, to: made.state.doc.content.size })).toBe(false)
  })
})
