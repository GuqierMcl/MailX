import { describe, expect, it } from 'vitest'
import { encodeQrMatrix } from './totp-qr'

function hasFinderAt(modules: boolean[][], row: number, col: number): boolean {
  for (let dr = 0; dr < 7; dr++) {
    for (let dc = 0; dc < 7; dc++) {
      const border = dr === 0 || dr === 6 || dc === 0 || dc === 6
      const inner = dr >= 2 && dr <= 4 && dc >= 2 && dc <= 4
      const expected = border || inner
      if (modules[row + dr]?.[col + dc] !== expected) return false
    }
  }
  return true
}

describe('offline TOTP QR encoder', () => {
  it('encodes short and realistic otpauth:// URIs with valid dimensions, finder, and timing patterns', () => {
    const cases = [
      { text: 'HELLO', expectedSize: 21 },
      {
        text: 'otpauth://totp/MailX:admin%40example.com?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=MailX&algorithm=SHA1&digits=6&period=30',
        expectedMinSize: 37,
      },
      {
        text: `otpauth://totp/MailX:${'very-long-mailbox-address-'.repeat(4)}@example.com?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=MailX`,
        expectedMinSize: 45,
      },
    ]

    for (const tc of cases) {
      const modules = encodeQrMatrix(tc.text)
      expect(modules).not.toBeNull()
      if (!modules) continue
      const size = modules.length
      expect((size - 17) % 4).toBe(0)
      if (tc.expectedSize) expect(size).toBe(tc.expectedSize)
      if (tc.expectedMinSize) expect(size).toBeGreaterThanOrEqual(tc.expectedMinSize)

      // Three 7x7 finder patterns
      expect(hasFinderAt(modules, 0, 0)).toBe(true)
      expect(hasFinderAt(modules, 0, size - 7)).toBe(true)
      expect(hasFinderAt(modules, size - 7, 0)).toBe(true)

      // Alternating timing patterns on row 6 and col 6 between separators
      for (let i = 8; i < size - 8; i++) {
        expect(modules[6]?.[i]).toBe(i % 2 === 0)
        expect(modules[i]?.[6]).toBe(i % 2 === 0)
      }

      // Mandatory dark module at (size - 8, 8)
      expect(modules[size - 8]?.[8]).toBe(true)
    }
  })

  it('returns null cleanly when payload exceeds version 10 capacity', () => {
    expect(encodeQrMatrix('a'.repeat(300))).toBeNull()
  })
})
