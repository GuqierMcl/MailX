import { mergeAttributes, Node, type Command, type JSONContent, type MarkdownParseHelpers, type MarkdownToken } from '@tiptap/core'
import type { Node as ProseMirrorNode, Schema } from '@tiptap/pm/model'
import { Selection, TextSelection } from '@tiptap/pm/state'
import {
  addColumnAfter,
  addColumnBefore,
  addRowAfter,
  addRowBefore,
  CellSelection,
  columnResizing,
  deleteCellSelection,
  deleteColumn,
  deleteRow,
  deleteTable,
  findTable,
  goToNextCell,
  isInTable,
  mergeCells,
  setCellAttr,
  splitCell,
  tableEditing,
  TableView,
  toggleHeaderColumn,
  toggleHeaderRow,
} from '@tiptap/pm/tables'
import {
  formatMailColwidth,
  isMailCellBg,
  isMailTextAlign,
  MAIL_MAX_COLSPAN,
  MAIL_MAX_ROWSPAN,
  MAIL_MIN_COLWIDTH,
  parseMailColwidth,
  parseMailSpan,
  type MailCellBg,
} from './mail-body-format'

/**
 * Block nodes allowed inside a table cell or visual signature block.
 * Excluding `table`, `signatureBlock`, and `sourceSignatureBlock` prevents nested tables
 * and tables inside visual signatures at the ProseMirror schema level.
 */
export const MAIL_INNER_BLOCK_CONTENT =
  '(paragraph | heading | bulletList | orderedList | blockquote | codeBlock | horizontalRule)+'

export type InsertMailTableOptions = {
  rows?: number
  cols?: number
  withHeaderRow?: boolean
}

declare module '@tiptap/core' {
  interface Commands<ReturnType> {
    mailTable: {
      insertMailTable: (options?: InsertMailTableOptions) => ReturnType
      addMailRowBefore: () => ReturnType
      addMailRowAfter: () => ReturnType
      deleteMailRow: () => ReturnType
      addMailColumnBefore: () => ReturnType
      addMailColumnAfter: () => ReturnType
      deleteMailColumn: () => ReturnType
      deleteMailTable: () => ReturnType
      mergeMailCells: () => ReturnType
      splitMailCell: () => ReturnType
      toggleMailHeaderRow: () => ReturnType
      toggleMailHeaderColumn: () => ReturnType
      setMailCellBackground: (background: MailCellBg | null) => ReturnType
    }
  }
}

/**
 * CSP-safe TableView: inherits `@tiptap/pm/tables`'s CSSOM column width updates
 * (`col.style.width = ...`, `table.style.width = ...`) without ever calling
 * `setAttribute('style', ...)` or injecting `<style>` tags.
 */
class MailTableView extends TableView {
  constructor(node: ProseMirrorNode, defaultCellMinWidth: number) {
    super(node, defaultCellMinWidth)
    this.dom.className = 'mail-table-wrapper tableWrapper'
  }
}

function createTableNode(
  schema: Schema,
  rowsCount: number,
  colsCount: number,
  withHeaderRow: boolean,
): ProseMirrorNode | null {
  const tableType = schema.nodes.table
  const rowType = schema.nodes.tableRow
  const headerType = schema.nodes.tableHeader
  const cellType = schema.nodes.tableCell
  const paragraphType = schema.nodes.paragraph
  if (!tableType || !rowType || !headerType || !cellType || !paragraphType) return null

  const rows: ProseMirrorNode[] = []
  for (let rowIndex = 0; rowIndex < rowsCount; rowIndex += 1) {
    const cells: ProseMirrorNode[] = []
    const type = withHeaderRow && rowIndex === 0 ? headerType : cellType
    for (let colIndex = 0; colIndex < colsCount; colIndex += 1) {
      cells.push(type.create(null, paragraphType.create()))
    }
    rows.push(rowType.create(null, cells))
  }
  return tableType.create(null, rows)
}

