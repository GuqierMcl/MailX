import { describe, expect, it } from 'vitest'
import {
  countMultiLineCredentialPaste,
  MAX_BATCH_IMPORT_ACCOUNTS,
  parseBatchMicrosoftTokenText,
  parseSingleMicrosoftTokenLine,
  sanitizeBatchText,
} from './microsoft-oauth-token-parser'

const CLIENT_A = '11111111-2222-3333-4444-555555555555'
const CLIENT_B = 'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee'
const RT_A = 'M.C500_BAY.0.U.-CgAB_ExampleRefreshTokenValue1234567890'
const RT_TRIPLE_HYPHEN = '0.AQoA_Part1---Part2---Part3_ValidBase64UrlToken1234567890'

describe('microsoft-oauth-token-parser', () => {
  it('parses both 4-field #1030 column orders and strips plaintext passwords', () => {
    const order1 = parseSingleMicrosoftTokenLine(`alice@outlook.com----MyPass123!----${CLIENT_A}----${RT_A}`)
    expect(order1).toEqual({
      emailAddress: 'alice@outlook.com',
      clientId: CLIENT_A,
      refreshToken: RT_A,
      strippedPassword: true,
    })

    const order2 = parseSingleMicrosoftTokenLine(`bob@hotmail.com----MyPass456!----${RT_A}----${CLIENT_A.toUpperCase()}`)
    expect(order2).toEqual({
      emailAddress: 'bob@hotmail.com',
      clientId: CLIENT_A,
      refreshToken: RT_A,
      strippedPassword: true,
    })
  })

  it('parses 3-field lines across delimiters without splitting triple-hyphen base64url refresh tokens', () => {
    const tripleHyphen = parseSingleMicrosoftTokenLine(`user@outlook.com----${CLIENT_A}----${RT_TRIPLE_HYPHEN}`)
    expect(tripleHyphen).toEqual({
      emailAddress: 'user@outlook.com',
      clientId: CLIENT_A,
      refreshToken: RT_TRIPLE_HYPHEN,
      strippedPassword: false,
    })

    for (const sep of ['\t', '|', ';', ',', ':']) {
      const parsed = parseSingleMicrosoftTokenLine(`carol@contoso.com${sep}${CLIENT_B}${sep}${RT_A}`)
      expect(parsed).toEqual({
        emailAddress: 'carol@contoso.com',
        clientId: CLIENT_B,
        refreshToken: RT_A,
        strippedPassword: false,
      })
    }

    // Password column containing `----` inside a tab- or pipe-delimited 4-field line falls through cleanly.
    const tabWithDashesInPassword = parseSingleMicrosoftTokenLine(`dave@outlook.com\tpass----word\t${CLIENT_A}\t${RT_A}`)
    expect(tabWithDashesInPassword).toEqual({
      emailAddress: 'dave@outlook.com',
      clientId: CLIENT_A,
      refreshToken: RT_A,
      strippedPassword: true,
    })
  })

  it('immediately strips plaintext password columns via sanitizeBatchText', () => {
    const raw = [
      '# comment kept',
      `a@outlook.com----SecretPass1----${CLIENT_A}----${RT_A}`,
      `b@outlook.com----${CLIENT_B}----${RT_TRIPLE_HYPHEN}`,
    ].join('\n')

    const sanitized = sanitizeBatchText(raw)
    expect(sanitized.strippedCount).toBe(1)
    expect(sanitized.text).not.toContain('SecretPass1')
    expect(sanitized.text).toContain(`a@outlook.com----${CLIENT_A}----${RT_A}`)
    expect(sanitized.text).toContain(`b@outlook.com----${CLIENT_B}----${RT_TRIPLE_HYPHEN}`)
  })

  it('deduplicates existing and duplicate rows, reports invalid reasons, and counts multi-line pastes', () => {
    const raw = [
      '',
      '// comment ignored',
      `existing@outlook.com----${CLIENT_A}----${RT_A}`,
      `fresh@outlook.com----Pass!----${CLIENT_A}----${RT_A}`,
      `FRESH@outlook.com----${CLIENT_B}----${RT_TRIPLE_HYPHEN}`,
      `two-uuids@outlook.com----${CLIENT_A}----${CLIENT_B}----${RT_A}`,
      `no-email----${CLIENT_A}----${RT_A}`,
      `short@outlook.com----${CLIENT_A}----short`,
    ].join('\n')

    // 6 non-empty, non-comment delimited lines in raw (3 valid + 3 invalid).
    expect(countMultiLineCredentialPaste(raw)).toBe(6)
    const result = parseBatchMicrosoftTokenText(raw, new Set(['existing@outlook.com']))
    expect(result.readyCount).toBe(1)
    expect(result.existingCount).toBe(1)
    expect(result.duplicateCount).toBe(1)
    expect(result.invalidCount).toBe(3)
    expect(result.strippedPasswordCount).toBe(1)
    expect(result.rows.filter((r) => r.kind === 'invalid').map((r) => r.reason)).toEqual([
      'ambiguousClientId',
      'missingEmail',
      'missingRefreshToken',
    ])
  })

  it('flags batches exceeding MAX_BATCH_IMPORT_ACCOUNTS', () => {
    const lines = Array.from(
      { length: MAX_BATCH_IMPORT_ACCOUNTS + 1 },
      (_, i) => `u${i}@outlook.com----${CLIENT_A}----${RT_A}_${i}`,
    ).join('\n')
    const parsed = parseBatchMicrosoftTokenText(lines, new Set())
    expect(parsed.readyCount).toBe(MAX_BATCH_IMPORT_ACCOUNTS + 1)
  })
})
