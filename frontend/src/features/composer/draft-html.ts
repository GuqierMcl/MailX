/** A local hint while typing; the core derives the authoritative plain text on save. */
export function draftHtmlIsEmpty(html: string): boolean {
  const template = document.createElement('template')
  template.innerHTML = html
  // An untouched default signature block does not count as user-authored body content.
  template.content.querySelectorAll('div[data-mailx-signature]').forEach((node) => node.remove())
  return !template.content.textContent?.trim() && !template.content.querySelector('a[href], img[src^="cid:"]')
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

/** Whitespace by JavaScript and by Unicode, plus zero-width characters editors leave behind. */
const FINGERPRINT_IGNORED = /[\s\u0085\u200b\ufeff]/gu

/**
 * Mirror of the core's `untouched_fingerprint` (core/src/drafts/body.rs): the subject, the body text outside
 * signature blocks, the number of `cid:` images outside them and of regular files a template brought in,
 * whitespace ignored, hashed with 64-bit FNV-1a.
 * When it matches `Draft.untouchedFingerprint`, the draft still holds only what the app put there.
 */
export function untouchedFingerprint(subject: string, html: string, templateFiles = 0): string {
  const template = document.createElement('template')
  template.innerHTML = html
  template.content.querySelectorAll('div[data-mailx-signature]').forEach((node) => node.remove())
  // A variable chip's label follows the UI language; only its presence is content.
  template.content.querySelectorAll('span[data-mailx-var]').forEach((node) => { node.textContent = '' })
  const text = template.content.textContent ?? ''
  const images = template.content.querySelectorAll('img[src^="cid:"]').length
  const canonical = `${subject.replace(FINGERPRINT_IGNORED, '')}\u001f${text.replace(FINGERPRINT_IGNORED, '')}\u001f${images}${templateFiles > 0 ? `\u001f${templateFiles}` : ''}`
  let hash = 0xcbf29ce484222325n
  for (const byte of new TextEncoder().encode(canonical)) {
    hash ^= BigInt(byte)
    hash = (hash * 0x100000001b3n) & 0xffffffffffffffffn
  }
  return hash.toString(16).padStart(16, '0')
}

/** Whether the content still matches what the app made (`null` fingerprint: nothing to compare with). */
export function draftIsUntouched(subject: string, html: string, fingerprint: string | null | undefined, templateFiles = 0): boolean {
  return Boolean(fingerprint) && untouchedFingerprint(subject, html, templateFiles) === fingerprint
}
