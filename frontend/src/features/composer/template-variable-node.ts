import { Mark, Node, mergeAttributes } from '@tiptap/core'
import { InputRule } from '@tiptap/core'
import { NodeSelection, TextSelection } from '@tiptap/pm/state'
import type { Node as ProseMirrorNode } from '@tiptap/pm/model'
import type { EditorView } from '@tiptap/pm/view'
import { t } from '@/i18n'
import type { TemplateVariable } from '@/generated/accounts'
import { cleanFallback, isRefreshVariable, isTemplateVariable, variableLabel } from './template-variables'

/**
 * Where a variable chip lives:
 * - `template`: the template editor. Clicking a chip edits its fallback.
 * - `draft`: the composer. A chip still in a draft is waiting for its value; clicking it lets the user type one.
 */
export type VariableMode = 'template' | 'draft'

/** A chip the user picked (click, Tab, Enter or "去填写"), for the host to open its popover. Arrow keys only select. */
export type ActiveVariable = { pos: number; key: TemplateVariable; fallback: string; element: HTMLElement }

/** Mutable so the host can swap its handlers without recreating the editor. */
export type VariableHost = {
  mode: VariableMode
  onActivate: (active: ActiveVariable | null) => void
  /** `{{` typed in the template editor: open the variable menu at the caret. */
  onTrigger?: (caret: DOMRect) => void
}

declare module '@tiptap/core' {
  interface Commands<ReturnType> {
    templateVariable: {
      insertTemplateVariable: (key: TemplateVariable) => ReturnType
      setVariableFallback: (pos: number, fallback: string) => ReturnType
      /** Replaces a chip with what the user typed; an empty value removes it. */
      fillTemplateVariable: (pos: number, value: string) => ReturnType
      /** Selects the next chip after the cursor and opens its box; false when there is none after it. */
      selectNextTemplateVariable: () => ReturnType
    }
  }
}

function variableAt(doc: ProseMirrorNode, pos: number): ProseMirrorNode | null {
  const node = doc.nodeAt(pos)
  return node?.type.name === 'templateVariable' ? node : null
}

/** Positions of every chip, in document order. */
function variablePositions(doc: ProseMirrorNode): number[] {
  const found: number[] = []
  doc.descendants((node, pos) => {
    if (node.type.name === 'templateVariable') found.push(pos)
  })
  return found
}

function activate(view: EditorView, host: VariableHost, pos: number) {
  const node = variableAt(view.state.doc, pos)
  const element = view.nodeDOM(pos)
  if (!node || !(element instanceof HTMLElement) || !isTemplateVariable(node.attrs.key)) return
  host.onActivate({ pos, key: node.attrs.key, fallback: String(node.attrs.fallback ?? ''), element })
}

