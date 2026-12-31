import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { host } from '@/lib/host'
import { instanceStorageKey } from '@/lib/instance-storage'
import { isOnboardingCompleted } from '@/features/onboarding/onboarding-storage'
import { lunarRelatedYear } from '@/features/now/calendar'
import { localDay } from '@/features/now/greeting'
import { ENTRANCE_KEY, LAST_VISIT_KEY } from '@/features/now/visit'
import { deferredLocaleWindows, refreshCeremonyPayload, resolveAutoCeremony, resolvePreviewCeremony } from './registry'
import type { CeremonyPayload } from './types'

export const CEREMONY_STATE_KEY = 'mailx.ceremony.state'
const EXIT_MS = 420
const MAX_SEEN_KEYS = 24

export type StoredCeremonyState = {
  gregorianYear: number
  lunarYear: number | null
  lastDay: string
  seen: string[]
}

function readStorage(key: string): string | null {
  try {
    return globalThis.localStorage?.getItem(key) ?? null
  } catch {
    return null
  }
}

function writeStorage(key: string, value: string): void {
  try {
    globalThis.localStorage?.setItem(key, value)
  } catch {
    // Private storage or full quota: degrade gracefully in memory.
  }
}

export function readCeremonyState(instanceId?: string | null): StoredCeremonyState | null {
  const raw = readStorage(instanceStorageKey(CEREMONY_STATE_KEY, instanceId))
  if (!raw) return null
  try {
    const parsed = JSON.parse(raw) as Partial<StoredCeremonyState>
    if (typeof parsed.gregorianYear !== 'number' || !Number.isFinite(parsed.gregorianYear)) return null
    const lunarYear = typeof parsed.lunarYear === 'number' && Number.isFinite(parsed.lunarYear) ? parsed.lunarYear : null
    const lastDay = typeof parsed.lastDay === 'string' ? parsed.lastDay : ''
    const seen = Array.isArray(parsed.seen) ? parsed.seen.filter((item): item is string => typeof item === 'string') : []
    return { gregorianYear: parsed.gregorianYear, lunarYear, lastDay, seen }
  } catch {
    return null
  }
}

export function writeCeremonyState(state: StoredCeremonyState, instanceId?: string | null): void {
  const trimmed: StoredCeremonyState = {
    ...state,
    seen: state.seen.slice(-MAX_SEEN_KEYS),
  }
  writeStorage(instanceStorageKey(CEREMONY_STATE_KEY, instanceId), JSON.stringify(trimmed))
}

/**
 * For existing users who upgrade into a version with `<CeremonyStage>` right after
 * New Year's / before Lunar Eve, recover their last visit date from `LAST_VISIT_KEY`
 * or `ENTRANCE_KEY` — ONLY when `isOnboardingCompleted` is also present so brand-new
 * installs and clean-slate tests never trigger spurious ceremonies.
 */
function inferLegacyPriorDate(now: Date, instanceId?: string | null): Date | null {
  if (!isOnboardingCompleted(instanceId)) return null
  const lastVisitRaw = readStorage(instanceStorageKey(LAST_VISIT_KEY, instanceId))
  if (lastVisitRaw) {
    const parsed = Date.parse(lastVisitRaw)
    if (!Number.isNaN(parsed)) {
      const candidate = new Date(parsed)
      if (candidate.getFullYear() >= now.getFullYear() - 1 && candidate.getTime() <= now.getTime()) {
        return candidate
      }
    }
  }
  const entranceRaw = readStorage(instanceStorageKey(ENTRANCE_KEY, instanceId))
  if (entranceRaw && /^\d{4}-\d{2}-\d{2}$/.test(entranceRaw)) {
    const [y, m, d] = entranceRaw.split('-').map(Number)
    const candidate = new Date(y, m - 1, d, 12, 0, 0)
    if (!Number.isNaN(candidate.getTime()) && candidate.getFullYear() >= now.getFullYear() - 1 && candidate.getTime() <= now.getTime()) {
      return candidate
    }
  }
  return null
}

/** Dev/browser preview param (`?ceremony=newYear|springFestivalEve|springFestival`). */
export function readCeremonyPreviewParam(search = typeof window !== 'undefined' ? window.location.search : ''): string | null {
  if (!import.meta.env.DEV && host === 'desktop') return null
  const value = new URLSearchParams(search).get('ceremony')
  return value ? value.trim() : null
}

