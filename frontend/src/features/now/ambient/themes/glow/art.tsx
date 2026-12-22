import type { CSSProperties } from 'react'
import { cn } from '@/lib/utils'

export type GlowSceneId =
  | 'glowDawn'
  | 'glowMorning'
  | 'glowNoon'
  | 'glowAfternoon'
  | 'glowDusk'
  | 'glowNight'

/** `token` at `percent`, scaled by `--now-glow`, fading over transparent. */
const tint = (token: string, percent: number) =>
  `color-mix(in oklch, var(${token}) calc(${percent}% * var(--now-glow)), transparent)`

const glow = (shape: string, token: string, percent: number) =>
  `radial-gradient(${shape}, ${tint(token, percent)}, transparent 70%)`

/**
 * Restores the early Now page's soft top-of-island oklch radial color washes:
 * warm amber & rose at dawn, clear sky in the morning, soft gold at noon,
 * golden amber in the afternoon, orange & violet at dusk, and indigo & violet
 * at night. The accent color (`--primary`) runs through daylight segments;
 * every wash fades out cleanly before the content below.
 */
const GLOW_LAYERS: Record<GlowSceneId, readonly string[]> = {
  glowDawn: [
    glow('70% 55% at 12% 0%', '--color-amber-300', 30),
    glow('55% 45% at 88% 4%', '--color-rose-300', 20),
    glow('80% 50% at 50% 0%', '--primary', 8),
  ],
  glowMorning: [
    glow('65% 50% at 85% 0%', '--color-sky-300', 24),
    glow('70% 50% at 12% 0%', '--primary', 10),
  ],
  glowNoon: [
    glow('90% 45% at 50% 0%', '--color-amber-200', 16),
    glow('60% 40% at 50% 0%', '--primary', 8),
  ],
  glowAfternoon: [
    glow('65% 50% at 88% 2%', '--color-amber-300', 22),
    glow('60% 45% at 10% 0%', '--primary', 10),
  ],
  glowDusk: [
    glow('65% 50% at 90% 0%', '--color-orange-300', 22),
    glow('60% 50% at 8% 6%', '--color-violet-400', 18),
    glow('80% 45% at 50% 0%', '--primary', 8),
  ],
  glowNight: [
    glow('70% 55% at 15% 0%', '--color-indigo-500', 24),
    glow('55% 45% at 90% 8%', '--color-violet-500', 14),
    glow('80% 50% at 50% 0%', '--foreground', 5),
  ],
}

/** Compositor-only transform/opacity classes that auto-pause on blur, hide, dim, or reduced motion. */
const LAYER_CLASSES = ['now-ambient-drift', 'now-ambient-drift-slow', 'now-ambient-breathe'] as const

export function GlowAmbientSceneArt({
  scene,
  animate,
  preview = false,
}: {
  scene: GlowSceneId
  animate: boolean
  /** Compact thumbnail mode used inside Settings → Now. */
  preview?: boolean
}) {
  const layers = GLOW_LAYERS[scene]
  return (
    <div
      data-slot="now-ambient-glow"
      data-scene={scene}
      className={cn(
        'absolute inset-0 overflow-hidden',
        preview
          ? '[--now-glow:1.65] dark:[--now-glow:1.35]'
          : '[--now-glow:1] max-md:[--now-glow:0.6] dark:[--now-glow:0.75]',
      )}
    >
      {animate && !preview ? (
        layers.map((layer, index) => (
          <div
            key={index}
            data-slot="now-ambient-glow-layer"
            className={cn('absolute -inset-x-[6%] -top-[6%] bottom-0', LAYER_CLASSES[index])}
            style={{ backgroundImage: layer } satisfies CSSProperties}
          />
        ))
      ) : (
        <div
          data-slot="now-ambient-glow-static"
          className="absolute inset-0"
          style={{ backgroundImage: layers.join(', ') } satisfies CSSProperties}
        />
      )}
    </div>
  )
}
