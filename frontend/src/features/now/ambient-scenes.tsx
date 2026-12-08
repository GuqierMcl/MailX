import { useId } from 'react'
import { cn } from '@/lib/utils'
import type { AmbientOccasion } from './ambient-occasions'
import { isClassicConcreteScene, type NowConcreteScene, type NowSeason } from './ambient-preference'
import { ClassicAmbientSceneArt } from './classic-ambient-scenes'
import type { DaySegment } from './greeting'
import { OccasionDoodleArt } from './occasion-doodles'

type SeasonPalette = {
  varsClass: string
}

const SEASON_PALETTES: Record<NowSeason, SeasonPalette> = {
  spring: {
    varsClass:
      '[--scene-a:var(--color-emerald-600)] [--scene-b:var(--color-sky-600)] [--scene-accent:var(--color-rose-400)] [--scene-glow:var(--color-emerald-200)] dark:[--scene-a:var(--color-emerald-300)] dark:[--scene-b:var(--color-sky-300)] dark:[--scene-accent:var(--color-rose-300)] dark:[--scene-glow:var(--color-emerald-500)]',
  },
  summer: {
    varsClass:
      '[--scene-a:var(--color-teal-600)] [--scene-b:var(--color-amber-500)] [--scene-accent:var(--color-rose-500)] [--scene-glow:var(--color-teal-200)] dark:[--scene-a:var(--color-teal-300)] dark:[--scene-b:var(--color-amber-200)] dark:[--scene-accent:var(--color-rose-300)] dark:[--scene-glow:var(--color-teal-500)]',
  },
  autumn: {
    varsClass:
      '[--scene-a:var(--color-amber-600)] [--scene-b:var(--color-orange-600)] [--scene-accent:var(--color-rose-500)] [--scene-glow:var(--color-amber-200)] dark:[--scene-a:var(--color-amber-300)] dark:[--scene-b:var(--color-orange-300)] dark:[--scene-accent:var(--color-rose-300)] dark:[--scene-glow:var(--color-amber-500)]',
  },
  winter: {
    varsClass:
      '[--scene-a:var(--color-sky-600)] [--scene-b:var(--color-slate-600)] [--scene-accent:var(--color-rose-500)] [--scene-glow:var(--color-sky-300)] dark:[--scene-a:var(--color-sky-300)] dark:[--scene-b:var(--color-slate-300)] dark:[--scene-accent:var(--color-rose-300)] dark:[--scene-glow:var(--color-sky-500)]',
  },
}

const MINIMAL_PALETTES: Record<DaySegment, string> = {
  earlyMorning:
    '[--sky-a:var(--color-amber-300)] [--sky-b:var(--color-rose-300)] dark:[--sky-a:var(--color-amber-500)] dark:[--sky-b:var(--color-rose-500)]',
  morning:
    '[--sky-a:var(--color-sky-300)] [--sky-b:var(--color-cyan-200)] dark:[--sky-a:var(--color-sky-500)] dark:[--sky-b:var(--color-cyan-500)]',
  noon:
    '[--sky-a:var(--color-sky-300)] [--sky-b:var(--color-teal-200)] dark:[--sky-a:var(--color-sky-500)] dark:[--sky-b:var(--color-teal-500)]',
  afternoon:
    '[--sky-a:var(--color-amber-200)] [--sky-b:var(--color-orange-300)] dark:[--sky-a:var(--color-amber-500)] dark:[--sky-b:var(--color-orange-500)]',
  evening:
    '[--sky-a:var(--color-rose-300)] [--sky-b:var(--color-violet-300)] dark:[--sky-a:var(--color-rose-500)] dark:[--sky-b:var(--color-violet-500)]',
  night:
    '[--sky-a:var(--color-indigo-300)] [--sky-b:var(--color-violet-300)] dark:[--sky-a:var(--color-indigo-500)] dark:[--sky-b:var(--color-violet-500)]',
}

export type SceneProps = {
  scene: NowConcreteScene
  segment: DaySegment
  season?: NowSeason
  occasion?: AmbientOccasion | null
  animate: boolean
  /** Compact thumbnail mode used inside Settings → Now. */
  preview?: boolean
}