function insertTableCommand(options?: InsertMailTableOptions): Command {
  return ({ state, tr, dispatch }) => {
    // Disallow inserting a table inside an existing table or inside a signature block.
    const { $from } = state.selection
    for (let depth = $from.depth; depth > 0; depth -= 1) {
      const name = $from.node(depth).type.name
      if (name === 'table' || name === 'signatureBlock' || name === 'sourceSignatureBlock') {
        return false
      }
    }
    const rows = Math.max(1, Math.min(options?.rows ?? 3, 20))
    const cols = Math.max(1, Math.min(options?.cols ?? 3, 12))
    const withHeaderRow = options?.withHeaderRow ?? true
    const table = createTableNode(state.schema, rows, cols, withHeaderRow)
    if (!table) return false
    if (!dispatch) return true

    const { from, to } = state.selection
    // Replace an empty top-level paragraph directly so we don't leave a stray blank line above.
    const isReplacingEmptyParagraph =
      from === to &&
      $from.depth === 1 &&
      $from.parent.type.name === 'paragraph' &&
      $from.parent.content.size === 0

    let insertPos: number
    if (isReplacingEmptyParagraph) {
      const start = $from.before(1)
      const end = $from.after(1)
      tr.replaceWith(start, end, table)
      insertPos = start
    } else {
      const topAfter = $from.depth >= 1 ? $from.after(1) : to
      tr.insert(topAfter, table)
      insertPos = topAfter
    }

    // Ensure there is an editable paragraph after the table when it sits at the end
    // of the document or directly before a signature block / quoted reply.
    const afterTable = insertPos + table.nodeSize
    const nextNode = tr.doc.nodeAt(afterTable)
    if (
      !nextNode ||
      nextNode.type.name === 'signatureBlock' ||
      nextNode.type.name === 'sourceSignatureBlock' ||
      nextNode.type.name === 'blockquote'
    ) {
      const paragraph = state.schema.nodes.paragraph.create()
      tr.insert(afterTable, paragraph)
    }

    // Place the caret inside the first cell of the newly inserted table.
    const firstCellCaret = Selection.near(tr.doc.resolve(insertPos + 1), 1)
    tr.setSelection(firstCellCaret).scrollIntoView()
    return true
  }
}

function escapeMarkdownCell(text: string): string {
  return text.replace(/\r\n?|\n/g, ' ').replace(/\|/g, '\\|').trim()
}

type MarkedTableCell = {
  text?: string
  tokens?: MarkdownToken[]
  header?: boolean
  align?: 'left' | 'center' | 'right' | null
}

type MarkedTableToken = MarkdownToken & {
  header?: MarkedTableCell[]
  align?: Array<'left' | 'center' | 'right' | null>
  rows?: MarkedTableCell[][]
}

function markdownCellParagraph(
  cell: MarkedTableCell,
  align: 'left' | 'center' | 'right' | null | undefined,
  helpers: MarkdownParseHelpers,
): JSONContent {
  const inline = cell.tokens && cell.tokens.length > 0
    ? helpers.parseInline(cell.tokens)
    : cell.text
      ? [helpers.createTextNode(cell.text)]
      : []
  const attrs = isMailTextAlign(align) ? { textAlign: align } : undefined
  return helpers.createNode('paragraph', attrs, inline)
}

