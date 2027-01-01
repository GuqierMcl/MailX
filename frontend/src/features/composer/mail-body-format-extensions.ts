import { Extension, Mark, Node, textblockTypeInputRule, type Command, type Editor } from '@tiptap/core'
import { liftEmptyBlock, splitBlockAs } from '@tiptap/pm/commands'
import { closeHistory } from '@tiptap/pm/history'
import type { Node as ProseMirrorNode } from '@tiptap/pm/model'
import { Plugin, Selection, TextSelection, type EditorState } from '@tiptap/pm/state'
import { isInTable } from '@tiptap/pm/tables'
import { fontFamilyCss } from '@/lib/appearance'
import {
  isMailColor, isMailFirstIndent, isMailFont, isMailFontSize, isMailHighlight, isMailIndent, isMailTextAlign,
  MAIL_FIRST_INDENT, MAIL_MAX_INDENT, parseCustomMailFontFamily, parseMailIndent,
  type MailColor, type MailFont, type MailFontSize, type MailHighlight, type MailTextAlign,
} from './mail-body-format'

declare module '@tiptap/core' {
  interface Commands<ReturnType> {
    mailTextAlign: {
      setMailTextAlign: (alignment: MailTextAlign) => ReturnType
      unsetMailTextAlign: () => ReturnType
    }
    mailBlockIndent: {
      indentMailBlock: () => ReturnType
      outdentMailBlock: () => ReturnType
      unsetMailIndent: () => ReturnType
    }
    mailFirstIndent: {
      toggleMailFirstIndent: () => ReturnType
      unsetMailFirstIndent: () => ReturnType
    }
    mailColor: {
      setMailColor: (color: MailColor) => ReturnType
      unsetMailColor: () => ReturnType
    }
    mailHighlight: {
      setMailHighlight: (highlight: MailHighlight) => ReturnType
      unsetMailHighlight: () => ReturnType
    }
    mailFont: {
      setMailFont: (font: MailFont) => ReturnType
      unsetMailFont: () => ReturnType
    }
    mailSize: {
      setMailSize: (size: MailFontSize) => ReturnType
      unsetMailSize: () => ReturnType
    }
  }
}

export type MarkSelectionState = {
  /** Exact attribute value shared by the entire selection, or `''` when absent / mixed. */
  value: string
  /** `true` when a non-empty selection spans text with different attribute values. */
  mixed: boolean
}

/**
 * Reads a mark attribute across the whole selection so toolbar dropdowns can
 * distinguish a uniform value from a mixed selection (e.g. 12px + 18px).
 */
export function selectionMarkState(editor: Editor, markName: string, attrName: string): MarkSelectionState {
  const { state } = editor
  const { selection } = state
  const markType = state.schema.marks[markName]
  if (!markType) return { value: '', mixed: false }
  if (selection.empty) {
    const marks = state.storedMarks ?? selection.$from.marks()
    const value = String(markType.isInSet(marks)?.attrs?.[attrName] ?? '')
    return { value, mixed: false }
  }
  let seen = false
  let first = ''
  let mixed = false
  for (const range of selection.ranges) {
    state.doc.nodesBetween(range.$from.pos, range.$to.pos, (node) => {
      if (mixed || !node.isText) return
      const value = String(markType.isInSet(node.marks)?.attrs?.[attrName] ?? '')
      if (!seen) {
        seen = true
        first = value
      } else if (value !== first) {
        mixed = true
      }
    })
    if (mixed) break
  }
  if (mixed) return { value: '', mixed: true }
  if (!seen) {
    const value = String(markType.isInSet(selection.$from.marks())?.attrs?.[attrName] ?? '')
    return { value, mixed: false }
  }
  return { value: first, mixed: false }
}

function alignText(alignment: MailTextAlign): Command {
  return ({ tr, dispatch }) => {
    if (alignment !== 'left' && !isMailTextAlign(alignment)) return false
    const textAlign = alignment === 'left' ? null : alignment
    const storedMarks = tr.storedMarks
    let applicable = false
    let changed = false
    // Walk the selected text blocks, including paragraphs inside lists and
    // quotes. Container nodes themselves never receive alignment attributes.
    for (const range of tr.selection.ranges) {
      tr.doc.nodesBetween(range.$from.pos, range.$to.pos, (node, position) => {
        if (node.type.name !== 'paragraph' && node.type.name !== 'heading') return
        applicable = true
        if (dispatch && node.attrs.textAlign !== textAlign) {
          tr.setNodeMarkup(position, undefined, { ...node.attrs, textAlign })
          changed = true
        }
      })
    }
    // setNodeMarkup clears pending typing marks. Preserve the chain's current
    // marks, including an explicit empty set from a preceding clear command.
    if (changed && tr.selection.empty) tr.setStoredMarks(storedMarks)
    return applicable
  }
}

