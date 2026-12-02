import type { IdentitySmtpSummary } from '@/generated/accounts'
import { connection, savedEndpointDraft, secret, type ConnectionDraft, type SecretDraft } from './account-draft'

export interface AliasSmtpDraft {
  custom: boolean
  changed: boolean
  endpoint: ConnectionDraft
  password: SecretDraft
}

export function aliasSmtpDraft(saved?: IdentitySmtpSummary | null): AliasSmtpDraft {
  return {
    custom: !!saved, changed: false,
    endpoint: saved ? savedEndpointDraft(saved) : { host: '', port: '465', tls: 'implicit', username: '' },
    password: { replace: !saved?.passwordConfigured, value: '' },
  }
}

export function smtpChange(draft: AliasSmtpDraft, address: string, saved?: IdentitySmtpSummary | null) {
  if (!draft.changed) return null
  if (!draft.custom) return saved ? 'remove' : null
  return { smtp: connection(draft.endpoint, 'smtp', address), password: secret(draft.password, 'smtpPassword') }
}
