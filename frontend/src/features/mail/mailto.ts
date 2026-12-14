import type { MailAddress } from '@/generated/accounts'

const MAX_RECIPIENTS = 100
const MAX_SUBJECT_BYTES = 998
const MAX_NAME_CHARS = 256
const MAX_BODY_CHARS = 32_768
const LOCAL_ATEXT_RE = /^[A-Za-z0-9.!#$%&'*+/=?^_`{|}~-]+$/
const DOMAIN_LABEL_RE = /^[A-Za-z0-9-]+$/
// eslint-disable-next-line no-control-regex
const CONTROL_CHARS_RE = /[\u0000-\u001F\u007F-\u009F]/g

export type ComposePrefill = {
  to: MailAddress[]
  cc: MailAddress[]
  bcc: MailAddress[]
  subject: string
  bodyHtml: string
}

/**
 * Mirrors `core/src/drafts/validate.rs::valid_address`: ASCII dot-atom local
 * part and ASCII LDH domain labels so prefilled drafts never fail validation.
 */
export function isValidDraftAddress(raw: string): boolean {
  const address = raw.trim()
  if (!address || address.length > 254) return false
  const at = address.indexOf('@')
  if (at <= 0 || at !== address.lastIndexOf('@')) return false
  const local = address.slice(0, at)
  const domain = address.slice(at + 1)
  if (
    local.length === 0 ||
    local.length > 64 ||
    local.startsWith('.') ||
    local.endsWith('.') ||
    local.includes('..') ||
    !LOCAL_ATEXT_RE.test(local)
  ) {
    return false
  }
  if (domain.length === 0 || domain.length > 253) return false
  return domain.split('.').every((label) => (
    label.length > 0 &&
    label.length <= 63 &&
    !label.startsWith('-') &&
    !label.endsWith('-') &&
    DOMAIN_LABEL_RE.test(label)
  ))
}

function cleanDisplayName(raw: string | null | undefined): string | null {
  if (!raw) return null
  const collapsed = raw.replace(CONTROL_CHARS_RE, ' ').replace(/\s+/g, ' ').trim()
  if (!collapsed) return null
  const truncated = Array.from(collapsed).slice(0, MAX_NAME_CHARS).join('').trim()
  return truncated || null
}

/** Sanitizes a candidate recipient to satisfy `core/src/drafts/validate.rs::clean_address`. */
export function sanitizeDraftRecipient(entry: MailAddress): MailAddress | null {
  const address = entry.address.trim()
  if (!isValidDraftAddress(address)) return null
  return {
    name: cleanDisplayName(entry.name),
    address,
  }
}

/**
 * Decodes percent-encoded segments in a `mailto:` URL without turning `+` into
 * a space (RFC 6068 preserves literal `+` such as `user+tag@example.com`), and
 * tolerates malformed `%` sequences without throwing.
 */
function safePercentDecode(value: string): string {
  try {
    return decodeURIComponent(value)
  } catch {
    return value.replace(/%[0-9A-Fa-f]{2}(?:%[0-9A-Fa-f]{2})*/g, (chunk) => {
      let out = ''
      for (let i = 0; i < chunk.length;) {
        let decoded: string | null = null
        for (let bytes = 4; bytes >= 1; bytes -= 1) {
          const sliceLen = bytes * 3
          if (i + sliceLen > chunk.length) continue
          try {
            decoded = decodeURIComponent(chunk.slice(i, i + sliceLen))
            out += decoded
            i += sliceLen
            break
          } catch {
            // Try a shorter byte sequence; fall back to keeping the raw byte.
          }
        }
        if (decoded === null) {
          out += chunk.slice(i, i + 3)
          i += 3
        }
      }
      return out
    })
  }
}

function splitRecipients(raw: string): string[] {
  const tokens: string[] = []
  let current = ''
  let inQuotes = false
  let escaped = false
  let angleDepth = 0
  for (const ch of raw) {
    if (escaped) {
      current += ch
      escaped = false
      continue
    }
    if (ch === '\\' && inQuotes) {
      current += ch
      escaped = true
      continue
    }
    if (ch === '"') {
      inQuotes = !inQuotes
      current += ch
      continue
    }
    if (!inQuotes) {
      if (ch === '<') angleDepth += 1
      else if (ch === '>' && angleDepth > 0) angleDepth -= 1
      else if ((ch === ',' || ch === ';') && angleDepth === 0) {
        if (current.trim()) tokens.push(current.trim())
        current = ''
        continue
      }
    }
    current += ch
  }
  if (current.trim()) tokens.push(current.trim())
  return tokens
}

function parseRecipientToken(token: string): MailAddress | null {
  const trimmed = token.trim()
  if (!trimmed) return null
  const angleMatch = /^(.*?)<([^<>]+)>$/s.exec(trimmed)
  if (angleMatch) {
    let rawName = angleMatch[1].trim()
    if (rawName.length >= 2 && rawName.startsWith('"') && rawName.endsWith('"')) {
      rawName = rawName.slice(1, -1).replace(/\\(["\\])/g, '$1')
    }
    return sanitizeDraftRecipient({ name: rawName || null, address: angleMatch[2] })
  }
  return sanitizeDraftRecipient({ name: null, address: trimmed })
}

function parseRecipientList(raw: string): MailAddress[] {
  const result: MailAddress[] = []
  for (const token of splitRecipients(raw)) {
    const parsed = parseRecipientToken(token)
    if (parsed) result.push(parsed)
  }
  return result
}

function dedupeRecipients(list: MailAddress[]): MailAddress[] {
  const seen = new Set<string>()
  const result: MailAddress[] = []
  for (const entry of list) {
    const key = entry.address.toLowerCase()
    if (seen.has(key)) continue
    seen.add(key)
    result.push(entry)
  }
  return result
}

function truncateUtf8Bytes(text: string, maxBytes: number): string {
  const encoder = new TextEncoder()
  if (encoder.encode(text).length <= maxBytes) return text
  let bytes = 0
  let out = ''
  for (const ch of text) {
    const len = encoder.encode(ch).length
    if (bytes + len > maxBytes) break
    out += ch
    bytes += len
  }
  return out.trimEnd()
}

function escapeHtml(text: string): string {
  return text
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
    .replaceAll("'", '&#39;')
}

function plainBodyToDraftHtml(raw: string): string {
  const normalized = raw
    .replace(/\r\n?/g, '\n')
    // Keep newlines and tabs; drop other C0/C1 control characters.
    // eslint-disable-next-line no-control-regex
    .replace(/[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F-\u009F]/g, '')
  if (!normalized.trim()) return ''
  const limited = Array.from(normalized).slice(0, MAX_BODY_CHARS).join('')
  return limited
    .split('\n')
    .map((line) => (line ? `<p>${escapeHtml(line)}</p>` : '<p></p>'))
    .join('')
}

/**
 * Safely parses a `mailto:` URL into sanitized draft prefill fields.
 * Returns `null` if the URL is not a `mailto:` link or yields no usable data.
 */
export function parseMailtoUrl(raw: string): ComposePrefill | null {
  const trimmed = raw.trim()
  if (!/^mailto:/i.test(trimmed)) return null

  const withoutScheme = trimmed.slice(7)
  const hashIndex = withoutScheme.indexOf('#')
  const withoutHash = hashIndex >= 0 ? withoutScheme.slice(0, hashIndex) : withoutScheme
  const queryIndex = withoutHash.indexOf('?')
  const rawPath = queryIndex >= 0 ? withoutHash.slice(0, queryIndex) : withoutHash
  const rawQuery = queryIndex >= 0 ? withoutHash.slice(queryIndex + 1) : ''

  const toList: MailAddress[] = []
  const ccList: MailAddress[] = []
  const bccList: MailAddress[] = []
  let subject = ''
  let bodyHtml = ''

  if (rawPath) {
    toList.push(...parseRecipientList(safePercentDecode(rawPath)))
  }

  if (rawQuery) {
    for (const part of rawQuery.split('&')) {
      if (!part) continue
      const eq = part.indexOf('=')
      const key = safePercentDecode(eq >= 0 ? part.slice(0, eq) : part).trim().toLowerCase()
      const value = eq >= 0 ? safePercentDecode(part.slice(eq + 1)) : ''
      if (!key) continue
      if (key === 'to') toList.push(...parseRecipientList(value))
      else if (key === 'cc') ccList.push(...parseRecipientList(value))
      else if (key === 'bcc') bccList.push(...parseRecipientList(value))
      else if (key === 'subject' && !subject) {
        const cleaned = value.replace(CONTROL_CHARS_RE, ' ').trim()
        if (cleaned) subject = truncateUtf8Bytes(cleaned, MAX_SUBJECT_BYTES)
      } else if (key === 'body' && !bodyHtml) {
        bodyHtml = plainBodyToDraftHtml(value)
      }
    }
  }

  const dedupedTo = dedupeRecipients(toList)
  const dedupedCc = dedupeRecipients(ccList)
  const dedupedBcc = dedupeRecipients(bccList)

  let remaining = MAX_RECIPIENTS
  const to = dedupedTo.slice(0, remaining)
  remaining -= to.length
  const cc = dedupedCc.slice(0, remaining)
  remaining -= cc.length
  const bcc = dedupedBcc.slice(0, remaining)

  if (to.length === 0 && cc.length === 0 && bcc.length === 0 && !subject && !bodyHtml) {
    return null
  }

  return { to, cc, bcc, subject, bodyHtml }
}
