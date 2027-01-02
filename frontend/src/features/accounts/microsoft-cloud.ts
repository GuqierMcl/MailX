import type { Account, MicrosoftCloud } from '@/generated/accounts'

export const GLOBAL_GRAPH_HOST = 'graph.microsoft.com'
export const CHINA_21VIANET_GRAPH_HOST = 'microsoftgraph.chinacloudapi.cn'
export const CHINA_21VIANET_LOGIN_HOST = 'login.partner.microsoftonline.cn'
export const CHINA_21VIANET_IMAP_HOST = 'partner.outlook.cn'

type AccountCloudShape = Pick<Account, 'providerId' | 'authentication'>

export function microsoftCloudOfAccount(account: AccountCloudShape | null | undefined): MicrosoftCloud {
  if (!account || account.authentication.kind !== 'oauth2') return 'global'
  const config = account.authentication.configuration
  if (!config) return 'global'
  const { clientRegistrationId = '', issuer = '' } = config
  if (
    clientRegistrationId.startsWith('ms-cn-byo-v1:')
    || clientRegistrationId.startsWith('ms-token-cn-v1:')
    || issuer.toLowerCase().startsWith(`https://${CHINA_21VIANET_LOGIN_HOST}/`)
  ) {
    return 'china21Vianet'
  }
  return 'global'
}

export function isMicrosoftChina21VianetAccount(account: AccountCloudShape | null | undefined): boolean {
  return microsoftCloudOfAccount(account) === 'china21Vianet'
}

export function graphHostOfAccount(account: AccountCloudShape | null | undefined): string {
  return isMicrosoftChina21VianetAccount(account) ? CHINA_21VIANET_GRAPH_HOST : GLOBAL_GRAPH_HOST
}

export function isMicrosoftChinaByoRegistration(clientRegistrationId: string): boolean {
  return clientRegistrationId.startsWith('ms-cn-byo-v1:')
}

export function isConfidentialOAuthRegistration(clientRegistrationId: string): boolean {
  return clientRegistrationId.includes(':sec:')
}

/**
 * Extracts a saved non-generic tenant (GUID or domain) from `ms-cn-byo-v1:*`
 * or `ms-token-v1:*` / `ms-token-cn-v1:*` registration IDs.
 */
export function savedMicrosoftCustomTenant(clientRegistrationId: string): string {
  const parts = clientRegistrationId.split(':')
  let authority: string | undefined
  if (parts[0] === 'ms-cn-byo-v1' && parts.length === 4) {
    authority = parts[2]
  } else if ((parts[0] === 'ms-token-v1' || parts[0] === 'ms-token-cn-v1') && parts.length === 6) {
    authority = parts[4]
  }
  if (!authority || authority === 'common' || authority === 'consumers' || authority === 'organizations') {
    return ''
  }
  return authority
}

/**
 * Validates an optional 21Vianet tenant authority typed on the client:
 * blank defaults to `organizations`; `common`, `consumers`, and consumer MSA
 * tenant GUID are rejected.
 */
export function isValidChina21VianetTenantInput(raw: string): boolean {
  const trimmed = raw.trim().toLowerCase()
  if (!trimmed) return true
  if (trimmed.length > 128) return false
  if (trimmed === 'common' || trimmed === 'consumers' || trimmed === '9188040d-6c67-4c5b-b112-36a304b66dad') {
    return false
  }
  if (trimmed === 'organizations') return true
  if (/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(trimmed)) {
    return true
  }
  if (
    trimmed === 'localhost'
    || !trimmed.includes('.')
    || trimmed.startsWith('.')
    || trimmed.endsWith('.')
  ) {
    return false
  }
  const labels = trimmed.split('.')
  if (labels.length < 2 || labels.every((label) => /^\d+$/.test(label))) {
    return false
  }
  return labels.every(
    (label) =>
      label.length >= 1
      && label.length <= 63
      && !label.startsWith('-')
      && !label.endsWith('-')
      && /^[a-z0-9-]+$/.test(label),
  )
}
