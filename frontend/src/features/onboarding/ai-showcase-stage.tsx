import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Calendar03Icon, CheckmarkCircle02Icon, LanguagesIcon, PencilEdit02Icon, Shield01Icon, SunriseIcon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { AiMark } from '@/features/ai/ai-mark'
import { useDocumentVisible } from '@/features/ai/use-document-visible'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import { cn } from '@/lib/utils'

const SCENES = ['now', 'summary', 'compose'] as const
type SceneId = (typeof SCENES)[number]
const ROTATE_MS = 5200

/**
 * Left-pane live animated AI showcase for Act 3 ("Power up AI").
 * Carries the single `.ai-border` flowing focal element on screen, rotates
 * calmly across three signature MailX AI scenarios, and pauses on hover/focus,
 * hidden tabs or reduced motion.
 */
export function AiShowcaseStage({ selfHosted }: { selfHosted: boolean }) {
  useTranslation()
  const [scene, setScene] = useState<SceneId>('now')
  const [pausedByPointer, setPausedByPointer] = useState(false)
  const visible = useDocumentVisible()
  const reducedMotion = usePrefersReducedMotion()
  const paused = pausedByPointer || !visible || reducedMotion

  useEffect(() => {
    if (paused) return
    const timer = window.setInterval(() => {
      setScene((current) => SCENES[(SCENES.indexOf(current) + 1) % SCENES.length])
    }, ROTATE_MS)
    return () => window.clearInterval(timer)
  }, [paused])

  return (
    <div className="flex flex-col gap-4">
      <div>
        <div className="flex items-center gap-2">
          <AiMark className="size-5 shrink-0" />
          <h2 className="text-xl font-semibold tracking-tight text-balance">{t('onboarding:ai.title')}</h2>
        </div>
        <p className="mt-2 text-sm leading-relaxed text-muted-foreground">
          {t(selfHosted ? 'onboarding:web.aiSubtitle' : 'onboarding:ai.subtitle')}
        </p>
      </div>

      {/* Single glowing AI focal frame */}
      <div
        role="region"
        aria-label={t('onboarding:ai.showcase.label')}
        onMouseEnter={() => setPausedByPointer(true)}
        onMouseLeave={() => setPausedByPointer(false)}
        onFocus={() => setPausedByPointer(true)}
        onBlur={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
            setPausedByPointer(false)
          }
        }}
        className="relative rounded-2xl"
      >
        <span
          aria-hidden="true"
          data-flow={!paused ? 'true' : undefined}
          className="ai-border pointer-events-none absolute inset-0 rounded-2xl opacity-85"
        />
        <div className="relative flex min-h-56 flex-col justify-between gap-4 rounded-2xl bg-background/90 p-4 shadow-xs">
          {/* Scene selector tabs */}
          <div role="tablist" aria-label={t('onboarding:ai.showcase.label')} className="flex flex-wrap gap-1.5">
            {SCENES.map((id) => {
              const active = scene === id
              return (
                <button
                  key={id}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  onClick={() => setScene(id)}
                  className={cn(
                    'rounded-full px-3 py-1 text-xs font-medium transition-colors focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring',
                    active ? 'bg-foreground text-background' : 'bg-muted/60 text-muted-foreground hover:bg-muted hover:text-foreground',
                  )}
                >
                  {t(`onboarding:ai.showcase.tabs.${id}`)}
                </button>
              )
            })}
          </div>

          {/* Animated miniature scene */}
          <div key={scene} className="flex flex-1 flex-col justify-center gap-2.5 animate-view-in-up motion-reduce:animate-none">
            {scene === 'now' && (
              <>
                <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
                  <HugeiconsIcon icon={SunriseIcon} className="size-3.5 text-amber-500" aria-hidden="true" />
                  <span>{t('onboarding:ai.showcase.now.eyebrow')}</span>
                </div>
                <p className="text-sm leading-relaxed text-foreground">
                  <AiMark className="mr-1.5 inline-block size-3.5 align-[-2px]" />
                  {t('onboarding:ai.showcase.now.briefing')}
                  <AiMark data-paused={paused ? 'true' : undefined} className="ai-caret" />
                </p>
                <div className="mt-1 flex flex-col gap-1.5">
                  <div className="self-end rounded-xl bg-muted px-3 py-1.5 text-xs text-foreground">
                    {t('onboarding:ai.showcase.now.userMessage')}
                  </div>
                  <div className="inline-flex items-center gap-1.5 text-xs text-muted-foreground">
                    <HugeiconsIcon icon={CheckmarkCircle02Icon} className="size-3.5 text-emerald-600 dark:text-emerald-400" aria-hidden="true" />
                <span>{t(selfHosted ? 'onboarding:web.toolDone' : 'onboarding:ai.showcase.now.toolDone')}</span>
                  </div>
                </div>
              </>
            )}

            {scene === 'summary' && (
              <>
                <p className="truncate text-xs font-medium text-muted-foreground">{t('onboarding:ai.showcase.summary.subject')}</p>
                <div className="rounded-xl bg-muted/50 p-3">
                  <div className="flex items-center gap-1.5 text-xs font-medium">
                    <AiMark className="size-3.5 shrink-0" />
                    <span>{t('onboarding:ai.showcase.summary.badge')}</span>
                  </div>
                  <ul className="mt-2 space-y-1 text-xs leading-relaxed text-foreground/90">
                    <li>• {t('onboarding:ai.showcase.summary.point1')}</li>
                    <li>• {t('onboarding:ai.showcase.summary.point2')}</li>
                  </ul>
                </div>
                <div className="flex items-center gap-2 rounded-xl bg-muted/45 px-3 py-2 text-xs">
                  <HugeiconsIcon icon={Calendar03Icon} className="size-3.5 shrink-0 text-primary" aria-hidden="true" />
                  <span className="min-w-0 flex-1 truncate font-medium">{t('onboarding:ai.showcase.summary.eventTitle')}</span>
                  <span className="shrink-0 font-medium text-primary">{t('onboarding:ai.showcase.summary.eventAction')}</span>
                </div>
              </>
            )}

            {scene === 'compose' && (
              <>
                <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
                  <HugeiconsIcon icon={PencilEdit02Icon} className="size-3.5" aria-hidden="true" />
                  <span>{t('onboarding:ai.showcase.compose.eyebrow')}</span>
                </div>
                <p className="rounded-xl bg-muted/45 px-3 py-2 text-xs text-muted-foreground">
                  {t('onboarding:ai.showcase.compose.note')}
                </p>
                <p className="rounded-xl bg-muted/65 px-3 py-2.5 text-xs leading-relaxed text-foreground">
                  <AiMark className="mr-1.5 inline-block size-3 align-[-1px]" />
                  {t('onboarding:ai.showcase.compose.draft')}
                </p>
                <div className="inline-flex items-center gap-1.5 self-start rounded-full bg-muted/50 px-2.5 py-1 text-[11px] text-muted-foreground">
                  <HugeiconsIcon icon={LanguagesIcon} className="size-3 shrink-0" aria-hidden="true" />
                  <span>{t('onboarding:ai.showcase.compose.translateBadge')}</span>
                </div>
              </>
            )}
          </div>
        </div>
      </div>

      {/* Privacy assurance strip */}
      <div className="flex items-center gap-2 rounded-xl bg-muted/45 px-3.5 py-2.5 text-xs text-muted-foreground">
        <HugeiconsIcon icon={Shield01Icon} strokeWidth={1.9} className="size-4 shrink-0 text-emerald-600 dark:text-emerald-400" aria-hidden="true" />
        <span>{t(selfHosted ? 'onboarding:web.aiPrivacy' : 'onboarding:ai.privacy')}</span>
      </div>
    </div>
  )
}
