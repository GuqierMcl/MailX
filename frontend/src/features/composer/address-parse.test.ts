import { describe, expect, it } from 'vitest'
import { formatAddressList, formatMailbox, formatMailboxList, isValidAddress, mergeRecipients, parseRecipient, parseRecipients, splitRecipients, toMailAddresses } from './address-parse'

describe('address validity (same rule as the core)', () => {
  it('accepts plain ASCII addresses and rejects what the core rejects', () => {
    for (const ok of ['a@b.co', 'first.last+tag@sub.example.org', "o'neil@example.com"]) expect(isValidAddress(ok)).toBe(true)
    for (const bad of ['', 'a', 'a@', '@b.com', 'a@@b.com', 'a b@c.com', '.a@b.com', 'a..b@c.com', 'a@-b.com', 'a@b..com', '"q"@b.com', '用户@例子.中国', 'a@b_c.com']) {
      expect(isValidAddress(bad)).toBe(false)
    }
  })
})

describe('recipient parsing', () => {
  it('splits at commas, semicolons and line breaks outside quotes and brackets', () => {
    expect(splitRecipients('a@x.com, b@y.com; "Doe, Jo" <jo@z.com>\nc@w.com').segments)
      .toEqual(['a@x.com', 'b@y.com', '"Doe, Jo" <jo@z.com>'])
    expect(splitRecipients('a@x.com, b@').trailing).toBe(' b@')
    // An escaped quote inside a quoted name does not end the quotes early.
    expect(splitRecipients('"He said \\"hi, bye\\"" <hb@example.test>, c@example.test'))
      .toEqual({ segments: ['"He said \\"hi, bye\\"" <hb@example.test>'], trailing: ' c@example.test' })
  })

  it('reads names, quoted names, angle-only and bare addresses', () => {
    expect(parseRecipient('Name <a@b.co>')).toEqual({ name: 'Name', address: 'a@b.co', valid: true })
    expect(parseRecipient('"Doe, Jo" <jo@z.com>')).toEqual({ name: 'Doe, Jo', address: 'jo@z.com', valid: true })
    expect(parseRecipient('<a@b.co>')).toEqual({ name: null, address: 'a@b.co', valid: true })
    expect(parseRecipient('  c@d.org ')).toEqual({ name: null, address: 'c@d.org', valid: true })
    expect(parseRecipient('   ')).toBeNull()
  })

  it('keeps invalid input as an invalid recipient instead of dropping it', () => {
    expect(parseRecipient('not-an-address')).toEqual({ name: null, address: 'not-an-address', valid: false })
    expect(parseRecipient('Name <bad@@x>')?.valid).toBe(false)
  })

  it('parses a pasted list, including the unfinished tail', () => {
    expect(parseRecipients('Name <a@b.co>, c@d.org').map((item) => item.address)).toEqual(['a@b.co', 'c@d.org'])
  })

  it('merges without duplicates (case-insensitive) and saves only valid chips', () => {
    const existing = [{ name: null, address: 'A@b.co', valid: true }]
    const merged = mergeRecipients(existing, [{ name: 'X', address: 'a@B.co', valid: true }, { name: null, address: 'bad', valid: false }])
    expect(merged.map((item) => item.address)).toEqual(['A@b.co', 'bad'])
    expect(toMailAddresses(merged)).toEqual([{ name: null, address: 'A@b.co' }])
  })
})

describe('copying mailboxes back into a recipient field', () => {
  it('keeps plain names bare and quotes RFC 5322 specials and escapes', () => {
    expect(formatMailbox({ name: null, address: 'plain@example.test' })).toBe('plain@example.test')
    expect(formatMailbox({ name: '张三', address: 'zs@example.test' })).toBe('张三 <zs@example.test>')
    expect(formatMailbox({ name: 'Zhang San', address: 'zs@example.test' })).toBe('Zhang San <zs@example.test>')
    expect(formatMailbox({ name: 'Doe, Jo', address: 'jo@example.test' })).toBe('"Doe, Jo" <jo@example.test>')
    expect(formatMailbox({ name: 'A <B> (C)', address: 'c@example.test' })).toBe('"A <B> (C)" <c@example.test>')
    expect(formatMailbox({ name: 'He said "hi"', address: 'h@example.test' })).toBe('"He said \\"hi\\"" <h@example.test>')
    expect(formatMailbox({ name: 'back\\slash', address: 'b@example.test' })).toBe('"back\\\\slash" <b@example.test>')
  })

  it('joins with commas and parses back into the same chips', () => {
    const list = [
      { name: null, address: 'plain@example.test' },
      { name: 'Doe, Jo', address: 'jo@example.test' },
      { name: 'He said "hi, bye"', address: 'hb@example.test' },
      { name: '张三', address: 'zs@example.test' },
      { name: 'A <B>', address: 'ab@example.test' },
    ]
    const text = formatMailboxList(list)
    expect(text).toBe('plain@example.test, "Doe, Jo" <jo@example.test>, "He said \\"hi, bye\\"" <hb@example.test>, 张三 <zs@example.test>, "A <B>" <ab@example.test>')
    expect(parseRecipients(text)).toEqual(list.map((item) => ({ ...item, valid: true })))
  })

  it('formats bare addresses in first-seen order and ignores display names', () => {
    const text = formatAddressList([
      { name: 'Doe, Jo', address: ' jo@example.test ' },
      { name: 'Duplicate', address: 'JO@example.test' },
      { name: 'He said "hi"', address: 'hb@example.test' },
      { name: null, address: '' },
      { name: 'Another', address: 'jo@example.test' },
    ])
    expect(text).toBe('jo@example.test, hb@example.test')
    expect(parseRecipients(text)).toEqual([
      { name: null, address: 'jo@example.test', valid: true },
      { name: null, address: 'hb@example.test', valid: true },
    ])
  })
})
