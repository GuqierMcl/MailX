import { t } from '@/i18n'
import { canInsertNode, generateHTML, isNodeSelection, mergeAttributes, nodeInputRule, Node, type CommandProps, type EditorOptions } from '@tiptap/core'
import HardBreak from '@tiptap/extension-hard-break'
import Link from '@tiptap/extension-link'
import { Markdown } from '@tiptap/markdown'
import { DOMParser, Fragment, Slice } from '@tiptap/pm/model'
import { NodeSelection, Plugin, TextSelection } from '@tiptap/pm/state'
import StarterKit from '@tiptap/starter-kit'
import { createCjkMarked } from '@/lib/cjk-markdown'
import { InlineImageNode, type InlineImageController } from './inline-image'
import {
  formatMailColwidth, isMailCellBg, isMailColor, isMailFirstIndent, isMailFont, isMailFontSize,
  isMailHighlight, isMailTextAlign, MAIL_CELL_BG_HEX, MAIL_FIRST_INDENT, MAIL_HIGHLIGHT_HEX,
  MAIL_MAX_COLSPAN, MAIL_MAX_ROWSPAN, MAIL_TEXT_COLOR_HEX,
  normalizeMailRuleColor, normalizeMailRuleHeight, normalizeMailRuleWidth,
  parseMailColwidth, parseMailIndent, parseMailSpan,
} from './mail-body-format'
import { MailBlockIndent, MailCodeBlock, MailImeCompositionGuard, MailListIndent, MailTextAlignment, MailTextColor, MailTextFont, MailTextHighlight, MailTextSize } from './mail-body-format-extensions'
import { MAIL_INNER_BLOCK_CONTENT, MAIL_TABLE_EXTENSIONS } from './mail-table'
import { FilledVariableMark, LinkedVariableMark, TemplateVariableNode, type VariableHost } from './template-variable-node'
import { cleanFallback, isTemplateVariable } from './template-variables'

/** Keep the editing schema in step with the core's outgoing HTML whitelist. */
export function allowedMailLink(value: string): boolean {
  if (!/^(https?:\/\/|mailto:)/i.test(value) || Array.from(value).some((character) => character.charCodeAt(0) <= 32 || character.charCodeAt(0) === 127)) return false
  try {
    const url = new URL(value)
    return url.protocol === 'mailto:' ? url.pathname.length > 0 : url.hostname.length > 0
  } catch {
    return false
  }
}

/** Controlled styling of a horizontal rule: a short signature line, a coloured rule and so on. */
export type MailDividerAttrs = {
  color?: string | null
  width?: string | null
  height?: string | null
  align?: 'center' | 'right' | null
}

declare module '@tiptap/core' {
  interface Commands<ReturnType> {
    mailDivider: {
      /** Inserts a horizontal rule with the given controlled length, colour, thickness and alignment. */
      insertMailDivider: (attrs?: MailDividerAttrs) => ReturnType
    }
  }
}

// HardBreak's default Mod-Enter would consume the composer's send shortcut.
const MailHardBreak = HardBreak.extend({
  addKeyboardShortcuts() {
    return { 'Shift-Enter': () => this.editor.commands.setHardBreak() }
  },
})

/**
 * The composer's horizontal rule. Beyond the stock rule it keeps the length, colour,
 * thickness and alignment of a line pasted from another mail client as controlled
 * `data-` attributes — the same CSP-safe form as alignment and text colours.
 */
