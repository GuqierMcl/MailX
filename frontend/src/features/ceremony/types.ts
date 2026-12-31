/**
 * Shared types for MailX's reusable ceremony stage (`<CeremonyStage>`).
 * Used for New Year, Lunar New Year's Eve, Spring Festival, and future
 * milestone / annual-recap curtains.
 */

export type CeremonyLocaleScope = 'all' | readonly string[]

/**
 * Matches a BCP-47 language tag (e.g. `zh-CN`, `zh-TW`, `zh-Hant`, `en`) against
 * a declarative locale scope (`'all'` or an array of language prefixes such as `['zh']`).
 */
export function matchesCeremonyLocale(language: string, scope: CeremonyLocaleScope): boolean {
  if (scope === 'all') return true
  const norm = language.trim().toLowerCase()
  if (!norm) return false
  return scope.some((prefix) => {
    const target = prefix.trim().toLowerCase()
    return target.length > 0 && (norm === target || norm.startsWith(`${target}-`))
  })
}

export type CeremonyThemeTokens = {
  stageWash: string
  halo1: string
  halo2: string
  halo3: string
  accent: string
  accentSoft: string
  accentRing: string
  hairline: string
  horizon1: string
  horizon2: string
  pedestalBg: string
  pedestalBorder: string
  pedestalShadow: string
  watermarkColor: string
  particle1: string
  particle2: string
  titleGradient: string
}

export type CeremonyPalette = {
  light: CeremonyThemeTokens
  dark: CeremonyThemeTokens
  fireworks: {
    light: readonly (readonly string[])[]
    dark: readonly (readonly string[])[]
  }
}

export type CeremonyPayload = {
  /** Registered ceremony kind id (e.g. `'newYear'`, `'springFestivalEve'`, `'springFestival'`). */
  id: string
  /** Unique dedupe key for one occurrence (e.g. `'newYear:2027'`, `'springFestival:2027'`). */
  key: string
  palette: CeremonyPalette
  fireworks: boolean
  particleDirection: 'down' | 'up'
  /** Monumental ultra-faint backdrop watermark (`'2027'`, `'除夕'`, `'新春'`, ...). */
  watermark: string
  /** Editorial hairline eyebrow (`'2026 → 2027 · 新年伊始'`). */
  eyebrow: string
  /** Hero display title (`'你好，2027'`). */
  title: string
  /** Balanced poetic subtitle lines rendered with explicit semantic breaks. */
  lines: readonly string[]
  /** Gently breathing borderless enter button text. */
  enterPrompt: string
  /** Compact chip label shown on the Now page during the festive window. */
  replayChip: string
}

export type CeremonyEvalContext = {
  date: Date
  language: string
  prevGregorianYear: number | null
  prevLunarYear: number | null
  prevDay: string | null
  seen: ReadonlySet<string>
}

export type CeremonyDefinition = {
  id: string
  locales: CeremonyLocaleScope
  palette: CeremonyPalette
  fireworks: boolean
  particleDirection?: 'down' | 'up'
  /** Returns a payload when this occasion should auto-open as a ceremony curtain. */
  resolveAutoTrigger: (ctx: CeremonyEvalContext) => CeremonyPayload | null
  /** Returns a payload when the Now page should offer a subtle replay chip today. */
  resolveReplay: (ctx: { date: Date; language: string }) => CeremonyPayload | null
  /** Builds a preview payload regardless of calendar date (used by `?ceremony=<id>` in dev). */
  buildPreview: (ctx: { date: Date; language: string }) => CeremonyPayload
}
