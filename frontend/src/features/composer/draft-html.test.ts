import { describe, expect, it } from 'vitest'
import { draftHtmlIsEmpty, draftIsUntouched, extractSignatureBlock, untouchedFingerprint } from './draft-html'

describe('untouchedFingerprint', () => {
  it('matches the core for the shared vector', () => {
    // Same input and value as `user_region_and_fingerprint_rules` in core/src/drafts/template_tests.rs.
    expect(untouchedFingerprint('周报 Weekly', '<p>Hello <strong>世界</strong></p><p><img src="cid:a@b"></p><div data-mailx-signature=""><p>Sig</p></div>'))
      .toBe('5952ed82c2d206d6')
    expect(untouchedFingerprint('周报', '<p>Hi</p>', 2)).toBe('1e2ab31f944a99bc')
    expect(untouchedFingerprint('周报', '<p>Hi</p>', 0, 2)).toBe('8c4e6ca8fa0a220a')
    expect(untouchedFingerprint('周报', '<p>Hi</p>', 1, 2)).toBe('59df8a0a87d2d162')
    expect(untouchedFingerprint(
      '周报',
      '<p><span data-color="red"><mark data-highlight="yellow">重要😀</mark></span> <u>提示</u></p><div data-mailx-signature=""><p><span data-color="blue">Sig</span></p></div>',
    )).toBe('0aa4564f1af558d2')
  })

  it('ignores whitespace and the signature but not text or images', () => {
    const base = untouchedFingerprint('Subject', '<p>Hello world</p>')
    expect(untouchedFingerprint(' Subject ', '<p>Hello world</p>\n<p></p>')).toBe(base)
    expect(untouchedFingerprint('Subject', '<p>Hello world</p><div data-mailx-signature="x"><p>Sig</p></div>')).toBe(base)
    expect(untouchedFingerprint('Subject', '<p>Hello world!</p>')).not.toBe(base)
    expect(untouchedFingerprint('Subject', '<p>Hello world<img src="cid:a@b"></p>')).not.toBe(base)
  })

  it('ignores the language of a variable chip\'s label', () => {
    expect(untouchedFingerprint('', '<p><span data-mailx-var="today">今天日期</span>好</p>'))
      .toBe(untouchedFingerprint('', '<p><span data-mailx-var="today">Today\'s date</span>好</p>'))
  })

  it('ignores a filled value while its text is unchanged, and counts an edited one', () => {
    const filled = untouchedFingerprint('', '<p><span data-mailx-var="recipientName" data-mailx-value="张三">张三</span>，您好</p>')
    expect(untouchedFingerprint('', '<p><span data-mailx-var="recipientName" data-mailx-value="李四">李四</span>，您好</p>')).toBe(filled)
    expect(untouchedFingerprint('', '<p><span data-mailx-var="recipientName" data-mailx-value="张三">张总</span>，您好</p>')).not.toBe(filled)
  })

  it('treats a missing fingerprint as touched', () => {
    expect(draftIsUntouched('', '<p></p>', null)).toBe(false)
    expect(draftIsUntouched('', '<p>Hi</p>', untouchedFingerprint('', '<p>Hi</p>'))).toBe(true)
  })

  it('tracks table cells in draftHtmlIsEmpty and untouchedFingerprint outside signature blocks', () => {
    const emptyTable = '<table><tbody><tr><td><p></p></td><td><p></p></td></tr></tbody></table>'
    expect(draftHtmlIsEmpty('<p></p>')).toBe(true)
    expect(draftHtmlIsEmpty(emptyTable)).toBe(false)
    expect(untouchedFingerprint('', emptyTable)).not.toBe(untouchedFingerprint('', '<p></p>'))
    const twoRows = '<table><tbody><tr><td><p></p></td><td><p></p></td></tr><tr><td><p></p></td><td><p></p></td></tr></tbody></table>'
    expect(untouchedFingerprint('', emptyTable)).not.toBe(untouchedFingerprint('', twoRows))
  })

  it('tracks controlled rich-text formatting outside signatures and stays stable across variable refills', () => {
    const plain = untouchedFingerprint('', '<p>重要提示</p>')
    const red = untouchedFingerprint('', '<p><span data-color="red">重要提示</span></p>')
    const blue = untouchedFingerprint('', '<p><span data-color="blue">重要提示</span></p>')
    const partialRed = untouchedFingerprint('', '<p><span data-color="red">重要</span>提示</p>')
    const underlined = untouchedFingerprint('', '<p><u>重要提示</u></p>')
    expect(red).not.toBe(plain)
    expect(blue).not.toBe(red)
    expect(partialRed).not.toBe(red)
    expect(underlined).not.toBe(plain)
    // Formatting inside a signature block does not count as user edits.
    expect(untouchedFingerprint('', '<p>重要提示</p><div data-mailx-signature="s"><p><span data-color="red">签名</span></p></div>')).toBe(plain)
    // App-owned variable refill inside a colored span keeps the same fingerprint.
    const coloredPending = untouchedFingerprint('', '<p><span data-color="red"><span data-mailx-var="recipientName">收件人姓名</span>，您好</span></p>')
    const coloredFilled = untouchedFingerprint('', '<p><span data-color="red"><span data-mailx-var="recipientName" data-mailx-value="张三">张三</span>，您好</span></p>')
    expect(coloredFilled).toBe(coloredPending)
  })

  it('restricts own-signature helpers to top-level blocks and counts quoted signatures inside blockquote', () => {
    const quotedOnly = '<blockquote><div data-mailx-signature="quoted-1" data-mailx-signature-mode="source"><p>Quoted Sig</p></div></blockquote>'
    expect(extractSignatureBlock(quotedOnly)).toBeNull()
    expect(draftHtmlIsEmpty(quotedOnly)).toBe(false)
    expect(untouchedFingerprint('', quotedOnly)).not.toBe(untouchedFingerprint('', ''))

    const withOwn = `<p>Hi</p><div data-mailx-signature="own-1"><p>Own Sig</p></div>${quotedOnly}`
    expect(extractSignatureBlock(withOwn)).toEqual({ signatureId: 'own-1', innerHtml: '<p>Own Sig</p>' })
  })
})
