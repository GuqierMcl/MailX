import { describe, expect, it } from 'vitest'
import { draftIsUntouched, untouchedFingerprint } from './draft-html'

describe('untouchedFingerprint', () => {
  it('matches the core for the shared vector', () => {
    // Same input and value as `user_region_and_fingerprint_rules` in core/src/drafts/template_tests.rs.
    expect(untouchedFingerprint('周报 Weekly', '<p>Hello <strong>世界</strong></p><p><img src="cid:a@b"></p><div data-mailx-signature=""><p>Sig</p></div>'))
      .toBe('5952ed82c2d206d6')
  })

  it('ignores whitespace and the signature but not text or images', () => {
    const base = untouchedFingerprint('Subject', '<p>Hello world</p>')
    expect(untouchedFingerprint(' Subject ', '<p>Hello world</p>\n<p></p>')).toBe(base)
    expect(untouchedFingerprint('Subject', '<p>Hello world</p><div data-mailx-signature="x"><p>Sig</p></div>')).toBe(base)
    expect(untouchedFingerprint('Subject', '<p>Hello world!</p>')).not.toBe(base)
    expect(untouchedFingerprint('Subject', '<p>Hello world<img src="cid:a@b"></p>')).not.toBe(base)
  })

  it('treats a missing fingerprint as touched', () => {
    expect(draftIsUntouched('', '<p></p>', null)).toBe(false)
    expect(draftIsUntouched('', '<p>Hi</p>', untouchedFingerprint('', '<p>Hi</p>'))).toBe(true)
  })
})
