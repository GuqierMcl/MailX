import { useEffect, useRef, useState } from 'react'
import { listSessions, type BrowserSession } from './auth-api'

export function useActiveSessions(generation: number, revision: number) {
  // Server deadlines must also work when the browser wall clock is ahead.
  const serverOffset = useRef(0)
  const [now, setNow] = useState(0)
  const [snapshot, setSnapshot] = useState<{ generation: number; sessions: BrowserSession[] }>()
  const sessions = snapshot?.generation === generation ? snapshot.sessions : []
  const items = sessions.filter(item => item.current || item.expiresAt * 1000 > now)
  const [failedGeneration, setFailedGeneration] = useState<number>()
  const [reload, setReload] = useState(0)
  const refresh = () => setReload(n => n + 1)
  useEffect(() => {
    const controller = new AbortController()
    const { signal } = controller
    void listSessions(signal).then(result => {
      if (signal.aborted) return
      serverOffset.current = result.serverTime * 1000 - performance.now()
      setNow(result.serverTime * 1000)
      setSnapshot({ generation, sessions: result.sessions })
      setFailedGeneration(undefined)
    }).catch(() => { if (!signal.aborted) setFailedGeneration(generation) })
    const visible = () => {
      if (document.hidden) return
      setNow(performance.now() + serverOffset.current)
      refresh()
    }
    const timer = window.setInterval(visible, 60_000)
    window.addEventListener('focus', visible)
    window.addEventListener('online', visible)
    document.addEventListener('visibilitychange', visible)
    window.addEventListener('mailx:web-sessions-changed', visible)
    return () => {
      window.clearInterval(timer)
      controller.abort()
      window.removeEventListener('focus', visible)
      window.removeEventListener('online', visible)
      document.removeEventListener('visibilitychange', visible)
      window.removeEventListener('mailx:web-sessions-changed', visible)
    }
  }, [generation, revision, reload])
  const nextExpiry = items.reduce((next, item) => item.current ? next : Math.min(next, item.expiresAt * 1000), Infinity)
  useEffect(() => {
    if (nextExpiry - now > 60_000) return
    const timer = window.setTimeout(() => setNow(nextExpiry), Math.ceil(nextExpiry - now))
    return () => window.clearTimeout(timer)
  }, [nextExpiry, now])
  const others = items.filter(item => !item.current).length
  return { now, items, others, error: failedGeneration === generation }
}
