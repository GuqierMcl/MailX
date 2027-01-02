import type { DraftKind } from '@/generated/accounts'
import { foldsReplyQuote, forwardHeaderIndex, replyQuoteSpan } from './reply-quote'
import { isTemplateVariable } from './template-variables'

/** A local hint while typing; the core derives the authoritative plain text on save. */
export function draftHtmlIsEmpty(html: string): boolean {
  const template = document.createElement('template')
  template.innerHTML = html
  // Only the draft's own top-level signature block is excluded; quoted signatures inside `<blockquote>` count as content.
  Array.from(template.content.children)
    .filter((node) => node.matches('div[data-mailx-signature]'))
    .forEach((node) => node.remove())
  return !template.content.textContent?.trim() && !template.content.querySelector('a[href], img[src^="cid:"], table')
}

/** Extracts the draft's own top-level signature block's id and normalized inner HTML, or `null` if none exists. */
export function extractSignatureBlock(html: string): { signatureId: string; innerHtml: string } | null {
  const template = document.createElement('template')
  template.innerHTML = html
  const block = Array.from(template.content.children).find((node) => node.matches('div[data-mailx-signature]'))
  if (!block) return null
  return {
    signatureId: block.getAttribute('data-mailx-signature') ?? '',
    innerHtml: block.innerHTML.trim(),
  }
}

/** Apply just the returned signature, including its draft-specific image CIDs, to newer local HTML. */
export function mergeDraftSignature(html: string, savedHtml: string, kind: DraftKind): string {
  const saved = document.createElement('template')
  saved.innerHTML = savedHtml
  const body = document.createElement('template')
  body.innerHTML = html
  const selector = 'div[data-mailx-signature]'
  const replacement = Array.from(saved.content.children).find((element) => element.matches(selector))
  const blocks = Array.from(body.content.children)
  const existing = blocks.filter((element) => element.matches(selector))
  if (existing.length) {
    if (replacement) existing[0].before(replacement)
    existing.forEach((element) => element.remove())
  } else if (replacement) {
    const empty = (element: Element | undefined) => element?.tagName === 'P' && !element.textContent.trim() && !element.querySelector('img')
    let at = blocks.length
    if (foldsReplyQuote(kind)) {
      at = replyQuoteSpan(blocks.map((element) => ({ quote: element.tagName === 'BLOCKQUOTE', paragraph: element.tagName === 'P', empty: empty(element) })))?.start ?? at
    } else if (kind === 'forward') {
      const divider = forwardHeaderIndex(blocks.map((element) => element.tagName === 'P' ? element.textContent.trim() : ''))
      if (divider >= 0) at = divider
    }
    const anchor = blocks[at] ?? null
    if (!empty(blocks[at - 1])) body.content.insertBefore(document.createElement('p'), anchor)
    body.content.insertBefore(replacement, anchor)
    if (anchor && !empty(anchor)) body.content.insertBefore(document.createElement('p'), anchor)
  }
  return body.innerHTML
}

/** Whitespace by JavaScript and by Unicode, plus zero-width characters editors leave behind. */
const FINGERPRINT_IGNORED = /[\s\u0085\u200b\ufeff]/gu
const FINGERPRINT_IGNORED_CHAR = /^[\s\u0085\u200b\ufeff]$/u

const FINGERPRINT_FORMAT_ATTRS = [
  'data-align',
  'data-indent',
  'data-first-indent',
  'data-color',
  'data-highlight',
  'data-font',
  'data-size',
  'data-bg',
  'data-rule-color',
  'data-rule-width',
  'data-rule-height',
] as const

type FingerprintState = {
  textPart: string
  textChars: number
  images: number
  tableCells: number
  formatParts: string[]
}

function isAppVariableElement(el: Element): boolean {
  if (el.tagName !== 'SPAN') return false
  if (!isTemplateVariable(el.getAttribute('data-mailx-var'))) return false
  const recorded = el.getAttribute('data-mailx-value')
  return recorded === null || (el.textContent ?? '') === recorded
}

