import { t } from '@/i18n'
import { isChineseLanguage, isSpringFestivalEve, lunarDate, lunarRelatedYear, lunarStemBranch } from '@/features/now/calendar'
import { localDay } from '@/features/now/greeting'
import { matchesCeremonyLocale, type CeremonyDefinition, type CeremonyEvalContext, type CeremonyPalette, type CeremonyPayload } from './types'

const NEW_YEAR_PALETTE: CeremonyPalette = {
  light: {
    stageWash: 'radial-gradient(74% 62% at 50% 24%, rgba(251, 234, 198, 0.42) 0%, rgba(253, 250, 245, 0.18) 52%, transparent 100%)',
    halo1: 'rgba(245, 185, 76, 0.34)',
    halo2: 'rgba(129, 140, 248, 0.20)',
    halo3: 'rgba(251, 146, 60, 0.16)',
    accent: '#a66712',
    accentSoft: 'rgba(204, 132, 28, 0.11)',
    accentRing: 'rgba(196, 132, 36, 0.24)',
    hairline: 'rgba(180, 126, 40, 0.32)',
    horizon1: 'rgba(184, 124, 34, 0.28)',
    horizon2: 'rgba(129, 140, 248, 0.20)',
    pedestalBg: 'linear-gradient(155deg, rgba(255, 255, 255, 0.92), rgba(248, 244, 236, 0.65))',
    pedestalBorder: 'rgba(184, 134, 52, 0.18)',
    pedestalShadow: '0 18px 42px -18px rgba(145, 96, 20, 0.24), 0 2px 8px -2px rgba(15, 23, 42, 0.06), inset 0 1px 0 rgba(255, 255, 255, 0.95)',
    watermarkColor: 'rgba(168, 118, 36, 0.048)',
    particle1: '#d48a1c',
    particle2: '#6366f1',
    titleGradient: 'linear-gradient(180deg, #16181f 20%, #3b2d18 100%)',
  },
  dark: {
    stageWash: 'radial-gradient(72% 58% at 50% 24%, rgba(245, 185, 76, 0.10) 0%, rgba(99, 102, 241, 0.05) 55%, transparent 100%)',
    halo1: 'rgba(251, 191, 36, 0.22)',
    halo2: 'rgba(129, 140, 248, 0.22)',
    halo3: 'rgba(251, 113, 133, 0.12)',
    accent: '#f3c266',
    accentSoft: 'rgba(243, 194, 102, 0.14)',
    accentRing: 'rgba(243, 194, 102, 0.26)',
    hairline: 'rgba(243, 194, 102, 0.34)',
    horizon1: 'rgba(243, 194, 102, 0.28)',
    horizon2: 'rgba(165, 180, 252, 0.20)',
    pedestalBg: 'linear-gradient(155deg, rgba(255, 255, 255, 0.085), rgba(255, 255, 255, 0.025))',
    pedestalBorder: 'rgba(246, 201, 108, 0.22)',
    pedestalShadow: '0 24px 48px -18px rgba(0, 0, 0, 0.72), inset 0 1px 0 rgba(255, 255, 255, 0.14)',
    watermarkColor: 'rgba(246, 206, 122, 0.042)',
    particle1: '#f6c96c',
    particle2: '#a5b4fc',
    titleGradient: 'linear-gradient(180deg, #ffffff 25%, #f3d79e 115%)',
  },
  fireworks: {
    light: [
      ['#c67e12', '#e09d28', '#5b5ce6', '#e07a45'],
      ['#b87314', '#d89b26', '#6e6ef0', '#d97706'],
    ],
    dark: [
      ['#fcd34d', '#fde68a', '#a5b4fc', '#ffffff'],
      ['#fbbf24', '#fdba74', '#818cf8', '#fffbeb'],
    ],
  },
}

