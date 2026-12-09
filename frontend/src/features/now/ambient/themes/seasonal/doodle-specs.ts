import type { SolarTerm } from '../../../calendar'
import { ambientOccasionKey } from '../../occasions'
import type { AmbientOccasion, RegionalHoliday } from '../../types'

export type OccasionMotif =
  | 'plumSnow'
  | 'iceCrystal'
  | 'winterSolstice'
  | 'heavySnow'
  | 'lightSnow'
  | 'earlyWinter'
  | 'springSwallow'
  | 'springRain'
  | 'awakening'
  | 'equinoxSpring'
  | 'qingmingKite'
  | 'grainRain'
  | 'earlySummer'
  | 'wheatFull'
  | 'goldenWheat'
  | 'summerLotus'
  | 'summerFan'
  | 'summerFirefly'
  | 'autumnLeaf'
  | 'endOfHeat'
  | 'whiteDew'
  | 'equinoxAutumn'
  | 'chrysanthemum'
  | 'frostMaple'
  | 'redLantern'
  | 'eveFireworks'
  | 'skyLantern'
  | 'dragonBoat'
  | 'magpieBridge'
  | 'midAutumnMoon'
  | 'newYearSun'
  | 'celebrationRibbon'
  | 'sunburstCraft'
  | 'valentineHeart'
  | 'easterEgg'
  | 'earthGlobe'
  | 'koinobori'
  | 'harvestLeaf'
  | 'halloweenMoon'
  | 'christmasPine'
  | 'midnightSparkle'

export type OccasionAccent = 'none' | 'snow' | 'rain' | 'petals' | 'fireflies' | 'stars' | 'sparkles'

export type OccasionPalette = {
  varsClass: string
}

export type OccasionSpec = {
  key: string
  motif: OccasionMotif
  palette: OccasionPalette
  accent: OccasionAccent
}

const PALETTE_WINTER_PLUM: OccasionPalette = {
  varsClass:
    '[--doodle-a:var(--color-sky-600)] [--doodle-b:var(--color-slate-600)] [--doodle-accent:var(--color-rose-500)] [--doodle-glow:var(--color-sky-300)] dark:[--doodle-a:var(--color-sky-300)] dark:[--doodle-b:var(--color-slate-300)] dark:[--doodle-accent:var(--color-rose-300)] dark:[--doodle-glow:var(--color-sky-500)]',
}

const PALETTE_ICE: OccasionPalette = {
  varsClass:
    '[--doodle-a:var(--color-cyan-600)] [--doodle-b:var(--color-sky-700)] [--doodle-accent:var(--color-indigo-500)] [--doodle-glow:var(--color-cyan-300)] dark:[--doodle-a:var(--color-cyan-200)] dark:[--doodle-b:var(--color-sky-300)] dark:[--doodle-accent:var(--color-indigo-300)] dark:[--doodle-glow:var(--color-cyan-500)]',
}

const PALETTE_SPRING_GREEN: OccasionPalette = {
  varsClass:
    '[--doodle-a:var(--color-emerald-600)] [--doodle-b:var(--color-teal-600)] [--doodle-accent:var(--color-rose-400)] [--doodle-glow:var(--color-emerald-200)] dark:[--doodle-a:var(--color-emerald-300)] dark:[--doodle-b:var(--color-teal-300)] dark:[--doodle-accent:var(--color-rose-300)] dark:[--doodle-glow:var(--color-emerald-500)]',
}

const PALETTE_SPRING_SKY: OccasionPalette = {
  varsClass:
    '[--doodle-a:var(--color-sky-600)] [--doodle-b:var(--color-emerald-600)] [--doodle-accent:var(--color-amber-500)] [--doodle-glow:var(--color-sky-200)] dark:[--doodle-a:var(--color-sky-300)] dark:[--doodle-b:var(--color-emerald-300)] dark:[--doodle-accent:var(--color-amber-300)] dark:[--doodle-glow:var(--color-sky-500)]',
}

const PALETTE_SUMMER_LOTUS: OccasionPalette = {
  varsClass:
    '[--doodle-a:var(--color-teal-600)] [--doodle-b:var(--color-emerald-600)] [--doodle-accent:var(--color-rose-500)] [--doodle-glow:var(--color-teal-200)] dark:[--doodle-a:var(--color-teal-300)] dark:[--doodle-b:var(--color-emerald-300)] dark:[--doodle-accent:var(--color-rose-300)] dark:[--doodle-glow:var(--color-teal-500)]',
}