/** The CSP-safe equivalent of TextAlign; deliberately has no keyboard shortcuts. */
export const MailTextAlignment = Extension.create({
  name: 'mailTextAlign',
  addGlobalAttributes() {
    return [{
      types: ['paragraph', 'heading'],
      attributes: {
        textAlign: {
          default: null,
          parseHTML: (element) => {
            const alignment = element.getAttribute('data-align')
            return isMailTextAlign(alignment) ? alignment : null
          },
          renderHTML: (attributes) => isMailTextAlign(attributes.textAlign) ? { 'data-align': attributes.textAlign } : {},
        },
      },
    }]
  },
  addCommands() {
    return {
      setMailTextAlign: (alignment) => alignText(alignment),
      unsetMailTextAlign: () => alignText('left'),
    }
  },
})

/** A fixed palette mark. It neither imports CSS colors nor generates styles. */
export const MailTextColor = Mark.create({
  name: 'mailColor',
  addAttributes() {
    return {
      color: {
        default: null,
        parseHTML: (element) => {
          const color = element.getAttribute('data-color')
          return isMailColor(color) ? color : null
        },
        renderHTML: (attributes) => isMailColor(attributes.color) ? { 'data-color': attributes.color } : {},
      },
    }
  },
  parseHTML() {
    return [{ tag: 'span[data-color]', consuming: false, getAttrs: (element) => isMailColor(element.getAttribute('data-color')) ? null : false }]
  },
  renderHTML({ HTMLAttributes }) {
    return ['span', HTMLAttributes, 0]
  },
  addCommands() {
    return {
      setMailColor: (color) => ({ commands }) => isMailColor(color) && commands.setMark(this.name, { color }),
      unsetMailColor: () => ({ commands }) => commands.unsetMark(this.name),
    }
  },
})

export const MailTextHighlight = Mark.create({
  name: 'mailHighlight',
  addAttributes() {
    return {
      highlight: {
        default: null,
        parseHTML: (element) => {
          const highlight = element.getAttribute('data-highlight')
          return isMailHighlight(highlight) ? highlight : null
        },
        renderHTML: (attributes) => isMailHighlight(attributes.highlight) ? { 'data-highlight': attributes.highlight } : {},
      },
    }
  },
  parseHTML() {
    return [{ tag: 'mark[data-highlight]', getAttrs: (element) => isMailHighlight(element.getAttribute('data-highlight')) ? null : false }]
  },
  renderHTML({ HTMLAttributes }) {
    return ['mark', HTMLAttributes, 0]
  },
  addCommands() {
    return {
      setMailHighlight: (highlight) => ({ commands }) => isMailHighlight(highlight) && commands.setMark(this.name, { highlight }),
      unsetMailHighlight: () => ({ commands }) => commands.unsetMark(this.name),
    }
  },
})

/** CSP-safe font family mark backed by fixed cross-platform stacks in CSS / core. */
export const MailTextFont = Mark.create({
  name: 'mailFont',
  addAttributes() {
    return {
      font: {
        default: null,
        parseHTML: (element) => {
          const font = element.getAttribute('data-font')
          return isMailFont(font) ? font : null
        },
        renderHTML: (attributes) => isMailFont(attributes.font) ? { 'data-font': attributes.font } : {},
      },
    }
  },
  parseHTML() {
    return [{ tag: 'span[data-font]', consuming: false, getAttrs: (element) => isMailFont(element.getAttribute('data-font')) ? null : false }]
  },
  renderHTML({ HTMLAttributes }) {
    return ['span', HTMLAttributes, 0]
  },
  addMarkView() {
    return ({ HTMLAttributes }) => {
      const dom = document.createElement('span')
      const font = typeof HTMLAttributes['data-font'] === 'string' ? HTMLAttributes['data-font'] : ''
      if (font) {
        dom.setAttribute('data-font', font)
        const customFamily = parseCustomMailFontFamily(font)
        if (customFamily) {
          dom.style.fontFamily = fontFamilyCss(customFamily)
        }
      }
      return { dom, contentDOM: dom }
    }
  },
  addCommands() {
    return {
      setMailFont: (font) => ({ commands }) => isMailFont(font) && commands.setMark(this.name, { font }),
      unsetMailFont: () => ({ commands }) => commands.unsetMark(this.name),
    }
  },
})

