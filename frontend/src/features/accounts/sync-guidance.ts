import { t } from '@/i18n'
import type { Account, DefaultNetworkRoute, SyncFailure } from '@/generated/accounts'
import { isGraphAccount } from './account-status'
import { graphHostOfAccount } from './microsoft-cloud'

export type SyncFailureHint = {
  key:
    | 'accounts:syncGuidanceOAuthMailPortProxy'
    | 'accounts:syncGuidanceMailPortProxy'
    | 'accounts:syncGuidanceHttpsProxy'
    | 'accounts:syncGuidanceDirect'
    | 'accounts:syncGuidanceOAuthMailPortSystem'
    | 'accounts:syncGuidanceSystem'
    | 'accounts:syncGuidanceCertificate'
    | 'accounts:syncGuidanceCertificateTemporal'
    | 'accounts:syncGuidanceCertificateSerious'
  target: string
  proxy?: string
}

const ROUTE_FAILURE_CODES = new Set<SyncFailure['code']>(['tls', 'timeout', 'network', 'proxy'])

export function isRouteFailure(code: SyncFailure['code']): boolean {
  return ROUTE_FAILURE_CODES.has(code)
}

export function isVerifiableFailure(code: SyncFailure['code']): boolean {
  return isRouteFailure(code) || code === 'certificate'
}

type EffectiveRoute = { kind: 'direct' } | { kind: 'proxy'; label: string } | { kind: 'system' }
type PrimaryEndpoint = { kind: 'mailPort' | 'https'; target: string }

function formatHostPort(host: string, port: number): string {
  const trimmed = host.trim()
  const formattedHost = trimmed.includes(':') && !trimmed.startsWith('[') ? `[${trimmed}]` : trimmed
  return `${formattedHost}:${port}`
}

function proxyLabel(route: { proxyKind: 'socks5' | 'httpConnect'; host: string; port: number }): string {
  const kind = route.proxyKind === 'socks5' ? 'SOCKS5' : 'HTTP'
  return `${kind} ${formatHostPort(route.host, route.port)}`
}

function accountPrimaryEndpoint(account: Account): PrimaryEndpoint | null {
  if (account.authentication.kind === 'local') return null
  if (isGraphAccount(account)) {
    return { kind: 'https', target: graphHostOfAccount(account) }
  }
  if ('ews' in account) {
    const raw = account.ews.url.trim()
    if (!raw) return null
    try {
      const parsed = new URL(raw)
      return { kind: 'https', target: parsed.host || raw }
    } catch {
      return { kind: 'https', target: raw }
    }
  }
  if ('pop3' in account) {
    const host = account.pop3.host.trim()
    return host ? { kind: 'mailPort', target: formatHostPort(host, account.pop3.port) } : null
  }
  if ('imap' in account) {
    const host = account.imap.host.trim()
    return host ? { kind: 'mailPort', target: formatHostPort(host, account.imap.port) } : null
  }
  return null
}

function effectiveRoute(account: Account, defaultNetworkRoute?: DefaultNetworkRoute): EffectiveRoute {
  if (account.route.kind === 'direct') return { kind: 'direct' }
  if (account.route.kind === 'custom') return { kind: 'proxy', label: proxyLabel(account.route) }
  if (defaultNetworkRoute?.kind === 'direct') return { kind: 'direct' }
  if (defaultNetworkRoute?.kind === 'custom') return { kind: 'proxy', label: proxyLabel(defaultNetworkRoute) }
  return { kind: 'system' }
}

/**
 * Provider-neutral diagnostic guidance derived from the account's actual
 * protocol endpoint, effective network route, and failure category.
 *
 * Authentication and provider-policy failures are handled by their own
 * dedicated sign-in / credential / provider-help UI so network, certificate,
 * and credential guidance never mix together.
 */
export function syncFailureHint(
  failure: SyncFailure,
  account: Account,
  defaultNetworkRoute?: DefaultNetworkRoute,
): SyncFailureHint | null {
  const endpoint = accountPrimaryEndpoint(account)
  if (!endpoint) return null
  if (failure.code === 'certificate') {
    if (failure.certificateProblem === 'expired' || failure.certificateProblem === 'notYetValid') {
      return { key: 'accounts:syncGuidanceCertificateTemporal', target: endpoint.target }
    }
    if (
      failure.certificateProblem === 'revoked'
      || failure.certificateProblem === 'badSignature'
      || failure.certificateProblem === 'wrongPurpose'
    ) {
      return { key: 'accounts:syncGuidanceCertificateSerious', target: endpoint.target }
    }
    return { key: 'accounts:syncGuidanceCertificate', target: endpoint.target }
  }
  if (!isRouteFailure(failure.code)) return null
  const route = effectiveRoute(account, defaultNetworkRoute)
  const oauthMailPort = account.authentication.kind === 'oauth2' && endpoint.kind === 'mailPort'
  if (route.kind === 'proxy') {
    if (endpoint.kind === 'https') {
      return { key: 'accounts:syncGuidanceHttpsProxy', proxy: route.label, target: endpoint.target }
    }
    return {
      key: oauthMailPort ? 'accounts:syncGuidanceOAuthMailPortProxy' : 'accounts:syncGuidanceMailPortProxy',
      proxy: route.label,
      target: endpoint.target,
    }
  }
  if (route.kind === 'direct') {
    return { key: 'accounts:syncGuidanceDirect', target: endpoint.target }
  }
  return {
    key: oauthMailPort ? 'accounts:syncGuidanceOAuthMailPortSystem' : 'accounts:syncGuidanceSystem',
    target: endpoint.target,
  }
}

export function syncFailureHintText(hint: SyncFailureHint): string {
  return hint.proxy
    ? t(hint.key, { proxy: hint.proxy, target: hint.target })
    : t(hint.key, { target: hint.target })
}
