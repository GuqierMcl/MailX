import { useEffect, useState, useSyncExternalStore } from 'react'
import { instanceStorageKey } from '@/lib/instance-storage'
import { localDay, nextBoundary } from './greeting'

export const LAST_VISIT_KEY = 'mailx.now.lastVisitedAt'
export const ENTRANCE_KEY = 'mailx.now.entranceDay'

function read(key: string): string | null {
  try {
    return globalThis.localStorage?.getItem(key) ?? null
  } catch {
    return null
  }
}

function write(key: string, value: string) {
  try {
    globalThis.localStorage?.setItem(key, value)
  } catch {
    // Private storage or a full quota: the page still works, it just forgets.
  }
}

/** When the user last looked at the page; on first use, the start of today (local time). */
export function readLastVisit(now = new Date()): string {
  const saved = read(instanceStorageKey(LAST_VISIT_KEY))
  if (saved && !Number.isNaN(Date.parse(saved))) return new Date(saved).toISOString()
  const start = new Date(now)
  start.setHours(0, 0, 0, 0)
  return start.toISOString()
}

export function writeLastVisit(now = new Date(), storageKey = instanceStorageKey(LAST_VISIT_KEY)) {
  write(storageKey, now.toISOString())
}

/**
 * The `since` of this visit, fixed for as long as the page stays open. Leaving
 * the page (it unmounts) or hiding the window while on it records the visit, so
 * the next one counts from here. Several windows share the key: the latest wins.
 */
export function useLastVisit(): string {
  const [since] = useState(() => readLastVisit())
  const storageKey = instanceStorageKey(LAST_VISIT_KEY)
  useEffect(() => {
    const onVisibility = () => {
      if (document.visibilityState === 'hidden') writeLastVisit(new Date(), storageKey)
    }
    document.addEventListener('visibilitychange', onVisibility)
    return () => {
      document.removeEventListener('visibilitychange', onVisibility)
      writeLastVisit(new Date(), storageKey)
    }
  }, [storageKey])
  return since
}

/** Whether this is the first visit of the local day; the answer holds for this visit. */
export function useFirstVisitToday(): boolean {
  const storageKey = instanceStorageKey(ENTRANCE_KEY)
  const [first] = useState(() => read(storageKey) !== localDay(new Date()))
  useEffect(() => {
    write(storageKey, localDay(new Date()))
  }, [storageKey])
  return first
}

/**
 * The page's one clock for relative times ("5 minutes ago"): ticks once a
 * minute while the document is visible, stops while it is hidden, and ticks
 * at once on return. One shared ticker feeds every subscriber, so each list
 * row label can subscribe on its own instead of re-rendering the whole list.
 */
let minuteTick = Date.now()
let minuteTimer: ReturnType<typeof setInterval> | undefined
const minuteListeners = new Set<() => void>()

function stopMinuteTicker() {
  if (minuteTimer !== undefined) {
    clearInterval(minuteTimer)
    minuteTimer = undefined
  }
}

function tickMinuteClock() {
  minuteTick = Date.now()
  for (const listener of [...minuteListeners]) listener()
}

function startMinuteTicker() {
  stopMinuteTicker()
  minuteTimer = setInterval(tickMinuteClock, 60_000)
}

function onMinuteVisibility() {
  if (minuteListeners.size === 0) return
  if (document.visibilityState === 'hidden') stopMinuteTicker()
  else {
    tickMinuteClock()
    startMinuteTicker()
  }
}

function subscribeMinuteClock(listener: () => void) {
  if (minuteListeners.size === 0) {
    minuteTick = Date.now()
    if (document.visibilityState !== 'hidden') startMinuteTicker()
    document.addEventListener('visibilitychange', onMinuteVisibility)
  }
  minuteListeners.add(listener)
  return () => {
    minuteListeners.delete(listener)
    if (minuteListeners.size === 0) {
      stopMinuteTicker()
      document.removeEventListener('visibilitychange', onMinuteVisibility)
    }
  }
}

function readMinuteClock(): number {
  return minuteTick
}

export function useMinuteClock(): number {
  return useSyncExternalStore(subscribeMinuteClock, readMinuteClock)
}

/**
 * The current time, updated only when the greeting can change (a segment
 * boundary or midnight): one timer at a time, no polling.
 */
export function useDayClock(): Date {
  const [now, setNow] = useState(() => new Date())
  useEffect(() => {
    const delay = Math.max(1000, nextBoundary(now).getTime() - Date.now() + 1000)
    const timer = setTimeout(() => setNow(new Date()), delay)
    return () => clearTimeout(timer)
  }, [now])
  return now
}