/** CSP-safe inline font size mark backed by discrete pixel steps in CSS / core. */
export const MailTextSize = Mark.create({
  name: 'mailSize',
  addAttributes() {
    return {
      size: {
        default: null,
        parseHTML: (element) => {
          const size = element.getAttribute('data-size')
          return isMailFontSize(size) ? size : null
        },
        renderHTML: (attributes) => isMailFontSize(attributes.size) ? { 'data-size': attributes.size } : {},
      },
    }
  },
  parseHTML() {
    return [{ tag: 'span[data-size]', consuming: false, getAttrs: (element) => isMailFontSize(element.getAttribute('data-size')) ? null : false }]
  },
  renderHTML({ HTMLAttributes }) {
    return ['span', HTMLAttributes, 0]
  },
  addCommands() {
    return {
      setMailSize: (size) => ({ commands }) => isMailFontSize(size) && commands.setMark(this.name, { size }),
      unsetMailSize: () => ({ commands }) => commands.unsetMark(this.name),
    }
  },
})

/**
 * Attribute-free `<pre><code>` block for email: never emits `class="language-..."`
 * and deliberately omits `Mod-Alt-c` so the composer's Cc shortcut stays intact.
 */
export const MailCodeBlock = Node.create({
  name: 'codeBlock',
  content: 'text*',
  marks: '',
  group: 'block',
  code: true,
  defining: true,
  markdownTokenName: 'code',
  parseHTML() {
    return [{ tag: 'pre', preserveWhitespace: 'full' }]
  },
  renderHTML() {
    return ['pre', ['code', 0]]
  },
  parseMarkdown(token, helpers) {
    const raw = token.raw ?? ''
    if (raw.startsWith('```') || raw.startsWith('~~~')) {
      return helpers.createNode('codeBlock', {}, token.text ? [helpers.createTextNode(token.text)] : [])
    }
    if (token.codeBlockStyle === 'indented') {
      // Ordinary 4-space / tab-indented plain text (e.g. CJK paragraph indentation)
      // stays regular paragraphs rather than turning into a code block on paste.
      const source = raw.replace(/\r\n?/g, '\n').replace(/\n+$/, '')
      return source.split('\n').map((line) => helpers.createNode('paragraph', {}, line ? [helpers.createTextNode(line)] : []))
    }
    return []
  },
  renderMarkdown(node, helpers) {
    if (!node.content) return '```\n\n```'
    return ['```', helpers.renderChildren(node.content), '```'].join('\n')
  },
  addCommands() {
    return {
      setCodeBlock: () => ({ commands }) => commands.setNode(this.name),
      toggleCodeBlock: () => ({ commands }) => commands.toggleNode(this.name, 'paragraph'),
    }
  },
  addInputRules() {
    return [
      textblockTypeInputRule({ find: /^```[a-z]*[\s\n]$/, type: this.type }),
      textblockTypeInputRule({ find: /^~~~[a-z]*[\s\n]$/, type: this.type }),
    ]
  },
  addKeyboardShortcuts() {
    return {
      Backspace: () => {
        const { empty, $anchor } = this.editor.state.selection
        if (!empty || $anchor.parent.type.name !== this.name) return false
        if ($anchor.pos === 1 || !$anchor.parent.textContent.length) {
          return this.editor.commands.clearNodes()
        }
        return false
      },
      Enter: () => {
        const { state } = this.editor
        const { selection } = state
        const { $from, empty } = selection
        if (!empty || $from.parent.type !== this.type) return false
        const atEnd = $from.parentOffset === $from.parent.nodeSize - 2
        if (!atEnd || !$from.parent.textContent.endsWith('\n\n')) return false
        return this.editor.chain().command(({ tr }) => {
          tr.delete($from.pos - 2, $from.pos)
          return true
        }).exitCode().run()
      },
      ArrowUp: () => {
        const { state } = this.editor
        const { selection } = state
        const { $from, empty } = selection
        if (!empty || $from.parent.type !== this.type || $from.parentOffset !== 0) return false
        const before = $from.before()
        if (before > 0) return false
        return this.editor.commands.insertContentAt(0, { type: 'paragraph' })
      },
      ArrowDown: () => {
        const { state } = this.editor
        const { selection, doc } = state
        const { $from, empty } = selection
        if (!empty || $from.parent.type !== this.type) return false
        if ($from.parentOffset !== $from.parent.nodeSize - 2) return false
        const after = $from.after()
        if (after === undefined) return false
        if (doc.nodeAt(after)) {
          return this.editor.commands.command(({ tr }) => {
            tr.setSelection(Selection.near(doc.resolve(after)))
            return true
          })
        }
        return this.editor.commands.exitCode()
      },
    }
  },
})

function insideListItem(doc: ProseMirrorNode, pos: number): boolean {
  const $pos = doc.resolve(pos)
  for (let depth = $pos.depth; depth > 0; depth--) {
    if ($pos.node(depth).type.name === 'listItem') return true
  }
  return false
}

/** Explicitly detects whether any part of the selection touches a `listItem`. */
export function selectionHasListItem(state: EditorState): boolean {
  const { selection, doc } = state
  for (const range of selection.ranges) {
    const { $from, $to } = range
    if (insideListItem(doc, $from.pos) || insideListItem(doc, $to.pos)) return true
    let found = false
    doc.nodesBetween($from.pos, $to.pos, (node) => {
      if (node.type.name === 'listItem') {
        found = true
        return false
      }
    })
    if (found) return true
  }
  return false
}

function stepBlockIndent(delta: 1 | -1 | 0): Command {
  return ({ tr, dispatch }) => {
    const storedMarks = tr.storedMarks
    let applicable = false
    let changed = false
    for (const range of tr.selection.ranges) {
      tr.doc.nodesBetween(range.$from.pos, range.$to.pos, (node, position) => {
        if (node.type.name !== 'paragraph' && node.type.name !== 'heading') return
        if (insideListItem(tr.doc, position)) return
        const current = isMailIndent(node.attrs.indent) ? node.attrs.indent : 0
        if (delta === 1) {
          if (current >= MAIL_MAX_INDENT) return
          applicable = true
          if (dispatch) {
            tr.setNodeMarkup(position, undefined, { ...node.attrs, indent: current + 1 })
            changed = true
          }
        } else if (delta === -1) {
          if (current <= 0) return
          applicable = true
          if (dispatch) {
            const next = current - 1
            tr.setNodeMarkup(position, undefined, { ...node.attrs, indent: next > 0 ? next : null })
            changed = true
          }
        } else {
          applicable = true
          if (dispatch && current > 0) {
            tr.setNodeMarkup(position, undefined, { ...node.attrs, indent: null })
            changed = true
          }
        }
      })
    }
    if (changed) {
      if (dispatch) closeHistory(tr)
      if (tr.selection.empty) tr.setStoredMarks(storedMarks)
    }
    return applicable
  }
}

/**
 * The two first-line commands. Only a top-level paragraph takes a first-line indent: a heading
 * does not, and inside a list item the marker already starts the line.
 */
function stepFirstIndent(mode: 'toggle' | 'clear'): Command {
  return ({ tr, dispatch }) => {
    const storedMarks = tr.storedMarks
    let applicable = false
    let changed = false
    for (const range of tr.selection.ranges) {
      tr.doc.nodesBetween(range.$from.pos, range.$to.pos, (node, position) => {
        if (node.type.name !== 'paragraph') return
        if (insideListItem(tr.doc, position)) return
        const current = isMailFirstIndent(node.attrs.firstIndent)
        if (mode === 'clear' && !current) return
        applicable = true
        if (dispatch) {
          tr.setNodeMarkup(position, undefined, {
            ...node.attrs,
            firstIndent: mode === 'toggle' && !current ? MAIL_FIRST_INDENT : null,
          })
          changed = true
        }
      })
    }
    if (changed && tr.selection.empty) tr.setStoredMarks(storedMarks)
    return applicable
  }
}

/** CSP-safe discrete block indentation (`data-indent="1..6"`) and first-line indent (`data-first-indent="1"`). */
export const MailBlockIndent = Extension.create({
  name: 'mailBlockIndent',
  addGlobalAttributes() {
    return [
      {
        types: ['paragraph', 'heading'],
        attributes: {
          indent: {
            default: null,
            parseHTML: (element) => element.closest('li') ? null : parseMailIndent(element.getAttribute('data-indent')),
            renderHTML: (attributes) => isMailIndent(attributes.indent) ? { 'data-indent': String(attributes.indent) } : {},
          },
        },
      },
      {
        types: ['paragraph'],
        attributes: {
          firstIndent: {
            default: null,
            parseHTML: (element) => element.closest('li') ? null : element.getAttribute('data-first-indent'),
            renderHTML: (attributes) => isMailFirstIndent(attributes.firstIndent) ? { 'data-first-indent': MAIL_FIRST_INDENT } : {},
          },
        },
      },
    ]
  },
  addCommands() {
    return {
      indentMailBlock: () => stepBlockIndent(1),
      outdentMailBlock: () => stepBlockIndent(-1),
      unsetMailIndent: () => stepBlockIndent(0),
      toggleMailFirstIndent: () => stepFirstIndent('toggle'),
      unsetMailFirstIndent: () => stepFirstIndent('clear'),
    }
  },
  addKeyboardShortcuts() {
    return {
      Backspace: () => {
        const { empty, $from } = this.editor.state.selection
        if (!empty || $from.parentOffset !== 0 || selectionHasListItem(this.editor.state)) return false
        // At the start of a paragraph the first-line indent goes before the block indent,
        // so one Backspace undoes the last thing the author applied.
        if (isMailFirstIndent($from.parent.attrs.firstIndent)) return this.editor.commands.unsetMailFirstIndent()
        if (!isMailIndent($from.parent.attrs.indent)) return false
        return this.editor.commands.outdentMailBlock()
      },
    }
  },
  addProseMirrorPlugins() {
    const editor = this.editor
    return [
      new Plugin({
        appendTransaction(transactions, _oldState, newState) {
          if (!transactions.some((transaction) => transaction.docChanged)) return null
          let tr: typeof newState.tr | null = null
          newState.doc.descendants((node, pos) => {
            if (node.type.name !== 'paragraph' && node.type.name !== 'heading') return
            if (!insideListItem(newState.doc, pos)) return
            const indent = isMailIndent(node.attrs.indent) ? node.attrs.indent : null
            const firstIndent = isMailFirstIndent(node.attrs.firstIndent) ? node.attrs.firstIndent : null
            if (indent === null && firstIndent === null) return
            tr ??= newState.tr
            tr.setNodeMarkup(pos, undefined, { ...node.attrs, indent: null, firstIndent: null })
          })
          return tr
        },
      }),
      new Plugin({
        props: {
          handleKeyDown(view, event) {
            if (event.key !== 'Enter') return false
            if (event.shiftKey || event.ctrlKey || event.metaKey || event.altKey) return false
            if (event.isComposing || event.keyCode === 229 || view.composing) return false
            if (!view.editable || !editor.isEditable) return false
            if (selectionHasListItem(view.state)) return false
            return splitIndentedBlock(editor, view)
          },
        },
      }),
    ]
  },
})

const CODE_BLOCK_INDENT = '  '

type CodeBlockSlice = {
  blockStart: number
  content: string
  from: number
  to: number
  empty: boolean
}

function collectSelectedCodeBlocks(state: EditorState): CodeBlockSlice[] | null {
  const { selection, doc } = state
  if (selection.empty) {
    const { $from } = selection
    if ($from.parent.type.name !== 'codeBlock') return null
    return [{
      blockStart: $from.start(),
      content: $from.parent.textContent,
      from: $from.parentOffset,
      to: $from.parentOffset,
      empty: true,
    }]
  }
  const byStart = new Map<number, CodeBlockSlice>()
  let hasOtherTextblock = false
  for (const range of selection.ranges) {
    const rangeFrom = range.$from.pos
    const rangeTo = range.$to.pos
    doc.nodesBetween(rangeFrom, rangeTo, (node, pos) => {
      if (hasOtherTextblock) return false
      if (!node.isTextblock) return
      if (node.type.name !== 'codeBlock') {
        hasOtherTextblock = true
        return false
      }
      const blockStart = pos + 1
      const from = Math.max(0, rangeFrom - blockStart)
      const to = Math.min(node.content.size, rangeTo - blockStart)
      const existing = byStart.get(blockStart)
      if (existing) {
        existing.from = Math.min(existing.from, from)
        existing.to = Math.max(existing.to, to)
      } else {
        byStart.set(blockStart, {
          blockStart,
          content: node.textContent,
          from,
          to,
          empty: false,
        })
      }
    })
    if (hasOtherTextblock) return null
  }
  if (byStart.size === 0) return null
  return [...byStart.values()].sort((a, b) => a.blockStart - b.blockStart)
}

function stepCodeBlockIndent(editor: Editor, blocks: readonly CodeBlockSlice[], direction: 1 | -1): void {
  const tr = editor.state.tr
  const removeLineIndent = (blockStart: number, content: string, start: number): boolean => {
    const match = /^(?: {1,2}|\t)/.exec(content.slice(start))
    if (!match) return false
    tr.delete(blockStart + start, blockStart + start + match[0].length)
    return true
  }
  // Apply edits in reverse document order so later changes never shift earlier block offsets.
  for (const block of [...blocks].reverse()) {
    const { blockStart, content, from, to, empty } = block
    const starts = [0]
    for (let index = 0; index < content.length; index += 1) {
      if (content[index] === '\n') starts.push(index + 1)
    }
    const lineEnd = (start: number) => {
      const next = content.indexOf('\n', start)
      return next === -1 ? content.length : next
    }
    if (empty) {
      if (direction === 1) {
        tr.insertText(CODE_BLOCK_INDENT, blockStart + from)
      } else {
        let start = 0
        for (const value of starts) if (value <= from) start = value
        removeLineIndent(blockStart, content, start)
      }
    } else {
      // Skip empty lines symmetrically so indent/outdent leave blank lines untouched.
      const lines = starts
        .filter((start) => {
          const end = lineEnd(start)
          return end > start && end > from && start < to
        })
        .reverse()
      for (const start of lines) {
        if (direction === 1) tr.insertText(CODE_BLOCK_INDENT, blockStart + start)
        else removeLineIndent(blockStart, content, start)
      }
    }
  }
  if (!tr.docChanged) return
  closeHistory(tr)
  editor.view.dispatch(tr)
}

export type MailListIndentOptions = {
  /** Whether Tab / Shift+Tab indent the document instead of moving focus to the next control. */
  tabIndent: boolean
}

function splitIndentedBlock(editor: Editor, view: Editor['view']): boolean {
  const { state } = view
  const { selection } = state
  if (!(selection instanceof TextSelection)) return false
  const { $from, empty } = selection
  const node = $from.parent
  if ((node.type.name !== 'paragraph' && node.type.name !== 'heading') || !isMailIndent(node.attrs.indent)) return false
  const storedMarks = state.storedMarks

  if (empty && node.content.size === 0) {
    if ($from.depth > 1 && !$from.node($from.depth - 1).type.spec.isolating) {
      let handled = false
      liftEmptyBlock(state, (tr) => {
        const liftedFrom = tr.selection.$from
        const liftedNode = liftedFrom.parent
        if ((liftedNode.type.name === 'paragraph' || liftedNode.type.name === 'heading') && isMailIndent(liftedNode.attrs.indent)) {
          tr.setNodeMarkup(liftedFrom.before(), undefined, { ...liftedNode.attrs, indent: null })
        }
        if (storedMarks) tr.setStoredMarks(storedMarks)
        view.dispatch(tr)
        handled = true
      })
      if (handled) return true
    }
    const tr = state.tr.setNodeMarkup($from.before(), undefined, { ...node.attrs, indent: null })
    if (storedMarks) tr.setStoredMarks(storedMarks)
    tr.scrollIntoView()
    view.dispatch(tr)
    return true
  }

  if (empty && $from.parentOffset === 0 && node.content.size > 0) {
    const paragraphType = state.schema.nodes.paragraph
    if (!paragraphType) return false
    const parentNode = $from.node($from.depth - 1)
    const index = $from.index($from.depth - 1)
    if (!parentNode.canReplaceWith(index, index, paragraphType)) return false
    const emptyParagraph = paragraphType.create()
    const tr = state.tr.insert($from.before(), emptyParagraph)
    tr.setSelection(TextSelection.create(tr.doc, $from.pos + emptyParagraph.nodeSize))
    if (storedMarks) tr.setStoredMarks(storedMarks)
    tr.scrollIntoView()
    view.dispatch(tr)
    return true
  }

  const split = splitBlockAs((parent, atEnd) => {
    if (parent.type.name !== 'paragraph' && parent.type.name !== 'heading') return null
    const paragraphType = state.schema.nodes.paragraph
    if (atEnd && parent.type.name === 'heading' && paragraphType) {
      const validAttrs = paragraphType.create().attrs
      const attrs: Record<string, unknown> = { indent: null }
      for (const key of Object.keys(validAttrs)) {
        if (key !== 'indent' && Object.prototype.hasOwnProperty.call(parent.attrs, key)) {
          attrs[key] = parent.attrs[key]
        }
      }
      return { type: paragraphType, attrs }
    }
    return { type: parent.type, attrs: { ...parent.attrs, indent: null } }
  })
  return split(state, (tr) => {
    const marks = state.storedMarks || (state.selection.$to.parentOffset && state.selection.$from.marks())
    if (marks) tr.ensureMarks(marks.filter((mark) => editor.extensionManager.splittableMarks.includes(mark.type.name)))
    view.dispatch(tr)
  })
}

/** Tab / Shift+Tab indent blocks or nest list items, without moving focus; Mod+]/[ stays available. */
export const MailListIndent = Extension.create<MailListIndentOptions>({
  name: 'mailListIndent',
  // Keep priority below MailTable (default 100) so table Tab / Shift+Tab cell navigation
  // and last-cell row append always run first regardless of extension registration order.
  priority: 50,
  addOptions() {
    return { tabIndent: true }
  },
  addKeyboardShortcuts() {
    return {
      'Mod-]': () => selectionHasListItem(this.editor.state)
        ? this.editor.commands.sinkListItem('listItem')
        : this.editor.commands.indentMailBlock(),
      'Mod-[': () => selectionHasListItem(this.editor.state)
        ? this.editor.commands.liftListItem('listItem')
        : this.editor.commands.outdentMailBlock(),
    }
  },
  addProseMirrorPlugins() {
    const editor = this.editor
    const tabIndent = this.options.tabIndent
    return [new Plugin({
      props: {
        handleDOMEvents: {
          keydown(view, event) {
            // During IME composition (including keydown before view.composing flips),
            // bypass ProseMirror's keydown/keymap pipeline (ListItem, MailTable, MailListIndent)
            // without calling preventDefault(), so the IME receives Tab natively.
            if (event.key === 'Tab' && (event.isComposing || event.keyCode === 229 || view.composing)) {
              return true
            }
            return false
          },
        },
        handleKeyDown(view, event) {
          if (event.key !== 'Tab' || event.ctrlKey || event.metaKey || event.altKey) return false
          // Never block the IME from receiving Tab during composition.
          if (event.isComposing || event.keyCode === 229 || view.composing) return false
          if (!view.editable || !editor.isEditable) return false
          const direction = event.shiftKey ? -1 : 1
          if (!tabIndent) {
            // Template / signature editors keep native Tab on ordinary blocks, while
            // preserving pre-PR list-item Tab / Shift+Tab fallback (e.g. first list item
            // stays inside the editor instead of jumping focus out).
            if (!selectionHasListItem(view.state)) return false
            if (direction === 1) editor.commands.sinkListItem('listItem')
            else editor.commands.liftListItem('listItem')
            return true
          }
          // MailTable (priority 100) runs before MailListIndent (priority 50). Reaching here
          // inside a table means boundary navigation (e.g. Shift+Tab at cell (0,0)); keep focus
          // in the composer instead of indenting or escaping.
          if (isInTable(view.state)) return true
          if (selectionHasListItem(view.state)) {
            if (direction === 1) editor.commands.sinkListItem('listItem')
            else editor.commands.liftListItem('listItem')
            return true
          }
          const codeBlocks = collectSelectedCodeBlocks(view.state)
          if (codeBlocks) {
            stepCodeBlockIndent(editor, codeBlocks, direction)
            return true
          }
          if (direction === 1) editor.commands.indentMailBlock()
          else editor.commands.outdentMailBlock()
          return true
        },
      },
    })]
  },
})

type ComposingEditorView = Editor['view'] & {
  markCursor?: unknown
  domSel?: {
    sync: (force?: boolean) => void
    ignore?: () => void
    ensureListener?: () => void
    synced?: boolean
  }
}

/**
 * Protects active IME compositions (especially Windows WebView2 + TSF inline
 * preedit IMEs such as Weasel/Rime) from two ProseMirror failure modes:
 * 1. Letting keydown events during or closing composition reach ProseMirror's
 *    keymaps or `captureKeyDown`, which can preventDefault Backspace/Enter/Esc.
 * 2. Calling `domSel.sync()` (`Selection.collapse` / `extend`) while
 *    `view.composing` is true, which causes Chromium's Windows TSF bridge to
 *    terminate composition mid-edit and duplicate the preedit text.
 */
export const MailImeCompositionGuard = Extension.create({
  name: 'mailImeCompositionGuard',
  priority: 1000,
  addProseMirrorPlugins() {
    const releaseDeferred = new WeakMap<Editor['view'], () => void>()
    return [new Plugin({
      props: {
        handleDOMEvents: {
          keydown(view, event) {
            // During IME composition (including pre-compositionstart keydown and
            // WebView composition-ending keyCode 229 events), bypass ProseMirror's
            // keydown/keymap/captureKeyDown pipeline without calling preventDefault().
            if (event.isComposing || event.keyCode === 229 || view.composing) {
              return true
            }
            releaseDeferred.get(view)?.()
            return false
          },
          beforeinput(view, event) {
            if (!(event as InputEvent).isComposing && !view.composing) {
              releaseDeferred.get(view)?.()
            }
            return false
          },
          compositionend(view) {
            releaseDeferred.get(view)?.()
            // Must return false so prosemirror-view's own compositionend handler runs.
            return false
          },
          blur(view) {
            releaseDeferred.get(view)?.()
            return false
          },
          mousedown(view) {
            releaseDeferred.get(view)?.()
            return false
          },
          touchstart(view) {
            releaseDeferred.get(view)?.()
            return false
          },
          contextmenu(view) {
            releaseDeferred.get(view)?.()
            return false
          },
        },
      },
      view(editorView) {
        const internal = editorView as ComposingEditorView
        const domSel = internal.domSel
        if (!domSel || typeof domSel.sync !== 'function') {
          if (import.meta.env.DEV) {
            console.warn('MailImeCompositionGuard: EditorView.domSel.sync unavailable; mid-composition selection guard disabled.')
          }
          return {}
        }
        const hadOwnSync = Object.prototype.hasOwnProperty.call(domSel, 'sync')
        const previousSync = domSel.sync
        const originalSync = previousSync.bind(domSel)
        let deferredSync = false
        const release = () => {
          if (!deferredSync) return
          deferredSync = false
          domSel.synced = false
        }
        releaseDeferred.set(editorView, release)

        // Capture-phase listeners run before prosemirror-view's bubble-phase
        // initInput handlers, which invoke leaveComposition/endComposition on
        // missed compositionend or pointer/contextmenu exits before handleDOMEvents.
        const onCapturePointerExit = () => { release() }
        const onCaptureKeyOrBeforeInput = (event: Event) => {
          if (!deferredSync) return
          if ((event as KeyboardEvent | InputEvent).isComposing === false) {
            release()
          }
        }
        const dom = editorView.dom
        dom.addEventListener('keydown', onCaptureKeyOrBeforeInput, true)
        dom.addEventListener('beforeinput', onCaptureKeyOrBeforeInput, true)
        dom.addEventListener('mousedown', onCapturePointerExit, true)
        dom.addEventListener('touchstart', onCapturePointerExit, true)
        dom.addEventListener('contextmenu', onCapturePointerExit, true)

        const guardedSync = (force?: boolean) => {
          // `markCursor` is only set before composition begins (`!composing`).
          // Once `composing` is true, never overwrite browser DOM selection.
          if (internal.composing && !internal.markCursor) {
            deferredSync = true
            domSel.ensureListener?.()
            domSel.ignore?.()
            return
          }
          deferredSync = false
          originalSync(force)
        }
        domSel.sync = guardedSync
        return {
          update(view) {
            if (deferredSync && !view.composing) {
              release()
              originalSync()
            }
          },
          destroy() {
            release()
            releaseDeferred.delete(editorView)
            dom.removeEventListener('keydown', onCaptureKeyOrBeforeInput, true)
            dom.removeEventListener('beforeinput', onCaptureKeyOrBeforeInput, true)
            dom.removeEventListener('mousedown', onCapturePointerExit, true)
            dom.removeEventListener('touchstart', onCapturePointerExit, true)
            dom.removeEventListener('contextmenu', onCapturePointerExit, true)
            if (domSel.sync === guardedSync) {
              if (hadOwnSync) domSel.sync = previousSync
              else delete (domSel as { sync?: unknown }).sync
            }
          },
        }
      },
    })]
  },
})
