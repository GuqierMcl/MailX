import { Fragment, useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type CSSProperties } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowRight01Icon } from '@hugeicons/core-free-icons'
import { Island } from '@/features/shell/island'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import { appLogoUrl, cachedAppearance } from '@/lib/appearance'
import { cn } from '@/lib/utils'
import { CeremonyFireworksCanvas } from './fireworks-canvas'
import type { CeremonyPayload } from './types'

/** Brief pointer-click grace period after mount so waking the window never flash-closes the greeting. */
export const CEREMONY_CLICK_GUARD_MS = 350

function useDarkClass(): boolean {
  const [dark, setDark] = useState(() => (
    typeof document !== 'undefined' ? document.documentElement.classList.contains('dark') : false
  ))
  useEffect(() => {
    if (typeof document === 'undefined' || typeof MutationObserver === 'undefined') return
    const target = document.documentElement
    const update = () => setDark(target.classList.contains('dark'))
    update()
    const observer = new MutationObserver(update)
    observer.observe(target, { attributes: true, attributeFilter: ['class'] })
    return () => observer.disconnect()
  }, [])
  return dark
}

function useWindowInactive(): boolean {
  const [hidden, setHidden] = useState(() => (typeof document !== 'undefined' ? document.hidden : false))
  const [focused, setFocused] = useState(true)
  useEffect(() => {
    if (typeof document === 'undefined') return
    const onVisibility = () => setHidden(document.hidden)
    const onFocus = () => setFocused(true)
    const onBlur = () => setFocused(document.hasFocus())
    document.addEventListener('visibilitychange', onVisibility)
    window.addEventListener('focus', onFocus)
    window.addEventListener('blur', onBlur)
    return () => {
      document.removeEventListener('visibilitychange', onVisibility)
      window.removeEventListener('focus', onFocus)
      window.removeEventListener('blur', onBlur)
    }
  }, [])
  return hidden || !focused
}

export type CeremonyStageProps = {
  payload: CeremonyPayload
  leaving?: boolean
  /** Enables ambient motion and fireworks (false when reduced-motion or Now ambient is static/off). */
  animate?: boolean
  onFinish: () => void
}

/**
 * Reusable full-island ceremony stage modeled on MailX's `OnboardingFinale`.
 * Waits calmly until the user clicks anywhere or presses Enter / Space / Escape,
 * then lifts smoothly via `onboarding-stage-leave` to unveil the live workbench.
 */
