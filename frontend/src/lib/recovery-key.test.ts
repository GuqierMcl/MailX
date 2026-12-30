import { describe, expect, it } from 'vitest'
import { normalizeRecoveryKeyInput, parseRecoveryKeyWords, recoveryKeyText } from './recovery-key'

const SAMPLE_WORDS = [
  'abandon', 'ability', 'able', 'about', 'above', 'absent',
  'absorb', 'abstract', 'absurd', 'abuse', 'access', 'accident',
  'account', 'accuse', 'achieve', 'acid', 'acoustic', 'acquire',
  'across', 'act', 'action', 'actor', 'actress', 'actual',
]

describe('recovery-key helpers', () => {
  it('extracts the 24 words from a pasted recovery key text document', () => {
    const pasted = recoveryKeyText(SAMPLE_WORDS)
    expect(parseRecoveryKeyWords(pasted)).toEqual(SAMPLE_WORDS)
    expect(normalizeRecoveryKeyInput(pasted)).toBe(SAMPLE_WORDS.join(' '))
  })

  it('strips numbered markers, punctuation, extra whitespace and upper-case letters', () => {
    const numbered = SAMPLE_WORDS.map((word, idx) => `${idx + 1}. ${word.toUpperCase()}`).join('\n')
    expect(parseRecoveryKeyWords(numbered)).toEqual(SAMPLE_WORDS)
    expect(normalizeRecoveryKeyInput('  1) Abandon,  2. ABILITY;  3: able  ')).toBe('abandon ability able')
    expect(normalizeRecoveryKeyInput('(1) Abandon (2) ability (3) able')).toBe('abandon ability able')
  })

  it('returns empty for blank input', () => {
    expect(parseRecoveryKeyWords('   \n\t  ')).toEqual([])
    expect(normalizeRecoveryKeyInput('   ')).toBe('')
  })
})