const MailHorizontalRule = Node.create({
  name: 'horizontalRule',
  group: 'block',
  markdownTokenName: 'hr',
  addAttributes() {
    return {
      color: {
        default: null,
        parseHTML: (element) => normalizeMailRuleColor(element.getAttribute('data-rule-color')),
        renderHTML: (attributes) => (attributes.color ? { 'data-rule-color': attributes.color } : {}),
      },
      width: {
        default: null,
        parseHTML: (element) => normalizeMailRuleWidth(element.getAttribute('data-rule-width')),
        renderHTML: (attributes) => (attributes.width ? { 'data-rule-width': attributes.width } : {}),
      },
      height: {
        default: null,
        parseHTML: (element) => normalizeMailRuleHeight(element.getAttribute('data-rule-height')),
        renderHTML: (attributes) => (attributes.height ? { 'data-rule-height': attributes.height } : {}),
      },
      align: {
        default: null,
        parseHTML: (element) => {
          const align = element.getAttribute('data-align')
          return isMailTextAlign(align) ? align : null
        },
        renderHTML: (attributes) => (isMailTextAlign(attributes.align) ? { 'data-align': attributes.align } : {}),
      },
    }
  },
  parseHTML() {
    return [{ tag: 'hr' }]
  },
  renderHTML({ HTMLAttributes }) {
    return ['hr', mergeAttributes(HTMLAttributes)]
  },
  parseMarkdown: (_token, helpers) => helpers.createNode('horizontalRule'),
  renderMarkdown: () => '---',
  addInputRules() {
    return [nodeInputRule({ find: /^(?:---|—-|___\s|\*\*\*\s)$/, type: this.type })]
  },
  addNodeView() {
    const editor = this.editor
    return ({ node, getPos }) => {
      // The packaged app's CSP blocks a `style` attribute written through markup,
      // so the line's own length and colour are applied through the CSSOM instead.
      const dom = document.createElement('hr')
      let current = node
      const paint = () => {
        dom.style.borderTopWidth = current.attrs.height ?? ''
        dom.style.borderTopColor = current.attrs.color ?? ''
        dom.style.width = current.attrs.width ?? ''
        dom.style.marginLeft = current.attrs.width && current.attrs.align ? 'auto' : ''
        dom.style.marginRight = current.attrs.width && current.attrs.align === 'center' ? 'auto' : ''
      }
      paint()
      // Clicking the line selects the rule itself, so the divider dialog can change it in place.
      const selectRule = (event: MouseEvent) => {
        if (event.button !== 0 || !editor.isEditable) return
        const pos = typeof getPos === 'function' ? getPos() : undefined
        if (typeof pos !== 'number') return
        event.preventDefault()
        event.stopPropagation()
        editor.chain().focus().setNodeSelection(pos).run()
      }
      dom.addEventListener('mousedown', selectRule)
      return {
        dom,
        update(next) {
          if (next.type !== current.type) return false
          current = next
          paint()
          return true
        },
        selectNode() { dom.classList.add('ProseMirror-selectednode') },
        deselectNode() { dom.classList.remove('ProseMirror-selectednode') },
        ignoreMutation: () => true,
        destroy() { dom.removeEventListener('mousedown', selectRule) },
      }
    }
  },
  addCommands() {
    const insertRule = (attrs?: MailDividerAttrs) => ({ chain, state }: CommandProps) => {
      if (!canInsertNode(state, state.schema.nodes[this.name])) return false
      const { selection } = state
      const { $to: $originTo } = selection
      const rule = { type: this.name, attrs: attrs ?? {} }
      const currentChain = chain()
      if (isNodeSelection(selection)) currentChain.insertContentAt($originTo.pos, rule)
      else currentChain.insertContent(rule)
      return currentChain
        .command(({ state: chainState, tr, dispatch }) => {
          if (dispatch) {
            const { $to } = tr.selection
            const posAfter = $to.end()
            if ($to.nodeAfter) {
              if ($to.nodeAfter.isTextblock) tr.setSelection(TextSelection.create(tr.doc, $to.pos + 1))
              else if ($to.nodeAfter.isBlock) tr.setSelection(NodeSelection.create(tr.doc, $to.pos))
              else tr.setSelection(TextSelection.create(tr.doc, $to.pos))
            } else {
              const nodeType = chainState.schema.nodes.paragraph ?? $to.parent.type.contentMatch.defaultType
              const appended = nodeType?.create()
              if (appended) {
                tr.insert(posAfter, appended)
                tr.setSelection(TextSelection.create(tr.doc, posAfter + 1))
              }
            }
            tr.scrollIntoView()
          }
          return true
        })
        .run()
    }
    return {
      setHorizontalRule: () => insertRule(),
      insertMailDivider: insertRule,
    }
  },
})

/** Controlled editable container for an email signature block (`<div data-mailx-signature="...">`). */
export const SignatureBlock = Node.create({
  name: 'signatureBlock',
  group: 'block',
  content: MAIL_INNER_BLOCK_CONTENT,
  defining: true,
  isolating: false,
  addAttributes() {
    return {
      signatureId: {
        default: '',
        parseHTML: (element) => element.getAttribute('data-mailx-signature') ?? '',
        renderHTML: (attributes) => ({ 'data-mailx-signature': String(attributes.signatureId ?? '') }),
      },
      // The backend writes how the signature is authored. Keep it across a parse/render round trip so
      // saving a draft from the rich editor does not downgrade a source signature; absent means visual.
      signatureMode: {
        default: 'visual',
        parseHTML: (element) => (element.getAttribute('data-mailx-signature-mode') === 'source' ? 'source' : 'visual'),
        renderHTML: (attributes) => (attributes.signatureMode === 'source' ? { 'data-mailx-signature-mode': 'source' } : {}),
      },
    }
  },
  parseHTML() {
    return [{
      tag: 'div[data-mailx-signature]',
      // A source signature is the read-only atom below. It never enters the editable schema, where
      // Tiptap would rewrite its tables and inline styles into ordinary paragraphs and marks.
      getAttrs: (element) => (element.getAttribute('data-mailx-signature-mode') === 'source' ? false : null),
    }]
  },
  renderHTML({ HTMLAttributes }) {
    return ['div', mergeAttributes(HTMLAttributes), 0]
  },
})

export type SourceSignatureOptions = { controller: InlineImageController | null }

