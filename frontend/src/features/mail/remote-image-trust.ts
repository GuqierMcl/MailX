import type { SecuritySettings } from '@/generated/accounts'

const MAX_ADDRESS_CHARS = 320
const MAX_DOMAIN_CHARS = 253
const DOMAIN_LABEL_RE = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/
const IPV4_RE = /^\d{1,3}(?:\.\d{1,3}){3}$/

export type SenderTrustTargets = {
  /** Canonical lowercased exact sender address, e.g. `news@example.com`. */
  address: string
  /** Canonical lowercased sender domain without leading `@`, e.g. `example.com`. */
  domain: string
}

export type TrustedImageInput =
  | { kind: 'sender'; value: string }
  | { kind: 'domain'; value: string }

function hasControlOrSpace(value: string): boolean {
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i)
    if (code <= 0x20 || code === 0x7f) return true
  }
  return false
}

/**
 * Validates and normalizes a sender domain (optional leading `@` is stripped).
 * Rejects IP literals, URLs, ports, bare TLDs without a dot, and malformed labels.
 */
export function normalizeTrustedImageDomain(raw: string | null | undefined): string | null {
  if (typeof raw !== 'string') return null
  const trimmed = raw.trim()
  const candidate = trimmed.startsWith('@') ? trimmed.slice(1) : trimmed
  if (
    !candidate
    || candidate.length > MAX_DOMAIN_CHARS
    || candidate.startsWith('.')
    || candidate.endsWith('.')
    || candidate.includes('..')
    || hasControlOrSpace(candidate)
    || /[@/\\:[\]?#]/.test(candidate)
  ) {
    return null
  }
  let hostname: string
  try {
    const parsed = new URL(`https://${candidate}`)
    hostname = parsed.hostname.toLowerCase()
  } catch {
    return null
  }
  if (
    !hostname
    || hostname.length > MAX_DOMAIN_CHARS
    || !hostname.includes('.')
    || hostname.startsWith('.')
    || hostname.endsWith('.')
    || hostname.startsWith('[')
    || IPV4_RE.test(hostname)
  ) {
    return null
  }
  const labels = hostname.split('.')
  if (!labels.every((label) => DOMAIN_LABEL_RE.test(label))) return null
  return hostname
}

/**
 * Extracts normalized `{ address, domain }` trust targets from an email's sender address.
 * Never throws; malformed or empty addresses degrade to `null`.
 */
export function parseSenderTrustTargets(senderAddress: string | null | undefined): SenderTrustTargets | null {
  if (typeof senderAddress !== 'string') return null
  const address = senderAddress.trim().toLowerCase()
  if (!address || address.length > MAX_ADDRESS_CHARS || hasControlOrSpace(address)) return null
  const at = address.indexOf('@')
  if (at <= 0 || at !== address.lastIndexOf('@')) return null
  const local = address.slice(0, at)
  const rawDomain = address.slice(at + 1)
  if (!local || !rawDomain) return null
  const domain = normalizeTrustedImageDomain(rawDomain)
  if (!domain) return null
  return { address: `${local}@${domain}`, domain }
}

/**
 * Returns `true` when `senderAddress` matches either an exact entry in
 * `trustedImageSenders` or an exact domain in `trustedImageDomains`.
 */
export function isSenderTrustedForImages(
  senderAddress: string | null | undefined,
  security: Pick<SecuritySettings, 'trustedImageSenders' | 'trustedImageDomains'> | null | undefined,
): boolean {
  if (!security) return false
  const targets = parseSenderTrustTargets(senderAddress)
  if (!targets) return false
  const senders = security.trustedImageSenders ?? []
  if (senders.some((entry) => {
    if (typeof entry !== 'string') return false
    const normalized = parseSenderTrustTargets(entry)?.address
    return normalized ? normalized === targets.address : entry.trim().toLowerCase() === targets.address
  })) {
    return true
  }
  const domains = security.trustedImageDomains ?? []
  return domains.some((entry) => normalizeTrustedImageDomain(entry) === targets.domain)
}

/**
 * Parses manual input from Settings -> Privacy & Security.
 * Accepts either an exact email address (`alice@example.com`) or a domain (`@example.com` / `example.com`).
 */
export function parseTrustedImageInput(raw: string): TrustedImageInput | null {
  const trimmed = raw.trim()
  if (!trimmed) return null
  if (trimmed.startsWith('@') || !trimmed.includes('@')) {
    const domain = normalizeTrustedImageDomain(trimmed)
    return domain ? { kind: 'domain', value: domain } : null
  }
  const targets = parseSenderTrustTargets(trimmed)
  return targets ? { kind: 'sender', value: targets.address } : null
}

const MAX_SESSION_IMAGE_GRANTS = 200
const sessionImageGrants = new WeakMap<object, Set<string>>()

/** Records that the user explicitly clicked "Load images" on `emailId` in this session. */
export function rememberSessionImageGrant(client: object, emailId: string): void {
  let set = sessionImageGrants.get(client)
  if (!set) {
    set = new Set()
    sessionImageGrants.set(client, set)
  }
  set.delete(emailId)
  set.add(emailId)
  while (set.size > MAX_SESSION_IMAGE_GRANTS) {
    const oldest = set.values().next().value
    if (oldest === undefined) break
    set.delete(oldest)
  }
}

export function hasSessionImageGrant(client: object, emailId: string): boolean {
  return sessionImageGrants.get(client)?.has(emailId) ?? false
}
