import { describe, expect, it } from 'vitest'
import { isValidDraftAddress, parseMailtoUrl, sanitizeDraftRecipient, type ComposePrefill } from './mailto'
import sharedVectors from './__fixtures__/mailto-vectors.json'

describe('mailto parsing and draft recipient sanitization', () => {
  it('matches the shared mailto vector fixture used by mailx-core', () => {
    for (const vector of sharedVectors as { name: string; input: string; expected: ComposePrefill | null }[]) {
      expect(parseMailtoUrl(vector.input), vector.name).toEqual(vector.expected)
    }
  })
  it('validates and sanitizes recipient addresses to match core draft rules', () => {
    expect(isValidDraftAddress('alice@example.com')).toBe(true)
    expect(isValidDraftAddress('user+tag@sub.example.com')).toBe(true)
    expect(isValidDraftAddress('bad..dot@example.com')).toBe(false)
    expect(isValidDraftAddress('a@b@example.com')).toBe(false)
    expect(isValidDraftAddress('bad@-example.com')).toBe(false)
    expect(isValidDraftAddress(`${'a'.repeat(65)}@example.com`)).toBe(false)

    expect(sanitizeDraftRecipient({
      name: '  Alice\r\n\tBob  ',
      address: '  alice@example.com ',
    })).toEqual({ name: 'Alice Bob', address: 'alice@example.com' })

    expect(sanitizeDraftRecipient({
      name: 'Invalid',
      address: 'not-an-address',
    })).toBeNull()

    const longName = '张'.repeat(300)
    expect(Array.from(sanitizeDraftRecipient({ name: longName, address: 'a@example.com' })?.name ?? '')).toHaveLength(256)
  })

  it('parses path and query fields while preserving literal plus signs per RFC 6068', () => {
    expect(parseMailtoUrl('MAILTO:user+tag@example.com?SUBJECT=A%2BB+C&body=Line%201%2B2')).toEqual({
      to: [{ name: null, address: 'user+tag@example.com' }],
      cc: [],
      bcc: [],
      subject: 'A+B+C',
      bodyHtml: '<p>Line 1+2</p>',
    })
  })

  it('parses quoted display names with commas, semicolon lists, cc, bcc, and deduplicates per field', () => {
    expect(
      parseMailtoUrl(
        'mailto:%22Doe%2C%20Alice%22%20%3Calice%40example.com%3E,%20Bob%20%3Cbob%40example.com%3E?to=ALICE@example.com&cc=carol@example.com;%20dave@example.com&bcc=eve@example.com#section',
      ),
    ).toEqual({
      to: [
        { name: 'Doe, Alice', address: 'alice@example.com' },
        { name: 'Bob', address: 'bob@example.com' },
      ],
      cc: [
        { name: null, address: 'carol@example.com' },
        { name: null, address: 'dave@example.com' },
      ],
      bcc: [{ name: null, address: 'eve@example.com' }],
      subject: '',
      bodyHtml: '',
    })
  })

  it('escapes HTML in body text, strips control characters, and caps subject/body/recipient sizes', () => {
    const parsed = parseMailtoUrl(
      'mailto:alice@example.com?subject=Hello%0d%0aWorld&body=%3Cscript%3Ealert(1)%3C/script%3E%0d%0a%0d%0aLine%20%26%202',
    )
    expect(parsed).toEqual({
      to: [{ name: null, address: 'alice@example.com' }],
      cc: [],
      bcc: [],
      subject: 'Hello  World',
      bodyHtml: '<p>&lt;script&gt;alert(1)&lt;/script&gt;</p><p></p><p>Line &amp; 2</p>',
    })

    // UTF-8 byte truncation never exceeds 998 bytes or leaves partial multibyte chars.
    const utf8Subject = encodeURIComponent('你'.repeat(400))
    const longSubjParsed = parseMailtoUrl(`mailto:alice@example.com?subject=${utf8Subject}`)
    expect(longSubjParsed).not.toBeNull()
    expect(new TextEncoder().encode(longSubjParsed!.subject).length).toBeLessThanOrEqual(998)
    expect(longSubjParsed!.subject.includes('\uFFFD')).toBe(false)

    // 100-recipient limit spans across to, cc, and bcc combined.
    const eightyTo = Array.from({ length: 80 }, (_, i) => `to${i}@example.com`).join(',')
    const fortyCc = Array.from({ length: 40 }, (_, i) => `cc${i}@example.com`).join(',')
    const limited = parseMailtoUrl(`mailto:${eightyTo}?cc=${fortyCc}&bcc=extra@example.com`)
    expect(limited).not.toBeNull()
    expect(limited!.to).toHaveLength(80)
    expect(limited!.cc).toHaveLength(20)
    expect(limited!.bcc).toHaveLength(0)

    // Body character cap of 32,768 chars.
    const hugeBody = parseMailtoUrl(`mailto:alice@example.com?body=${'x'.repeat(40_000)}`)
    expect(hugeBody?.bodyHtml).toBe(`<p>${'x'.repeat(32_768)}</p>`)
  })

  it('tolerates malformed percent escapes and rejects invalid or empty mailto links', () => {
    expect(parseMailtoUrl('mailto:alice@example.com?subject=100%discount')).toEqual({
      to: [{ name: null, address: 'alice@example.com' }],
      cc: [],
      bcc: [],
      subject: '100%discount',
      bodyHtml: '',
    })

    // Invalid UTF-8 byte adjacent to valid UTF-8 escapes still decodes the valid segments.
    expect(parseMailtoUrl('mailto:alice@example.com?subject=A%20%FF%E4%B8%AD')).toEqual({
      to: [{ name: null, address: 'alice@example.com' }],
      cc: [],
      bcc: [],
      subject: 'A %FF中',
      bodyHtml: '',
    })

    expect(parseMailtoUrl('https://example.com')).toBeNull()
    expect(parseMailtoUrl('mailto:')).toBeNull()
    expect(parseMailtoUrl('mailto:invalid-address?body=%20%20')).toBeNull()
  })
})
