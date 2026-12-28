import { useCallback, useEffect, useRef, useState } from 'react'
import { initializeLanguage } from '@/i18n/locale'
import { applyAppearance, cachedAppearance } from '@/lib/appearance'
import { bootInstanceId } from '@/lib/instance-storage'
import {
  applySessionMetadata,
  deferSessionCheck,
  fetchAuthSession,
  getActiveCsrfToken,
  SESSION_WRITE_TIMEOUT_MS,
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
  const [bootInstance] = useState(bootInstanceId)
  const [sessionGeneration, setSessionGeneration] = useState(0)
  const [readError, setReadError] = useState<'webRequestFailed' | 'webOriginDenied' | null>(null)
  const active = useRef<AuthSessionResponse | null>(null)
  const pending = useRef<AbortController | null>(null)
  const expiryTimer = useRef<number | null>(null)
  const peerRotations = useRef(new Map<string, number>())
  const peerCheck = useRef<SessionCheck>('refresh')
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

  const accept = useCallback((next: AuthSessionResponse | null) => {
    // Invalidate reads started before a login, logout or cookie rotation.
    cancelCheck()
    // Local security actions can rotate both the cookie and the login method.
    // Only leaving this instance invalidates its workbench and recovery codes.
    const previous = active.current
    if (previous?.csrfToken !== next?.csrfToken) setSessionGeneration((value) => value + 1)
    const leftInstance = previous?.authenticated && (!next?.authenticated || previous.instanceId !== next.instanceId)
    if (leftInstance) onSessionExpired?.()
    if (leftInstance || !next?.owner?.totpEnabled) setSetupCodes(null)
    active.current = next
    applySessionMetadata(next?.authenticated ? next : null)
    if (leftInstance || (!previous && bootInstance && bootInstance !== next?.instanceId)) {
      applyAppearance(cachedAppearance())
      initializeLanguage()
    }
    setSession(next)
    setReadError(next ? null : 'webOriginDenied')
  }, [bootInstance, cancelCheck, onSessionExpired])

  const expire = useCallback(() => {
    const current = active.current
    if (!current?.authenticated) return
    accept({
      ...current, authenticated: false, csrfToken: null, expiresAt: null, bodyOrigin: undefined,
      oidcEnabled: false, oidcProviderName: null,
      owner: null, instanceId: null, loginMethod: null,
    })
    notifyOtherTabs()
  }, [accept, notifyOtherTabs])

  const refresh = useCallback(async (reason: SessionCheck = 'refresh') => {
    if (peerRotations.current.size) {
      if (reason === 'unauthenticated') peerCheck.current = reason
      return
    }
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
      // A revoked provider can be the very reason this session expired.
      // Keep the sign-in methods returned by the anonymous session read.
      if (confirmingExpiry && !next.authenticated) notifyOtherTabs()
      accept(next)
    } catch (error) {
      if (controller.signal.aborted || !isCurrent()) return
      // A session GET carries no CSRF token. Rejection here means the current
      // origin lost access, even if the cookie is still valid elsewhere.
      if (error instanceof WebAuthApiError && error.code === 'csrf_invalid') {
        accept(null)
        return
      }
      if (expiryTimer.current !== null) notifyWebSessionExpired()
      else if (error instanceof WebAuthApiError && error.code === 'unauthenticated') expire()
      if (!active.current) setReadError('webRequestFailed')
    } finally {
      if (pending.current === controller) cancelCheck()
    }
  }, [accept, cancelCheck, expire, notifyOtherTabs])

  useEffect(() => {
    const connection = openSessionChannel()
    channel.current = connection
    const onFocus = () => void refresh()
    const rotations = peerRotations.current
    if (connection) {
      const finishRotation = (id: string) => {
        window.clearTimeout(rotations.get(id))
        rotations.delete(id)
        if (rotations.size) return
        const reason = peerCheck.current
        peerCheck.current = 'refresh'
        void refresh(reason)
      }
      connection.onmessage = ({ data }: MessageEvent<WebSessionMessage>) => {
        // Each peer revokes the old session before receiving Set-Cookie. A
        // failed concurrent write must not end a different tab's wait.
        const event = typeof data === 'string' ? data : data?.event
        const id = typeof data === 'string' ? undefined : data?.rotationId
        if (event === 'rotation-started') {
          if (id && !rotations.has(id) && active.current?.authenticated) {
            if (expiryTimer.current !== null) peerCheck.current = 'unauthenticated'
            cancelCheck()
            rotations.set(id, window.setTimeout(() => finishRotation(id), SESSION_WRITE_TIMEOUT_MS))
          }
          return
        }
        // A delayed notification may refer to a batch older than the one on screen.
        if (event === 'recovery-codes-changed') {
          setSetupCodes((codes) => codes?.recoveryCodesVersion === undefined ? null : codes)
          setRecoveryCodesInvalidation((count) => count + 1)
        }
        if (id) finishRotation(id)
        else void refresh()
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
      rotations.forEach(timer => window.clearTimeout(timer))
      rotations.clear()
      peerCheck.current = 'refresh'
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
        // Bound the wait for a current cookie even if the device is offline.
        void refresh('unauthenticated')
        // A server-confirmed session can outlive a fast client clock.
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
    session, sessionGeneration, readError, refresh, updateSession, notifyOtherTabs, onLoggedOut,
    setupCodes, setSetupCodes, recoveryCodesInvalidation,
  }
}