const SPRING_EVE_PALETTE: CeremonyPalette = {
  light: {
    stageWash: 'radial-gradient(74% 62% at 50% 24%, rgba(253, 224, 182, 0.44) 0%, rgba(236, 233, 252, 0.16) 54%, transparent 100%)',
    halo1: 'rgba(245, 158, 11, 0.30)',
    halo2: 'rgba(99, 102, 241, 0.22)',
    halo3: 'rgba(239, 68, 68, 0.14)',
    accent: '#b05310',
    accentSoft: 'rgba(217, 119, 6, 0.12)',
    accentRing: 'rgba(217, 119, 6, 0.26)',
    hairline: 'rgba(196, 108, 28, 0.34)',
    horizon1: 'rgba(196, 108, 28, 0.26)',
    horizon2: 'rgba(129, 140, 248, 0.22)',
    pedestalBg: 'linear-gradient(155deg, rgba(255, 255, 255, 0.92), rgba(252, 244, 232, 0.65))',
    pedestalBorder: 'rgba(217, 119, 6, 0.20)',
    pedestalShadow: '0 18px 42px -18px rgba(180, 92, 24, 0.24), 0 2px 8px -2px rgba(15, 23, 42, 0.06), inset 0 1px 0 rgba(255, 255, 255, 0.95)',
    watermarkColor: 'rgba(180, 92, 24, 0.048)',
    particle1: '#de8524',
    particle2: '#818cf8',
    titleGradient: 'linear-gradient(180deg, #17151a 20%, #4d2614 100%)',
  },
  dark: {
    stageWash: 'radial-gradient(72% 58% at 50% 24%, rgba(251, 146, 60, 0.11) 0%, rgba(99, 102, 241, 0.07) 55%, transparent 100%)',
    halo1: 'rgba(251, 146, 60, 0.24)',
    halo2: 'rgba(99, 102, 241, 0.24)',
    halo3: 'rgba(244, 63, 94, 0.14)',
    accent: '#fbbf24',
    accentSoft: 'rgba(251, 191, 36, 0.14)',
    accentRing: 'rgba(251, 191, 36, 0.28)',
    hairline: 'rgba(251, 191, 36, 0.34)',
    horizon1: 'rgba(251, 191, 36, 0.26)',
    horizon2: 'rgba(165, 180, 252, 0.22)',
    pedestalBg: 'linear-gradient(155deg, rgba(255, 255, 255, 0.085), rgba(255, 255, 255, 0.025))',
    pedestalBorder: 'rgba(251, 191, 36, 0.24)',
    pedestalShadow: '0 24px 48px -18px rgba(0, 0, 0, 0.72), inset 0 1px 0 rgba(255, 255, 255, 0.14)',
    watermarkColor: 'rgba(251, 191, 36, 0.044)',
    particle1: '#fbbf24',
    particle2: '#fb7185',
    titleGradient: 'linear-gradient(180deg, #ffffff 25%, #fed7aa 115%)',
  },
  fireworks: {
    light: [
      ['#cc6b12', '#e39626', '#c94332', '#6366f1'],
      ['#be5e16', '#e5a430', '#d8553d', '#de8b3d'],
    ],
    dark: [
      ['#fbbf24', '#fb923c', '#fda4af', '#c7d2fe'],
      ['#fde68a', '#fb923c', '#f472b6', '#ffffff'],
    ],
  },
}

