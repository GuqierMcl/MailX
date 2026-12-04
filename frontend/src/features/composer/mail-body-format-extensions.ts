import { Extension, Mark, Node, textblockTypeInputRule, type Command, type Editor } from '@tiptap/core'
import { Selection } from '@tiptap/pm/state'
import {
  isMailColor, isMailFont, isMailFontSize, isMailHighlight, isMailTextAlign,
  type MailColor, type MailFont, type MailFontSize, type MailHighlight, type MailTextAlign,
} from './mail-body-format'

declare module '@tiptap/core' {
  interface Commands<ReturnType> {
    mailTextAlign: {
      setMailTextAlign: (alignment: MailTextAlign) => ReturnType
      unsetMailTextAlign: () => ReturnType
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

/** Tab / Shift+Tab list nesting while keeping focus movable outside lists. */
export const MailListIndent = Extension.create({
  name: 'mailListIndent',
  addKeyboardShortcuts() {
    return {
      Tab: () => {
        if (!this.editor.isActive('listItem')) return false
        this.editor.commands.sinkListItem('listItem')
        return true
      },
      'Shift-Tab': () => {
        if (!this.editor.isActive('listItem')) return false
        this.editor.commands.liftListItem('listItem')
        return true
      },
    }
  },
})