/**
 * Minimalist Google-Doodle style SVG scenes for the Now page:
 * - On holidays and Chinese solar terms in automatic mode, renders dedicated seasonal artwork.
 * - Otherwise renders a restrained seasonal or pure sky accent in the upper-right whitespace.
 */
export function AmbientSceneArt({
  scene,
  segment,
  season = 'spring',
  occasion = null,
  animate,
  preview = false,
}: SceneProps) {
  if (isClassicConcreteScene(scene)) {
    return <ClassicAmbientSceneArt scene={scene} segment={segment} animate={animate} preview={preview} />
  }
  if (scene === 'seasonal' && occasion) {
    return <OccasionDoodleArt occasion={occasion} segment={segment} animate={animate} preview={preview} />
  }
  if (scene === 'minimal') {
    return <MinimalSkyArt segment={segment} animate={animate} preview={preview} />
  }
  const effectiveSeason: NowSeason = scene === 'seasonal' ? season : scene
  return (
    <SeasonalMinimalArt
      scene={scene}
      season={effectiveSeason}
      segment={segment}
      animate={animate}
      preview={preview}
    />
  )
}

function MinimalSkyArt({ segment, animate, preview }: { segment: DaySegment; animate: boolean; preview: boolean }) {
  const uid = useId().replace(/:/g, '')
  const varsClass = MINIMAL_PALETTES[segment]
  return (
    <svg
      data-slot="now-ambient-svg"
      data-scene="minimal"
      viewBox={preview ? '740 45 420 215' : '0 0 1200 720'}
      preserveAspectRatio={preview ? 'xMidYMid slice' : 'xMaxYMin slice'}
      className={cn('absolute inset-0 size-full', varsClass)}
    >
      <defs>
        <radialGradient id={`${uid}-sky`} cx="50%" cy="50%" r="50%">
          <stop offset="0%" stopColor="var(--sky-a)" stopOpacity={preview ? 0.38 : 0.14} />
          <stop offset="60%" stopColor="var(--sky-b)" stopOpacity={preview ? 0.14 : 0.05} />
          <stop offset="100%" stopColor="var(--sky-b)" stopOpacity="0" />
        </radialGradient>
      </defs>
      <circle
        cx="968"
        cy="152"
        r={preview ? 190 : 240}
        fill={`url(#${uid}-sky)`}
        className={cn(animate && 'now-ambient-breathe')}
        style={{ transformOrigin: '968px 152px' }}
      />
      <path
        d="M832,196 Q966,136 1098,178"
        fill="none"
        stroke="var(--sky-a)"
        strokeWidth="2.2"
        strokeLinecap="round"
        strokeOpacity={preview ? 0.42 : 0.24}
        className={cn(animate && 'now-ambient-drift')}
      />
    </svg>
  )
}

function CelestialBadge({ segment, animate }: { segment: DaySegment; animate: boolean }) {
  if (segment === 'night') {
    return (
      <path
        d="M1044,92 A24,24 0 1,0 1058,132 A19,19 0 1,1 1044,92 Z"
        fill="var(--scene-b)"
        fillOpacity="0.46"
        className={cn(animate && 'now-ambient-breathe')}
        style={{ transformOrigin: '1036px 114px' }}
      />
    )
  }
  return (
    <circle
      cx="1038"
      cy="112"
      r="22"
      fill="var(--scene-b)"
      fillOpacity={segment === 'earlyMorning' || segment === 'evening' ? 0.34 : 0.26}
      className={cn(animate && 'now-ambient-breathe')}
      style={{ transformOrigin: '1038px 112px' }}
    />
  )
}

