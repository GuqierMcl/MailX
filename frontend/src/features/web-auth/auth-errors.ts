import { WebAuthApiError } from './auth-api'

export type AuthErrorKey = ReturnType<typeof authErrorKey> | ReturnType<typeof authRedirectErrorKey> | 'webSetupUnavailable'

export function authRedirectErrorKey(code: string) {
  if (code === 'account_disabled') return 'webAccountDisabled'
  if (code === 'access_denied') return 'webAuthAccessDenied'
  return 'webAuthFailed'
}

export function authErrorKey(error: unknown, step: 'login' | 'security' | 'enrollment' = 'login') {
  if (!(error instanceof WebAuthApiError)) return 'webRequestFailed'
  switch (error.code) {
    case 'invalid_credentials': return step === 'security' ? 'webInvalidPassword' : 'webInvalidCredentials'
    case 'invalid_totp': return step === 'enrollment' ? 'webSetupInvalidTotp' : 'webInvalidCode'
    case 'totp_required': return 'webCodeRequired'
    case 'invalid_prepare_token': return 'webEnrollmentExpired'
    case 'account_disabled': return 'webAccountDisabled'
    case 'validation': return 'webValidationFailed'
    case 'rate_limited': return 'webRateLimited'
    case 'unauthenticated': return 'webSessionExpired'
    case 'csrf_invalid': return 'webSessionChanged'
    default: return 'webRequestFailed'
  }
}
