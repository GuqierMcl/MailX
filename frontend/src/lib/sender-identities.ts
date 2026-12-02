import { isValidAddress } from '@/features/composer/address-parse'
import type { IdentitySmtpSummary, SenderIdentity } from '@/generated/accounts'

export function aliasCredentialIssue(server: IdentitySmtpSummary) {
  if (server.trust !== 'trusted') return 'credentialUntrusted'
  return server.passwordConfigured ? null : 'credentialMissing'
}

export function isValidSenderAddress(address: string): boolean {
  return !address.includes('*') && isValidAddress(address)
}

export function isValidIdentityAddress(address: string): boolean {
  return isValidAddress(address)
}

export function resolveSenderIdentity(
  identities: readonly SenderIdentity[], accountId: string, address: string | null | undefined,
): SenderIdentity | undefined {
  const own = identities.filter((identity) => identity.accountId === accountId)
  const primary = own.find((identity) => identity.isPrimary)
  if (address == null) return primary
  const key = address.trim().toLowerCase()
  if (primary?.address.toLowerCase() === key) return primary
  const exact = own.find((identity) => !identity.isWildcard && identity.address.toLowerCase() === key)
  if (exact || !isValidSenderAddress(address.trim())) return exact
  const wildcard = '*' + key.slice(key.indexOf('@'))
  return own.find((identity) => identity.isWildcard && identity.address.toLowerCase() === wildcard)
}

export function withoutSenderTag(address: string): string {
  return address.replace(/^([^+@]+)\+[^@]*@/, '$1@')
}

/** Across recipients, concrete matches (including +tags) precede wildcard matches. */
export function pickRecipientIdentity(identities: SenderIdentity[], accountId: string, candidates: string[]) {
  let wildcard: { identity: SenderIdentity; address: string } | undefined
  for (const candidate of candidates) {
    let address = candidate.trim()
    let identity = resolveSenderIdentity(identities, accountId, address)
    if (identity && !identity.isWildcard) return { identity, address }
    if (!isValidAddress(address)) continue
    const allowWildcard = !address.includes('*')
    address = withoutSenderTag(address)
    identity = resolveSenderIdentity(identities, accountId, address)
    if (!identity) continue
    if (!identity.isWildcard) return { identity, address }
    if (allowWildcard) wildcard ??= { identity, address }
  }
  return wildcard
}
