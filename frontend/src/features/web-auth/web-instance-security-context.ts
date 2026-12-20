import { createContext } from 'react'
import type { WebAuthUser, WebInstanceSecurity } from './auth-api'

export const WebInstanceSecurityContext = createContext<WebInstanceSecurity | null>(null)

export interface WebUserSession {
  user: WebAuthUser
  oidcProviderName?: string | null
  onLoggedOut: () => void
}

export const WebUserSessionContext = createContext<WebUserSession | null>(null)
