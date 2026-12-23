import { Editor } from '@tiptap/core'
import { CellSelection } from '@tiptap/pm/tables'
import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest'
import { mailEditorOptions, shouldPreferHtmlPaste } from './mail-body-editor-schema'
import { formatMailColwidth, parseMailColwidth } from './mail-body-format'
import editorCss from './mail-body-editor.css?raw'
import MailBodyEditor from './mail-body-editor'
import { RichFragmentEditor } from '@/features/settings/rich-fragment-editor'
import { testClient, exampleAccount } from '@/features/accounts/test-fixtures'

const editors: Editor[] = []

beforeAll(() => {
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList
  Range.prototype.getBoundingClientRect = () => new DOMRect()
})

afterEach(() => {
  editors.splice(0).forEach((editor) => editor.destroy())
})

function engine(content = '<p></p>', tables = true) {
  const editor = new Editor({ ...mailEditorOptions(null, null, { tables }), content })
  editors.push(editor)
  return editor
}

function key(editor: Editor, value: string, modifiers: KeyboardEventInit = {}) {
  const event = new KeyboardEvent('keydown', { key: value, bubbles: true, cancelable: true, ...modifiers })
  editor.view.dom.dispatchEvent(event)
  return event
}

describe('mail table schema, commands, and CSP compliance', () => {
  it('inserts tables, navigates with Tab (auto-appending a row on the last cell), and escapes top/bottom with arrows', () => {
    const editor = engine('<p></p>')
    expect(editor.commands.insertMailTable({ rows: 2, cols: 2, withHeaderRow: true })).toBe(true)
    expect(editor.getHTML()).toBe(
      '<table><tbody><tr><th><p></p></th><th><p></p></th></tr><tr><td><p></p></td><td><p></p></td></tr></tbody></table><p></p>',
    )
    // CSP invariant: serialized HTML contains zero inline style attributes.
    expect(editor.getHTML()).not.toContain('style=')

    // Type into cell (0,0), Tab to (0,1), Tab to (1,0), Tab to (1,1), then Tab appends row 3!
    editor.commands.insertContent('A')
    expect(key(editor, 'Tab').defaultPrevented).toBe(true)
    editor.commands.insertContent('B')
    expect(key(editor, 'Tab').defaultPrevented).toBe(true)
    editor.commands.insertContent('C')
    expect(key(editor, 'Tab').defaultPrevented).toBe(true)
    editor.commands.insertContent('D')
    expect(key(editor, 'Tab').defaultPrevented).toBe(true)
    editor.commands.insertContent('E')
    expect(editor.state.doc.firstChild?.childCount).toBe(3)
    expect(editor.getHTML()).toContain('<td><p>E</p></td>')

    // Shift-Tab moves backward to cell D and selects its content (standard spreadsheet behavior).
    expect(key(editor, 'Tab', { shiftKey: true }).defaultPrevented).toBe(true)
    editor.commands.insertContent('2')
    expect(editor.getHTML()).toContain('<td><p>2</p></td>')

    // ArrowUp at the first cell of a table at pos 0 inserts a paragraph above it.
    editor.commands.setTextSelection(3)
    expect(key(editor, 'ArrowUp').defaultPrevented).toBe(true)
    expect(editor.state.doc.firstChild?.type.name).toBe('paragraph')

    // ArrowDown at the last cell when table ends the doc inserts a trailing paragraph.
    const endTable = engine('<table><tbody><tr><td><p>Z</p></td></tr></tbody></table>')
    endTable.commands.setTextSelection(endTable.state.doc.content.size - 3)
    expect(key(endTable, 'ArrowDown').defaultPrevented).toBe(true)
    expect(endTable.state.doc.lastChild?.type.name).toBe('paragraph')
  })

  it('supports adding/deleting rows & columns, merging/splitting cells, header toggles, and controlled cell backgrounds', () => {
    const editor = engine('<table><tbody><tr><th><p>H1</p></th><th><p>H2</p></th></tr><tr><td><p>A</p></td><td><p>B</p></td></tr></tbody></table>')
    // Move to first body cell (A).
    const firstTdPos = editor.state.doc.textBetween(0, editor.state.doc.content.size, '\n')
    expect(firstTdPos).toContain('A')

    // Select both cells in row 2 using CellSelection and merge them.
    const row2Start = editor.state.doc.firstChild!.firstChild!.nodeSize + 1
    const cellAPos = row2Start + 1
    const cellBPos = cellAPos + editor.state.doc.firstChild!.child(1).firstChild!.nodeSize
    editor.view.dispatch(editor.state.tr.setSelection(CellSelection.create(editor.state.doc, cellAPos, cellBPos)))
    expect(editor.commands.setMailCellBackground('blue')).toBe(true)
    expect(editor.getHTML()).toContain('data-bg="blue"')
    expect(editor.commands.mergeMailCells()).toBe(true)
    expect(editor.getHTML()).toContain('colspan="2"')
    expect(editor.commands.splitMailCell()).toBe(true)
    expect(editor.getHTML()).not.toContain('colspan="2"')

    // Row & column operations and header toggle.
    expect(editor.commands.addMailRowAfter()).toBe(true)
    expect(editor.state.doc.firstChild?.childCount).toBe(3)
    expect(editor.commands.deleteMailRow()).toBe(true)
    expect(editor.state.doc.firstChild?.childCount).toBe(2)
    expect(editor.commands.addMailColumnAfter()).toBe(true)
    expect(editor.state.doc.firstChild?.firstChild?.childCount).toBe(3)
    expect(editor.commands.deleteMailColumn()).toBe(true)
    expect(editor.state.doc.firstChild?.firstChild?.childCount).toBe(2)
    expect(editor.commands.toggleMailHeaderRow()).toBe(true)
    expect(editor.commands.deleteMailTable()).toBe(true)
    expect(editor.getHTML()).not.toContain('<table')
  })

  it('round-trips colwidth through data-colwidth without emitting inline style attributes and blocks tables inside visual signatures', () => {
    const html = '<table><tbody><tr><th data-colwidth="120" data-bg="gray"><p>列一</p></th><th data-colwidth="240"><p>列二</p></th></tr></tbody></table>'
    const editor = engine(html)
    expect(editor.getHTML()).toBe(html)
    expect(editor.getHTML()).not.toContain('style=')
    // Live TableView applies column widths through CSSOM on <col>.
    const cols = Array.from(editor.view.dom.querySelectorAll<HTMLTableColElement>('col'))
    expect(cols.map((col) => col.style.width)).toEqual(['120px', '240px'])

    // Visual signature editor schema disables tables.
    const sigEditor = engine(html, false)
    expect(sigEditor.getHTML()).not.toContain('<table')

    // Merged-cell partial colwidths (0 for unset sub-column) survive round-trip and clamp out-of-range values.
    expect(parseMailColwidth('0,180', 2)).toEqual([0, 180])
    expect(parseMailColwidth('120,0', 2)).toEqual([120, 0])
    expect(parseMailColwidth('0', 1)).toBeNull()
    expect(parseMailColwidth('0,0', 2)).toBeNull()
    expect(formatMailColwidth([0, 2500])).toBe('0,2000')
    expect(formatMailColwidth([12, 0])).toBe('24,0')
    expect(formatMailColwidth([0, 0])).toBeNull()

    const mergedHtml = '<table><tbody><tr><td colspan="2" data-colwidth="0,180"><p>Merged</p></td></tr></tbody></table>'
    const mergedEditor = engine(mergedHtml)
    expect(mergedEditor.getHTML()).toBe(mergedHtml)
  })

  it('does not prematurely escape multi-item lists inside cells and guards shortcuts when read-only', () => {
    const listTable = engine('<table><tbody><tr><td><ul><li><p>First</p></li><li><p>Second</p></li></ul></td></tr></tbody></table>')
    // Place caret at the start of "Second" (second list item) — ArrowUp must stay inside the cell.
    let secondPos = 0
    listTable.state.doc.descendants((node, pos) => {
      if (node.isText && node.text === 'Second') secondPos = pos
    })
    listTable.commands.setTextSelection(secondPos)
    expect(key(listTable, 'ArrowUp').defaultPrevented).toBe(false)
    expect(listTable.state.doc.firstChild?.type.name).toBe('table')

    // Place caret at the end of "First" (first list item) — ArrowDown must stay inside the cell.
    let firstEndPos = 0
    listTable.state.doc.descendants((node, pos) => {
      if (node.isText && node.text === 'First') firstEndPos = pos + node.nodeSize
    })
    listTable.commands.setTextSelection(firstEndPos)
    expect(key(listTable, 'ArrowDown').defaultPrevented).toBe(false)
    expect(listTable.state.doc.lastChild?.type.name).toBe('table')

    // Read-only editor blocks mutating table shortcuts (Tab row-append, Backspace CellSelection, ArrowUp/Down escape).
    const readOnlyEditor = engine('<table><tbody><tr><td><p>Only</p></td></tr></tbody></table>')
    readOnlyEditor.setEditable(false)
    readOnlyEditor.commands.setTextSelection(3)
    expect(key(readOnlyEditor, 'Tab').defaultPrevented).toBe(false)
    expect(readOnlyEditor.state.doc.firstChild?.childCount).toBe(1)
    expect(key(readOnlyEditor, 'ArrowUp').defaultPrevented).toBe(false)
    expect(readOnlyEditor.state.doc.firstChild?.type.name).toBe('table')
    readOnlyEditor.commands.setTextSelection(readOnlyEditor.state.doc.content.size - 3)
    expect(key(readOnlyEditor, 'ArrowDown').defaultPrevented).toBe(false)
    expect(readOnlyEditor.state.doc.lastChild?.type.name).toBe('table')
    const cellPos = 2
    readOnlyEditor.view.dispatch(readOnlyEditor.state.tr.setSelection(CellSelection.create(readOnlyEditor.state.doc, cellPos, cellPos)))
    expect(key(readOnlyEditor, 'Backspace').defaultPrevented).toBe(false)
    expect(readOnlyEditor.getHTML()).toContain('Only')
  })

  it('prefers HTML paste over image files when clipboard carries a spreadsheet table alongside a PNG preview', () => {
    const spreadsheetClip = {
      getData: (type: string) => (type === 'text/html' ? '<table><tr><td>100</td><td>200</td></tr></table>' : ''),
    } as unknown as DataTransfer
    expect(shouldPreferHtmlPaste(spreadsheetClip)).toBe(true)

    const pureImageClip = {
      getData: (type: string) => (type === 'text/html' ? '<title>shot.png</title><img src="https://example.com/shot.png">' : ''),
    } as unknown as DataTransfer
    expect(shouldPreferHtmlPaste(pureImageClip)).toBe(false)

    const emptyHtmlClip = { getData: () => '' } as unknown as DataTransfer
    expect(shouldPreferHtmlPaste(emptyHtmlClip)).toBe(false)
  })
})

