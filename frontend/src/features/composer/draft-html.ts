import type { DraftKind } from '@/generated/accounts'
import { foldsReplyQuote, forwardHeaderIndex, replyQuoteSpan } from './reply-quote'

/** A local hint while typing; the core derives the authoritative plain text on save. */
export function draftHtmlIsEmpty(html: string): boolean {
  const template = document.createElement('template')
  template.innerHTML = html
  // An untouched default signature block does not count as user-authored body content.
  template.content.querySelectorAll('div[data-mailx-signature]').forEach((node) => node.remove())
  return !template.content.textContent?.trim() && !template.content.querySelector('a[href], img[src^="cid:"], table')
}

/** Extracts the first signature block's id and normalized inner HTML, or `null` if none exists. */
export function extractSignatureBlock(html: string): { signatureId: string; innerHtml: string } | null {
  const template = document.createElement('template')
  template.innerHTML = html
  const block = template.content.querySelector('div[data-mailx-signature]')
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

/**
 * Mirror of the core's `untouched_fingerprint` (core/src/drafts/body.rs): the subject, the body text outside
 * signature blocks, the number of `cid:` images outside them, the regular files a template brought in, and the
 * template-added recipients still present, whitespace ignored, hashed with 64-bit FNV-1a.
 * When it matches `Draft.untouchedFingerprint`, the draft still holds only what the app put there.
 */
export function untouchedFingerprint(subject: string, html: string, templateFiles = 0, templateRecipients = 0): string {
  const template = document.createElement('template')
  template.innerHTML = html
  template.content.querySelectorAll('div[data-mailx-signature]').forEach((node) => node.remove())
  // A variable chip's label follows the UI language, and a filled value is the app's while its text is unchanged;
  // only their presence is content. An edited value counts as text (the core demotes it on the next save).
  template.content.querySelectorAll('span[data-mailx-var]').forEach((node) => {
    const value = node.getAttribute('data-mailx-value')
    if (value === null || node.textContent === value) node.textContent = ''
  })
  const text = template.content.textContent ?? ''
  const images = template.content.querySelectorAll('img[src^="cid:"]').length
  const tableCells = template.content.querySelectorAll('td, th').length
  const filesPart = templateFiles > 0 ? `\u001f${templateFiles}` : ''
  const recipientsPart = templateRecipients > 0 ? `\u001fr${templateRecipients}` : ''
  const tablePart = tableCells > 0 ? `\u001ft${tableCells}` : ''
  const canonical = `${subject.replace(FINGERPRINT_IGNORED, '')}\u001f${text.replace(FINGERPRINT_IGNORED, '')}\u001f${images}${filesPart}${recipientsPart}${tablePart}`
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
