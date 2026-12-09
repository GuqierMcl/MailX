import { cn } from '@/lib/utils'

export type ClassicOccasionEffect = 'snow' | 'rain' | 'fullMoon' | 'festive'

const SNOWFLAKES: { x: number; y: number; r: number; delay: string }[] = [
  { x: 10, y: 8, r: 2.2, delay: '0s' },
  { x: 22, y: 18, r: 1.6, delay: '-5s' },
  { x: 36, y: 6, r: 2.0, delay: '-11s' },
  { x: 52, y: 14, r: 1.5, delay: '-3s' },
  { x: 68, y: 10, r: 2.3, delay: '-8s' },
  { x: 80, y: 20, r: 1.7, delay: '-15s' },
  { x: 91, y: 12, r: 2.0, delay: '-19s' },
]

const RAINDROPS: { x: number; y: number; len: number; delay: string }[] = [
  { x: 14, y: 6, len: 26, delay: '0s' },
  { x: 28, y: 14, len: 20, delay: '-4s' },
  { x: 44, y: 8, len: 24, delay: '-9s' },
  { x: 66, y: 12, len: 22, delay: '-2s' },
  { x: 82, y: 6, len: 28, delay: '-7s' },
  { x: 93, y: 16, len: 18, delay: '-12s' },
]

/** Light solar-term / holiday overlay specific to classic fine-line scenes. */
export function ClassicOccasionOverlay({ effect, animate }: { effect: ClassicOccasionEffect | null; animate: boolean }) {
  if (!effect) return null
  if (effect === 'fullMoon') {
    return (
      <div
        data-slot="now-ambient-occasion"
        className={cn(
          'absolute top-10 right-[15%] size-24 rounded-full bg-[radial-gradient(circle,color-mix(in_oklch,var(--color-amber-200)_42%,transparent)_0%,color-mix(in_oklch,var(--color-amber-300)_16%,transparent)_58%,transparent_76%)]',
          animate && 'now-ambient-breathe',
        )}
      />
    )
  }
  if (effect === 'snow') {
    return (
      <svg data-slot="now-ambient-occasion" viewBox="0 0 100 50" preserveAspectRatio="xMidYMin slice" className="absolute inset-x-0 top-0 h-80 w-full">
        {SNOWFLAKES.map((flake, index) => (
          <circle
            key={index}
            cx={flake.x}
            cy={flake.y}
            r={flake.r * 0.28}
            style={{ animationDelay: flake.delay }}
            className={cn('fill-sky-400/35 dark:fill-sky-100/40', animate && 'now-ambient-fall')}
          />
        ))}
      </svg>
    )
  }
  if (effect === 'rain') {
    return (
      <svg data-slot="now-ambient-occasion" viewBox="0 0 100 50" preserveAspectRatio="xMidYMin slice" className="absolute inset-x-0 top-0 h-80 w-full">
        {RAINDROPS.map((drop, index) => (
          <line
            key={index}
            x1={drop.x}
            y1={drop.y}
            x2={drop.x - 1.2}
            y2={drop.y + drop.len * 0.18}
            strokeWidth={0.22}
            strokeLinecap="round"
            style={{ animationDelay: drop.delay }}
            className={cn('stroke-sky-500/25 dark:stroke-sky-300/30', animate && 'now-ambient-fall')}
          />
        ))}
      </svg>
    )
  }
  return (
    <div
      data-slot="now-ambient-occasion"
      className={cn(
        'absolute inset-0 bg-[radial-gradient(50%_40%_at_80%_8%,color-mix(in_oklch,var(--color-rose-400)_16%,transparent),transparent_70%),radial-gradient(45%_35%_at_20%_12%,color-mix(in_oklch,var(--color-amber-300)_16%,transparent),transparent_70%)]',
        animate && 'now-ambient-breathe',
      )}
    />
  )
}
