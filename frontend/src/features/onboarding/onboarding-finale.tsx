import { useCallback, useLayoutEffect, useRef } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowRight01Icon, CheckmarkCircle02Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import type { Account } from '@/generated/accounts'
import { AiMark } from '@/features/ai/ai-mark'
import type { DaySegment } from '@/features/now/greeting'
import { GreetingIcon } from '@/features/now/greeting-icon'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import { appLogoUrl, cachedAppearance } from '@/lib/appearance'
import { cn } from '@/lib/utils'

export type OnboardingFinaleProps = {
  segment: DaySegment
  accounts: Account[]
  aiReady: boolean
  aiServiceLabel: string | null
  onFinish: () => void
}

/**
 * Curtain-call finale shown after onboarding finishes so the transition into
 * the main workbench echoes the opening ceremony instead of cutting abruptly.
 * Waits calmly until the user clicks anywhere or presses Enter/Space/Escape.
 */
export function OnboardingFinale({
  segment,
  accounts,
  aiReady,
  aiServiceLabel,
  onFinish,
}: OnboardingFinaleProps) {
  useTranslation()
  const reducedMotion = usePrefersReducedMotion()
  const doneRef = useRef(false)
  const onFinishRef = useRef(onFinish)

  useLayoutEffect(() => {
    onFinishRef.current = onFinish
  }, [onFinish])

  const triggerFinish = useCallback(() => {
    if (doneRef.current) return
    doneRef.current = true
    onFinishRef.current()
  }, [])

  useLayoutEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || event.metaKey || event.ctrlKey || event.altKey) return
      if (event.key === 'Enter' || event.key === ' ' || event.key === 'Escape') {
        event.preventDefault()
        triggerFinish()
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [triggerFinish])

  const stagger = (delayMs: number) => (reducedMotion ? undefined : { animationDelay: `${delayMs}ms` })
  const latestAccount = accounts.at(-1) ?? null
  const showAiChip = aiReady && Boolean(aiServiceLabel)
  const showReadinessPill = Boolean(latestAccount) || showAiChip

  return (
    <div
      data-slot="onboarding-finale"
      onClick={triggerFinish}
      className="flex size-full cursor-pointer select-none flex-col items-center overflow-hidden px-6 sm:px-10"
    >
      <div aria-hidden className="min-h-6 flex-[2] sm:min-h-10" />

      <div
        role="status"
        aria-live="polite"
        className="mx-auto flex w-full max-w-2xl flex-col items-center text-center"
      >
        {/* Centerpiece MailX emblem with serene or AI-tinted halo */}
        <div
          style={stagger(60)}
          className={cn('relative mb-6 flex items-center justify-center', !reducedMotion && 'onboarding-logo-enter')}
        >
          {aiReady ? (
            <>
              <span
                aria-hidden="true"
                className="onboarding-ai-halo pointer-events-none absolute -inset-8 rounded-full blur-2xl"
              />
              <span
                aria-hidden="true"
                style={stagger(160)}
                className={cn(
                  'pointer-events-none absolute -inset-3.5 rounded-full ring-1 ring-(--ai-2)/25',
                  !reducedMotion && 'onboarding-halo-bloom',
                )}
              />
            </>
          ) : (
            <>
              <span
                aria-hidden="true"
                className="startup-logo-glow pointer-events-none absolute -inset-7 rounded-full bg-foreground/[0.06] blur-2xl dark:bg-white/[0.11]"
              />
              <span
                aria-hidden="true"
                style={stagger(160)}
                className={cn(
                  'pointer-events-none absolute -inset-3 rounded-full ring-1 ring-foreground/[0.07] dark:ring-white/[0.1]',
                  !reducedMotion && 'onboarding-halo-bloom',
                )}
              />
            </>
          )}
          <img
            src={appLogoUrl(cachedAppearance().appIcon)}
            alt=""
            width={76}
            height={76}
            draggable={false}
            className="startup-logo-breathe relative size-[76px] drop-shadow-md"
          />
        </div>

        {/* Time-of-day greeting + warm finale headline */}
        <div
          style={stagger(200)}
          className={cn('flex flex-col items-center', !reducedMotion && 'onboarding-stagger-in')}
        >
          <p className="inline-flex items-center gap-1 rounded-full bg-muted/65 px-3 py-1 text-xs font-medium text-muted-foreground">
            <GreetingIcon segment={segment} mode={reducedMotion ? 'none' : 'first'} />
            <span>{t(`now:greeting.${segment}`)}</span>
          </p>
          <h1 className="mt-4 text-3xl font-semibold tracking-tight text-balance sm:text-4xl">
            {t('onboarding:finale.title')}
          </h1>
        </div>

        {/* Dynamic readiness confirmation + calm closing subtitle */}
        <div
          style={stagger(340)}
          className={cn('flex flex-col items-center', !reducedMotion && 'onboarding-stagger-in')}
        >
          {showReadinessPill && (
            <div className="mt-4 inline-flex flex-wrap items-center justify-center gap-2 rounded-full bg-muted/60 px-4 py-1.5 text-xs font-medium text-foreground shadow-2xs">
              {latestAccount && (
                <span className="inline-flex items-center gap-1.5">
                  <HugeiconsIcon
                    icon={CheckmarkCircle02Icon}
                    className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400"
                    aria-hidden="true"
                  />
                  <span>
                    {accounts.length > 1
                      ? t('onboarding:finale.accountReadyMany', { account: latestAccount.emailAddress, count: accounts.length })
                      : t('onboarding:finale.accountReady', { account: latestAccount.emailAddress })}
                  </span>
                </span>
              )}
              {latestAccount && showAiChip && (
                <span aria-hidden="true" className="text-muted-foreground/50">·</span>
              )}
              {showAiChip && (
                <span className="inline-flex items-center gap-1.5">
                  <AiMark className="size-3.5 shrink-0" />
                  <span>{t('onboarding:finale.aiReady', { service: aiServiceLabel ?? '' })}</span>
                </span>
              )}
            </div>
          )}

          <p className="mt-3.5 max-w-md text-sm leading-relaxed text-muted-foreground text-balance sm:text-[15px]">
            {t(aiReady ? 'onboarding:finale.subtitleWithAi' : 'onboarding:finale.subtitleMailOnly')}
          </p>
        </div>

        {/* Gently breathing borderless prompt to enter */}
        <div
          style={stagger(720)}
          className={cn('mt-8', !reducedMotion && 'onboarding-stagger-in')}
        >
          <button
            type="button"
            onClick={(event) => {
              event.stopPropagation()
              triggerFinish()
            }}
            className={cn(
              'group/enter inline-flex cursor-pointer items-center gap-1.5 rounded-full px-3.5 py-1.5 text-xs font-medium text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring',
              !reducedMotion && 'onboarding-prompt-breathe',
            )}
          >
            <span>{t('onboarding:finale.enterPrompt')}</span>
            <HugeiconsIcon
              icon={ArrowRight01Icon}
              strokeWidth={1.9}
              className="size-3.5 transition-transform duration-200 group-hover/enter:translate-x-0.5 motion-reduce:transition-none"
              aria-hidden="true"
            />
          </button>
        </div>
      </div>

      <div aria-hidden className="min-h-6 flex-[3] sm:min-h-10" />
    </div>
  )
}
