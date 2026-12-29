import { trimLocalPassword, WebAuthApiError } from './auth-api'

export type AuthErrorKey = ReturnType<typeof authErrorKey> | ReturnType<typeof authRedirectErrorKey>
  | 'webSetupUnavailable' | 'webPasswordLength' | 'webPasswordMismatch' | 'webSessionWriteUnknown'

export function localPasswordError(password: string, confirmation = password) {
  const trimmed = trimLocalPassword(password)
  const bytes = new TextEncoder().encode(trimmed).length
  if (bytes < 8 || bytes > 256) return 'webPasswordLength'
  if (trimmed !== trimLocalPassword(confirmation)) return 'webPasswordMismatch'
  return null
}

export function authRedirectErrorKey(code: string) {
  if (code === 'access_denied') return 'webAuthAccessDenied'
  if (code === 'oidc_unavailable') return 'webOidc.unavailable'
  return 'webAuthFailed'
}

export function authErrorKey(error: unknown, step: 'login' | 'security' | 'enrollment' = 'login') {
  if (!(error instanceof WebAuthApiError)) return 'webRequestFailed'
  switch (error.code) {
    case 'invalid_credentials': return step === 'security' ? 'webInvalidPassword' : 'webInvalidCredentials'
    case 'invalid_totp': return step === 'enrollment' ? 'webSetupInvalidTotp' : 'webInvalidCode'
    case 'totp_required': return 'webCodeRequired'
    case 'invalid_prepare_token': return 'webEnrollmentExpired'
    case 'validation': return 'webValidationFailed'
    case 'rate_limited': return 'webRateLimited'
    case 'unauthenticated': return 'webSessionExpired'
    case 'session_unavailable': return 'webSessionUnavailable'
    case 'csrf_invalid': return 'webSessionChanged'
    default: return 'webRequestFailed'
  }
}
