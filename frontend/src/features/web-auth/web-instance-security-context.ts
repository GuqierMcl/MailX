import { createContext } from 'react'
import type { AuthSessionResponse, WebAuthUser, WebInstanceSecurity } from './auth-api'

type WebInstanceContextValue = WebInstanceSecurity & Partial<Pick<AuthSessionResponse, 'csrfToken' | 'localEnabled'>>

export const WebInstanceSecurityContext = createContext<WebInstanceContextValue | null>(null)

export type WebSessionMessage = 'refresh' | 'recovery-codes-changed'

export interface WebUserSession {
  user: WebAuthUser
  expiresAt?: number | null
  updateSession?: (session: AuthSessionResponse, message?: WebSessionMessage) => void
  notifyOtherTabs?: (message?: WebSessionMessage) => void
  recoveryCodesInvalidation?: number
  oidcProviderName?: string | null
  onLoggedOut: () => void
}

export const WebUserSessionContext = createContext<WebUserSession | null>(null)
