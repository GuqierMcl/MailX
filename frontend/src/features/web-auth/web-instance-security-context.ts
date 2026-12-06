import { createContext } from 'react'
import type { WebInstanceSecurity } from './auth-api'

export const WebInstanceSecurityContext = createContext<WebInstanceSecurity | null>(null)
