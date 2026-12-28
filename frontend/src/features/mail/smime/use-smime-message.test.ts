import { describe, expect, it } from 'vitest'
import type { EmailDetail } from '@/generated/accounts'
import { looksSmime } from './use-smime-message'

function email(mimeTypes: string[], smimeProtected = false): EmailDetail {
  return {
    attachments: mimeTypes.map((mimeType, index) => ({ id: String(index), fileName: 'part', mimeType, size: 1, isInline: false })),
    smimeProtected,
  } as unknown as EmailDetail
}

describe('looksSmime', () => {
  it('recognizes signature and enveloped MIME parts without inspecting ordinary mail', () => {
    expect(looksSmime(email(['application/pkcs7-signature']))).toBe(true)
    expect(looksSmime(email(['APPLICATION/PKCS7-MIME']))).toBe(true)
    expect(looksSmime(email(['application/x-pkcs7-mime']))).toBe(true)
    expect(looksSmime(email(['text/plain', 'image/png']))).toBe(false)
  })

  it('uses the core flag when protocol parts are hidden from attachments', () => {
    expect(looksSmime(email([], true))).toBe(true)
    expect(looksSmime(email([], false))).toBe(false)
  })
})
