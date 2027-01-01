import { useCallback, useLayoutEffect, useRef } from 'react'

/**
 * Returns a callback whose identity never changes while it always calls the
 * latest closure, so a memoized child (sidebar, rail, list) does not re-render
 * just because its parent rendered again.
 */
export function useStableCallback<T extends (...args: never[]) => unknown>(fn: T): T {
  const latest = useRef(fn)
  useLayoutEffect(() => { latest.current = fn })
  const stable = useCallback((...args: Parameters<T>) => latest.current(...args), [])
  return stable as unknown as T
}