const SPRING_FESTIVAL_PALETTE: CeremonyPalette = {
  light: {
    stageWash: 'radial-gradient(74% 62% at 50% 24%, rgba(254, 224, 212, 0.44) 0%, rgba(254, 240, 206, 0.22) 52%, transparent 100%)',
    halo1: 'rgba(220, 68, 55, 0.22)',
    halo2: 'rgba(234, 162, 47, 0.26)',
    halo3: 'rgba(244, 114, 182, 0.10)',
    accent: '#b82d24',
    accentSoft: 'rgba(184, 45, 36, 0.10)',
    accentRing: 'rgba(190, 58, 42, 0.24)',
    hairline: 'rgba(190, 58, 42, 0.30)',
    horizon1: 'rgba(196, 60, 44, 0.26)',
    horizon2: 'rgba(212, 142, 34, 0.24)',
    pedestalBg: 'linear-gradient(155deg, rgba(255, 255, 255, 0.92), rgba(253, 242, 236, 0.65))',
    pedestalBorder: 'rgba(196, 62, 46, 0.20)',
    pedestalShadow: '0 18px 42px -18px rgba(184, 45, 36, 0.24), 0 2px 8px -2px rgba(15, 23, 42, 0.06), inset 0 1px 0 rgba(255, 255, 255, 0.95)',
    watermarkColor: 'rgba(190, 48, 36, 0.044)',
    particle1: '#d9483b',
    particle2: '#e5a93c',
    titleGradient: 'linear-gradient(180deg, #1b1314 20%, #6d1f1a 100%)',
  },
  dark: {
    stageWash: 'radial-gradient(72% 58% at 50% 24%, rgba(225, 75, 62, 0.12) 0%, rgba(245, 179, 66, 0.06) 55%, transparent 100%)',
    halo1: 'rgba(225, 75, 62, 0.24)',
    halo2: 'rgba(245, 179, 66, 0.22)',
    halo3: 'rgba(251, 146, 60, 0.12)',
    accent: '#f48c7c',
    accentSoft: 'rgba(244, 140, 124, 0.14)',
    accentRing: 'rgba(245, 179, 66, 0.28)',
    hairline: 'rgba(245, 179, 66, 0.34)',
    horizon1: 'rgba(244, 140, 124, 0.26)',
    horizon2: 'rgba(245, 179, 66, 0.24)',
    pedestalBg: 'linear-gradient(155deg, rgba(255, 255, 255, 0.085), rgba(255, 255, 255, 0.025))',
    pedestalBorder: 'rgba(244, 140, 124, 0.24)',
    pedestalShadow: '0 24px 48px -18px rgba(0, 0, 0, 0.72), inset 0 1px 0 rgba(255, 255, 255, 0.14)',
    watermarkColor: 'rgba(244, 140, 124, 0.042)',
    particle1: '#f5b342',
    particle2: '#f48c7c',
    titleGradient: 'linear-gradient(180deg, #ffffff 25%, #fecaca 115%)',
  },
  fireworks: {
    light: [
      ['#d13224', '#e5652e', '#d68914', '#eab444'],
      ['#c22525', '#de4e38', '#e68608', '#e4b22e'],
      ['#d27812', '#e69f22', '#c83526', '#ed9662'],
    ],
    dark: [
      ['#ff6b5b', '#ff9e6d', '#ffd97d', '#fff3cf'],
      ['#ff5c5c', '#ffb35c', '#ffe28a', '#ffffff'],
      ['#ffd166', '#f79d65', '#ff758f', '#fff4d6'],
    ],
  },
}

function buildNewYearPayload(year: number, lng: string): CeremonyPayload {
  return {
    id: 'newYear',
    key: `newYear:${year}`,
    palette: NEW_YEAR_PALETTE,
    fireworks: true,
    particleDirection: 'down',
    watermark: String(year),
    eyebrow: t('now:ceremony.newYear.eyebrow', { prevYear: year - 1, year, lng }),
    title: t('now:ceremony.newYear.title', { year, lng }),
    lines: [
      t('now:ceremony.newYear.line1', { year, lng }),
      t('now:ceremony.newYear.line2', { year, lng }),
    ],
    enterPrompt: t('now:ceremony.enterPrompt', { lng }),
    replayChip: t('now:ceremony.newYear.replayChip', { year, lng }),
  }
}

function buildSpringFestivalEvePayload(upcomingLunarYear: number, lng: string): CeremonyPayload {
  const stemBranch = lunarStemBranch(upcomingLunarYear)
  return {
    id: 'springFestivalEve',
    key: `springFestivalEve:${upcomingLunarYear}`,
    palette: SPRING_EVE_PALETTE,
    fireworks: true,
    particleDirection: 'down',
    watermark: t('now:ceremony.springFestivalEve.watermark', { lng }),
    eyebrow: t('now:ceremony.springFestivalEve.eyebrow', { stemBranch, lng }),
    title: t('now:ceremony.springFestivalEve.title', { lng }),
    lines: [
      t('now:ceremony.springFestivalEve.line1', { lng }),
      t('now:ceremony.springFestivalEve.line2', { lng }),
    ],
    enterPrompt: t('now:ceremony.enterPrompt', { lng }),
    replayChip: t('now:ceremony.springFestivalEve.replayChip', { lng }),
  }
}

