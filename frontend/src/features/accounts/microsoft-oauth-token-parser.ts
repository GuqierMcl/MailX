/**
 * Parser, validator, and password sanitizer for Microsoft OAuth2 imported
 * refresh-token credentials (`Email`, `Client ID`, `Refresh Token`).
 *
 * Plaintext password columns commonly present in 4-field exports
 * (`Email----Password----ClientID----RefreshToken` or
 * `Email----Password----RefreshToken----ClientID`) are immediately stripped
 * and never retained in state, RPC payloads, or clipboard output.
 */

export const MAX_BATCH_IMPORT_ACCOUNTS = 50
export const MAX_BATCH_FILE_BYTES = 256 * 1024

const GUID_PATTERN = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i
const EMAIL_PATTERN = /^[^\s@/:?#%]+@[^\s@/:?#%]+\.[^\s@/:?#%]+$/
const MIN_REFRESH_TOKEN_LENGTH = 24
const MAX_REFRESH_TOKEN_LENGTH = 16384

export type ParsedMicrosoftTokenCredential = {
  emailAddress: string
  clientId: string
  refreshToken: string
  strippedPassword: boolean
}

export type BatchParseInvalidReason =
  | 'unrecognizedFormat'
  | 'missingEmail'
  | 'missingClientId'
  | 'ambiguousClientId'
  | 'missingRefreshToken'

export type ParsedBatchTokenRow =
  | {
    kind: 'ready'
    lineNumber: number
    emailAddress: string
    clientId: string
    refreshToken: string
    strippedPassword: boolean
  }
  | {
    kind: 'existing'
    lineNumber: number
    emailAddress: string
  }
  | {
    kind: 'duplicate'
    lineNumber: number
    emailAddress: string
  }
  | {
    kind: 'invalid'
    lineNumber: number
    reason: BatchParseInvalidReason
  }

export type ParsedBatchMicrosoftTokens = {
  rows: ParsedBatchTokenRow[]
  readyCount: number
  existingCount: number
  duplicateCount: number
  invalidCount: number
  strippedPasswordCount: number
}

export function isValidMicrosoftClientId(value: string): boolean {
  return GUID_PATTERN.test(value.trim())
}

export function isValidMicrosoftEmail(value: string): boolean {
  const trimmed = value.trim()
  return trimmed.length > 0 && trimmed.length <= 320 && EMAIL_PATTERN.test(trimmed)
}

function isPrintableTokenCandidate(value: string): boolean {
  if (value.length < MIN_REFRESH_TOKEN_LENGTH || value.length > MAX_REFRESH_TOKEN_LENGTH) {
    return false
  }
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i)
    if (code <= 0x20 || code >= 0x7f) return false
  }
  return true
}

function hasMicrosoftRefreshTokenPrefix(value: string): boolean {
  return value.startsWith('M.') || value.startsWith('0.A') || value.startsWith('1.')
}

function unquoteCsvCell(raw: string): string {
  const trimmed = raw.trim()
  if (trimmed.length >= 2 && trimmed.startsWith('"') && trimmed.endsWith('"')) {
    return trimmed.slice(1, -1).replaceAll('""', '"').trim()
  }
  return trimmed
}

/**
 * Splits a credential line using the detected delimiter in strict priority order.
 *
 * IMPORTANT: Never split on 3 hyphens (`---`): base64url Microsoft Entra
 * (`0.A...`) refresh tokens can legitimately contain `---`. Only `----`+ (4 or
 * more consecutive hyphens) is treated as a dash delimiter.
 */
function splitCredentialFields(line: string): string[] | null {
  const trimmed = line.trim()
  if (!trimmed) return null

  if (/-{4,}/.test(trimmed)) {
    const dashParts = trimmed.split(/-{4,}/).map((part) => part.trim())
    if (dashParts.length >= 3) {
      return dashParts
    }
  }
  if (trimmed.includes('\t')) {
    return trimmed.split('\t').map((part) => part.trim())
  }
  if (trimmed.includes('|')) {
    return trimmed.split('|').map((part) => part.trim())
  }
  if (trimmed.includes(';')) {
    return trimmed.split(';').map((part) => part.trim())
  }
  if (trimmed.includes(',')) {
    return trimmed.split(',').map(unquoteCsvCell)
  }
  if (trimmed.includes(':')) {
    const colonParts = trimmed.split(':').map((part) => part.trim())
    if (colonParts.length >= 3) {
      return colonParts
    }
  }
  return null
}