function sharedCellAttributes() {
  return {
    colspan: {
      default: 1,
      parseHTML: (element: HTMLElement) => parseMailSpan(element.getAttribute('colspan'), MAIL_MAX_COLSPAN),
      renderHTML: (attributes: Record<string, unknown>) => {
        const span = parseMailSpan(attributes.colspan, MAIL_MAX_COLSPAN)
        return span > 1 ? { colspan: String(span) } : {}
      },
    },
    rowspan: {
      default: 1,
      parseHTML: (element: HTMLElement) => parseMailSpan(element.getAttribute('rowspan'), MAIL_MAX_ROWSPAN),
      renderHTML: (attributes: Record<string, unknown>) => {
        const span = parseMailSpan(attributes.rowspan, MAIL_MAX_ROWSPAN)
        return span > 1 ? { rowspan: String(span) } : {}
      },
    },
    colwidth: {
      default: null,
      parseHTML: (element: HTMLElement) => {
        const span = parseMailSpan(element.getAttribute('colspan'), MAIL_MAX_COLSPAN)
        return parseMailColwidth(element.getAttribute('data-colwidth'), span)
      },
      renderHTML: (attributes: Record<string, unknown>) => {
        const formatted = formatMailColwidth(attributes.colwidth)
        return formatted ? { 'data-colwidth': formatted } : {}
      },
    },
    background: {
      default: null,
      parseHTML: (element: HTMLElement) => {
        const bg = element.getAttribute('data-bg')
        return isMailCellBg(bg) ? bg : null
      },
      renderHTML: (attributes: Record<string, unknown>) =>
        isMailCellBg(attributes.background) ? { 'data-bg': attributes.background } : {},
    },
  }
}

/** Reads the shared cell background across the current selection (single cell or CellSelection). */
export function activeCellBackground(state: { selection: Selection }): { value: MailCellBg | ''; mixed: boolean } {
  const { selection } = state
  if (selection instanceof CellSelection) {
    let seen = false
    let first: MailCellBg | '' = ''
    let mixed = false
    selection.forEachCell((cell) => {
      if (mixed) return
      const bg = isMailCellBg(cell.attrs.background) ? cell.attrs.background : ''
      if (!seen) {
        seen = true
        first = bg
      } else if (bg !== first) {
        mixed = true
      }
    })
    return mixed ? { value: '', mixed: true } : { value: first, mixed: false }
  }
  const { $from } = selection
  for (let depth = $from.depth; depth > 0; depth -= 1) {
    const node = $from.node(depth)
    if (node.type.name === 'tableCell' || node.type.name === 'tableHeader') {
      const bg = isMailCellBg(node.attrs.background) ? node.attrs.background : ''
      return { value: bg, mixed: false }
    }
  }
  return { value: '', mixed: false }
}