/**
 * Re-apply every inline style through the CSSOM. The packaged app's CSP allows only `style-src
 * 'self'` (desktop/tauri.conf.json), which blocks a `style` attribute parsed from markup but not
 * properties assigned through `element.style` — React's `style` prop depends on the same rule.
 * Without this pass a source signature would lose its colors and spacing in the app while the
 * sent copy kept them.
 */
function reapplyInlineStyles(root: HTMLElement) {
  for (const element of Array.from(root.querySelectorAll<HTMLElement>('[style]'))) {
    const cssText = element.getAttribute('style') ?? ''
    element.removeAttribute('style')
    element.style.cssText = cssText
  }
}

/**
 * The `<div data-mailx-signature-mode="source">` element for a node, contents included.
 * This element is what `getHTML()` and clipboard copy serialize, so its markup stays verbatim.
 * The node view below paints the copy that is actually displayed and applies the CSP-proof
 * styles there (see `reapplyInlineStyles`).
 */
function sourceSignatureElement(signatureId: unknown, html: unknown): HTMLElement {
  const dom = document.createElement('div')
  dom.setAttribute('data-mailx-signature', String(signatureId ?? ''))
  dom.setAttribute('data-mailx-signature-mode', 'source')
  // The core already cleaned this fragment with the signature profile. Assigning it through
  // innerHTML does not execute script elements, and the atom is never editable. (Inline event
  // handler attributes could still fire, which is what filterClipboardHtml strips for pasted copy.)
  dom.innerHTML = String(html ?? '')
  return dom
}

/**
 * A signature written as HTML source, shown as one read-only atom. Its markup is kept verbatim:
 * tables, `font`/`center` and controlled inline styles never pass through the rich-text schema.
 * The block can be selected, deleted or replaced as a whole, not edited inside.
 */
export const SourceSignatureBlock = Node.create<SourceSignatureOptions>({
  name: 'sourceSignatureBlock',
  group: 'block',
  atom: true,
  selectable: true,
  draggable: false,
  addOptions() {
    return { controller: null }
  },
  addAttributes() {
    return {
      signatureId: {
        default: '',
        parseHTML: (element) => element.getAttribute('data-mailx-signature') ?? '',
        renderHTML: () => ({}),
      },
      mode: {
        default: 'source',
        parseHTML: () => 'source',
        renderHTML: () => ({}),
      },
      html: {
        default: '',
        parseHTML: (element) => element.innerHTML,
        renderHTML: () => ({}),
      },
    }
  },
  parseHTML() {
    // Higher priority than SignatureBlock, and only the exact source spelling.
    return [{ tag: 'div[data-mailx-signature][data-mailx-signature-mode="source"]', priority: 60 }]
  },
  renderHTML({ node }) {
    return sourceSignatureElement(node.attrs.signatureId, node.attrs.html)
  },
  addNodeView() {
    const controller = this.options.controller
    return ({ node }) => {
      let current = node
      // Bumped on every repaint so a slow preview never lands in a newer block.
      let token = 0
      const dom = document.createElement('div')
      dom.className = 'mail-source-signature'

      // `cid:` references resolve to the draft's inline attachments, exactly like the body's own images.
      const hydrateImages = () => {
        const mine = ++token
        if (!controller) return
        for (const image of Array.from(dom.querySelectorAll<HTMLImageElement>('img[src^="cid:"]'))) {
          const cid = (image.getAttribute('src') ?? '').slice('cid:'.length)
          if (!controller.has(cid)) continue
          void controller.load(cid).then((url) => {
            if (mine !== token || !url) return
            image.setAttribute('src', url)
          })
        }
      }
      const paint = () => {
        dom.setAttribute('data-mailx-signature', String(current.attrs.signatureId ?? ''))
        dom.setAttribute('data-mailx-signature-mode', 'source')
        dom.innerHTML = String(current.attrs.html ?? '')
        // Repaint rebuilds the markup, so the CSP-proof styles have to be re-applied too.
        reapplyInlineStyles(dom)
        hydrateImages()
      }
      paint()
      const unsubscribe = controller?.subscribe(paint)

      return {
        dom,
        update(next) {
          if (next.type !== current.type) return false
          const changed = next.attrs.signatureId !== current.attrs.signatureId || next.attrs.html !== current.attrs.html
          current = next
          if (changed) paint()
          return true
        },
        selectNode() { dom.classList.add('ProseMirror-selectednode') },
        deselectNode() { dom.classList.remove('ProseMirror-selectednode') },
        ignoreMutation: () => true,
        destroy() {
          token += 1
          unsubscribe?.()
        },
      }
    }
  },
})

function richHtmlBlockElement(html: unknown): HTMLElement {
  const dom = document.createElement('div')
  dom.setAttribute('data-mailx-html-block', '')
  // The core already cleaned this fragment with the strict RichBlock profile.
  dom.innerHTML = String(html ?? '')
  return dom
}