const PALETTE_SUMMER_GOLD: OccasionPalette = {
  varsClass:
    '[--doodle-a:var(--color-amber-600)] [--doodle-b:var(--color-lime-600)] [--doodle-accent:var(--color-orange-500)] [--doodle-glow:var(--color-amber-200)] dark:[--doodle-a:var(--color-amber-300)] dark:[--doodle-b:var(--color-lime-300)] dark:[--doodle-accent:var(--color-orange-300)] dark:[--doodle-glow:var(--color-amber-500)]',
}

const PALETTE_AUTUMN_GOLD: OccasionPalette = {
  varsClass:
    '[--doodle-a:var(--color-amber-600)] [--doodle-b:var(--color-orange-600)] [--doodle-accent:var(--color-rose-500)] [--doodle-glow:var(--color-amber-200)] dark:[--doodle-a:var(--color-amber-300)] dark:[--doodle-b:var(--color-orange-300)] dark:[--doodle-accent:var(--color-rose-300)] dark:[--doodle-glow:var(--color-amber-500)]',
}

const PALETTE_AUTUMN_DEW: OccasionPalette = {
  varsClass:
    '[--doodle-a:var(--color-slate-600)] [--doodle-b:var(--color-amber-600)] [--doodle-accent:var(--color-cyan-600)] [--doodle-glow:var(--color-slate-300)] dark:[--doodle-a:var(--color-slate-300)] dark:[--doodle-b:var(--color-amber-200)] dark:[--doodle-accent:var(--color-cyan-300)] dark:[--doodle-glow:var(--color-slate-500)]',
}

const PALETTE_FESTIVE_RED: OccasionPalette = {
  varsClass:
    '[--doodle-a:var(--color-rose-600)] [--doodle-b:var(--color-amber-500)] [--doodle-accent:var(--color-red-500)] [--doodle-glow:var(--color-rose-300)] dark:[--doodle-a:var(--color-rose-300)] dark:[--doodle-b:var(--color-amber-300)] dark:[--doodle-accent:var(--color-red-400)] dark:[--doodle-glow:var(--color-rose-500)]',
}

const PALETTE_MOONLIGHT: OccasionPalette = {
  varsClass:
    '[--doodle-a:var(--color-indigo-600)] [--doodle-b:var(--color-amber-500)] [--doodle-accent:var(--color-violet-500)] [--doodle-glow:var(--color-amber-200)] dark:[--doodle-a:var(--color-indigo-300)] dark:[--doodle-b:var(--color-amber-200)] dark:[--doodle-accent:var(--color-violet-300)] dark:[--doodle-glow:var(--color-amber-400)]',
}

const PALETTE_BLUE_CELEBRATION: OccasionPalette = {
  varsClass:
    '[--doodle-a:var(--color-blue-600)] [--doodle-b:var(--color-rose-500)] [--doodle-accent:var(--color-amber-500)] [--doodle-glow:var(--color-blue-200)] dark:[--doodle-a:var(--color-blue-300)] dark:[--doodle-b:var(--color-rose-300)] dark:[--doodle-accent:var(--color-amber-300)] dark:[--doodle-glow:var(--color-blue-500)]',
}

const PALETTE_EMERALD_FESTIVE: OccasionPalette = {
  varsClass:
    '[--doodle-a:var(--color-emerald-600)] [--doodle-b:var(--color-rose-600)] [--doodle-accent:var(--color-amber-500)] [--doodle-glow:var(--color-emerald-200)] dark:[--doodle-a:var(--color-emerald-300)] dark:[--doodle-b:var(--color-rose-300)] dark:[--doodle-accent:var(--color-amber-300)] dark:[--doodle-glow:var(--color-emerald-500)]',
}

