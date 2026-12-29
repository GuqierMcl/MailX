import { useLayoutEffect, useRef, useState } from 'react'
import { WebAuthApiError } from './auth-api'
import { authErrorKey, type AuthErrorKey } from './auth-errors'

// These operations change the session list, never the current browser's credentials.
const LIST_WRITE_TIMEOUT_MS = 10_000

export function useSessionWrite(refresh: () => void, invalidated = false) {
  const pending = useRef<AbortController | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<AuthErrorKey | null>(null)
  useLayoutEffect(() => () => {
    pending.current?.abort()
    pending.current = null
  }, [invalidated])

  async function run<T>(write: (signal: AbortSignal) => Promise<T>, done: (result: T) => void,
    failed?: (reason: AuthErrorKey) => void) {
    if (invalidated || pending.current) return
    const controller = new AbortController()
    pending.current = controller
    setBusy(true)
    setError(null)
    const timer = window.setTimeout(() => controller.abort(), LIST_WRITE_TIMEOUT_MS)
    // A response may be lost after the server commits. Never replay a write or
    // wait indefinitely for a transport that ignores cancellation.
    const aborted = new Promise<never>((_, reject) => {
      controller.signal.addEventListener('abort', () => reject(new WebAuthApiError('transport', 'Aborted')), { once: true })
    })
    try {
      const result = await Promise.race([write(controller.signal), aborted])
      if (pending.current !== controller) return
      done(result)
      refresh()
    } catch (err) {
      if (pending.current !== controller) return
      const reason = err instanceof WebAuthApiError && err.code === 'transport'
        ? 'webSessionWriteUnknown' : authErrorKey(err, 'security')
      setError(reason)
      failed?.(reason)
      if (reason === 'webSessionWriteUnknown' || reason === 'webSessionUnavailable') refresh()
    } finally {
      window.clearTimeout(timer)
      if (pending.current === controller) {
        pending.current = null
        setBusy(false)
      }
    }
  }
  return { run, busy, error } as const
}