/**
 * An isolated rich HTML block authored via MCP / AI (`<div data-mailx-html-block>`),
 * rendered as one read-only atom so controlled inline styles and layout tables
 * round-trip through the composer without Tiptap rewriting them.
 */
export const RichHtmlBlock = Node.create<SourceSignatureOptions>({
  name: 'richHtmlBlock',
  group: 'block',
  atom: true,
  selectable: true,
  draggable: false,
  isolating: true,
  addOptions() {
    return { controller: null }
  },
  addAttributes() {
    return {
      html: {
        default: '',
        parseHTML: (element) => element.innerHTML,
        renderHTML: () => ({}),
      },
    }
  },
  parseHTML() {
    return [{ tag: 'div[data-mailx-html-block]', priority: 60 }]
  },
  renderHTML({ node }) {
    return richHtmlBlockElement(node.attrs.html)
  },
  addNodeView() {
    const controller = this.options.controller
    return ({ node }) => {
      let current = node
      let token = 0
      const dom = document.createElement('div')
      dom.className = 'mail-rich-html-block'

      const hydrateImages = () => {
        const mine = ++token
        if (!controller) return
        for (const image of Array.from(dom.querySelectorAll<HTMLImageElement>('img[src^="cid:"]'))) {
          const cid = (image.getAttribute('src') ?? '').slice('cid:'.length)
          if (!controller.has(cid)) continue
          void controller.load(cid).then((url) => {
            if (mine !== token || !url) return
            image.setAttribute('src', url)
          })
        }
      }
      const paint = () => {
        dom.setAttribute('data-mailx-html-block', '')
        dom.innerHTML = String(current.attrs.html ?? '')
        reapplyInlineStyles(dom)
        hydrateImages()
      }
      const handleAnchorClick = (event: MouseEvent) => {
        if (event.target instanceof HTMLElement && event.target.closest('a')) {
          event.preventDefault()
          event.stopPropagation()
        }
      }
      dom.addEventListener('click', handleAnchorClick)
      paint()
      const unsubscribe = controller?.subscribe(paint)

      return {
        dom,
        update(next) {
          if (next.type !== current.type) return false
          const changed = next.attrs.html !== current.attrs.html
          current = next
          if (changed) paint()
          return true
        },
        selectNode() { dom.classList.add('ProseMirror-selectednode') },
        deselectNode() { dom.classList.remove('ProseMirror-selectednode') },
        ignoreMutation: () => true,
        stopEvent: (event) => event.target instanceof HTMLElement && Boolean(event.target.closest('a')),
        destroy() {
          token += 1
          dom.removeEventListener('click', handleAnchorClick)
          unsubscribe?.()
        },
      }
    }
  },
})

const MailLink = Link.extend({
  addAttributes() {
    return { href: { default: null } }
  },
  parseMarkdown(token, helpers) {
    const content = helpers.parseInline(token.tokens || [])
    return allowedMailLink(token.href ?? '') ? helpers.applyMark('link', content, { href: token.href }) : content
  },
}).configure({
  openOnClick: false,
  autolink: true,
  linkOnPaste: true,
  markdownLinks: true,
  defaultProtocol: 'https',
  HTMLAttributes: { target: null, rel: null, class: null },
  isAllowedUri: allowedMailLink,
  shouldAutoLink: allowedMailLink,
})

function cssDeclaration(style: string | null, property: string): string | null {
  if (!style) return null
  for (const part of style.split(';')) {
    const colon = part.indexOf(':')
    if (colon < 0) continue
    if (part.slice(0, colon).trim().toLowerCase() === property) {
      return part.slice(colon + 1).replace(/\s*!\s*important\s*$/i, '').trim()
    }
  }
  return null
}