/** Exhaustive minimalist Google-Doodle specs for all 24 Chinese solar terms. */
export const SOLAR_TERM_DOODLES: Record<SolarTerm, OccasionSpec> = {
  xiaohan: { key: 'solarTerm:xiaohan', motif: 'iceCrystal', palette: PALETTE_ICE, accent: 'snow' },
  dahan: { key: 'solarTerm:dahan', motif: 'plumSnow', palette: PALETTE_WINTER_PLUM, accent: 'snow' },
  lichun: { key: 'solarTerm:lichun', motif: 'springSwallow', palette: PALETTE_SPRING_GREEN, accent: 'petals' },
  yushui: { key: 'solarTerm:yushui', motif: 'springRain', palette: PALETTE_SPRING_SKY, accent: 'rain' },
  jingzhe: { key: 'solarTerm:jingzhe', motif: 'awakening', palette: PALETTE_SPRING_GREEN, accent: 'sparkles' },
  chunfen: { key: 'solarTerm:chunfen', motif: 'equinoxSpring', palette: PALETTE_SPRING_SKY, accent: 'petals' },
  qingming: { key: 'solarTerm:qingming', motif: 'qingmingKite', palette: PALETTE_SPRING_SKY, accent: 'rain' },
  guyu: { key: 'solarTerm:guyu', motif: 'grainRain', palette: PALETTE_SPRING_GREEN, accent: 'rain' },
  lixia: { key: 'solarTerm:lixia', motif: 'earlySummer', palette: PALETTE_SUMMER_LOTUS, accent: 'none' },
  xiaoman: { key: 'solarTerm:xiaoman', motif: 'wheatFull', palette: PALETTE_SUMMER_GOLD, accent: 'none' },
  mangzhong: { key: 'solarTerm:mangzhong', motif: 'goldenWheat', palette: PALETTE_SUMMER_GOLD, accent: 'sparkles' },
  xiazhi: { key: 'solarTerm:xiazhi', motif: 'summerLotus', palette: PALETTE_SUMMER_LOTUS, accent: 'sparkles' },
  xiaoshu: { key: 'solarTerm:xiaoshu', motif: 'summerFan', palette: PALETTE_SUMMER_LOTUS, accent: 'none' },
  dashu: { key: 'solarTerm:dashu', motif: 'summerFirefly', palette: PALETTE_SUMMER_LOTUS, accent: 'fireflies' },
  liqiu: { key: 'solarTerm:liqiu', motif: 'autumnLeaf', palette: PALETTE_AUTUMN_GOLD, accent: 'none' },
  chushu: { key: 'solarTerm:chushu', motif: 'endOfHeat', palette: PALETTE_AUTUMN_GOLD, accent: 'none' },
  bailu: { key: 'solarTerm:bailu', motif: 'whiteDew', palette: PALETTE_AUTUMN_DEW, accent: 'sparkles' },
  qiufen: { key: 'solarTerm:qiufen', motif: 'equinoxAutumn', palette: PALETTE_AUTUMN_GOLD, accent: 'none' },
  hanlu: { key: 'solarTerm:hanlu', motif: 'chrysanthemum', palette: PALETTE_AUTUMN_GOLD, accent: 'none' },
  shuangjiang: { key: 'solarTerm:shuangjiang', motif: 'frostMaple', palette: PALETTE_AUTUMN_GOLD, accent: 'petals' },
  lidong: { key: 'solarTerm:lidong', motif: 'earlyWinter', palette: PALETTE_AUTUMN_DEW, accent: 'none' },
  xiaoxue: { key: 'solarTerm:xiaoxue', motif: 'lightSnow', palette: PALETTE_ICE, accent: 'snow' },
  daxue: { key: 'solarTerm:daxue', motif: 'heavySnow', palette: PALETTE_ICE, accent: 'snow' },
  dongzhi: { key: 'solarTerm:dongzhi', motif: 'winterSolstice', palette: PALETTE_WINTER_PLUM, accent: 'snow' },
}

