import {
  formatMailColwidth, isMailCellBg, isMailColor, isMailFont, isMailFontSize, isMailHighlight,
  isMailTextAlign, normalizeMailRuleColor, normalizeMailRuleHeight, normalizeMailRuleWidth, MAIL_MAX_COLSPAN, MAIL_MAX_ROWSPAN, parseMailColwidth, parseMailIndent, parseMailSpan,
} from '@/features/composer/mail-body-format'

const BLOCKS = new Set(['P', 'H1', 'H2', 'H3'])
const TABLE_TAGS = new Set(['TABLE', 'THEAD', 'TBODY', 'TFOOT', 'TR', 'TH', 'TD'])
const ALLOWED = new Set(['P', 'BR', 'HR', 'STRONG', 'B', 'EM', 'I', 'U', 'S', 'STRIKE', 'DEL', 'CODE', 'PRE', 'A', 'UL', 'OL', 'LI', 'BLOCKQUOTE', 'H1', 'H2', 'H3', 'SPAN', 'MARK', 'IMG', ...TABLE_TAGS])
const DROP_CONTENT = new Set(['SCRIPT', 'STYLE', 'IFRAME', 'OBJECT', 'EMBED', 'TEMPLATE', 'SVG', 'MATH', 'NOSCRIPT', 'HEAD', 'TITLE'])

/**
 * The core's signature profile (core/src/drafts/body.rs and drafts/signature_profile.rs),
 * approximated for the browser preview. A source signature keeps layout tags, table
 * attributes and controlled inline styles; a visual one stays inside the composer whitelist.
 */
const SIGNATURE_TAGS = new Set([...ALLOWED, 'DIV', 'TABLE', 'THEAD', 'TBODY', 'TFOOT', 'TR', 'TD', 'TH', 'CAPTION', 'COLGROUP', 'COL', 'SMALL', 'FONT', 'CENTER', 'BIG', 'SUB', 'SUP'])
const SIGNATURE_STYLE_TAGS = new Set(['DIV', 'P', 'H1', 'H2', 'H3', 'SPAN', 'HR', 'TABLE', 'TD', 'TH', 'TR'])
const SIGNATURE_STYLE_PROPERTIES = new Set([
  'color', 'background-color', 'font-family', 'font-size', 'font-weight', 'font-style', 'font-variant',
  'line-height', 'letter-spacing', 'word-spacing', 'text-align', 'text-decoration', 'text-indent',
  'text-transform', 'white-space', 'word-break', 'overflow-wrap', 'vertical-align', 'width', 'height',
  'min-width', 'max-width', 'min-height', 'max-height', 'border', 'border-color', 'border-style',
  'border-width', 'border-collapse', 'border-spacing', 'border-radius', 'table-layout', 'list-style-type',
  'list-style-position', 'direction', 'display',
])
const SIGNATURE_DISPLAY = new Set(['block', 'inline', 'inline-block', 'table', 'table-row', 'table-cell'])

function safeHref(value: string): string | null {
  const href = value.trim()
  if (!/^(https?:\/\/|mailto:)/i.test(href) || Array.from(href).some((character) => character.charCodeAt(0) <= 32 || character.charCodeAt(0) === 127)) return null
  try {
    const url = new URL(href)
    return (url.protocol === 'mailto:' ? url.pathname.length > 0 : url.hostname.length > 0) ? href : null
  } catch {
    return null
  }
}

function signatureProperty(name: string): boolean {
  return SIGNATURE_STYLE_PROPERTIES.has(name)
    || name === 'margin' || name.startsWith('margin-')
    || name === 'padding' || name.startsWith('padding-')
    || (name.startsWith('border-') && !name.startsWith('border-image'))
}