export const MailTable = Node.create({
  name: 'table',
  group: 'block',
  content: 'tableRow+',
  isolating: true,
  markdownTokenName: 'table',

  extendNodeSchema(extension) {
    if (extension.name === 'table') return { tableRole: 'table' }
    if (extension.name === 'tableRow') return { tableRole: 'row' }
    if (extension.name === 'tableHeader') return { tableRole: 'header_cell' }
    if (extension.name === 'tableCell') return { tableRole: 'cell' }
    return {}
  },

  parseHTML() {
    return [{ tag: 'table' }]
  },

  renderHTML({ HTMLAttributes }) {
    return ['table', mergeAttributes(HTMLAttributes), ['tbody', 0]]
  },

  parseMarkdown(token, helpers) {
    const tableToken = token as MarkedTableToken
    const headerCells = tableToken.header ?? []
    const bodyRows = tableToken.rows ?? []
    const alignments = tableToken.align ?? []
    if (headerCells.length === 0 && bodyRows.length === 0) return []

    const rows: JSONContent[] = []
    if (headerCells.length > 0) {
      rows.push(
        helpers.createNode(
          'tableRow',
          undefined,
          headerCells.map((cell, index) =>
            helpers.createNode('tableHeader', undefined, [
              markdownCellParagraph(cell, cell.align ?? alignments[index], helpers),
            ]),
          ),
        ),
      )
    }
    for (const row of bodyRows) {
      if (row.length === 0) continue
      rows.push(
        helpers.createNode(
          'tableRow',
          undefined,
          row.map((cell, index) =>
            helpers.createNode('tableCell', undefined, [
              markdownCellParagraph(cell, cell.align ?? alignments[index], helpers),
            ]),
          ),
        ),
      )
    }
    if (rows.length === 0) return []
    return helpers.createNode('table', undefined, rows)
  },

  renderMarkdown(node, helpers) {
    const rowNodes = node.content ?? []
    if (rowNodes.length === 0) return ''

    const matrix: string[][] = []
    const alignments: Array<'left' | 'center' | 'right'> = []

    for (const rowNode of rowNodes) {
      const cells = rowNode.content ?? []
      const renderedRow: string[] = []
      cells.forEach((cellNode, index) => {
        const blocks = cellNode.content ?? []
        const firstAlign = blocks[0]?.attrs?.textAlign
        if (!alignments[index] && (firstAlign === 'center' || firstAlign === 'right')) {
          alignments[index] = firstAlign
        }
        const cellText = blocks
          .map((block) => helpers.renderChildren(block.content ?? []))
          .filter(Boolean)
          .join(' ')
        renderedRow.push(escapeMarkdownCell(cellText))
      })
      if (renderedRow.length > 0) matrix.push(renderedRow)
    }
    if (matrix.length === 0) return ''

    const colCount = Math.max(...matrix.map((row) => row.length))
    const padRow = (row: string[]) => {
      const padded = [...row]
      while (padded.length < colCount) padded.push('')
      return `| ${padded.join(' | ')} |`
    }
    const sep = Array.from({ length: colCount }, (_, index) => {
      const align = alignments[index]
      if (align === 'center') return ':---:'
      if (align === 'right') return '---:'
      return '---'
    })
    const lines = [padRow(matrix[0]), `| ${sep.join(' | ')} |`]
    for (let i = 1; i < matrix.length; i += 1) {
      lines.push(padRow(matrix[i]))
    }
    return lines.join('\n')
  },

  addCommands() {
    return {
      insertMailTable: (options) => insertTableCommand(options),
      addMailRowBefore: () => ({ state, dispatch }) => addRowBefore(state, dispatch),
      addMailRowAfter: () => ({ state, dispatch }) => addRowAfter(state, dispatch),
      deleteMailRow: () => ({ state, dispatch }) => deleteRow(state, dispatch),
      addMailColumnBefore: () => ({ state, dispatch }) => addColumnBefore(state, dispatch),
      addMailColumnAfter: () => ({ state, dispatch }) => addColumnAfter(state, dispatch),
      deleteMailColumn: () => ({ state, dispatch }) => deleteColumn(state, dispatch),
      deleteMailTable: () => ({ state, dispatch }) => deleteTable(state, dispatch),
      mergeMailCells: () => ({ state, dispatch }) => mergeCells(state, dispatch),
      splitMailCell: () => ({ state, dispatch }) => splitCell(state, dispatch),
      toggleMailHeaderRow: () => ({ state, dispatch }) => toggleHeaderRow(state, dispatch),
      toggleMailHeaderColumn: () => ({ state, dispatch }) => toggleHeaderColumn(state, dispatch),
      setMailCellBackground: (background) => ({ state, dispatch }) =>
        setCellAttr('background', background && isMailCellBg(background) ? background : null)(state, dispatch),
    }
  },

  addKeyboardShortcuts() {
    return {
      Tab: () => {
        const { state, view } = this.editor
        if (!isInTable(state)) return false
        if (goToNextCell(1)(state, view.dispatch)) return true
        // At the very last cell of the table: append a new row and jump into its first cell.
        if (!this.editor.isEditable) return false
        if (addRowAfter(state, view.dispatch)) {
          return goToNextCell(1)(view.state, view.dispatch)
        }
        return false
      },
      'Shift-Tab': () => {
        const { state, view } = this.editor
        if (!isInTable(state)) return false
        return goToNextCell(-1)(state, view.dispatch)
      },
      Backspace: () => {
        if (!this.editor.isEditable) return false
        const { state, view } = this.editor
        if (state.selection instanceof CellSelection) {
          return deleteCellSelection(state, view.dispatch)
        }
        return false
      },
      Delete: () => {
        if (!this.editor.isEditable) return false
        const { state, view } = this.editor
        if (state.selection instanceof CellSelection) {
          return deleteCellSelection(state, view.dispatch)
        }
        return false
      },
      ArrowUp: () => {
        if (!this.editor.isEditable) return false
        const { state, view } = this.editor
        const { selection } = state
        if (!selection.empty || !isInTable(state)) return false
        const found = findTable(selection.$from)
        if (!found || found.pos !== 0) return false
        if (selection.$from.index(found.depth) !== 0) return false
        // Only escape when caret is at the very start of every ancestor block inside this cell.
        if (selection.$from.parentOffset !== 0) return false
        const cellDepth = found.depth + 2
        for (let depth = selection.$from.depth - 1; depth >= cellDepth; depth -= 1) {
          if (selection.$from.index(depth) !== 0) return false
        }
        const tr = state.tr.insert(0, state.schema.nodes.paragraph.create())
        tr.setSelection(TextSelection.create(tr.doc, 1)).scrollIntoView()
        view.dispatch(tr)
        return true
      },
      ArrowDown: () => {
        if (!this.editor.isEditable) return false
        const { state, view } = this.editor
        const { selection, doc } = state
        if (!selection.empty || !isInTable(state)) return false
        const found = findTable(selection.$from)
        if (!found) return false
        const tableEnd = found.pos + found.node.nodeSize
        if (tableEnd !== doc.content.size) return false
        if (selection.$from.index(found.depth) !== found.node.childCount - 1) return false
        if (selection.$from.parentOffset !== selection.$from.parent.content.size) return false
        // Only escape when caret is at the very end of every ancestor block inside this cell.
        const cellDepth = found.depth + 2
        for (let depth = selection.$from.depth - 1; depth >= cellDepth; depth -= 1) {
          const ancestor = selection.$from.node(depth)
          if (selection.$from.index(depth) !== ancestor.childCount - 1) return false
        }
        const tr = state.tr.insert(tableEnd, state.schema.nodes.paragraph.create())
        tr.setSelection(TextSelection.create(tr.doc, tableEnd + 1)).scrollIntoView()
        view.dispatch(tr)
        return true
      },
    }
  },

  addProseMirrorPlugins() {
    return [
      columnResizing({
        handleWidth: 5,
        cellMinWidth: MAIL_MIN_COLWIDTH,
        defaultCellMinWidth: 100,
        lastColumnResizable: true,
        View: MailTableView,
      }),
      tableEditing({ allowTableNodeSelection: true }),
    ]
  },
})

export const MailTableRow = Node.create({
  name: 'tableRow',
  content: '(tableCell | tableHeader)+',

  parseHTML() {
    return [{ tag: 'tr' }]
  },

  renderHTML({ HTMLAttributes }) {
    return ['tr', mergeAttributes(HTMLAttributes), 0]
  },
})

export const MailTableHeader = Node.create({
  name: 'tableHeader',
  content: MAIL_INNER_BLOCK_CONTENT,
  isolating: true,

  addAttributes() {
    return sharedCellAttributes()
  },

  parseHTML() {
    return [{ tag: 'th' }]
  },

  renderHTML({ HTMLAttributes }) {
    return ['th', mergeAttributes(HTMLAttributes), 0]
  },
})

export const MailTableCell = Node.create({
  name: 'tableCell',
  content: MAIL_INNER_BLOCK_CONTENT,
  isolating: true,

  addAttributes() {
    return sharedCellAttributes()
  },

  parseHTML() {
    return [{ tag: 'td' }]
  },

  renderHTML({ HTMLAttributes }) {
    return ['td', mergeAttributes(HTMLAttributes), 0]
  },
})

export const MAIL_TABLE_EXTENSIONS = [MailTable, MailTableRow, MailTableHeader, MailTableCell]
