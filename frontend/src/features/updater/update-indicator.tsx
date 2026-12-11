import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { CircleArrowUp01Icon } from '@hugeicons/core-free-icons'
import { Button } from '@/components/ui/button'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { TitleBarActions } from '@/features/window-chrome/title-bar'
import { downloadPercent, type UpdateSnapshot } from './types'
import { indicatorLabel } from './details'

/**
 * A title-bar button that appears only while there is something to say about
 * an update: found, downloading, or ready to install. Same size as the theme
 * toggle, next to it on the left, never expanding.
 */
export function UpdateIndicator({ snapshot, onOpen }: { snapshot: UpdateSnapshot; onOpen: () => void }) {
  useTranslation()
  const label = indicatorLabel(snapshot)
  const [lastVisible, setLastVisible] = useState<{ label: string; snapshot: UpdateSnapshot } | null>(
    label ? { label, snapshot } : null,
  )
  if (label && (lastVisible?.label !== label || lastVisible?.snapshot !== snapshot)) {
    setLastVisible({ label, snapshot })
  }
  const visible = Boolean(label)
  const display = visible && label ? { label, snapshot } : lastVisible
  if (!display) return null

  // A notify-only edition never downloads: it only ever shows the found state.
  const phase = display.snapshot.canInstall ? display.snapshot.phase : 'available'
  const percent = downloadPercent(display.snapshot)
  const iconTone = phase === 'ready'
    ? 'text-emerald-600 dark:text-emerald-400'
    : phase === 'failed'
      ? 'text-destructive'
      : 'text-sky-600 dark:text-sky-400'
  const overflowIcon = phase === 'downloading'
    ? <ProgressRing percent={percent ?? 0} />
    : <HugeiconsIcon icon={CircleArrowUp01Icon} strokeWidth={2} className={iconTone} />
  const overflowDot = phase === 'failed' ? 'bg-destructive' : phase === 'ready' ? 'bg-emerald-500' : phase === 'available' ? 'bg-sky-500' : null
  const overflowSeverity = phase === 'failed' ? 'error' : phase === 'ready' ? 'success' : 'info'

  return (
    <TitleBarActions
      side="trailing"
      order={-1}
      visible={visible}
      overflow={{
        id: 'updater',
        priority: 4,
        label: display.label,
        icon: overflowIcon,
        dot: overflowDot,
        dotSeverity: overflowSeverity,
        onSelect: onOpen,
      }}
    >
      <Tooltip>
        <TooltipTrigger
          render={(
            <Button
              variant="ghost"
              size="icon-sm"
              className={phase === 'ready' ? 'bg-emerald-500/10 hover:bg-emerald-500/15 dark:bg-emerald-400/10 dark:hover:bg-emerald-400/15' : undefined}
              aria-label={display.label}
              onClick={onOpen}
            />
          )}
        >
          {phase === 'downloading'
            ? <ProgressRing percent={percent ?? 0} />
            : (
              <span className="relative flex">
                <HugeiconsIcon icon={CircleArrowUp01Icon} strokeWidth={2} className={iconTone} />
                {phase === 'available' && (
                  <span aria-hidden className="absolute -top-0.5 -right-0.5 size-1.5 rounded-full bg-sky-500 ring-2 ring-background dark:bg-sky-400" />
                )}
              </span>
            )}
        </TooltipTrigger>
        <TooltipContent side="bottom">{display.label}</TooltipContent>
      </Tooltip>
    </TitleBarActions>
  )
}

/** A ring in the same box as the icon, filled to the download's share. No animation. */
function ProgressRing({ percent }: { percent: number }) {
  const radius = 6
  const circumference = 2 * Math.PI * radius
  return (
    <svg viewBox="0 0 16 16" aria-hidden className="size-4 -rotate-90">
      <circle cx="8" cy="8" r={radius} fill="none" strokeWidth="2" className="stroke-sky-500/20 dark:stroke-sky-400/20" />
      <circle
        cx="8" cy="8" r={radius} fill="none" strokeWidth="2" strokeLinecap="round"
        strokeDasharray={circumference}
        strokeDashoffset={circumference * (1 - Math.min(100, Math.max(0, percent)) / 100)}
        className="stroke-sky-500 dark:stroke-sky-400"
      />
    </svg>
  )
}