function walkFingerprintNode(node: Node, state: FingerprintState, isTopLevel: boolean) {
  if (node.nodeType === Node.TEXT_NODE) {
    for (const ch of node.nodeValue ?? '') {
      if (!FINGERPRINT_IGNORED_CHAR.test(ch)) {
        state.textPart += ch
        state.textChars += 1
      }
    }
    return
  }
  if (node.nodeType !== Node.ELEMENT_NODE) return
  const el = node as Element
  const tag = el.tagName.toLowerCase()
  if (isTopLevel && tag === 'div' && el.hasAttribute('data-mailx-signature')) return
  if (tag === 'img' && (el.getAttribute('src') ?? '').startsWith('cid:')) {
    state.images += 1
  }
  if (tag === 'td' || tag === 'th') {
    state.tableCells += 1
  }
  const startOffset = state.textChars
  // A variable chip's label follows the UI language, and a filled value is the app's while its text is unchanged;
  // only their presence is content. An edited value counts as text (the core demotes it on the next save).
  if (!isAppVariableElement(el)) {
    for (const child of Array.from(el.childNodes)) {
      walkFingerprintNode(child, state, false)
    }
  }
  const spanLen = state.textChars - startOffset
  if (tag === 'u' || tag === 's' || tag === 'strike' || tag === 'del') {
    const canon = tag === 'u' ? 'u' : 's'
    state.formatParts.push(`${canon}@${startOffset}:${spanLen}`)
  }
  for (const attr of FINGERPRINT_FORMAT_ATTRS) {
    const val = el.getAttribute(attr)
    if (val) {
      state.formatParts.push(`${attr}=${val}@${startOffset}:${spanLen}`)
    }
  }
}

/**
 * Mirror of the core's `untouched_fingerprint` (core/src/drafts/body.rs): the subject, the body text outside
 * signature blocks, the number of `cid:` images outside them, the regular files a template brought in, the
 * template-added recipients still present, table cell count, and controlled rich-text formatting outside
 * signature blocks, whitespace ignored, hashed with 64-bit FNV-1a.
 * When it matches `Draft.untouchedFingerprint`, the draft still holds only what the app put there.
 */
export function untouchedFingerprint(subject: string, html: string, templateFiles = 0, templateRecipients = 0): string {
  const template = document.createElement('template')
  template.innerHTML = html
  const state: FingerprintState = { textPart: '', textChars: 0, images: 0, tableCells: 0, formatParts: [] }
  for (const child of Array.from(template.content.childNodes)) {
    walkFingerprintNode(child, state, true)
  }
  const filesPart = templateFiles > 0 ? `\u001f${templateFiles}` : ''
  const recipientsPart = templateRecipients > 0 ? `\u001fr${templateRecipients}` : ''
  const tablePart = state.tableCells > 0 ? `\u001ft${state.tableCells}` : ''
  const formatPart = state.formatParts.length > 0 ? `\u001ff${state.formatParts.join(',')}` : ''
  const canonical = `${subject.replace(FINGERPRINT_IGNORED, '')}\u001f${state.textPart}\u001f${state.images}${filesPart}${recipientsPart}${tablePart}${formatPart}`
  let hash = 0xcbf29ce484222325n
  for (const byte of new TextEncoder().encode(canonical)) {
    hash ^= BigInt(byte)
    hash = (hash * 0x100000001b3n) & 0xffffffffffffffffn
  }
  return hash.toString(16).padStart(16, '0')
}

/** Whether the content still matches what the app made (`null` fingerprint: nothing to compare with). */
export function draftIsUntouched(
  subject: string,
  html: string,
  fingerprint: string | null | undefined,
  templateFiles = 0,
  templateRecipients = 0,
): boolean {
  return Boolean(fingerprint) && untouchedFingerprint(subject, html, templateFiles, templateRecipients) === fingerprint
}