function buildSpringFestivalPayload(lunarYear: number, isFirstDay: boolean, lng: string): CeremonyPayload {
  const stemBranch = lunarStemBranch(lunarYear)
  return {
    id: 'springFestival',
    key: `springFestival:${lunarYear}`,
    palette: SPRING_FESTIVAL_PALETTE,
    fireworks: true,
    particleDirection: 'up',
    watermark: t('now:ceremony.springFestival.watermark', { lng }),
    eyebrow: t(isFirstDay ? 'now:ceremony.springFestival.eyebrowDay1' : 'now:ceremony.springFestival.eyebrowWindow', { stemBranch, lng }),
    title: t('now:ceremony.springFestival.title', { lng }),
    lines: [
      t('now:ceremony.springFestival.line1', { lng }),
      t('now:ceremony.springFestival.line2', { lng }),
    ],
    enterPrompt: t('now:ceremony.enterPrompt', { lng }),
    replayChip: t('now:ceremony.springFestival.replayChip', { lng }),
  }
}

/**
 * Single source of truth for all festive/milestone ceremonies.
 * Adding a future occasion (e.g., annual recap, release milestone, or another
 * locale's holiday) only requires appending a `CeremonyDefinition` here.
 */
export const CEREMONY_DEFINITIONS: readonly CeremonyDefinition[] = [
  {
    id: 'newYear',
    locales: 'all',
    palette: NEW_YEAR_PALETTE,
    fireworks: true,
    particleDirection: 'down',
    resolveAutoTrigger: (ctx) => {
      const year = ctx.date.getFullYear()
      const month = ctx.date.getMonth() + 1
      const day = ctx.date.getDate()
      if (month !== 1 || day < 1 || day > 7) return null
      if (ctx.prevGregorianYear === null || ctx.prevGregorianYear >= year) return null
      const key = `newYear:${year}`
      if (ctx.seen.has(key)) return null
      return buildNewYearPayload(year, ctx.language)
    },
    resolveReplay: ({ date, language }) => {
      const month = date.getMonth() + 1
      const day = date.getDate()
      if (month !== 1 || day < 1 || day > 3) return null
      return buildNewYearPayload(date.getFullYear(), language)
    },
    buildPreview: ({ date, language }) => {
      const year = date.getMonth() === 11 ? date.getFullYear() + 1 : date.getFullYear()
      return buildNewYearPayload(year, language)
    },
  },
  {
    id: 'springFestivalEve',
    locales: ['zh'],
    palette: SPRING_EVE_PALETTE,
    fireworks: true,
    particleDirection: 'down',
    resolveAutoTrigger: (ctx) => {
      if (!isSpringFestivalEve(ctx.date)) return null
      const todayKey = localDay(ctx.date)
      if (!ctx.prevDay || ctx.prevDay >= todayKey) return null
      const currentLunarYear = lunarRelatedYear(ctx.date)
      const upcomingLunarYear = currentLunarYear !== null ? currentLunarYear + 1 : ctx.date.getFullYear()
      const key = `springFestivalEve:${upcomingLunarYear}`
      if (ctx.seen.has(key)) return null
      return buildSpringFestivalEvePayload(upcomingLunarYear, ctx.language)
    },
    resolveReplay: ({ date, language }) => {
      if (!isSpringFestivalEve(date)) return null
      const currentLunarYear = lunarRelatedYear(date)
      const upcomingLunarYear = currentLunarYear !== null ? currentLunarYear + 1 : date.getFullYear()
      return buildSpringFestivalEvePayload(upcomingLunarYear, language)
    },
    buildPreview: ({ date, language }) => {
      const currentLunarYear = lunarRelatedYear(date)
      const upcomingLunarYear = currentLunarYear !== null ? currentLunarYear + 1 : date.getFullYear() + 1
      return buildSpringFestivalEvePayload(upcomingLunarYear, language)
    },
  },
  {
    id: 'springFestival',
    locales: ['zh'],
    palette: SPRING_FESTIVAL_PALETTE,
    fireworks: true,
    particleDirection: 'up',
    resolveAutoTrigger: (ctx) => {
      const lunar = lunarDate(ctx.date)
      if (!lunar || lunar.leap || lunar.month !== 1 || lunar.day < 1 || lunar.day > 7) return null
      const lYear = lunarRelatedYear(ctx.date, lunar)
      if (lYear === null) return null
      if (ctx.prevLunarYear === null || ctx.prevLunarYear >= lYear) return null
      const key = `springFestival:${lYear}`
      if (ctx.seen.has(key)) return null
      return buildSpringFestivalPayload(lYear, lunar.day === 1, ctx.language)
    },
    resolveReplay: ({ date, language }) => {
      const lunar = lunarDate(date)
      if (!lunar || lunar.leap || lunar.month !== 1 || lunar.day < 1 || lunar.day > 3) return null
      const lYear = lunarRelatedYear(date, lunar)
      if (lYear === null) return null
      return buildSpringFestivalPayload(lYear, lunar.day === 1, language)
    },
    buildPreview: ({ date, language }) => {
      const year = date.getMonth() >= 2 ? date.getFullYear() + 1 : date.getFullYear()
      return buildSpringFestivalPayload(year, true, language)
    },
  },
]

