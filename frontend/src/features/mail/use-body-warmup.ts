import { useCallback, useEffect, useMemo, useRef } from 'react'
import type { EmailSummary } from '@/generated/accounts'

/** How long the pointer rests on a row before its mail connection is warmed up. */
export const BODY_WARMUP_HOVER_MS = 150

/** Whether opening this row would first have to download its body. */
export function needsBodyDownload(email: EmailSummary) {
  return email.bodyState === 'missing' && !email.localOnly
}

/**
 * Hints the core to open a mail connection when the pointer rests on a row
 * whose body has not been downloaded yet, so opening it skips most of the
 * connection setup. Passing over rows on the way somewhere else sends nothing.
 * The core ignores the hint when a connection is already open.
 */
export function useBodyWarmup(warm: ((emailId: string) => void) | undefined) {
  const latest = useRef(warm)
  useEffect(() => { latest.current = warm }, [warm])
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  useEffect(() => () => clearTimeout(timer.current), [])

  const hover = useCallback((email: EmailSummary | undefined) => {
    clearTimeout(timer.current)
    if (!email || !needsBodyDownload(email)) return
    const emailId = email.id
    timer.current = setTimeout(() => { latest.current?.(emailId) }, BODY_WARMUP_HOVER_MS)
  }, [])
  const leave = useCallback(() => { clearTimeout(timer.current) }, [])
  return useMemo(() => ({ hover, leave }), [hover, leave])
}