/** An approximation of the core's cssparser pass: keep known declarations, drop active or escaping values. */
function signatureStyle(value: string): string | null {
  if (value.length > 8 * 1024) return null
  const kept: string[] = []
  for (const declaration of value.split(';')) {
    const colon = declaration.indexOf(':')
    if (colon < 0) continue
    const name = declaration.slice(0, colon).trim().toLowerCase()
    let raw = declaration.slice(colon + 1).trim()
    if (!name || !raw || raw.length > 200 || !signatureProperty(name)) continue
    // Mirror the core: the priority is dropped, the value is kept.
    raw = raw.replace(/\s*!\s*important\s*$/i, '').trim()
    if (!raw) continue
    if (/url\(|image-set\(|expression|behavior|-moz-binding|var\(|[\\@<>"]/i.test(raw)) continue
    if (name === 'display' && !SIGNATURE_DISPLAY.has(raw.toLowerCase())) continue
    if (name === 'direction' && !/^(ltr|rtl)$/i.test(raw)) continue
    // Negative lengths on layout properties can move the block over the message.
    if (name !== 'letter-spacing' && name !== 'word-spacing' && /(^|[\s,(])-\d/.test(raw)) continue
    kept.push(`${name}:${raw}`)
  }
  return kept.length ? kept.join(';') : null
}

function digits(value: string, min: number, max: number): string | null {
  const trimmed = value.trim()
  if (!/^\d+$/.test(trimmed)) return null
  const number = Number(trimmed)
  return number >= min && number <= max ? String(number) : null
}

function signatureDimension(value: string): string | null {
  const trimmed = value.trim()
  const percent = /^(\d+)%$/.exec(trimmed)
  if (percent) return digits(percent[1], 1, 1000) ? `${Number(percent[1])}%` : null
  const pixels = /^(\d+)(?:px|PX)$/.exec(trimmed)
  if (pixels) return digits(pixels[1], 1, 4096) ? `${Number(pixels[1])}px` : null
  return digits(trimmed, 1, 4096)
}

function signatureColor(value: string): string | null {
  return value.includes(';') || value.length > 128 ? null : value.trim() || null
}

function signatureAttribute(tag: string, name: string, value: string): string | null {
  if (name === 'style') return SIGNATURE_STYLE_TAGS.has(tag) ? signatureStyle(value) : null
  switch (`${tag}:${name}`) {
    case 'A:href': return safeHref(value)
    case 'OL:start': return /^-?\d+$/.test(value.trim()) && Number.isSafeInteger(Number(value.trim())) ? String(Number(value.trim())) : null
    case 'IMG:src': return value.trim().startsWith('cid:') ? value.trim() : null
    case 'IMG:alt': return value.slice(0, 256)
    case 'IMG:width': case 'IMG:height': return signatureDimension(value)
    case 'TABLE:width': case 'TABLE:height': case 'TD:width': case 'TD:height': case 'TH:width': case 'TH:height': return signatureDimension(value)
    case 'TABLE:border': return digits(value, 0, 100)
    case 'TABLE:cellpadding': case 'TABLE:cellspacing': return digits(value, 0, 1000)
    case 'TABLE:align': case 'TD:align': case 'TH:align': {
      const align = value.trim().toLowerCase()
      return ['left', 'center', 'right', 'justify'].includes(align) ? align : null
    }
    case 'TD:valign': case 'TH:valign': {
      const valign = value.trim().toLowerCase()
      return ['top', 'middle', 'bottom', 'baseline'].includes(valign) ? valign : null
    }
    case 'TABLE:bgcolor': case 'TD:bgcolor': case 'TH:bgcolor': case 'FONT:color': return signatureColor(value)
    case 'TD:colspan': case 'TD:rowspan': case 'TH:colspan': case 'TH:rowspan': return digits(value, 1, 1000)
    case 'TD:nowrap': case 'TH:nowrap': return 'nowrap'
    case 'FONT:size': return /^[+-]?\d{1,2}$/.test(value.trim()) ? value.trim() : null
    case 'FONT:face': return value.trim().slice(0, 128) || null
    case 'HR:color': return value.trim() || null
    case 'HR:width': return signatureDimension(value)
    case 'HR:size': return digits(value, 1, 10)
    case 'HR:align': return /^(left|center|right)$/i.test(value.trim()) ? value.trim().toLowerCase() : null
    default: return null
  }
}

/** `div[data-mailx-signature]` with a non-empty UUID: eligible for the signature profile at top level or inside `<blockquote>`. */
function signatureBlockId(node: Element): string | null {
  if (node.tagName !== 'DIV') return null
  const id = node.getAttribute('data-mailx-signature')?.trim() ?? ''
  return /^[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12}$/i.test(id) ? id : null
}

function isRichHtmlBlock(node: Element): boolean {
  return node.tagName === 'DIV' && node.hasAttribute('data-mailx-html-block')
}

function collectSpecialBlocks(
  children: Iterable<Element>,
  signatureRoots: Set<Element>,
  richRoots: Set<Element>,
  depth = 0,
) {
  for (const block of children) {
    if (depth === 0 && signatureBlockId(block) && block.getAttribute('data-mailx-signature-mode') === 'source') {
      signatureRoots.add(block)
      continue
    }
    if (isRichHtmlBlock(block)) {
      richRoots.add(block)
      continue
    }
    if (depth < 8 && block.tagName === 'BLOCKQUOTE') {
      collectSpecialBlocks(Array.from(block.children), signatureRoots, richRoots, depth + 1)
    }
  }
}

/** Browser-preview approximation only. Production HTML/text are owned by Rust. */
export function mockDraftBody(
  html: string,
  { sourceSignature = false, allowTables = true }: { sourceSignature?: boolean; allowTables?: boolean } = {},
): { bodyHtml: string; bodyText: string } {
  const template = document.createElement('template')
  template.innerHTML = html

  // Source signatures and rich HTML blocks (at top level or inside nested `<blockquote>` up to depth 8)
  // keep tables and controlled inline styles; visual blocks stay on the strict composer whitelist.
  const signatureRoots = new Set<Element>()
  const richRoots = new Set<Element>()
  collectSpecialBlocks(Array.from(template.content.children), signatureRoots, richRoots)
  const signatureScopes = new Set<Element>()
  for (const root of [...signatureRoots, ...richRoots]) {
    signatureScopes.add(root)
    for (const element of Array.from(root.querySelectorAll('*'))) signatureScopes.add(element)
  }
  // A source signature is saved as a bare fragment: the whole body is its signature profile.
  if (sourceSignature) for (const element of Array.from(template.content.querySelectorAll('*'))) signatureScopes.add(element)

  // Track non-source signature blocks before pre-order unwrapping removes anonymous `<div data-mailx-signature="">`.
  const visualSignatureScopes = new Set<Element>()
  for (const block of Array.from(template.content.querySelectorAll('div[data-mailx-signature]'))) {
    if (signatureScopes.has(block)) continue
    visualSignatureScopes.add(block)
    for (const element of Array.from(block.querySelectorAll('*'))) visualSignatureScopes.add(element)
  }

  for (const node of Array.from(template.content.querySelectorAll('*'))) {
    if (node.namespaceURI !== 'http://www.w3.org/1999/xhtml' || DROP_CONTENT.has(node.tagName)) {
      node.remove()
      continue
    }
    if (signatureScopes.has(node)) {
      const sigRoot = signatureRoots.has(node)
      const richRoot = richRoots.has(node)
      const kept: [string, string][] = []
      for (const attribute of Array.from(node.attributes)) {
        const value = sigRoot && attribute.name === 'data-mailx-signature'
          ? signatureBlockId(node)
          : sigRoot && attribute.name === 'data-mailx-signature-mode'
            ? (attribute.value === 'source' || attribute.value === 'visual' ? attribute.value : null)
            : richRoot && attribute.name === 'data-mailx-html-block'
              ? ''
              : signatureAttribute(node.tagName, attribute.name, attribute.value)
        if (value !== null) kept.push([attribute.name, value])
      }
      for (const attribute of Array.from(node.attributes)) node.removeAttribute(attribute.name)
      for (const [name, value] of kept) node.setAttribute(name, value)
      // A signature image must resolve to a staged copy; a remote one leaves no stub behind.
      if (node.tagName === 'IMG' && !node.getAttribute('src')?.startsWith('cid:')) node.remove()
      else if (!SIGNATURE_TAGS.has(node.tagName)) node.replaceWith(...node.childNodes)
      continue
    }
    const href = node.tagName === 'A' ? safeHref(node.getAttribute('href') ?? '') : null
    const start = node.tagName === 'OL' ? node.getAttribute('start') : null
    const align = BLOCKS.has(node.tagName) ? node.getAttribute('data-align') : null
    const ruleAlign = node.tagName === 'HR' ? node.getAttribute('data-align') : null
    const ruleColor = node.tagName === 'HR' ? normalizeMailRuleColor(node.getAttribute('data-rule-color')) : null
    const ruleWidth = node.tagName === 'HR' ? normalizeMailRuleWidth(node.getAttribute('data-rule-width')) : null
    const ruleHeight = node.tagName === 'HR' ? normalizeMailRuleHeight(node.getAttribute('data-rule-height')) : null
    const indent = BLOCKS.has(node.tagName) && !node.closest('li') ? parseMailIndent(node.getAttribute('data-indent')) : null
    const cid = node.tagName === 'IMG' && node.getAttribute('src')?.startsWith('cid:') ? node.getAttribute('src') : null
    const alt = cid ? node.getAttribute('alt') : null
    const signature = signatureBlockId(node)
    const signatureMode = signature && ['source', 'visual'].includes(node.getAttribute('data-mailx-signature-mode') ?? '') ? node.getAttribute('data-mailx-signature-mode') : null
    const color = node.tagName === 'SPAN' ? node.getAttribute('data-color') : null
    const font = node.tagName === 'SPAN' ? node.getAttribute('data-font') : null
    const size = node.tagName === 'SPAN' ? node.getAttribute('data-size') : null
    const highlight = node.tagName === 'MARK' ? node.getAttribute('data-highlight') : null
    const variable = node.tagName === 'SPAN' ? node.getAttribute('data-mailx-var') : null
    const recorded = variable ? node.getAttribute('data-mailx-value') : null
    // An edited value is ordinary text again; a chip with no value waits.
    const value = recorded !== null && recorded === (node.textContent ?? '') ? recorded : null
    const keepsVariable = variable !== null && (recorded === null || value !== null)
    const fallback = keepsVariable ? node.getAttribute('data-fallback') : null
    const filled = node.tagName === 'SPAN' && node.hasAttribute('data-mailx-filled')
    const inVisualSignature = !allowTables || visualSignatureScopes.has(node)
    const isTableTag = TABLE_TAGS.has(node.tagName)
    const isCell = node.tagName === 'TD' || node.tagName === 'TH'
    const colspan = isCell ? parseMailSpan(node.getAttribute('colspan'), MAIL_MAX_COLSPAN) : 1
    const rowspan = isCell ? parseMailSpan(node.getAttribute('rowspan'), MAIL_MAX_ROWSPAN) : 1
    const cellBg = isCell ? node.getAttribute('data-bg') : null
    const colwidth = isCell ? formatMailColwidth(parseMailColwidth(node.getAttribute('data-colwidth'), colspan)) : null
    for (const attribute of Array.from(node.attributes)) {
      node.removeAttribute(attribute.name)
    }
    if (href) node.setAttribute('href', href)
    if (cid) node.setAttribute('src', cid)
    if (cid && alt) node.setAttribute('alt', alt)
    if (signature) node.setAttribute('data-mailx-signature', signature)
    if (signatureMode) node.setAttribute('data-mailx-signature-mode', signatureMode)
    if (start && /^-?\d+$/.test(start) && Number.isSafeInteger(Number(start))) node.setAttribute('start', String(Number(start)))
    if (isMailTextAlign(align)) node.setAttribute('data-align', align)
    if (isMailTextAlign(ruleAlign)) node.setAttribute('data-align', ruleAlign)
    if (ruleColor) node.setAttribute('data-rule-color', ruleColor)
    if (ruleWidth) node.setAttribute('data-rule-width', ruleWidth)
    if (ruleHeight) node.setAttribute('data-rule-height', ruleHeight)
    if (indent !== null) node.setAttribute('data-indent', String(indent))
    if (isMailColor(color)) node.setAttribute('data-color', color)
    if (isMailFont(font)) node.setAttribute('data-font', font)
    if (isMailFontSize(size)) node.setAttribute('data-size', size)
    if (isMailHighlight(highlight)) node.setAttribute('data-highlight', highlight)
    if (keepsVariable) node.setAttribute('data-mailx-var', variable)
    if (value !== null) node.setAttribute('data-mailx-value', value)
    if (fallback) node.setAttribute('data-fallback', fallback)
    if (filled) node.setAttribute('data-mailx-filled', '')
    if (!inVisualSignature && isCell) {
      if (colspan > 1) node.setAttribute('colspan', String(colspan))
      if (rowspan > 1) node.setAttribute('rowspan', String(rowspan))
      if (colwidth) node.setAttribute('data-colwidth', colwidth)
      if (isMailCellBg(cellBg)) node.setAttribute('data-bg', cellBg)
    }
    if ((isTableTag && inVisualSignature) || (!ALLOWED.has(node.tagName) && !signature) || (node.tagName === 'SPAN' && !isMailColor(color) && !isMailFont(font) && !isMailFontSize(size) && !keepsVariable && !filled) || (node.tagName === 'MARK' && !isMailHighlight(highlight)) || (node.tagName === 'IMG' && !cid)) {
      node.replaceWith(...node.childNodes)
    }
  }
  const text = (node: Node): string => {
    if (node.nodeType === Node.TEXT_NODE) return node.textContent ?? ''
    const inside = Array.from(node.childNodes).map(text).join('')
    if (!(node instanceof HTMLElement)) return inside
    if (node.tagName === 'BR') return '\n'
    if (node.tagName === 'HR') return '---\n'
    if (node.tagName === 'PRE') return inside ? `${inside.replace(/\n$/, '')}\n` : ''
    if (node.tagName === 'SPAN' && node.hasAttribute('data-mailx-var') && !node.hasAttribute('data-mailx-value')) return node.getAttribute('data-fallback') ?? ''
    if (node.tagName === 'A') {
      const href = node.getAttribute('href')
      return href && inside !== href ? `${inside} <${href}>` : inside
    }
    if (node.tagName === 'BLOCKQUOTE') return inside.replace(/\n$/, '').split('\n').map((line) => line.trim() ? `> ${line}` : '').join('\n') + '\n'
    if (node.tagName === 'LI' && inside.trim()) {
      const parent = node.parentElement
      const number = Number(parent?.getAttribute('start') ?? 1) + (parent ? Array.from(parent.children).indexOf(node) : 0)
      return `${parent?.tagName === 'OL' ? `${number}. ` : '- '}${inside.replace(/\n$/, '')}\n`
    }
    // Tables read row by row: cells separated by a space, rows on their own lines.
    if (node.tagName === 'TD' || node.tagName === 'TH') {
      const normalized = inside.replace(/\s+/g, ' ').trim()
      return normalized ? `${normalized} ` : ''
    }
    if (node.tagName === 'TR') {
      const trimmed = inside.trimEnd()
      return trimmed ? `${trimmed}\n` : ''
    }
    if (node.tagName === 'TABLE') return inside ? `${inside.trimEnd()}\n` : ''
    if (BLOCKS.has(node.tagName) && node.closest('td, th')) {
      const trimmed = inside.trim()
      return trimmed ? `${trimmed} ` : ''
    }
    return inside + (BLOCKS.has(node.tagName) ? '\n' : '')
  }
  return { bodyHtml: template.innerHTML, bodyText: text(template.content).replace(/\n$/, '') }
}

export function mockPlainToHtml(text: string): string {
  return text.replace(/\r\n?/g, '\n').split('\n').map((line) => `<p>${line.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;')}</p>`).join('')
}