/** Returns the highest-priority ceremony that should auto-open right now, respecting locale scopes. */
export function resolveAutoCeremony(ctx: CeremonyEvalContext): CeremonyPayload | null {
  for (const def of CEREMONY_DEFINITIONS) {
    if (!matchesCeremonyLocale(ctx.language, def.locales)) continue
    const payload = def.resolveAutoTrigger(ctx)
    if (payload) return payload
  }
  return null
}

/** Returns the ceremony replay payload for the Now page chip on active festive days, respecting locale scopes. */
export function resolveReplayCeremony(ctx: { date: Date; language: string }): CeremonyPayload | null {
  for (const def of CEREMONY_DEFINITIONS) {
    if (!matchesCeremonyLocale(ctx.language, def.locales)) continue
    const payload = def.resolveReplay(ctx)
    if (payload) return payload
  }
  return null
}

/** Builds a preview ceremony by id (used by `?ceremony=<id>` in dev/browser preview). */
export function resolvePreviewCeremony(id: string, date: Date, language: string): CeremonyPayload | null {
  const def = CEREMONY_DEFINITIONS.find((entry) => entry.id === id)
  if (!def) return null
  return def.buildPreview({ date, language })
}

/**
 * Re-translates an existing payload's visible copy when `language` changes live
 * while the stage is mounted.
 */
export function refreshCeremonyPayload(payload: CeremonyPayload, date: Date, language: string): CeremonyPayload {
  const [id, rawYear] = payload.key.split(':')
  const year = Number.parseInt(rawYear ?? '', 10)
  if (id === 'newYear' && Number.isFinite(year)) return buildNewYearPayload(year, language)
  if (id === 'springFestivalEve' && Number.isFinite(year)) return buildSpringFestivalEvePayload(year, language)
  if (id === 'springFestival' && Number.isFinite(year)) {
    const lunar = lunarDate(date)
    const isFirstDay = Boolean(lunar && !lunar.leap && lunar.month === 1 && lunar.day === 1)
    return buildSpringFestivalPayload(year, isFirstDay, language)
  }
  return payload
}

/**
 * Indicates whether a locale-scoped Lunar ceremony window is currently active while
 * the user is in a non-Chinese locale, so storage does not prematurely advance
 * `lunarYear` / `lastDay` and block the ceremony if the user switches to Chinese
 * during the same holiday window.
 */
export function deferredLocaleWindows(date: Date, language: string): { deferLunarYear: boolean; deferLastDay: boolean } {
  if (isChineseLanguage(language)) return { deferLunarYear: false, deferLastDay: false }
  const lunar = lunarDate(date)
  const inSpringWindow = Boolean(lunar && !lunar.leap && lunar.month === 1 && lunar.day >= 1 && lunar.day <= 7)
  return {
    deferLunarYear: inSpringWindow,
    deferLastDay: isSpringFestivalEve(date),
  }
}
