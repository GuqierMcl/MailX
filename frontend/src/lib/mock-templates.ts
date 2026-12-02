import type { DraftKind, MailAddress, TemplateVariable } from '@/generated/accounts'
import { localDate } from '@/features/composer/template-variables'

const isSignature = (node: Node | undefined) => node instanceof HTMLElement && node.matches('div[data-mailx-signature]')
const html = (nodes: Node[]) => nodes.map((node) => (node instanceof Element ? node.outerHTML : node.textContent ?? '')).join('')

/** Top-level nodes and where what the user writes ends: the first signature block, else the quote. */
function split(body: string, kind: DraftKind): { nodes: Node[]; end: number } {
  const template = document.createElement('template')
  template.innerHTML = body
  const nodes = Array.from(template.content.childNodes)
  let end = nodes.findIndex(isSignature)
  if (end < 0) {
    end = nodes.length
    if (kind === 'reply' || kind === 'replyAll') {
      const quote = nodes.map((node) => node.nodeName).lastIndexOf('BLOCKQUOTE')
      if (quote >= 0) end = quote > 0 && nodes[quote - 1].nodeName === 'P' && nodes[quote - 1].textContent?.trim() ? quote - 1 : quote
    } else if (kind === 'forward') {
      const divider = nodes.findIndex((node) => /^-{10} .+ -{10}$/.test(node.textContent?.trim() ?? ''))
      if (divider >= 0) end = divider
    }
  }
  return { nodes, end }
}

/**
 * Browser-preview approximation of the core's `replace_user_region` (core/src/drafts/body.rs). Production drafts
 * are rewritten by Rust.
 */
export function mockReplaceUserRegion(body: string, templateHtml: string | null, kind: DraftKind): string {
  const { nodes, end } = split(body, kind)
  const head = templateHtml?.trim()
    ? `${templateHtml.trim()}${end < nodes.length ? '<p></p>' : ''}`
    : `<p></p>${isSignature(nodes[end]) ? '<p></p>' : ''}`
  return head + html(nodes.slice(end))
}

/** Browser-preview approximation of the core's `user_region_html`. */
export function mockUserRegion(body: string, kind: DraftKind): string {
  const { nodes, end } = split(body, kind)
  let last = end
  while (last > 0 && nodes[last - 1].nodeName === 'P' && !nodes[last - 1].textContent?.trim() && !(nodes[last - 1] as Element).querySelector?.('img')) last -= 1
  return html(nodes.slice(0, last))
}

export type MockVariableValues = {
  to: readonly MailAddress[]
  myName: string
  myEmail: string
  original: { sender: string; subject: string; date: string } | null
}

const escapeHtml = (text: string) => text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;')

/** Browser-preview approximation of the core's variable rules (core/src/drafts/variables.rs). */
function mockResolve(key: string, fallback: string, values: MockVariableValues): string | null {
  const recipients = (each: (address: MailAddress) => string) => {
    if (values.to.length === 0) return null
    if (values.to.length > 3 && fallback) return fallback
    const parts = values.to.map(each)
    return parts.join(parts.every((part) => /[぀-ヿ㐀-鿿가-힯]/.test(part)) ? '、' : ', ')
  }
  switch (key) {
    case 'recipientName': return recipients((address) => address.name?.trim() || address.address.split('@')[0])
    case 'recipientEmail': return recipients((address) => address.address)
    case 'myName': return values.myName
    case 'myEmail': return values.myEmail
    case 'today': return localDate(new Date())
    case 'originalSender': return values.original?.sender || fallback
    case 'originalSubject': return values.original?.subject.trim() ? values.original.subject : fallback
    case 'originalDate': return values.original?.date || fallback
    default: return null
  }
}

/** Values that follow the recipients or the sender (sending.md 17.11). */
const REFRESH: ReadonlySet<string> = new Set(['recipientName', 'recipientEmail', 'myName', 'myEmail'])

function variableSpan(key: string, fallback: string | null, value: string | null): HTMLSpanElement {
  const span = document.createElement('span')
  span.setAttribute('data-mailx-var', key)
  if (value !== null) span.setAttribute('data-mailx-value', value)
  if (fallback) span.setAttribute('data-fallback', fallback)
  return span
}

export function mockFillVariables(html: string, values: MockVariableValues): string {
  if (!html.includes('data-mailx-var')) return html
  const template = document.createElement('template')
  template.innerHTML = html
  template.content.querySelectorAll('span[data-mailx-var]').forEach((node) => {
    const key = node.getAttribute('data-mailx-var') ?? ''
    const recorded = node.getAttribute('data-mailx-value')
    // A value that follows nothing keeps what it was given.
    if (recorded !== null && !REFRESH.has(key)) return
    const fallback = node.getAttribute('data-fallback')
    const value = mockResolve(key, fallback ?? '', values)
    if (value === null) {
      if (recorded !== null) node.replaceWith(variableSpan(key, fallback, null))
      return
    }
    if (!value) { node.remove(); return }
    if (value === recorded) return
    const filled = variableSpan(key, fallback, value)
    filled.innerHTML = escapeHtml(value)
    node.replaceWith(filled)
  })
  return template.innerHTML
}

/** Turns a draft's filled values back into variables, for "save as template". */
export function mockToTemplate(html: string): string {
  if (!html.includes('data-mailx-value')) return html
  const template = document.createElement('template')
  template.innerHTML = html
  template.content.querySelectorAll('span[data-mailx-var][data-mailx-value]').forEach((node) => {
    node.removeAttribute('data-mailx-value')
    node.textContent = ''
  })
  return template.innerHTML
}

export function mockFillSubject(subject: string, values: MockVariableValues): string {
  return subject.replace(/\{\{\s*(today|myName|myEmail)\s*\}\}/g, (_whole, key: string) => mockResolve(key, '', values) ?? '')
}

export function mockTemplateVariables(subject: string, html: string): TemplateVariable[] {
  const found: TemplateVariable[] = []
  for (const match of subject.matchAll(/\{\{\s*(today|myName|myEmail)\s*\}\}/g)) {
    if (!found.includes(match[1] as TemplateVariable)) found.push(match[1] as TemplateVariable)
  }
  const template = document.createElement('template')
  template.innerHTML = html
  template.content.querySelectorAll('span[data-mailx-var]').forEach((node) => {
    const key = node.getAttribute('data-mailx-var') as TemplateVariable
    if (!found.includes(key)) found.push(key)
  })
  return found
}