/** The length, thickness, colour and alignment a copied `<hr>` was drawn with. */
function clipboardRule(element: Element) {
  const style = element.getAttribute('style') ?? ''
  const borderTop = cssDeclaration(style, 'border-top')
  const shorthandColor = borderTop ? /(#[0-9a-f]{3,6}|rgba?\([^)]*\))/i.exec(borderTop)?.[1] ?? null : null
  const shorthandPixels = borderTop ? /(\d+(?:\.\d+)?)px/i.exec(borderTop)?.[1] ?? null : null
  const color = normalizeMailRuleColor(element.getAttribute('data-rule-color'))
    ?? normalizeMailRuleColor(cssDeclaration(style, 'border-top-color'))
    ?? normalizeMailRuleColor(cssDeclaration(style, 'border-color'))
    ?? normalizeMailRuleColor(cssDeclaration(style, 'background-color'))
    ?? normalizeMailRuleColor(shorthandColor)
    ?? normalizeMailRuleColor(element.getAttribute('color'))
  const width = normalizeMailRuleWidth(element.getAttribute('data-rule-width'))
    ?? normalizeMailRuleWidth(cssDeclaration(style, 'width'))
    ?? normalizeMailRuleWidth(element.getAttribute('width'))
  const height = normalizeMailRuleHeight(element.getAttribute('data-rule-height'))
    ?? normalizeMailRuleHeight(cssDeclaration(style, 'height'))
    ?? normalizeMailRuleHeight(shorthandPixels ? `${shorthandPixels}px` : null)
    ?? normalizeMailRuleHeight(cssDeclaration(style, 'border-top-width'))
    ?? normalizeMailRuleHeight(element.getAttribute('size'))
  const marginParts = cssDeclaration(style, 'margin')?.split(/\s+/).filter(Boolean) ?? []
  const marginAlign = marginParts.length === 2 && marginParts[1].toLowerCase() === 'auto'
    ? 'center'
    : marginParts.length === 4 && marginParts[1].toLowerCase() === 'auto' && marginParts[3].toLowerCase() === 'auto'
      ? 'center'
      : marginParts.length === 4 && marginParts[3].toLowerCase() === 'auto'
        ? 'right'
        : null
  const align = (element.getAttribute('data-align') ?? element.getAttribute('align') ?? marginAlign ?? '').trim().toLowerCase()
  // Reading the plain rule's outgoing style back as explicit attributes would pin it to a
  // fixed grey instead of the theme border, so keep a bare default rule bare.
  if (!width && !align && color === '#d1d5db' && height === '1px') return { color: null, width: null, height: null, align: null }
  return { color, width, height, align: isMailTextAlign(align) ? align : null }
}

function normalizeHexColor(value: string | null): string | null {
  if (!value) return null
  const trimmed = value.trim().toLowerCase()
  if (/^#[0-9a-f]{6}$/.test(trimmed)) return trimmed
  if (/^#[0-9a-f]{3}$/.test(trimmed)) {
    return `#${trimmed[1]}${trimmed[1]}${trimmed[2]}${trimmed[2]}${trimmed[3]}${trimmed[3]}`
  }
  const rgb = /^rgb\(\s*(\d{1,3})\s*,\s*(\d{1,3})\s*,\s*(\d{1,3})\s*\)$/.exec(trimmed)
  if (rgb) {
    const channels = [Number(rgb[1]), Number(rgb[2]), Number(rgb[3])]
    if (channels.every((c) => c >= 0 && c <= 255)) {
      return `#${channels.map((c) => c.toString(16).padStart(2, '0')).join('')}`
    }
  }
  return null
}

function normalizeAlign(value: string | null): 'center' | 'right' | null {
  if (!value) return null
  const lower = value.trim().toLowerCase()
  return lower === 'center' || lower === 'right' ? lower : null
}

function unwrapElement(element: Element) {
  element.replaceWith(...Array.from(element.childNodes))
}

function wrapChildrenWith(element: Element, tagName: string) {
  const wrapper = document.createElement(tagName)
  wrapper.append(...Array.from(element.childNodes))
  element.append(wrapper)
}

function wrapChildrenWithAttr(element: Element, tagName: string, attrName: string, attrValue: string) {
  const wrapper = document.createElement(tagName)
  wrapper.setAttribute(attrName, attrValue)
  wrapper.append(...Array.from(element.childNodes))
  element.append(wrapper)
}

function isClipboardLayoutTable(table: Element): boolean {
  const role = table.getAttribute('role')?.trim().toLowerCase()
  if (role === 'presentation' || role === 'none') return true
  if (table.querySelector('table')) return true
  const cells = Array.from(table.querySelectorAll('td, th')).filter((cell) => cell.closest('table') === table)
  if (cells.length === 0) return true
  const hasTh = cells.some((cell) => cell.tagName === 'TH') || Boolean(table.querySelector('thead'))
  // A 1x1 borderless wrapper table is a layout box, whereas Excel/Sheets/Numbers
  // multi-cell selections frequently carry border="0" and must be preserved.
  if (cells.length === 1 && !hasTh && table.getAttribute('border')?.trim() === '0') return true
  return false
}

export { clipboardMayContainFiles, shouldPreferHtmlPaste } from './clipboard-paste'

/**
 * Clipboard HTML is never mounted. Remove active content and all incidental
 * attributes before ProseMirror parses it into the small editing schema. Common
 * table structures and inline formatting from emails / spreadsheets are normalized
 * into MailX's controlled elements and `data-*` attributes; `style` never survives.
 * The core independently sanitizes every save; this is the editing boundary.
 */
export function filterClipboardHtml(html: string): string {
  // A template's inert document never loads image/iframe resources while we
  // inspect them; DOMParser.parseFromString can fetch those before filtering.
  const template = document.createElement('template')
  template.innerHTML = html
  template.content.querySelectorAll('script,style,iframe,object,embed,svg,math,template,noscript,img,video,audio,source,link,meta,colgroup,col').forEach((element) => element.remove())

  // Unwrap layout tables outer-first so an inner data table inside a marketing wrapper survives.
  for (const table of Array.from(template.content.querySelectorAll('table'))) {
    if (!isClipboardLayoutTable(table)) continue
    for (const part of Array.from(table.querySelectorAll('thead,tbody,tfoot,tr,td,th')).filter((el) => el.closest('table') === table)) {
      if ((part.tagName === 'TD' || part.tagName === 'TH') && !part.querySelector('p,div,h1,h2,h3,h4,h5,h6,ul,ol,blockquote,pre,table')) {
        const p = document.createElement('p')
        p.append(...Array.from(part.childNodes))
        part.replaceWith(p)
      } else {
        unwrapElement(part)
      }
    }
    unwrapElement(table)
  }

  // Convert table captions into a bold lead paragraph and promote `<thead><td>` to `<th>`.
  for (const caption of Array.from(template.content.querySelectorAll('caption'))) {
    const table = caption.closest('table')
    if (table && caption.textContent?.trim()) {
      const p = document.createElement('p')
      const strong = document.createElement('strong')
      strong.append(...Array.from(caption.childNodes))
      p.append(strong)
      table.before(p)
    }
    caption.remove()
  }
  for (const cell of Array.from(template.content.querySelectorAll('thead td'))) {
    const th = document.createElement('th')
    for (const attr of Array.from(cell.attributes)) th.setAttribute(attr.name, attr.value)
    th.append(...Array.from(cell.childNodes))
    cell.replaceWith(th)
  }

  // Downgrade h4-h6 to h3 to keep heading semantics from pasted documents and emails.
  for (const heading of Array.from(template.content.querySelectorAll('h4,h5,h6'))) {
    const h3 = document.createElement('h3')
    for (const attr of Array.from(heading.attributes)) h3.setAttribute(attr.name, attr.value)
    h3.append(...Array.from(heading.childNodes))
    heading.replaceWith(h3)
  }

  const CELL_BLOCKS = 'p,h1,h2,h3,ul,ol,blockquote,pre,hr,div'
  for (const element of Array.from(template.content.querySelectorAll('*'))) {
    const tag = element.tagName
    const style = element.getAttribute('style')
    const href = tag === 'A' ? element.getAttribute('href') : null
    const start = tag === 'OL' ? element.getAttribute('start') : null
    const alignment = /^(P|H[1-3])$/.test(tag)
      ? (element.hasAttribute('data-align')
        ? normalizeAlign(element.getAttribute('data-align'))
        : (element.closest('table')
          ? normalizeAlign(element.getAttribute('align')) ?? normalizeAlign(cssDeclaration(style, 'text-align'))
          : null))
      : null
    const indent = /^(P|H[1-3])$/.test(tag) && !element.closest('li') ? parseMailIndent(element.getAttribute('data-indent')) : null
    const firstIndent = tag === 'P' && !element.closest('li') ? element.getAttribute('data-first-indent') : null

    // Table cell metadata: colspan/rowspan, controlled background, colwidth, and cell alignment.
    const isCell = tag === 'TD' || tag === 'TH'
    const colspan = isCell ? parseMailSpan(element.getAttribute('colspan'), MAIL_MAX_COLSPAN) : 1
    const rowspan = isCell ? parseMailSpan(element.getAttribute('rowspan'), MAIL_MAX_ROWSPAN) : 1
    const rawBg = isCell ? element.getAttribute('data-bg') : null
    const styleBgHex = isCell
      ? normalizeHexColor(cssDeclaration(style, 'background-color')) ?? normalizeHexColor(element.getAttribute('bgcolor'))
      : null
    const cellBg = isMailCellBg(rawBg) ? rawBg : (styleBgHex ? MAIL_CELL_BG_HEX[styleBgHex] ?? null : null)
    const colwidth = isCell ? formatMailColwidth(parseMailColwidth(element.getAttribute('data-colwidth'), colspan)) : null
    const cellAlign = isCell
      ? normalizeAlign(element.getAttribute('data-align'))
        ?? normalizeAlign(element.getAttribute('align'))
        ?? normalizeAlign(cssDeclaration(style, 'text-align'))
      : null

    // Inline style normalization from historical emails / spreadsheets / docs.
    if (style && (tag === 'TD' || tag === 'SPAN' || tag === 'FONT' || tag === 'B' || tag === 'STRONG' || tag === 'I' || tag === 'EM' || tag === 'U' || tag === 'S')) {
      const weight = cssDeclaration(style, 'font-weight')?.toLowerCase() ?? ''
      if (weight === 'bold' || weight === 'bolder' || (/^\d+$/.test(weight) && Number(weight) >= 600)) {
        if (tag !== 'B' && tag !== 'STRONG') wrapChildrenWith(element, 'strong')
      }
      const fontStyle = cssDeclaration(style, 'font-style')?.toLowerCase() ?? ''
      if (fontStyle === 'italic' || fontStyle === 'oblique') {
        if (tag !== 'I' && tag !== 'EM') wrapChildrenWith(element, 'em')
      }
      const deco = cssDeclaration(style, 'text-decoration')?.toLowerCase() ?? ''
      if (deco.includes('underline') && tag !== 'U') wrapChildrenWith(element, 'u')
      if (deco.includes('line-through') && tag !== 'S') wrapChildrenWith(element, 's')
    }

    // Controlled MailX inline text color, highlight, font and size: keep valid
    // palette attributes and exact MailX palette hex styles while dropping
    // arbitrary external CSS (`style` never survives).
    const rawColor = tag === 'SPAN' ? element.getAttribute('data-color') : null
    const styleColorHex = (tag === 'SPAN' || tag === 'FONT' || tag === 'A' || tag === 'B' || tag === 'STRONG' || tag === 'I' || tag === 'EM' || tag === 'U' || tag === 'S' || tag === 'MARK')
      ? normalizeHexColor(cssDeclaration(style, 'color')) ?? (tag === 'FONT' ? normalizeHexColor(element.getAttribute('color')) : null)
      : null
    const textColor = isMailColor(rawColor) ? rawColor : (styleColorHex ? MAIL_TEXT_COLOR_HEX[styleColorHex] ?? null : null)

    const rawHighlight = tag === 'MARK' ? element.getAttribute('data-highlight') : null
    const styleHighlightHex = (tag === 'MARK' || tag === 'SPAN' || tag === 'FONT')
      ? normalizeHexColor(cssDeclaration(style, 'background-color'))
      : null
    const highlight = isMailHighlight(rawHighlight) ? rawHighlight : (styleHighlightHex ? MAIL_HIGHLIGHT_HEX[styleHighlightHex] ?? null : null)

    const rawFont = tag === 'SPAN' ? element.getAttribute('data-font') : null
    const mailFont = isMailFont(rawFont) ? rawFont : null
    const rawSize = tag === 'SPAN' ? element.getAttribute('data-size') : null
    const mailSize = isMailFontSize(rawSize) ? rawSize : null

    // A copied variable chip stays a chip (only the fixed keys); anything else in a span is just text. A filled
    // value stays tied to its variable only while the text is still the recorded one.
    const variable = tag === 'SPAN' ? element.getAttribute('data-mailx-var') : null
    const recorded = variable ? element.getAttribute('data-mailx-value') : null
    const value = recorded !== null && recorded === (element.textContent ?? '') ? recorded : null
    // A pasted horizontal rule keeps the length, colour and thickness it was drawn
    // with; the copies below turn them into the same controlled attributes as everything else.
    const rule = element.tagName === 'HR' ? clipboardRule(element) : null
    const fallback = variable ? element.getAttribute('data-fallback') : null

    for (const attribute of Array.from(element.attributes)) element.removeAttribute(attribute.name)
    if (href && allowedMailLink(href.trim())) element.setAttribute('href', href.trim())
    if (start && /^-?\d+$/.test(start) && Number.isSafeInteger(Number(start))) element.setAttribute('start', String(Number(start)))
    if (isMailTextAlign(alignment)) element.setAttribute('data-align', alignment)
    if (indent !== null) element.setAttribute('data-indent', String(indent))
    if (isMailFirstIndent(firstIndent)) element.setAttribute('data-first-indent', MAIL_FIRST_INDENT)
    if (tag === 'SPAN') {
      if (textColor) element.setAttribute('data-color', textColor)
      if (mailFont) element.setAttribute('data-font', mailFont)
      if (mailSize) element.setAttribute('data-size', mailSize)
    } else if (textColor) {
      wrapChildrenWithAttr(element, 'span', 'data-color', textColor)
    }
    if (tag === 'MARK') {
      if (highlight) element.setAttribute('data-highlight', highlight)
    } else if (highlight) {
      wrapChildrenWithAttr(element, 'mark', 'data-highlight', highlight)
    }
    if (rule) {
      if (rule.color) element.setAttribute('data-rule-color', rule.color)
      if (rule.width) element.setAttribute('data-rule-width', rule.width)
      if (rule.height) element.setAttribute('data-rule-height', rule.height)
      if (rule.align) element.setAttribute('data-align', rule.align)
    }
    if (isCell) {
      if (colspan > 1) element.setAttribute('colspan', String(colspan))
      if (rowspan > 1) element.setAttribute('rowspan', String(rowspan))
      if (colwidth) element.setAttribute('data-colwidth', colwidth)
      if (cellBg) element.setAttribute('data-bg', cellBg)
      if (cellAlign) {
        // Push cell alignment down onto child paragraphs/headings so Tiptap preserves it cleanly.
        const blocks = Array.from(element.children).filter((child) => child.matches(CELL_BLOCKS))
        if (blocks.length > 0) {
          for (const block of blocks) {
            if (
              /^(P|H[1-3])$/.test(block.tagName)
              && !block.hasAttribute('data-align')
              && !block.hasAttribute('align')
              && !cssDeclaration(block.getAttribute('style'), 'text-align')
            ) {
              block.setAttribute('data-align', cellAlign)
            }
          }
        } else {
          const p = document.createElement('p')
          p.setAttribute('data-align', cellAlign)
          p.append(...Array.from(element.childNodes))
          element.append(p)
        }
      }
    }
    if (isTemplateVariable(variable)) {
      element.setAttribute('data-mailx-var', variable)
      if (value !== null) element.setAttribute('data-mailx-value', value)
      const cleaned = cleanFallback(fallback ?? '')
      if (cleaned) element.setAttribute('data-fallback', cleaned)
    }
  }
  return template.innerHTML
}

// The official extension supplies parsing/serialization, but no clipboard
// plugin. This bridge uses its parser (with a per-editor CJK-friendly Marked
// instance so fullwidth/CJK-adjacent bold & strikethrough parse cleanly) and
// the same mail paste boundary as HTML.
const MailMarkdown = Markdown.extend({
  addOptions() {
    return {
      ...this.parent?.(),
      marked: createCjkMarked(),
    }
  },
  addProseMirrorPlugins() {
    const editor = this.editor
    return [new Plugin({
      props: {
        clipboardTextParser(text, _context, plain, view) {
          if (!plain) {
            const content = editor.markdown!.parse(text)
            if (content.content?.length) {
              const template = document.createElement('template')
              template.innerHTML = filterClipboardHtml(generateHTML(content, editor.extensionManager.baseExtensions))
              const slice = DOMParser.fromSchema(view.state.schema).parseSlice(template.content, { preserveWhitespace: 'full' })
              if (slice.size > 0) return slice
            }
          }
          // Keep the original plain-paste behavior and don't replace a selection
          // with nothing when Markdown only contains unsupported nodes.
          const paragraphs = text.split(/\r\n?|\n/).map((line) => view.state.schema.nodes.paragraph.create(null, line ? view.state.schema.text(line) : null))
          return Slice.maxOpen(Fragment.fromArray(paragraphs))
        },
      },
    })]
  },
})

export type MailEditorSchemaOptions = {
  /** Enable data tables (composer and templates); disabled for visual signatures. */
  tables?: boolean
  /** Whether Tab / Shift+Tab indent the document instead of moving focus to the next control. */
  tabIndent?: boolean
}

/** `variables` sets how template variable chips behave here; without it they show but do nothing. */
export function mailEditorOptions(
  images: InlineImageController | null = null,
  variables: VariableHost | null = null,
  { tables = true, tabIndent = true }: MailEditorSchemaOptions = {},
): Partial<EditorOptions> {
  return {
    injectCSS: false,
    // Saved mail uses pre-wrap, so indentation, repeated spaces and tabs are
    // meaningful text. Do not collapse them when reopening a core-owned draft.
    parseOptions: { preserveWhitespace: 'full' },
    extensions: [
      MailImeCompositionGuard,
      StarterKit.configure({
        heading: { levels: [1, 2, 3] },
        code: {},
        codeBlock: false,
        horizontalRule: false,
        hardBreak: false,
        link: false,
        // These add no useful behavior to our text-only schema and the drop
        // cursor would draw an element with inline styles under the strict CSP.
        dropcursor: false,
        gapcursor: false,
        trailingNode: false,
      }),
      MailHardBreak,
      MailHorizontalRule,
      MailCodeBlock,
      // Register MailTable before MailListIndent; MailListIndent also sets explicit priority: 50
      // so table Tab / Shift+Tab navigation and row append always take precedence.
      ...(tables ? MAIL_TABLE_EXTENSIONS : []),
      MailListIndent.configure({ tabIndent }),
      MailLink,
      // Before SignatureBlock: the source and rich-HTML atom rules must win for their own blocks.
      SourceSignatureBlock.configure({ controller: images }),
      RichHtmlBlock.configure({ controller: images }),
      SignatureBlock,
      InlineImageNode.configure({ controller: images }),
      // Non-consuming span marks precede variable nodes/marks so a single span
      // carrying both formatting and variable attributes keeps every mark.
      MailTextAlignment,
      MailBlockIndent,
      MailTextColor,
      MailTextHighlight,
      MailTextFont,
      MailTextSize,
      TemplateVariableNode.configure({ host: variables }),
      FilledVariableMark,
      LinkedVariableMark,
      MailMarkdown,
    ],
    // Markdown has already been parsed. Don't reapply mark paste rules to its
    // output (for example, interpreting escaped emphasis a second time).
    enablePasteRules: false,
    editorProps: {
      attributes: { role: 'textbox', 'aria-label': t('composer:field.body'), 'aria-multiline': 'true', class: 'mail-body-content' },
      transformPastedHTML: filterClipboardHtml,
    },
  }
}
