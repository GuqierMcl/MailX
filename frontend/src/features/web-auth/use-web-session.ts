import { useCallback, useEffect, useRef, useState } from 'react'
import {
  applySessionMetadata,
  deferSessionCheck,
  fetchAuthSession,
  getActiveCsrfToken,
  notifyWebSessionExpired,
  subscribeWebSessionExpired,
  subscribeWebSessionRefresh,
  WebAuthApiError,
  type AuthSessionResponse,
  type RecoveryCodesResult,
  type SessionCheck,
} from './auth-api'
import type { WebSessionMessage } from './web-instance-security-context'

const EXPIRY_CHECK_TIMEOUT_MS = 5_000

function openSessionChannel() {
  try {
    return new BroadcastChannel('mailx-web-session')
  } catch {
    // Privacy settings or older browsers can limit cross-tab messaging.
    return null
  }
}

export function useWebSession(onSessionExpired?: () => void) {
  const [session, setSession] = useState<AuthSessionResponse | null>(null)
  const [readFailed, setReadFailed] = useState(false)
  const active = useRef<AuthSessionResponse | null>(null)
  const pending = useRef<AbortController | null>(null)
  const expiryTimer = useRef<number | null>(null)
  const channel = useRef<BroadcastChannel | null>(null)
  const [setupCodes, setSetupCodes] = useState<RecoveryCodesResult | null>(null)
  const [recoveryCodesInvalidation, setRecoveryCodesInvalidation] = useState(0)

  const notifyOtherTabs = useCallback((message: WebSessionMessage = 'refresh') => {
    try {
      channel.current?.postMessage(message)
    } catch {
      // A closed channel can fall back to focus and visibility checks.
    }
  }, [])

  const cancelCheck = useCallback(() => {
    pending.current?.abort()
    pending.current = null
    if (expiryTimer.current !== null) window.clearTimeout(expiryTimer.current)
    expiryTimer.current = null
  }, [])

  const accept = useCallback((next: AuthSessionResponse) => {
    // Invalidate reads started before a login, logout or cookie rotation.
    cancelCheck()
    const previous = active.current?.user
    const sameUser = previous?.id === next.user?.id && previous?.provider === next.user?.provider
    if (previous && (!next.authenticated || !sameUser)) {
      onSessionExpired?.()
    }
    if ((previous && !sameUser) || !next.user?.totpEnabled) setSetupCodes(null)
    active.current = next
    applySessionMetadata(next.authenticated ? next : null)
    setSession(next)
    setReadFailed(false)
  }, [cancelCheck, onSessionExpired])

  const expire = useCallback(() => {
    const current = active.current
    if (!current?.authenticated) return
    accept({ ...current, authenticated: false, csrfToken: null, user: null, expiresAt: null })
    notifyOtherTabs()
  }, [accept, notifyOtherTabs])

  const refresh = useCallback(async (reason: SessionCheck = 'refresh') => {
    if (deferSessionCheck(reason)) return
    const token = getActiveCsrfToken()
    const isCurrent = () => token === getActiveCsrfToken()
      && !deferSessionCheck(expiryTimer.current === null ? 'refresh' : 'unauthenticated')
    if (reason === 'unauthenticated') {
      // Share the in-flight read and bound how long a rejected session can stay open.
      expiryTimer.current ??= window.setTimeout(() => {
        if (isCurrent()) notifyWebSessionExpired()
        else cancelCheck()
      }, EXPIRY_CHECK_TIMEOUT_MS)
      if (pending.current) return
    }
    const startedBeforeRejection = expiryTimer.current === null
    pending.current?.abort()
    const controller = new AbortController()
    pending.current = controller
    try {
      let next = await fetchAuthSession(controller.signal)
      if (controller.signal.aborted || !isCurrent()) return
      // A read started before the 401 can still describe the old cookie.
      // A rotated token already proves the request belonged to an older session.
      const confirmingExpiry = expiryTimer.current !== null
      if (startedBeforeRejection && confirmingExpiry && (!next.authenticated || next.csrfToken === token)) {
        next = await fetchAuthSession(controller.signal)
        if (controller.signal.aborted || !isCurrent()) return
      }
      if (confirmingExpiry && !next.authenticated) notifyWebSessionExpired()
      else accept(next)
    } catch (error) {
      if (controller.signal.aborted || !isCurrent()) return
      if (expiryTimer.current !== null) notifyWebSessionExpired()
      else if (error instanceof WebAuthApiError && error.code === 'unauthenticated') expire()
      if (!active.current) setReadFailed(true)
    } finally {
      if (pending.current === controller) cancelCheck()
    }
  }, [accept, cancelCheck, expire])

  useEffect(() => {
    const connection = openSessionChannel()
    channel.current = connection
    const onFocus = () => void refresh()
    if (connection) {
      connection.onmessage = (event) => {
        // A delayed notification may refer to a batch older than the one on screen.
        if (event.data === 'recovery-codes-changed') {
          setSetupCodes((codes) => codes?.recoveryCodesVersion === undefined ? null : codes)
          setRecoveryCodesInvalidation((count) => count + 1)
        }
        void refresh()
      }
    }
    const whenVisible = () => {
      if (document.visibilityState === 'visible') void refresh()
    }
    const stopExpired = subscribeWebSessionExpired(expire)
    const stopRefresh = subscribeWebSessionRefresh(refresh)
    window.addEventListener('focus', onFocus)
    document.addEventListener('visibilitychange', whenVisible)
    void refresh()
    return () => {
      cancelCheck()
      stopExpired()
      stopRefresh()
      window.removeEventListener('focus', onFocus)
      document.removeEventListener('visibilitychange', whenVisible)
      connection?.close()
      channel.current = null
    }
  }, [cancelCheck, expire, refresh])

  const expiresAt = session?.expiresAt
  useEffect(() => {
    if (expiresAt == null) return
    // A remembered session can outlast the browser's maximum timer delay.
    const deadline = expiresAt * 1000
    let timer: number
    function checkDeadline() {
      const remaining = deadline - Date.now()
      if (remaining <= 0) {
        void refresh()
        // Retry if the server was unreachable or this device's clock runs ahead.
        timer = window.setTimeout(checkDeadline, 60_000)
      } else {
        timer = window.setTimeout(checkDeadline, Math.min(remaining, 2_147_483_647))
      }
    }
    checkDeadline()
    return () => window.clearTimeout(timer)
  }, [expiresAt, refresh])

  function updateSession(next: AuthSessionResponse, message?: WebSessionMessage) {
    accept(next)
    notifyOtherTabs(message)
  }

  function onLoggedOut() {
    expire()
    void refresh()
  }

  return {
    session, readFailed, refresh, updateSession, notifyOtherTabs, onLoggedOut,
    setupCodes, setSetupCodes, recoveryCodesInvalidation,
  }
}