describe('table toolbar, context menu, and template integration', () => {
  it('inserts a table via the toolbar grid picker, edits via toolbar menu & context menu, and leaves no style attributes', async () => {
    let latestHtml = '<p></p>'
    render(
      <MailBodyEditor
        value="<p></p>"
        onChange={(html) => { latestHtml = html }}
      />,
    )

    const insertBtn = await screen.findByRole('button', { name: '插入表格' })
    fireEvent.click(insertBtn)
    const grid = await screen.findByRole('grid', { name: '插入表格' })
    fireEvent.click(within(grid).getByRole('gridcell', { name: '插入 2 × 3 表格' }))

    await waitFor(() => expect(latestHtml).toContain('<table><tbody><tr><th><p></p></th><th><p></p></th><th><p></p></th></tr><tr><td><p></p></td><td><p></p></td><td><p></p></td></tr></tbody></table>'))
    expect(latestHtml).not.toContain('style=')

    // While cursor is inside the table, toolbar button switches to "表格操作".
    const tableMenuBtn = await screen.findByRole('button', { name: '表格操作' })
    expect(tableMenuBtn).toHaveAttribute('aria-pressed', 'true')
    fireEvent.click(tableMenuBtn)
    const addRowItem = await screen.findByRole('menuitem', { name: '在下方插入行' })
    fireEvent.click(addRowItem)
    await waitFor(() => expect(latestHtml.match(/<tr>/g)).toHaveLength(3))

    // Right-clicking inside a table cell opens the custom table context menu.
    const body = screen.getByRole('textbox', { name: '正文' })
    const td = body.querySelector('td')!
    fireEvent.contextMenu(td, { clientX: 40, clientY: 40 })
    const deleteTableItem = await screen.findByRole('menuitem', { name: '删除表格' })
    fireEvent.click(deleteTableItem)
    await waitFor(() => expect(latestHtml).not.toContain('<table'))
  })

  it('enables tables in template editor (variables=true) with template variables inside cells, and omits table button in visual signature editor', async () => {
    const client = testClient([exampleAccount()])
    const tplRef = { current: null as { html: () => string; stagedImages: () => unknown[] } | null }
    const { unmount } = render(
      <RichFragmentEditor
        client={client}
        initialHtml="<table><tbody><tr><th><p>日期</p></th><td><p><span data-mailx-var=&quot;today&quot;>今天日期</span></p></td></tr></tbody></table>"
        savedImages={[]}
        loadImage={vi.fn()}
        ariaLabel="模板正文"
        onProblem={vi.fn()}
        handleRef={tplRef as never}
        variables
      />,
    )
    expect(await screen.findByRole('button', { name: /插入表格|表格操作/ })).toBeInTheDocument()
    expect(tplRef.current?.html()).toContain('<table>')
    expect(tplRef.current?.html()).toContain('data-mailx-var="today"')
    unmount()

    render(
      <RichFragmentEditor
        client={client}
        initialHtml="<p>Sig</p>"
        savedImages={[]}
        loadImage={vi.fn()}
        ariaLabel="签名正文"
        onProblem={vi.fn()}
        handleRef={tplRef as never}
        variables={false}
      />,
    )
    expect(screen.queryByRole('button', { name: /插入表格|表格操作/ })).not.toBeInTheDocument()
  })

  it('prefers HTML table paste over image file attachment when clipboard holds both', async () => {
    const onPasteImages = vi.fn()
    let latestHtml = '<p></p>'
    render(
      <MailBodyEditor
        value="<p></p>"
        onChange={(html) => { latestHtml = html }}
        onPasteImages={onPasteImages}
      />,
    )
    const body = await screen.findByRole('textbox', { name: '正文' })
    const pngFile = new File([new Uint8Array([1, 2, 3])], 'cells.png', { type: 'image/png' })
    const pasteEvent = new Event('paste', { bubbles: true, cancelable: true })
    Object.defineProperty(pasteEvent, 'clipboardData', {
      value: {
        files: [pngFile],
        getData: (type: string) =>
          type === 'text/html'
            ? '<table border="0"><tr><td style="font-weight:bold">项目</td><td align="right">100</td></tr></table>'
            : '项目\t100',
      },
    })
    await act(async () => {
      body.dispatchEvent(pasteEvent)
    })
    expect(onPasteImages).not.toHaveBeenCalled()
    expect(latestHtml).toContain('<table>')
    expect(latestHtml).toContain('<strong>项目</strong>')
    expect(latestHtml).toContain('data-align="right"')
    expect(latestHtml).not.toContain('style=')
  })

  it('isolates composer table styles and context menu from HTML source signatures while keeping editor and AI preview tables styled', async () => {
    const sheet = new CSSStyleSheet()
    sheet.replaceSync(editorCss)
    const matchedDeclarations = (element: Element) => {
      const style = new Map<string, string>()
      for (const rule of Array.from(sheet.cssRules)) {
        if (!(rule instanceof CSSStyleRule) || !element.matches(rule.selectorText)) continue
        for (const name of Array.from(rule.style)) style.set(name, rule.style.getPropertyValue(name).trim())
      }
      return style
    }

    const sigId = '11111111-1111-4111-8111-111111111111'
    const value = [
      '<table><tbody><tr><th><p>项目</p></th><td><p>100</p></td></tr></tbody></table>',
      `<div data-mailx-signature="${sigId}" data-mailx-signature-mode="source">`,
      '<div>',
      '<table border="0" cellpadding="0" cellspacing="0" style="border-collapse:collapse;border-spacing:0"><tbody><tr>',
      '<td style="border-left:3px solid #0085D0;padding:2px 0 2px 14px;vertical-align:top">',
      '<table border="0" cellpadding="0" cellspacing="0" style="border-collapse:collapse;border-spacing:0"><tbody>',
      '<tr><td style="padding:0 0 4px 0;font-weight:700">张三 | 示例部门</td></tr>',
      '<tr><td style="padding:7px 0 0 0;border-top:1px solid #E2E8F0">',
      '<table border="0" cellpadding="0" cellspacing="0" style="border-collapse:collapse;border-spacing:0"><tbody>',
      '<tr><td style="padding:0 10px 0 0;white-space:nowrap">电话</td><td>13800000000</td></tr>',
      '<tr><td><img src="cid:icon@mailx.test" width="16" height="16" alt="icon"></td><td>user@example.com</td></tr>',
      '</tbody></table>',
      '</td></tr></tbody></table>',
      '</td></tr></tbody></table>',
      '</div></div>',
    ].join('')

    let latestHtml = value
    render(
      <div>
        <MailBodyEditor value={value} onChange={(html) => { latestHtml = html }} />
        <div className="mail-body-content mail-ai-preview">
          <table>
            <tbody>
              <tr>
                <th>AI列</th>
                <td data-bg="blue">AI值</td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>,
    )

    const body = await screen.findByRole('textbox', { name: '正文' })
    const bodyTable = body.querySelector('.mail-table-wrapper table')!
    const bodyTh = body.querySelector('.mail-table-wrapper th')!
    const bodyTd = body.querySelector('.mail-table-wrapper td')!
    expect(matchedDeclarations(bodyTable).get('width')).toBe('100%')
    expect(matchedDeclarations(bodyTable).get('table-layout')).toBe('fixed')
    expect(matchedDeclarations(bodyTable).get('border-collapse')).toBe('collapse')
    expect(matchedDeclarations(bodyTd).get('border')).toBe('1px solid var(--border)')
    expect(matchedDeclarations(bodyTd).get('padding')).toBe('6px 10px')
    expect(matchedDeclarations(bodyTd).get('min-width')).toBe('48px')
    expect(matchedDeclarations(bodyTh).get('font-weight')).toBe('600')

    // Bare tables inside `.mail-ai-preview` (no `.mail-table-wrapper`) remain styled.
    const aiPreview = document.querySelector('.mail-ai-preview')!
    const aiTable = aiPreview.querySelector('table')!
    const aiTd = aiPreview.querySelector('td')!
    expect(matchedDeclarations(aiTable).get('width')).toBe('100%')
    expect(matchedDeclarations(aiTable).get('table-layout')).toBe('fixed')
    expect(matchedDeclarations(aiTd).get('border')).toBe('1px solid var(--border)')
    expect(matchedDeclarations(aiTd).get('background')).toBe('var(--mail-cell-bg-blue)')

    // Source signature layout tables (outer & deeply nested) must never inherit composer data-table styles.
    const sigRoot = body.querySelector<HTMLElement>('[data-mailx-signature-mode="source"]')!
    expect(matchedDeclarations(sigRoot).get('white-space')).toBe('normal')
    const sigTables = Array.from(sigRoot.querySelectorAll('table'))
    expect(sigTables).toHaveLength(3)
    for (const sigTable of sigTables) {
      const decl = matchedDeclarations(sigTable)
      expect(decl.get('width')).toBeUndefined()
      expect(decl.get('table-layout')).toBeUndefined()
      expect(decl.get('border-collapse')).toBe('separate')
      // Author's inline CSSOM style from reapplyInlineStyles still wins.
      expect(sigTable.style.borderCollapse).toBe('collapse')
    }
    const sigCells = Array.from(sigRoot.querySelectorAll('td'))
    expect(sigCells.length).toBeGreaterThanOrEqual(7)
    for (const sigCell of sigCells) {
      const decl = matchedDeclarations(sigCell)
      expect(decl.get('border')).toBeUndefined()
      expect(decl.get('padding')).toBeUndefined()
      expect(decl.get('min-width')).toBeUndefined()
      expect(decl.get('white-space')).toBeUndefined()
    }
    const phoneLabelCell = sigCells.find((cell) => cell.textContent === '电话')!
    const phoneValueCell = sigCells.find((cell) => cell.textContent === '13800000000')!
    expect(phoneLabelCell.style.whiteSpace).toBe('nowrap')
    expect(phoneValueCell.style.border).toBe('')
    const sigImg = sigRoot.querySelector('img')!
    expect(matchedDeclarations(sigImg).get('display')).toBe('inline')

    // Right-clicking a cell inside the HTML source signature must not open the table editing menu or affect the body table.
    const ctxEvent = new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 40, clientY: 40 })
    phoneValueCell.dispatchEvent(ctxEvent)
    expect(ctxEvent.defaultPrevented).toBe(false)
    expect(screen.queryByRole('menuitem', { name: '删除表格' })).toBeNull()
    expect(latestHtml).toContain('<th><p>项目</p></th>')
  })
})
