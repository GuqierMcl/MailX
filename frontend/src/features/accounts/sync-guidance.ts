import { t } from '@/i18n'
import type { Account, DefaultNetworkRoute, SyncFailure } from '@/generated/accounts'

export type SyncFailureHint = {
  key:
    | 'accounts:syncGuidanceGmailProxy'
    | 'accounts:syncGuidanceGmailDirect'
    | 'accounts:syncGuidanceGmailDefault'
    | 'accounts:syncGuidanceProxy'
  proxy?: string
}

const CONNECTION_FAILURE_CODES = new Set<SyncFailure['code']>(['tls', 'timeout', 'network'])
const ROUTE_FAILURE_CODES = new Set<SyncFailure['code']>(['tls', 'timeout', 'network', 'proxy'])

export function isRouteFailure(code: SyncFailure['code']): boolean {
  return ROUTE_FAILURE_CODES.has(code)
}

type EffectiveRoute = { kind: 'direct' } | { kind: 'proxy'; label: string } | { kind: 'system' }

function proxyLabel(route: { proxyKind: 'socks5' | 'httpConnect'; host: string; port: number }): string {
  const kind = route.proxyKind === 'socks5' ? 'SOCKS5' : 'HTTP'
  const host = route.host.includes(':') && !route.host.startsWith('[') ? `[${route.host}]` : route.host
  return `${kind} ${host}:${route.port}`
}

function isGmailAccount(account: Account): boolean {
  if (account.providerId === 'gmail') return true
  if (!('imap' in account)) return false
  const host = account.imap.host.trim().toLowerCase()
  return host === 'imap.gmail.com' || host === 'imap.googlemail.com'
}

function effectiveRoute(account: Account, defaultNetworkRoute?: DefaultNetworkRoute): EffectiveRoute {
  if (account.route.kind === 'direct') return { kind: 'direct' }
  if (account.route.kind === 'custom') return { kind: 'proxy', label: proxyLabel(account.route) }
  if (defaultNetworkRoute?.kind === 'direct') return { kind: 'direct' }
  if (defaultNetworkRoute?.kind === 'custom') return { kind: 'proxy', label: proxyLabel(defaultNetworkRoute) }
  return { kind: 'system' }
}

/**
 * A route- and provider-aware explanation for a retryable connection failure.
 * The generic TLS copy cannot tell a Gmail user in mainland China that the
 * proxy node may allow HTTPS 443 yet drop IMAP/SMTP ports.
 */
export function syncFailureHint(
  failure: SyncFailure,
  account: Account,
  defaultNetworkRoute?: DefaultNetworkRoute,
): SyncFailureHint | null {
  if (!CONNECTION_FAILURE_CODES.has(failure.code)) return null
  const route = effectiveRoute(account, defaultNetworkRoute)
  if (isGmailAccount(account)) {
    if (route.kind === 'proxy') return { key: 'accounts:syncGuidanceGmailProxy', proxy: route.label }
    if (route.kind === 'direct') return { key: 'accounts:syncGuidanceGmailDirect' }
    return { key: 'accounts:syncGuidanceGmailDefault' }
  }
  if (route.kind === 'proxy') return { key: 'accounts:syncGuidanceProxy', proxy: route.label }
  return null
}

export function syncFailureHintText(hint: SyncFailureHint): string {
  return hint.proxy ? t(hint.key, { proxy: hint.proxy }) : t(hint.key)
}
