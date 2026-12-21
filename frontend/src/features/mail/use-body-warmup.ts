import { useCallback, useEffect, useMemo, useRef } from 'react'
import type { EmailSummary } from '@/generated/accounts'

/** How long the pointer rests on a row before opening it is prepared for. */
export const BODY_WARMUP_HOVER_MS = 150

/** Whether opening this row would first have to download its body. */
export function needsBodyDownload(email: EmailSummary) {
  return email.bodyState === 'missing' && !email.localOnly
}

/**
 * Prepares for opening the row the pointer rests on: `prefetch` reads the
 * message into the reader's cache, and for a row whose body is not downloaded
 * yet `warm` hints the core to open a mail connection, so opening it skips
 * most of the connection setup. Passing over rows on the way somewhere else
 * sends nothing. The core ignores the hint when a connection is already open.
 */
export function useBodyWarmup(
  warm: ((emailId: string) => void) | undefined,
  prefetch?: (email: EmailSummary) => void,
) {
  const latest = useRef({ warm, prefetch })
  useEffect(() => { latest.current = { warm, prefetch } }, [warm, prefetch])
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  useEffect(() => () => clearTimeout(timer.current), [])

  const hover = useCallback((email: EmailSummary | undefined) => {
    clearTimeout(timer.current)
    if (!email) return
    const warmable = needsBodyDownload(email)
    if (!warmable && !latest.current.prefetch) return
    timer.current = setTimeout(() => {
      latest.current.prefetch?.(email)
      if (warmable) latest.current.warm?.(email.id)
    }, BODY_WARMUP_HOVER_MS)
  }, [])
  const leave = useCallback(() => { clearTimeout(timer.current) }, [])
  return useMemo(() => ({ hover, leave }), [hover, leave])
}