export function CeremonyStage({
  payload,
  leaving = false,
  animate = true,
  onFinish,
}: CeremonyStageProps) {
  useTranslation('now')
  const titleId = useId()
  const grad1Id = useId()
  const grad2Id = useId()
  const reducedMotion = usePrefersReducedMotion()
  const dark = useDarkClass()
  const inactive = useWindowInactive()

  const doneRef = useRef(false)
  const mountedAtRef = useRef(0)
  const onFinishRef = useRef(onFinish)
  const enterButtonRef = useRef<HTMLButtonElement | null>(null)

  useLayoutEffect(() => {
    onFinishRef.current = onFinish
  }, [onFinish])

  useEffect(() => {
    if (!leaving) doneRef.current = false
  }, [leaving])

  useEffect(() => {
    mountedAtRef.current = performance.now()
    const previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null
    enterButtonRef.current?.focus({ preventScroll: true })
    return () => {
      if (previousFocus && previousFocus.isConnected) {
        previousFocus.focus({ preventScroll: true })
      }
    }
  }, [])

  const triggerFinish = useCallback((source: 'pointer' | 'keyboard') => {
    if (doneRef.current) return
    if (source === 'pointer' && !reducedMotion && performance.now() - mountedAtRef.current < CEREMONY_CLICK_GUARD_MS) {
      return
    }
    doneRef.current = true
    onFinishRef.current()
  }, [reducedMotion])

  useLayoutEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || event.metaKey || event.ctrlKey || event.altKey) return
      if (event.key === 'Tab') {
        event.preventDefault()
        event.stopPropagation()
        enterButtonRef.current?.focus({ preventScroll: true })
        return
      }
      if (event.key === 'Enter' || event.key === ' ' || event.key === 'Escape') {
        event.preventDefault()
        event.stopPropagation()
        triggerFinish('keyboard')
      }
    }
    window.addEventListener('keydown', onKeyDown, true)
    return () => window.removeEventListener('keydown', onKeyDown, true)
  }, [triggerFinish])

  const tokens = dark ? payload.palette.dark : payload.palette.light
  const allowMotion = animate && !reducedMotion
  const stagger = (delayMs: number): CSSProperties | undefined => (
    reducedMotion ? undefined : { animationDelay: `${delayMs}ms` }
  )

  const stageVars: CSSProperties = {
    ['--ceremony-wash' as string]: tokens.stageWash,
    ['--ceremony-halo-1' as string]: tokens.halo1,
    ['--ceremony-halo-2' as string]: tokens.halo2,
    ['--ceremony-halo-3' as string]: tokens.halo3,
    ['--ceremony-accent' as string]: tokens.accent,
    ['--ceremony-accent-ring' as string]: tokens.accentRing,
    ['--ceremony-hairline' as string]: tokens.hairline,
    ['--ceremony-horizon-1' as string]: tokens.horizon1,
    ['--ceremony-horizon-2' as string]: tokens.horizon2,
    ['--ceremony-pedestal-bg' as string]: tokens.pedestalBg,
    ['--ceremony-pedestal-border' as string]: tokens.pedestalBorder,
    ['--ceremony-pedestal-shadow' as string]: tokens.pedestalShadow,
    ['--ceremony-watermark' as string]: tokens.watermarkColor,
    ['--ceremony-title-gradient' as string]: tokens.titleGradient,
  }

  return (
    <div
      data-slot="ceremony-stage"
      data-ceremony={payload.id}
      data-open={leaving ? undefined : ''}
      data-paused={!allowMotion || inactive ? 'true' : undefined}
      role="dialog"
      aria-modal="true"
      aria-labelledby={titleId}
      style={stageVars}
      onClick={() => triggerFinish('pointer')}
      className={cn(
        'absolute inset-0 z-40 flex cursor-pointer flex-col bg-sidebar px-2 pb-2 select-none',
        !reducedMotion && !leaving && 'ceremony-stage-enter',
        leaving && 'onboarding-stage-leave pointer-events-none motion-reduce:animate-none',
      )}
    >
      <Island className="relative flex min-h-0 flex-1 flex-col items-center justify-center overflow-hidden bg-background">
        {/* Atmospheric backdrop, monumental watermark, edge-to-edge horizon arcs & fireworks */}
        <div
          aria-hidden="true"
          style={{ background: 'var(--ceremony-wash)' }}
          className={cn(
            'pointer-events-none absolute inset-0 overflow-hidden',
            !reducedMotion && 'onboarding-ambient-enter',
          )}
        >
          <div
            className={cn(
              'absolute -top-[28%] -right-[12%] h-[64vw] max-h-[760px] w-[64vw] max-w-[760px] rounded-full blur-[32px]',
              allowMotion && 'ceremony-glow-drift',
            )}
            style={{ background: 'radial-gradient(circle, var(--ceremony-halo-1) 0%, transparent 68%)' }}
          />
          <div
            className={cn(
              'absolute -bottom-[30%] -left-[10%] h-[58vw] max-h-[700px] w-[58vw] max-w-[700px] rounded-full blur-[36px]',
              allowMotion && 'ceremony-glow-drift-reverse',
            )}
            style={{ background: 'radial-gradient(circle, var(--ceremony-halo-2) 0%, transparent 68%)' }}
          />
          <div
            className={cn(
              'absolute top-[14%] left-1/2 h-[42vw] max-h-[500px] w-[42vw] max-w-[500px] -translate-x-1/2 rounded-full blur-[40px]',
              allowMotion && 'ceremony-halo-breathe',
            )}
            style={{ background: 'radial-gradient(circle, var(--ceremony-halo-3) 0%, transparent 72%)' }}
          />

          <div
            data-slot="ceremony-watermark"
            className="pointer-events-none absolute inset-x-0 top-[44%] flex -translate-y-1/2 justify-center"
          >
            <span
              className={cn(
                'leading-none font-bold tracking-[-0.04em] whitespace-nowrap tabular-nums',
                !reducedMotion && 'ceremony-watermark-enter',
              )}
              style={{
                fontSize: 'clamp(160px, 26vw, 340px)',
                color: 'var(--ceremony-watermark)',
                WebkitMaskImage: 'linear-gradient(180deg, rgba(0, 0, 0, 0.95) 20%, rgba(0, 0, 0, 0.15) 100%)',
                maskImage: 'linear-gradient(180deg, rgba(0, 0, 0, 0.95) 20%, rgba(0, 0, 0, 0.15) 100%)',
              }}
            >
              {payload.watermark}
            </span>
          </div>

          {/* Edge-to-edge horizon arcs animated with clip-path (never stroke-dasharray + non-scaling-stroke) */}
          <svg
            viewBox="0 0 1200 720"
            preserveAspectRatio="none"
            className={cn('pointer-events-none absolute inset-0 size-full', !reducedMotion && 'ceremony-arc-reveal')}
          >
            <defs>
              <linearGradient id={grad1Id} x1="0%" y1="0%" x2="100%" y2="0%">
                <stop offset="0%" stopColor="var(--ceremony-horizon-1)" stopOpacity="0.62" />
                <stop offset="25%" stopColor="var(--ceremony-horizon-1)" stopOpacity="0.92" />
                <stop offset="50%" stopColor="var(--ceremony-horizon-1)" stopOpacity="1" />
                <stop offset="75%" stopColor="var(--ceremony-horizon-1)" stopOpacity="0.92" />
                <stop offset="100%" stopColor="var(--ceremony-horizon-1)" stopOpacity="0.62" />
              </linearGradient>
            </defs>
            <path
              d="M -8 608 C 240 508, 430 504, 610 552 C 815 606, 995 538, 1208 478"
              fill="none"
              stroke={`url(#${grad1Id})`}
              strokeWidth={1.15}
              vectorEffect="non-scaling-stroke"
            />
          </svg>
          <svg
            viewBox="0 0 1200 720"
            preserveAspectRatio="none"
            className={cn('pointer-events-none absolute inset-0 size-full', !reducedMotion && 'ceremony-arc-reveal-secondary')}
          >
            <defs>
              <linearGradient id={grad2Id} x1="0%" y1="0%" x2="100%" y2="0%">
                <stop offset="0%" stopColor="var(--ceremony-horizon-2)" stopOpacity="0.58" />
                <stop offset="30%" stopColor="var(--ceremony-horizon-2)" stopOpacity="0.9" />
                <stop offset="55%" stopColor="var(--ceremony-horizon-2)" stopOpacity="1" />
                <stop offset="80%" stopColor="var(--ceremony-horizon-2)" stopOpacity="0.88" />
                <stop offset="100%" stopColor="var(--ceremony-horizon-2)" stopOpacity="0.58" />
              </linearGradient>
            </defs>
            <path
              d="M -8 652 C 290 572, 505 568, 725 604 C 915 636, 1060 590, 1208 546"
              fill="none"
              stroke={`url(#${grad2Id})`}
              strokeWidth={0.95}
              vectorEffect="non-scaling-stroke"
            />
          </svg>

          {allowMotion && (
            <CeremonyFireworksCanvas
              palette={payload.palette}
              fireworks={payload.fireworks}
              particleDirection={payload.particleDirection}
              paused={inactive || leaving}
              dark={dark}
            />
          )}
        </div>

        {/* Foreground 3-tier editorial composition */}
        <div className="relative z-10 mx-auto -mt-5 flex w-full max-w-[580px] flex-col items-center px-7 text-center">
          {/* Tactile glass squircle pedestal with official MailX logo */}
          <div
            style={stagger(60)}
            className={cn('relative mb-7 flex items-center justify-center', !reducedMotion && 'onboarding-logo-enter')}
          >
            <span
              aria-hidden="true"
              className={cn(
                'pointer-events-none absolute -inset-11 rounded-full blur-[26px]',
                allowMotion && 'ceremony-halo-breathe',
              )}
              style={{ background: 'radial-gradient(circle, var(--ceremony-halo-1) 0%, var(--ceremony-halo-2) 52%, transparent 74%)' }}
            />
            <span
              aria-hidden="true"
              style={{
                ...stagger(180),
                borderColor: 'var(--ceremony-accent-ring)',
                WebkitMaskImage: 'linear-gradient(145deg, rgba(0,0,0,0.85) 0%, rgba(0,0,0,0.12) 48%, rgba(0,0,0,0.75) 100%)',
                maskImage: 'linear-gradient(145deg, rgba(0,0,0,0.85) 0%, rgba(0,0,0,0.12) 48%, rgba(0,0,0,0.75) 100%)',
              }}
              className={cn(
                'pointer-events-none absolute -inset-5 rounded-[34px] border',
                !reducedMotion && 'onboarding-halo-bloom',
              )}
            />
            <div
              className={cn(
                'relative flex size-24 items-center justify-center rounded-[26px] border backdrop-blur-md',
                allowMotion && 'startup-logo-breathe',
              )}
              style={{
                background: 'var(--ceremony-pedestal-bg)',
                borderColor: 'var(--ceremony-pedestal-border)',
                boxShadow: 'var(--ceremony-pedestal-shadow)',
              }}
            >
              <img
                src={appLogoUrl(cachedAppearance().appIcon)}
                alt=""
                width={68}
                height={68}
                draggable={false}
                className="relative size-[68px] drop-shadow-md"
              />
            </div>
          </div>

          {/* Tier 1: Editorial hairline eyebrow */}
          <div
            style={stagger(200)}
            className={cn('inline-flex items-center gap-3', !reducedMotion && 'onboarding-stagger-in')}
          >
            <span
              aria-hidden="true"
              className="h-px w-5 sm:w-8.5"
              style={{ background: 'linear-gradient(90deg, transparent, var(--ceremony-hairline))' }}
            />
            <span
              className="inline-flex items-center gap-1.5 text-xs font-medium tracking-[0.14em] uppercase tabular-nums"
              style={{ color: 'var(--ceremony-accent)' }}
            >
              <span aria-hidden="true" className="text-[10px] opacity-85">✦</span>
              <span>{payload.eyebrow}</span>
              <span aria-hidden="true" className="text-[10px] opacity-85">✦</span>
            </span>
            <span
              aria-hidden="true"
              className="h-px w-5 sm:w-8.5"
              style={{ background: 'linear-gradient(90deg, var(--ceremony-hairline), transparent)' }}
            />
          </div>

          {/* Tier 2: Hero display title */}
          <h1
            id={titleId}
            style={{
              ...stagger(280),
              fontSize: 'clamp(34px, 4.8vw, 46px)',
              backgroundImage: 'var(--ceremony-title-gradient)',
            }}
            className={cn(
              'mt-4 bg-clip-text leading-[1.18] font-semibold tracking-[0.015em] text-transparent',
              !reducedMotion && 'onboarding-stagger-in',
            )}
          >
            {payload.title}
          </h1>

          {/* Tier 3: Deliberately balanced poetic blessing */}
          <p
            style={stagger(400)}
            className={cn(
              'mt-4.5 text-[15.5px] leading-[1.85] text-muted-foreground',
              !reducedMotion && 'onboarding-stagger-in',
            )}
          >
            {payload.lines.map((line, index) => (
              <Fragment key={index}>
                {index > 0 && <br />}
                {line}
              </Fragment>
            ))}
          </p>

          {/* Calm borderless enter prompt */}
          <div
            style={stagger(700)}
            className={cn('mt-10', !reducedMotion && 'onboarding-stagger-in')}
          >
            <button
              ref={enterButtonRef}
              type="button"
              onClick={(event) => {
                event.stopPropagation()
                triggerFinish('pointer')
              }}
              className={cn(
                'group/enter inline-flex cursor-pointer items-center gap-1.5 rounded-full border border-transparent px-4.5 py-2 text-xs font-medium tracking-[0.02em] text-muted-foreground transition-colors hover:border-foreground/10 hover:bg-foreground/5 hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring',
                !reducedMotion && 'onboarding-prompt-breathe',
              )}
            >
              <span>{payload.enterPrompt}</span>
              <HugeiconsIcon
                icon={ArrowRight01Icon}
                strokeWidth={1.9}
                className="size-3.5 transition-transform duration-200 group-hover/enter:translate-x-0.5 motion-reduce:transition-none"
                aria-hidden="true"
              />
            </button>
          </div>
        </div>
      </Island>
    </div>
  )
}