function parseFields(
  fields: string[],
): { ok: true; value: ParsedMicrosoftTokenCredential } | { ok: false; reason: BatchParseInvalidReason } {
  const nonEmpty = fields.map((part) => part.trim()).filter(Boolean)
  if (nonEmpty.length < 3) {
    return { ok: false, reason: 'unrecognizedFormat' }
  }

  const guidIndices: number[] = []
  const emailIndices: number[] = []
  for (let i = 0; i < nonEmpty.length; i += 1) {
    const part = nonEmpty[i]
    if (GUID_PATTERN.test(part)) {
      guidIndices.push(i)
    } else if (isValidMicrosoftEmail(part)) {
      emailIndices.push(i)
    }
  }

  if (emailIndices.length === 0) {
    return { ok: false, reason: 'missingEmail' }
  }
  if (guidIndices.length === 0) {
    return { ok: false, reason: 'missingClientId' }
  }
  if (guidIndices.length > 1) {
    return { ok: false, reason: 'ambiguousClientId' }
  }

  const emailIndex = emailIndices[0]
  const guidIndex = guidIndices[0]
  const remaining = nonEmpty
    .map((part, index) => ({ part, index }))
    .filter(({ index }) => index !== emailIndex && index !== guidIndex)

  const tokenCandidates = remaining.filter(({ part }) => isPrintableTokenCandidate(part))
  if (tokenCandidates.length === 0) {
    return { ok: false, reason: 'missingRefreshToken' }
  }

  tokenCandidates.sort((a, b) => {
    const aMs = hasMicrosoftRefreshTokenPrefix(a.part) ? 1 : 0
    const bMs = hasMicrosoftRefreshTokenPrefix(b.part) ? 1 : 0
    if (a.part.length !== b.part.length) return b.part.length - a.part.length
    if (aMs !== bMs) return bMs - aMs
    return b.index - a.index
  })

  const refreshToken = tokenCandidates[0].part
  const strippedPassword = remaining.length > 1

  return {
    ok: true,
    value: {
      emailAddress: nonEmpty[emailIndex],
      clientId: nonEmpty[guidIndex].toLowerCase(),
      refreshToken,
      strippedPassword,
    },
  }
}

/**
 * Parses a single delimited line (3 or 4 fields, order-independent) for
 * Smart Paste in single-account or token-renewal inputs.
 */
export function parseSingleMicrosoftTokenLine(raw: string): ParsedMicrosoftTokenCredential | null {
  const nonEmptyLines = raw
    .replace(/\r\n?/g, '\n')
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line.length > 0 && !line.startsWith('#') && !line.startsWith('//'))
  if (nonEmptyLines.length !== 1) return null
  const fields = splitCredentialFields(nonEmptyLines[0])
  if (!fields) return null
  const parsed = parseFields(fields)
  return parsed.ok ? parsed.value : null
}

/**
 * Counts actionable non-comment lines in a multi-line paste to decide whether
 * single-account fields should offer switching to Batch Import.
 */
export function countMultiLineCredentialPaste(raw: string): number {
  const lines = raw
    .replace(/\r\n?/g, '\n')
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line.length > 0 && !line.startsWith('#') && !line.startsWith('//'))
  if (lines.length < 2) return 0
  const looksDelimited = lines.some((line) => splitCredentialFields(line) !== null)
  return looksDelimited ? lines.length : 0
}

/**
 * Immediately rewrites any valid 4-field (password-bearing) lines into clean
 * 3-field `Email----ClientID----RefreshToken` lines so plaintext passwords are
 * purged from the DOM textarea immediately on paste or file upload.
 */
export function sanitizeBatchText(raw: string): { text: string; strippedCount: number } {
  const normalized = raw.replace(/\r\n?/g, '\n')
  const lines = normalized.split('\n')
  let strippedCount = 0
  const rewritten = lines.map((line) => {
    const trimmed = line.trim()
    if (!trimmed || trimmed.startsWith('#') || trimmed.startsWith('//')) {
      return line
    }
    const fields = splitCredentialFields(trimmed)
    if (!fields) return line
    const parsed = parseFields(fields)
    if (parsed.ok && parsed.value.strippedPassword) {
      strippedCount += 1
      return `${parsed.value.emailAddress}----${parsed.value.clientId}----${parsed.value.refreshToken}`
    }
    return line
  })
  return { text: rewritten.join('\n'), strippedCount }
}

/**
 * Parses multi-line batch credential text, deduplicating against existing
 * accounts and earlier rows in the same text.
 */
export function parseBatchMicrosoftTokenText(
  raw: string,
  existingEmails: ReadonlySet<string>,
): ParsedBatchMicrosoftTokens {
  const normalized = raw.replace(/\r\n?/g, '\n')
  const lines = normalized.split('\n')
  const seen = new Set<string>()
  const rows: ParsedBatchTokenRow[] = []
  let readyCount = 0
  let existingCount = 0
  let duplicateCount = 0
  let invalidCount = 0
  let strippedPasswordCount = 0

  for (let idx = 0; idx < lines.length; idx += 1) {
    const trimmed = lines[idx].trim()
    if (!trimmed || trimmed.startsWith('#') || trimmed.startsWith('//')) {
      continue
    }
    const lineNumber = idx + 1
    const fields = splitCredentialFields(trimmed)
    if (!fields) {
      invalidCount += 1
      rows.push({ kind: 'invalid', lineNumber, reason: 'unrecognizedFormat' })
      continue
    }
    const parsed = parseFields(fields)
    if (!parsed.ok) {
      invalidCount += 1
      rows.push({ kind: 'invalid', lineNumber, reason: parsed.reason })
      continue
    }
    const { emailAddress, clientId, refreshToken, strippedPassword } = parsed.value
    if (strippedPassword) strippedPasswordCount += 1
    const lowerEmail = emailAddress.toLowerCase()
    if (existingEmails.has(lowerEmail)) {
      existingCount += 1
      rows.push({ kind: 'existing', lineNumber, emailAddress })
      continue
    }
    if (seen.has(lowerEmail)) {
      duplicateCount += 1
      rows.push({ kind: 'duplicate', lineNumber, emailAddress })
      continue
    }
    seen.add(lowerEmail)
    readyCount += 1
    rows.push({
      kind: 'ready',
      lineNumber,
      emailAddress,
      clientId,
      refreshToken,
      strippedPassword,
    })
  }

  return {
    rows,
    readyCount,
    existingCount,
    duplicateCount,
    invalidCount,
    strippedPasswordCount,
  }
}