export type CeremonyController = {
  /** Active ceremony currently mounted on stage, or `null`. */
  active: CeremonyPayload | null
  /** True while the 420ms curtain-lift exit animation is playing. */
  leaving: boolean
  /** True while a ceremony stage covers the workbench. */
  open: boolean
  /** Dismisses the active ceremony smoothly. */
  dismiss: () => void
  /** Opens any ceremony payload on demand (e.g. from the Now page replay chip). */
  replay: (payload: CeremonyPayload) => void
  /** Suppresses today's auto-ceremonies and dismisses any active curtain when an urgent notification or `mailto:` wakes MailX. */
  suppressAuto: () => void
}

export function useCeremonyController({
  ready,
  onboardingActive,
  enabled,
  deferred,
  now,
  language,
  webInstanceId,
  reducedMotion,
}: {
  /** True once accounts and settings (including effectiveLocale) have loaded. */
  ready: boolean
  onboardingActive: boolean
  enabled: boolean
  /** True while a modal/dialog/inline composer is open so we never steal focus mid-task. */
  deferred: boolean
  now: Date
  language: string
  webInstanceId?: string | null
  reducedMotion: boolean
}): CeremonyController {
  const [rawActive, setRawActive] = useState<{ payload: CeremonyPayload; language: string } | null>(null)
  const [leaving, setLeaving] = useState(false)
  const [queued, setQueued] = useState<CeremonyPayload | null>(null)
  const [docHidden, setDocHidden] = useState(() => (typeof document !== 'undefined' ? document.hidden : false))
  // Day-scoped suppression (`YYYY-MM-DD`) so a notification on Dec 31 never blocks Jan 1 rollover.
  const suppressedDayRef = useRef<string | null>(null)
  const previewAppliedRef = useRef(false)
  const exitTimerRef = useRef<number | null>(null)

  useEffect(() => {
    if (typeof document === 'undefined') return
    const onVisibility = () => setDocHidden(document.hidden)
    document.addEventListener('visibilitychange', onVisibility)
    return () => document.removeEventListener('visibilitychange', onVisibility)
  }, [])

  useEffect(() => () => {
    if (exitTimerRef.current !== null) window.clearTimeout(exitTimerRef.current)
  }, [])

  const recordCurrent = useCallback((date: Date, markSeenKey?: string, defer?: { deferLunarYear: boolean; deferLastDay: boolean }) => {
    const existing = readCeremonyState(webInstanceId)
    const seen = new Set(existing?.seen ?? [])
    if (markSeenKey) seen.add(markSeenKey)
    const nextGregorianYear = date.getFullYear()
    const nextLunarYear = defer?.deferLunarYear && existing ? existing.lunarYear : lunarRelatedYear(date)
    const nextLastDay = defer?.deferLastDay && existing ? existing.lastDay : localDay(date)
    writeCeremonyState({
      gregorianYear: nextGregorianYear,
      lunarYear: nextLunarYear,
      lastDay: nextLastDay,
      seen: [...seen],
    }, webInstanceId)
  }, [webInstanceId])

  // Dev preview (`?ceremony=<id>`) waits for `ready` so `effectiveLocale` is already loaded.
  useEffect(() => {
    if (!ready || previewAppliedRef.current) return
    previewAppliedRef.current = true
    const previewId = readCeremonyPreviewParam()
    if (!previewId) return
    const payload = resolvePreviewCeremony(previewId, now, language)
    if (payload) {
      queueMicrotask(() => {
        setLeaving(false)
        setRawActive({ payload, language })
      })
    }
  }, [language, now, ready])

  // Evaluate automatic triggers only once accounts and settings (effectiveLocale) are ready.
  useEffect(() => {
    if (!ready) return
    const currentGregorianYear = now.getFullYear()
    const currentLunarYear = lunarRelatedYear(now)
    const today = localDay(now)
    const suppressedToday = suppressedDayRef.current === today

    if (onboardingActive || !enabled || suppressedToday) {
      queueMicrotask(() => setQueued(null))
      recordCurrent(now)
      return
    }

    const defer = deferredLocaleWindows(now, language)
    const stored = readCeremonyState(webInstanceId)
    if (!stored) {
      const priorDate = inferLegacyPriorDate(now, webInstanceId)
      if (!priorDate) {
        // Brand-new install or clean-slate environment: seed quietly without popping a curtain.
        queueMicrotask(() => setQueued(null))
        writeCeremonyState({
          gregorianYear: currentGregorianYear,
          lunarYear: currentLunarYear,
          lastDay: today,
          seen: [],
        }, webInstanceId)
        return
      }
      const match = resolveAutoCeremony({
        date: now,
        language,
        prevGregorianYear: priorDate.getFullYear(),
        prevLunarYear: lunarRelatedYear(priorDate),
        prevDay: localDay(priorDate),
        seen: new Set(),
      })
      if (match) {
        queueMicrotask(() => setQueued((prev) => (prev?.key === match.key ? prev : match)))
      } else {
        queueMicrotask(() => setQueued(null))
        writeCeremonyState({
          gregorianYear: currentGregorianYear,
          lunarYear: defer.deferLunarYear ? lunarRelatedYear(priorDate) : currentLunarYear,
          lastDay: defer.deferLastDay ? localDay(priorDate) : today,
          seen: [],
        }, webInstanceId)
      }
      return
    }

    const match = resolveAutoCeremony({
      date: now,
      language,
      prevGregorianYear: stored.gregorianYear,
      prevLunarYear: stored.lunarYear,
      prevDay: stored.lastDay || null,
      seen: new Set(stored.seen),
    })

    if (match) {
      queueMicrotask(() => setQueued((prev) => (prev?.key === match.key ? prev : match)))
    } else {
      queueMicrotask(() => setQueued(null))
      const nextLunarYear = defer.deferLunarYear ? stored.lunarYear : currentLunarYear
      const nextLastDay = defer.deferLastDay ? stored.lastDay : today
      if (
        stored.gregorianYear !== currentGregorianYear
        || stored.lunarYear !== nextLunarYear
        || stored.lastDay !== nextLastDay
      ) {
        writeCeremonyState({
          gregorianYear: currentGregorianYear,
          lunarYear: nextLunarYear,
          lastDay: nextLastDay,
          seen: stored.seen,
        }, webInstanceId)
      }
    }
  }, [enabled, language, now, onboardingActive, ready, recordCurrent, webInstanceId])

  // Promote a queued ceremony to the live stage only when ready, visible, and unblocked.
  useEffect(() => {
    const today = localDay(now)
    if (
      !ready
      || !queued
      || rawActive
      || onboardingActive
      || !enabled
      || deferred
      || docHidden
      || suppressedDayRef.current === today
    ) {
      return
    }
    const next = queued
    recordCurrent(now, next.key)
    queueMicrotask(() => {
      setQueued(null)
      setLeaving(false)
      setRawActive({ payload: next, language })
    })
  }, [deferred, docHidden, enabled, language, now, onboardingActive, queued, rawActive, ready, recordCurrent])

  // Keep active ceremony copy synchronized only if `language` changes while open.
  const active = useMemo(
    () => (
      rawActive
        ? (rawActive.language === language ? rawActive.payload : refreshCeremonyPayload(rawActive.payload, now, language))
        : null
    ),
    [language, now, rawActive],
  )

  const dismiss = useCallback(() => {
    if (!rawActive) return
    if (exitTimerRef.current !== null) {
      window.clearTimeout(exitTimerRef.current)
      exitTimerRef.current = null
    }
    if (reducedMotion) {
      setLeaving(false)
      setRawActive(null)
      return
    }
    setLeaving(true)
    exitTimerRef.current = window.setTimeout(() => {
      exitTimerRef.current = null
      setLeaving(false)
      setRawActive(null)
    }, EXIT_MS)
  }, [rawActive, reducedMotion])

  const replay = useCallback((payload: CeremonyPayload) => {
    if (exitTimerRef.current !== null) {
      window.clearTimeout(exitTimerRef.current)
      exitTimerRef.current = null
    }
    setQueued(null)
    setLeaving(false)
    setRawActive({ payload, language })
  }, [language])

  const suppressAuto = useCallback(() => {
    suppressedDayRef.current = localDay(now)
    if (exitTimerRef.current !== null) {
      window.clearTimeout(exitTimerRef.current)
      exitTimerRef.current = null
    }
    setQueued(null)
    setLeaving(false)
    setRawActive(null)
    recordCurrent(now)
  }, [now, recordCurrent])

  return {
    active,
    leaving,
    open: active !== null,
    dismiss,
    replay,
    suppressAuto,
  }
}
