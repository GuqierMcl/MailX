import { t } from '@/i18n'
import { canInsertNode, generateHTML, isNodeSelection, mergeAttributes, Node, type EditorOptions } from '@tiptap/core'
import HardBreak from '@tiptap/extension-hard-break'
import Link from '@tiptap/extension-link'
import { Markdown } from '@tiptap/markdown'
import { DOMParser, Fragment, Slice } from '@tiptap/pm/model'
import { NodeSelection, Plugin, TextSelection } from '@tiptap/pm/state'
import StarterKit from '@tiptap/starter-kit'
import { InlineImageNode, type InlineImageController } from './inline-image'
import { isMailFirstIndent, isMailTextAlign, MAIL_FIRST_INDENT, normalizeMailRuleColor, normalizeMailRuleHeight, normalizeMailRuleWidth, parseMailIndent } from './mail-body-format'
import { MailBlockIndent, MailCodeBlock, MailListIndent, MailTextAlignment, MailTextColor, MailTextFont, MailTextHighlight, MailTextSize } from './mail-body-format-extensions'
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
  addNodeView() {
    return ({ node }) => {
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
      }
    }
  },
  addCommands() {
    return {
      setHorizontalRule: () => ({ chain, state }) => {
        if (!canInsertNode(state, state.schema.nodes[this.name])) return false
        const { selection } = state
        const { $to: $originTo } = selection
        const currentChain = chain()
        if (isNodeSelection(selection)) currentChain.insertContentAt($originTo.pos, { type: this.name })
        else currentChain.insertContent({ type: this.name })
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
      },
    }
  },
})

/** Controlled editable container for an email signature block (`<div data-mailx-signature="...">`). */
export const SignatureBlock = Node.create({
  name: 'signatureBlock',
  group: 'block',
  content: 'block+',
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

/** One declaration of a pasted `style` attribute, matched by property name. */
function styleDeclaration(style: string, property: string): string | null {
  for (const declaration of style.split(';')) {
    const colon = declaration.indexOf(':')
    if (colon < 0) continue
    if (declaration.slice(0, colon).trim().toLowerCase() === property) return declaration.slice(colon + 1).trim()
  }
  return null
}

/** The length, thickness, colour and alignment a copied `<hr>` was drawn with. */
function clipboardRule(element: Element) {
  const style = element.getAttribute('style') ?? ''
  const borderTop = styleDeclaration(style, 'border-top')
  const shorthandColor = borderTop ? /(#[0-9a-f]{3,6}|rgba?\([^)]*\))/i.exec(borderTop)?.[1] : null
  const shorthandPixels = borderTop ? /(\d+(?:\.\d+)?)px/i.exec(borderTop)?.[1] : null
  const color = normalizeMailRuleColor(
    styleDeclaration(style, 'border-top-color')
    ?? styleDeclaration(style, 'border-color')
    ?? styleDeclaration(style, 'background-color')
    ?? shorthandColor
    ?? element.getAttribute('color'),
  )
  const width = normalizeMailRuleWidth(styleDeclaration(style, 'width') ?? element.getAttribute('width'))
  const height = normalizeMailRuleHeight(
    styleDeclaration(style, 'height')
    ?? (shorthandPixels ? `${shorthandPixels}px` : null)
    ?? element.getAttribute('size'),
  )
  const align = element.getAttribute('align')?.trim().toLowerCase() ?? ''
  return { color, width, height, align: isMailTextAlign(align) ? align : null }
}

/**
 * Clipboard HTML is never mounted. Remove active content and all incidental
 * attributes before ProseMirror parses it into the small editing schema. In
 * particular, pasted CSS must not become formatting via a mark's style rule.
 * The core independently sanitizes every save; this is the editing boundary.
 */
export function filterClipboardHtml(html: string): string {
  // A template's inert document never loads image/iframe resources while we
  // inspect them; DOMParser.parseFromString can fetch those before filtering.
  const template = document.createElement('template')
  template.innerHTML = html
  template.content.querySelectorAll('script,style,iframe,object,embed,svg,math,template,noscript,img,video,audio,source,link,meta').forEach((element) => element.remove())
  for (const element of template.content.querySelectorAll('*')) {
    const href = element.tagName === 'A' ? element.getAttribute('href') : null
    const start = element.tagName === 'OL' ? element.getAttribute('start') : null
    const alignment = /^(P|H[1-3])$/.test(element.tagName) ? element.getAttribute('data-align') : null
    const indent = /^(P|H[1-3])$/.test(element.tagName) && !element.closest('li') ? parseMailIndent(element.getAttribute('data-indent')) : null
    const firstIndent = element.tagName === 'P' && !element.closest('li') ? element.getAttribute('data-first-indent') : null
    // A copied variable chip stays a chip (only the fixed keys); anything else in a span is just text. A filled
    // value stays tied to its variable only while the text is still the recorded one.
    const variable = element.tagName === 'SPAN' ? element.getAttribute('data-mailx-var') : null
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
    if (rule) {
      if (rule.color) element.setAttribute('data-rule-color', rule.color)
      if (rule.width) element.setAttribute('data-rule-width', rule.width)
      if (rule.height) element.setAttribute('data-rule-height', rule.height)
      if (rule.align) element.setAttribute('data-align', rule.align)
    }
    if (isTemplateVariable(variable)) {
      element.setAttribute('data-mailx-var', variable)
      if (value !== null) element.setAttribute('data-mailx-value', value)
      const cleaned = cleanFallback(fallback ?? '')
      if (cleaned) element.setAttribute('data-fallback', cleaned)
    }
    // Even valid palette/font/size names in external HTML are discarded. Formatting
    // marks only return through core-owned saved content or our formatting commands.
  }
  return template.innerHTML
}

// The official extension supplies parsing/serialization, but no clipboard
// plugin. This bridge uses its parser and the same mail paste boundary as HTML.
const MailMarkdown = Markdown.extend({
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

/** `variables` sets how template variable chips behave here; without it they show but do nothing. */
export function mailEditorOptions(images: InlineImageController | null = null, variables: VariableHost | null = null): Partial<EditorOptions> {
  return {
    injectCSS: false,
    // Saved mail uses pre-wrap, so indentation, repeated spaces and tabs are
    // meaningful text. Do not collapse them when reopening a core-owned draft.
    parseOptions: { preserveWhitespace: 'full' },
    extensions: [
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
      MailListIndent,
      MailLink,
      // Before SignatureBlock: the source rule must win for its own blocks.
      SourceSignatureBlock.configure({ controller: images }),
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
