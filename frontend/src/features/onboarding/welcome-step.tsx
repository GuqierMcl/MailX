import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowRight01Icon, ComputerIcon, Shield01Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { Button } from '@/components/ui/button'
import { AiMark } from '@/features/ai/ai-mark'
import { GreetingIcon } from '@/features/now/greeting-icon'
import type { DaySegment } from '@/features/now/greeting'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import { appLogoUrl, cachedAppearance } from '@/lib/appearance'
import { cn } from '@/lib/utils'

type WelcomeStepProps = {
  selfHosted: boolean
  segment: DaySegment
  onStart: () => void
  onOpenSettings: () => void
}

/**
 * Act 1 of the Welcome Island: centered prologue with breathing logo,
 * time-of-day greeting, staggered trust pills and primary start action.
 */
export function WelcomeStep({ selfHosted, segment, onStart, onOpenSettings }: WelcomeStepProps) {
  useTranslation()
  const reducedMotion = usePrefersReducedMotion()
  const stagger = (delayMs: number) => (reducedMotion ? undefined : { animationDelay: `${delayMs}ms` })

  const pillars = [
    {
      key: 'local' as const,
      icon: <HugeiconsIcon icon={ComputerIcon} strokeWidth={1.9} className="size-4 shrink-0 text-primary/80 transition-transform duration-200 group-hover/pill:scale-110" aria-hidden="true" />,
      title: t(selfHosted ? 'onboarding:web.storageTitle' : 'onboarding:welcome.trust.local.title'),
      detail: t(selfHosted ? 'onboarding:web.storageDetail' : 'onboarding:welcome.trust.local.detail'),
    },
    {
      key: 'keychain' as const,
      icon: <HugeiconsIcon icon={Shield01Icon} strokeWidth={1.9} className="size-4 shrink-0 text-emerald-600 transition-transform duration-200 group-hover/pill:scale-110 dark:text-emerald-400" aria-hidden="true" />,
      title: t(selfHosted ? 'onboarding:web.credentialsTitle' : 'onboarding:welcome.trust.keychain.title'),
      detail: t(selfHosted ? 'onboarding:web.credentialsDetail' : 'onboarding:welcome.trust.keychain.detail'),
    },
    {
      key: 'ai' as const,
      icon: <AiMark className="size-4 shrink-0 transition-transform duration-200 group-hover/pill:scale-110" />,
      title: t('onboarding:welcome.trust.ai.title'),
      detail: t(selfHosted ? 'onboarding:web.aiDetail' : 'onboarding:welcome.trust.ai.detail'),
    },
  ]

  return (
    <div className="flex min-h-full flex-col items-center px-6 sm:px-10">
      <div aria-hidden className="min-h-6 flex-[2] sm:min-h-10" />

      <div className="mx-auto flex w-full max-w-2xl flex-col items-center text-center">
        {/* Hero brand mark with slow halo bloom and gentle breathe */}
        <div
          style={stagger(80)}
          className={cn('relative mb-6 flex items-center justify-center', !reducedMotion && 'onboarding-logo-enter')}
        >
          <span
            aria-hidden="true"
            className="startup-logo-glow pointer-events-none absolute -inset-7 rounded-full bg-foreground/[0.06] blur-2xl dark:bg-white/[0.11]"
          />
          <span
            aria-hidden="true"
            style={stagger(200)}
            className={cn(
              'pointer-events-none absolute -inset-3 rounded-full ring-1 ring-foreground/[0.07] dark:ring-white/[0.1]',
              !reducedMotion && 'onboarding-halo-bloom',
            )}
          />
          <img
            src={appLogoUrl(cachedAppearance().appIcon)}
            alt=""
            width={76}
            height={76}
            draggable={false}
            className="startup-logo-breathe relative size-[76px] drop-shadow-md"
          />
        </div>

        {/* Time-of-day eyebrow + main headline */}
        <div
          style={stagger(240)}
          className={cn('flex flex-col items-center', !reducedMotion && 'onboarding-stagger-in')}
        >
          <p className="inline-flex items-center gap-1 rounded-full bg-muted/65 px-3 py-1 text-xs font-medium text-muted-foreground">
            <GreetingIcon segment={segment} mode={reducedMotion ? 'none' : 'first'} />
            <span>{t(`now:greeting.${segment}`)}</span>
          </p>
          <h1 className="mt-4 text-3xl font-semibold tracking-tight text-balance sm:text-4xl">
            {t('onboarding:welcome.title')}
          </h1>
        </div>

        <p
          style={stagger(380)}
          className={cn(
            'mt-3 max-w-lg text-sm leading-relaxed text-muted-foreground text-balance sm:text-[15px]',
            !reducedMotion && 'onboarding-stagger-in',
          )}
        >
          {t(selfHosted ? 'onboarding:web.welcome' : 'onboarding:welcome.subtitle')}
        </p>

        {/* Staggered micro-interactive trust pills */}
        <div className="mt-8 grid w-full max-w-xl grid-cols-1 gap-2.5 sm:grid-cols-3">
          {pillars.map((pillar, index) => (
            <div
              key={pillar.key}
              style={stagger(520 + index * 110)}
              className={cn(
                'group/pill flex flex-col items-start gap-1.5 rounded-2xl bg-muted/45 px-4 py-3.5 text-left transition-transform duration-200 ease-out hover:-translate-y-0.5 hover:bg-muted/65 motion-reduce:transition-none motion-reduce:hover:translate-y-0',
                !reducedMotion && 'onboarding-stagger-in',
              )}
            >
              <div className="flex items-center gap-2">
                {pillar.icon}
                <span className="text-xs font-semibold text-foreground">{pillar.title}</span>
              </div>
              <p className="text-xs leading-relaxed text-muted-foreground">{pillar.detail}</p>
            </div>
          ))}
        </div>

        {/* Primary CTA + subtle network/settings link */}
        <div
          style={stagger(880)}
          className={cn('mt-9 flex flex-col items-center gap-3', !reducedMotion && 'onboarding-stagger-in')}
        >
          <Button
            size="lg"
            autoFocus
            onClick={onStart}
            className="group/cta h-10 gap-2 rounded-full px-7 text-sm font-medium shadow-xs"
          >
            <span>{t('onboarding:welcome.start')}</span>
            <HugeiconsIcon
              icon={ArrowRight01Icon}
              strokeWidth={2}
              className="size-4 transition-transform duration-150 group-hover/cta:translate-x-0.5 motion-reduce:transition-none"
              aria-hidden="true"
            />
          </Button>
          <button
            type="button"
            onClick={onOpenSettings}
            className="text-xs text-muted-foreground transition-colors hover:text-foreground focus-visible:rounded-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
          >
            {t('onboarding:welcome.networkSettings')}
          </button>
        </div>
      </div>

      <div aria-hidden className="min-h-8 flex-[3] sm:min-h-14" />
    </div>
  )
}