/** `<span data-mailx-var="key" data-fallback="…">label</span>`: an atom the core fills in. */
export const TemplateVariableNode = Node.create<{ host: VariableHost | null }>({
  name: 'templateVariable',
  group: 'inline',
  inline: true,
  atom: true,
  selectable: true,
  draggable: false,

  addOptions() {
    return { host: null }
  },

  addAttributes() {
    return {
      key: {
        default: null,
        parseHTML: (element) => element.getAttribute('data-mailx-var'),
        renderHTML: (attributes) => ({ 'data-mailx-var': attributes.key }),
      },
      fallback: {
        default: '',
        parseHTML: (element) => cleanFallback(element.getAttribute('data-fallback') ?? ''),
        renderHTML: (attributes) => (attributes.fallback ? { 'data-fallback': attributes.fallback } : {}),
      },
    }
  },

  parseHTML() {
    // A filled value carries `data-mailx-value` and is ordinary text (LinkedVariableMark), not a chip.
    return [{ tag: 'span[data-mailx-var]', getAttrs: (element) => (
      !element.hasAttribute('data-mailx-value') && isTemplateVariable(element.getAttribute('data-mailx-var')) ? null : false) }]
  },

  renderHTML({ node, HTMLAttributes }) {
    const key = node.attrs.key as TemplateVariable
    return ['span', mergeAttributes(HTMLAttributes), isTemplateVariable(key) ? variableLabel(key) : '']
  },

  renderText({ node }) {
    return isTemplateVariable(node.attrs.key) ? `[${variableLabel(node.attrs.key)}]` : ''
  },

  addNodeView() {
    const host = this.options.host
    const editor = this.editor
    return ({ node, getPos }) => {
      let current = node
      const dom = document.createElement('span')
      dom.className = 'mail-variable'
      dom.contentEditable = 'false'
      dom.dataset.mode = host?.mode ?? 'template'
      const render = () => {
        const key = current.attrs.key as TemplateVariable
        const label = isTemplateVariable(key) ? variableLabel(key) : ''
        const fallback = String(current.attrs.fallback ?? '')
        dom.replaceChildren()
        const name = document.createElement('span')
        name.textContent = label
        dom.append(name)
        if (host?.mode === 'draft') {
          const pending = document.createElement('span')
          pending.className = 'mail-variable-pending'
          pending.textContent = t('composer:variable.pending')
          dom.append(pending)
          dom.setAttribute('aria-label', t('composer:variable.pendingLabel', { name: label }))
        } else {
          dom.toggleAttribute('data-has-fallback', Boolean(fallback))
          dom.setAttribute('aria-label', fallback
            ? t('composer:variable.labelWithFallback', { name: label, fallback })
            : t('composer:variable.label', { name: label }))
        }
        dom.title = fallback ? t('composer:variable.fallbackHint', { fallback }) : ''
      }
      render()
      // Picking a chip selects it and opens its box, also when it was already selected.
      const pick = (event: MouseEvent) => {
        const pos = typeof getPos === 'function' ? getPos() : undefined
        if (!host || pos === undefined || !editor.isEditable) return
        event.preventDefault()
        editor.view.dispatch(editor.state.tr.setSelection(NodeSelection.create(editor.state.doc, pos)))
        editor.view.focus()
        activate(editor.view, host, pos)
      }
      dom.addEventListener('mousedown', pick)
      return {
        dom,
        destroy() { dom.removeEventListener('mousedown', pick) },
        update(next) {
          if (next.type !== current.type) return false
          current = next
          render()
          return true
        },
        selectNode() { dom.dataset.selected = '' },
        deselectNode() { delete dom.dataset.selected },
        ignoreMutation: () => true,
      }
    }
  },

  addCommands() {
    return {
      insertTemplateVariable: (key) => ({ chain }) => chain()
        .insertContent([{ type: this.name, attrs: { key, fallback: '' } }])
        .run(),
      setVariableFallback: (pos, fallback) => ({ tr, state, dispatch }) => {
        const node = variableAt(state.doc, pos)
        if (!node) return false
        if (dispatch) tr.setNodeMarkup(pos, undefined, { ...node.attrs, fallback: cleanFallback(fallback) })
        return true
      },
      fillTemplateVariable: (pos, value) => ({ tr, state, dispatch }) => {
        const node = variableAt(state.doc, pos)
        if (!node) return false
        if (dispatch) {
          const text = value.trim()
          if (text) tr.replaceWith(pos, pos + node.nodeSize, state.schema.text(text, node.marks))
          else tr.delete(pos, pos + node.nodeSize)
          tr.setSelection(TextSelection.create(tr.doc, Math.min(pos + text.length, tr.doc.content.size)))
        }
        return true
      },
      selectNextTemplateVariable: () => ({ state, tr, dispatch, view }) => {
        const from = state.selection instanceof NodeSelection ? state.selection.from + 1 : state.selection.from
        // No wrapping: past the last chip, Tab leaves the body as usual.
        const next = variablePositions(state.doc).find((pos) => pos >= from)
        if (next === undefined) return false
        if (dispatch) {
          tr.setSelection(NodeSelection.create(state.doc, next)).scrollIntoView()
          const host = this.options.host
          if (host) activate(view, host, next)
        }
        return true
      },
    }
  },

  addKeyboardShortcuts() {
    return {
      // Tab jumps between chips while any wait in a draft; otherwise Tab keeps its usual meaning.
      Tab: () => this.options.host?.mode === 'draft' && this.editor.commands.selectNextTemplateVariable(),
      Enter: () => {
        const { selection } = this.editor.state
        if (!(selection instanceof NodeSelection) || selection.node.type.name !== this.name || !this.options.host) return false
        activate(this.editor.view, this.options.host, selection.from)
        return true
      },
    }
  },

  addInputRules() {
    const host = this.options.host
    if (host?.mode !== 'template') return []
    return [new InputRule({
      find: /\{\{$/,
      handler: ({ range, chain }) => {
        chain().deleteRange({ from: range.from, to: range.to }).run()
        const view = this.editor.view
        requestAnimationFrame(() => {
          if (this.editor.isDestroyed) return
          const at = view.coordsAtPos(view.state.selection.from)
          host.onTrigger?.(new DOMRect(at.left, at.top, 1, Math.max(at.bottom - at.top, 16)))
        })
      },
    })]
  },
})

/**
 * `<span data-mailx-var data-mailx-value>`: a value the app filled in. It stays marked while its text is unchanged,
 * so the core can fill it again when the recipients or the sender change; editing it turns it back into ordinary
 * text. Values that follow nothing (today, the original message) keep a plain look.
 */
export const LinkedVariableMark = Mark.create({
  name: 'linkedVariable',
  inclusive: false,
  addAttributes() {
    return {
      key: {
        default: null,
        parseHTML: (element) => element.getAttribute('data-mailx-var'),
        renderHTML: (attributes) => ({ 'data-mailx-var': attributes.key }),
      },
      value: {
        default: '',
        parseHTML: (element) => element.getAttribute('data-mailx-value') ?? '',
        renderHTML: (attributes) => ({ 'data-mailx-value': attributes.value }),
      },
      fallback: {
        default: '',
        parseHTML: (element) => cleanFallback(element.getAttribute('data-fallback') ?? ''),
        renderHTML: (attributes) => (attributes.fallback ? { 'data-fallback': attributes.fallback } : {}),
      },
    }
  },
  parseHTML() {
    return [{ tag: 'span[data-mailx-var][data-mailx-value]', getAttrs: (element) => (
      isTemplateVariable(element.getAttribute('data-mailx-var')) ? null : false) }]
  },
  renderHTML({ mark, HTMLAttributes }) {
    const key = mark.attrs.key
    const refreshable = isRefreshVariable(key)
    const followsSender = key === 'myName' || key === 'myEmail'
    return ['span', mergeAttributes(HTMLAttributes, {
      class: refreshable ? 'mail-linked-value mail-linked-value-follows' : 'mail-linked-value',
      ...(refreshable ? { title: t(followsSender ? 'composer:variable.followsSender' : 'composer:variable.followsRecipient') } : {}),
    }), 0]
  },
})

/**
 * `<span data-mailx-filled>`: a value the core just filled in. The composer shows it with a short highlight and
 * then drops the mark again; it never reaches a sent message. Drafts saved before filled values kept their key
 * still carry it.
 */
export const FilledVariableMark = Mark.create({
  name: 'filledVariable',
  inclusive: false,
  parseHTML() {
    return [{ tag: 'span[data-mailx-filled]' }]
  },
  renderHTML() {
    return ['span', { 'data-mailx-filled': '', class: 'mail-filled-variable' }, 0]
  },
})

/** Whether the document still carries a filled-value highlight. */
export function hasFilledMarks(doc: ProseMirrorNode): boolean {
  let found = false
  doc.descendants((node) => {
    if (found) return false
    if (node.marks.some((mark) => mark.type.name === 'filledVariable')) found = true
    return !found
  })
  return found
}
