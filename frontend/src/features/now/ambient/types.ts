import type { ReactNode } from 'react'
import type { Holiday, SolarTerm } from '../calendar'
import type { DaySegment } from '../greeting'

export type AmbientMode = 'full' | 'static' | 'off'
export type AmbientSeason = 'spring' | 'summer' | 'autumn' | 'winter'
export type AmbientHemisphere = 'north' | 'south'

export type AmbientRegion =
  | 'CN'
  | 'US'
  | 'CA'
  | 'GB'
  | 'FR'
  | 'DE'
  | 'EU'
  | 'JP'
  | 'KR'
  | 'SG'
  | 'AU'
  | 'IN'
  | 'GLOBAL'

export type RegionalHoliday =
  | Holiday
  | 'springFestivalEve'
  | 'doubleNinth'
  | 'nationalDayCN'
  | 'laborDay'
  | 'valentine'
  | 'easter'
  | 'earthDay'
  | 'childrenDayJP'
  | 'canadaDay'
  | 'independenceDayUS'
  | 'bastilleDay'
  | 'germanUnityDay'
  | 'thanksgivingCA'
  | 'thanksgivingUS'
  | 'halloween'
  | 'christmas'
  | 'newYearEve'
  | 'australiaDay'
  | 'singaporeNationalDay'
  | 'indiaIndependenceDay'

export type AmbientOccasion =
  | { kind: 'holiday'; holiday: RegionalHoliday }
  | { kind: 'solarTerm'; term: SolarTerm }

/**
 * Unified read-only environment snapshot supplied by the app shell.
 * Ambient scenes consume this context instead of re-implementing time,
 * time-zone, hemisphere, season, or holiday calculations.
 */
export type AmbientContext = {
  /** The instant this snapshot represents. */
  now: Date
  /** Calendar date in `timeZone` as `YYYY-MM-DD`. */
  dayKey: string
  /** Local hour (0–23) in `timeZone` at the time this snapshot was taken (note: `useAmbientContext()` refreshes on segment boundaries and midnight, not every hour). */
  hour: number
  /** Local day of week (0 = Sunday .. 6 = Saturday) in `timeZone`. */
  weekday: number
  /** Resolved IANA time zone (e.g. `'Asia/Shanghai'`), or `'UTC'`. */
  timeZone: string
  /** Broad hemisphere inferred from `timeZone`. */
  hemisphere: AmbientHemisphere
  /** Broad cultural/holiday region inferred from `timeZone`. */
  region: AmbientRegion
  /** Part of the day matching the Now page's greeting segments. */
  segment: DaySegment
  /** Meteorological season in `timeZone`, flipped for the southern hemisphere. */
  season: AmbientSeason
  /** Holiday or solar term active on this date in `timeZone`, if any. */
  occasion: AmbientOccasion | null
  /** Stable identifier for `occasion` (e.g. `'solarTerm:dahan'`), or null. */
  occasionKey: string | null
  /** Active UI language tag (e.g. `'zh-CN'`, `'en'`). */
  language: string
}

export type AmbientRenderProps = {
  context: AmbientContext
  animate: boolean
  /** Compact thumbnail mode used inside Settings → Now. */
  preview?: boolean
}

export type AmbientCapabilities = {
  /** Whether this scene may also serve as the onboarding stage backdrop. */
  onboarding?: boolean
  /** Soften opacity on narrow viewports so foreground content stays crisp. */
  dimOnNarrow?: boolean
}

export type AmbientGroupDefinition = {
  id: string
  label: () => string
}

/**
 * Contract for any pluggable Now-page ambient scene.
 * Adding a new backdrop only requires implementing this definition and
 * registering it in `registry.ts`—the host, Now page, onboarding stage, and
 * Settings picker all read from the registry without scene-specific branches.
 */
export type AmbientSceneDefinition = {
  id: string
  group: string
  label: () => string
  /** Optional corner badge rendered on the Settings preview card (e.g. "Auto", "大寒"). */
  badge?: (context: AmbientContext) => string | null
  /**
   * Concrete scene id exposed on `data-scene` (for dynamic scenes like `'auto'`
   * that delegate to a time-of-day scene). Defaults to `id`.
   */
  resolveSceneId?: (context: AmbientContext) => string
  /**
   * Occasion key exposed on `data-occasion` when this scene actively reacts to
   * `context.occasion`. Defaults to `null`.
   */
  activeOccasionKey?: (context: AmbientContext) => string | null
  /**
   * Key that triggers a smooth cross-fade in `NowAmbient` whenever it changes.
   * Each scene declares only the context dimensions it actually depends on.
   */
  transitionKey: (context: AmbientContext) => string
  /**
   * Optional context transform used when rendering the Settings thumbnail preview
   * (e.g. pinning a fixed scene to its signature day segment).
   */
  previewContext?: (context: AmbientContext) => AmbientContext
  capabilities?: AmbientCapabilities
  /**
   * Renders the scene as a React function component (mounted via `createElement`),
   * so scene implementations may safely call React hooks such as `useId` or `useMemo`.
   */
  render: (props: AmbientRenderProps) => ReactNode
}
