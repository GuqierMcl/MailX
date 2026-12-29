import { createContext, type RefObject } from 'react'
import type { AuthSessionResponse, WebLoginMethod, WebOwner } from './auth-api'

type WebInstanceContextValue = Pick<AuthSessionResponse, 'branding' | 'csrfToken' | 'confirmationOnly'>

export const WebInstanceSecurityContext = createContext<WebInstanceContextValue | null>(null)

type SessionUpdate = 'refresh' | 'recovery-codes-changed'
export type WebSessionMessage = SessionUpdate | { rotationId: string; event: 'rotation-started' | SessionUpdate }

export interface WebSession {
  owner: WebOwner
  instanceId: string
  sessionGeneration: number
  loginMethod: WebLoginMethod
  expiresAt?: number | null
  updateSession: (session: AuthSessionResponse, message?: WebSessionMessage) => void
  notifyOtherTabs: (message?: WebSessionMessage) => void
  recoveryCodesInvalidation?: number
  oidcProviderName?: string | null
  onLoggedOut: () => void
}

export const WebSessionContext = createContext<WebSession | null>(null)

export interface HistoryAlertTarget {
  element: HTMLElement
  review: (id: string) => void
}

export const HistoryAlertContext = createContext<{
  accountReview: RefObject<HistoryAlertTarget['review'] | null>
  target: HistoryAlertTarget | null
  setTarget: (target: HistoryAlertTarget | null) => void
  settings: HistoryAlertTarget | null
  setSettings: (target: HistoryAlertTarget | null) => void
} | null>(null)
