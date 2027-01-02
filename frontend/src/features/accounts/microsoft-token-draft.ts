import type { OAuthTokenProtocolPreference } from '@/generated/accounts'
import { initialDraft, type AccountDraft } from './account-draft'
import type { MailProvider } from './providers'

export type MicrosoftTokenDraft = {
  emailAddress: string
  clientId: string
  refreshToken: string
  clientSecret: string
  protocol: OAuthTokenProtocolPreference
  tenant: string
  routeDraft: AccountDraft
}

export function initialMicrosoftTokenDraft(provider: MailProvider): MicrosoftTokenDraft {
  return {
    emailAddress: '',
    clientId: '',
    refreshToken: '',
    clientSecret: '',
    protocol: 'auto',
    tenant: '',
    routeDraft: initialDraft(null, provider),
  }
}

export function clearMicrosoftTokenSecrets(draft: MicrosoftTokenDraft): MicrosoftTokenDraft {
  return {
    ...draft,
    refreshToken: '',
    clientSecret: '',
    routeDraft: {
      ...draft.routeDraft,
      proxyPassword: { replace: false, value: '' },
    },
  }
}
