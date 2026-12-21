import { describe, expect, it } from 'vitest'
import { draftHtmlIsEmpty, draftIsUntouched, untouchedFingerprint } from './draft-html'

describe('untouchedFingerprint', () => {
  it('matches the core for the shared vector', () => {
    // Same input and value as `user_region_and_fingerprint_rules` in core/src/drafts/template_tests.rs.
    expect(untouchedFingerprint('周报 Weekly', '<p>Hello <strong>世界</strong></p><p><img src="cid:a@b"></p><div data-mailx-signature=""><p>Sig</p></div>'))
      .toBe('5952ed82c2d206d6')
    expect(untouchedFingerprint('周报', '<p>Hi</p>', 2)).toBe('1e2ab31f944a99bc')
    expect(untouchedFingerprint('周报', '<p>Hi</p>', 0, 2)).toBe('8c4e6ca8fa0a220a')
    expect(untouchedFingerprint('周报', '<p>Hi</p>', 1, 2)).toBe('59df8a0a87d2d162')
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
})
