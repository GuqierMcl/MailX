import { useEffect, useState } from 'react'

function localClock() {
  const date = new Date()
  // Date getters read the active time zone, so capture the calendar and offset at observation time.
  const key = [date.getFullYear(), date.getMonth(), date.getDate(), date.getTimezoneOffset()].join(':')
  return { date, key }
}

/** Refresh local calendar calculations after midnight, sleep or a time-zone change. */
export function useLocalDate() {
  const [now, setNow] = useState(localClock)
  useEffect(() => {
    let timeout: number
    function refresh() {
      const next = localClock()
      const current = next.date
      const tomorrow = new Date(current.getFullYear(), current.getMonth(), current.getDate() + 1)
      setNow((previous) => previous.key === next.key ? previous : next)
      window.clearTimeout(timeout)
      timeout = window.setTimeout(refresh, tomorrow.getTime() - current.getTime())
    }
    refresh()
    window.addEventListener('focus', refresh)
    document.addEventListener('visibilitychange', refresh)
    return () => {
      window.clearTimeout(timeout)
      window.removeEventListener('focus', refresh)
      document.removeEventListener('visibilitychange', refresh)
    }
  }, [])
  return now.date
}