/** Exhaustive minimalist Google-Doodle specs for regional and traditional holidays. */
export const HOLIDAY_DOODLES: Record<RegionalHoliday, OccasionSpec> = {
  newYear: { key: 'holiday:newYear', motif: 'newYearSun', palette: PALETTE_FESTIVE_RED, accent: 'sparkles' },
  springFestivalEve: { key: 'holiday:springFestivalEve', motif: 'eveFireworks', palette: PALETTE_FESTIVE_RED, accent: 'sparkles' },
  springFestival: { key: 'holiday:springFestival', motif: 'redLantern', palette: PALETTE_FESTIVE_RED, accent: 'sparkles' },
  lantern: { key: 'holiday:lantern', motif: 'skyLantern', palette: PALETTE_FESTIVE_RED, accent: 'stars' },
  dragonBoat: { key: 'holiday:dragonBoat', motif: 'dragonBoat', palette: PALETTE_SUMMER_LOTUS, accent: 'none' },
  qixi: { key: 'holiday:qixi', motif: 'magpieBridge', palette: PALETTE_MOONLIGHT, accent: 'stars' },
  midAutumn: { key: 'holiday:midAutumn', motif: 'midAutumnMoon', palette: PALETTE_MOONLIGHT, accent: 'stars' },
  doubleNinth: { key: 'holiday:doubleNinth', motif: 'chrysanthemum', palette: PALETTE_AUTUMN_GOLD, accent: 'none' },
  nationalDayCN: { key: 'holiday:nationalDayCN', motif: 'celebrationRibbon', palette: PALETTE_FESTIVE_RED, accent: 'sparkles' },
  laborDay: { key: 'holiday:laborDay', motif: 'sunburstCraft', palette: PALETTE_AUTUMN_GOLD, accent: 'sparkles' },
  valentine: { key: 'holiday:valentine', motif: 'valentineHeart', palette: PALETTE_FESTIVE_RED, accent: 'petals' },
  easter: { key: 'holiday:easter', motif: 'easterEgg', palette: PALETTE_SPRING_GREEN, accent: 'petals' },
  earthDay: { key: 'holiday:earthDay', motif: 'earthGlobe', palette: PALETTE_SPRING_SKY, accent: 'none' },
  childrenDayJP: { key: 'holiday:childrenDayJP', motif: 'koinobori', palette: PALETTE_BLUE_CELEBRATION, accent: 'none' },
  canadaDay: { key: 'holiday:canadaDay', motif: 'frostMaple', palette: PALETTE_FESTIVE_RED, accent: 'sparkles' },
  independenceDayUS: { key: 'holiday:independenceDayUS', motif: 'celebrationRibbon', palette: PALETTE_BLUE_CELEBRATION, accent: 'stars' },
  bastilleDay: { key: 'holiday:bastilleDay', motif: 'celebrationRibbon', palette: PALETTE_BLUE_CELEBRATION, accent: 'sparkles' },
  germanUnityDay: { key: 'holiday:germanUnityDay', motif: 'celebrationRibbon', palette: PALETTE_AUTUMN_GOLD, accent: 'sparkles' },
  thanksgivingCA: { key: 'holiday:thanksgivingCA', motif: 'harvestLeaf', palette: PALETTE_AUTUMN_GOLD, accent: 'none' },
  thanksgivingUS: { key: 'holiday:thanksgivingUS', motif: 'harvestLeaf', palette: PALETTE_AUTUMN_GOLD, accent: 'none' },
  halloween: { key: 'holiday:halloween', motif: 'halloweenMoon', palette: PALETTE_MOONLIGHT, accent: 'stars' },
  christmas: { key: 'holiday:christmas', motif: 'christmasPine', palette: PALETTE_EMERALD_FESTIVE, accent: 'snow' },
  newYearEve: { key: 'holiday:newYearEve', motif: 'midnightSparkle', palette: PALETTE_MOONLIGHT, accent: 'sparkles' },
  australiaDay: { key: 'holiday:australiaDay', motif: 'sunburstCraft', palette: PALETTE_BLUE_CELEBRATION, accent: 'stars' },
  singaporeNationalDay: { key: 'holiday:singaporeNationalDay', motif: 'celebrationRibbon', palette: PALETTE_FESTIVE_RED, accent: 'stars' },
  indiaIndependenceDay: { key: 'holiday:indiaIndependenceDay', motif: 'celebrationRibbon', palette: PALETTE_SUMMER_GOLD, accent: 'sparkles' },
}

export function resolveOccasionSpec(occasion: AmbientOccasion): OccasionSpec {
  const spec = occasion.kind === 'holiday' ? HOLIDAY_DOODLES[occasion.holiday] : SOLAR_TERM_DOODLES[occasion.term]
  return { ...spec, key: ambientOccasionKey(occasion) }
}