function SeasonMotif({ season, animate }: { season: NowSeason; animate: boolean }) {
  switch (season) {
    case 'spring':
      return (
        <g className={cn(animate && 'now-ambient-sway')} style={{ transformOrigin: '868px 124px' }}>
          <path d="M844,116 Q924,132 1004,104" fill="none" stroke="var(--scene-a)" strokeWidth="2.8" strokeLinecap="round" strokeOpacity="0.48" />
          <ellipse cx="894" cy="148" rx="4.5" ry="10" fill="var(--scene-a)" fillOpacity="0.42" />
          <ellipse cx="944" cy="156" rx="4.5" ry="9" fill="var(--scene-a)" fillOpacity="0.36" />
          <circle cx="984" cy="128" r="7" fill="var(--scene-accent)" fillOpacity="0.52" />
        </g>
      )
    case 'summer':
      return (
        <g className={cn(animate && 'now-ambient-drift')} style={{ transformOrigin: '956px 188px' }}>
          <path d="M886,196 A68,20 0 1,0 1022,196 L954,196 Z" fill="var(--scene-a)" fillOpacity="0.28" />
          <path d="M954,142 C968,158 968,180 954,192 C940,180 940,158 954,142 Z" fill="var(--scene-accent)" fillOpacity="0.54" />
          <path d="M854,218 Q954,206 1054,218" fill="none" stroke="var(--scene-a)" strokeWidth="2" strokeLinecap="round" strokeOpacity="0.34" />
        </g>
      )
    case 'autumn':
      return (
        <g className={cn(animate && 'now-ambient-float')}>
          <path d="M944,122 C982,138 990,186 944,212 C898,186 906,138 944,122 Z" fill="var(--scene-a)" fillOpacity="0.44" />
          <path d="M944,130 L944,226" stroke="var(--scene-b)" strokeWidth="2.4" strokeLinecap="round" strokeOpacity="0.52" />
          <circle cx="1008" cy="166" r="8" fill="var(--scene-accent)" fillOpacity="0.46" />
        </g>
      )
    case 'winter':
      return (
        <g>
          <path d="M1076,144 C1008,152 946,184 878,174" fill="none" stroke="var(--scene-b)" strokeWidth="3.5" strokeLinecap="round" strokeOpacity="0.46" />
          <circle cx="916" cy="176" r="7.5" fill="var(--scene-accent)" fillOpacity="0.58" />
          <circle cx="972" cy="154" r="6" fill="var(--scene-accent)" fillOpacity="0.52" />
          <g className={cn(animate && 'now-ambient-fall')}>
            <circle cx="856" cy="116" r="2.6" fill="var(--scene-a)" fillOpacity="0.4" />
            <circle cx="932" cy="96" r="2.1" fill="var(--scene-a)" fillOpacity="0.35" />
            <circle cx="998" cy="134" r="2.4" fill="var(--scene-a)" fillOpacity="0.38" />
          </g>
        </g>
      )
  }
}

function SeasonalMinimalArt({
  scene,
  season,
  segment,
  animate,
  preview,
}: {
  scene: NowConcreteScene
  season: NowSeason
  segment: DaySegment
  animate: boolean
  preview: boolean
}) {
  const uid = useId().replace(/:/g, '')
  const palette = SEASON_PALETTES[season]
  return (
    <svg
      data-slot="now-ambient-svg"
      data-scene={scene}
      data-season={season}
      viewBox={preview ? '740 45 420 215' : '0 0 1200 720'}
      preserveAspectRatio={preview ? 'xMidYMid slice' : 'xMaxYMin slice'}
      className={cn('absolute inset-0 size-full', palette.varsClass)}
    >
      <defs>
        <radialGradient id={`${uid}-glow`} cx="50%" cy="50%" r="50%">
          <stop offset="0%" stopColor="var(--scene-glow)" stopOpacity={preview ? 0.34 : 0.12} />
          <stop offset="60%" stopColor="var(--scene-glow)" stopOpacity={preview ? 0.12 : 0.04} />
          <stop offset="100%" stopColor="var(--scene-glow)" stopOpacity="0" />
        </radialGradient>
      </defs>
      <circle cx="964" cy="154" r={preview ? 185 : 230} fill={`url(#${uid}-glow)`} />
      <CelestialBadge segment={segment} animate={animate} />
      <SeasonMotif season={season} animate={animate} />
    </svg>
  )
}
