import { Radio } from '@base-ui/react/radio'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  FilterHorizontalIcon,
  Layers01Icon,
  LeftToRightListBulletIcon,
  News01Icon,
  Notification03Icon,
} from '@hugeicons/core-free-icons'
import { useTranslation } from 'react-i18next'
import type { InboxView } from '@/generated/accounts'
import { RadioGroup } from '@/components/ui/radio-group'
import { t } from '@/i18n'
import { cn } from '@/lib/utils'

type InboxViewOption = {
  value: InboxView
  label: () => string
  subtitle?: () => string
  icon: typeof Layers01Icon
}

const INBOX_VIEW_OPTIONS: InboxViewOption[] = [
  {
    value: 'focused',
    label: () => t('mail:focusedInboxTitle'),
    subtitle: () => t('mail:focusedInboxSubtitle'),
    icon: Layers01Icon,
  },
  {
    value: 'split',
    label: () => t('mail:splitInboxTitle'),
    subtitle: () => t('mail:splitInboxSubtitle'),
    icon: FilterHorizontalIcon,
  },
  {
    value: 'simple',
    label: () => t('mail:classicInboxTitle'),
    subtitle: () => t('mail:classicInboxSubtitle'),
    icon: LeftToRightListBulletIcon,
  },
]

function FocusedPreview() {
  return (
    <div aria-hidden="true" className="flex h-[108px] w-full flex-col gap-1.5 px-2.5 pt-2.5 pb-4">
      <div className="flex items-center gap-1.5 rounded-[5px] bg-primary/12 px-1.5 py-1">
        <span className="size-2 shrink-0 rounded-full bg-primary" />
        <div className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span className="h-[3.5px] w-2/3 rounded-full bg-foreground/50" />
          <span className="h-[2.5px] w-full rounded-full bg-foreground/20" />
        </div>
      </div>
      <div className="flex items-center gap-1.5 px-1.5 py-0.5">
        <span className="size-2 shrink-0 rounded-full bg-amber-500" />
        <div className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span className="h-[3.5px] w-3/5 rounded-full bg-foreground/42" />
          <span className="h-[2.5px] w-11/12 rounded-full bg-foreground/15" />
        </div>
      </div>
      <div className="mt-auto flex flex-col gap-1.5 rounded-[5px] bg-muted/55 px-1.5 py-1.5">
        <div className="flex items-center gap-1.5">
          <HugeiconsIcon icon={Notification03Icon} className="size-2.5 shrink-0 text-muted-foreground" strokeWidth={2} />
          <span className="h-[3px] w-4.5 shrink-0 rounded-full bg-foreground/32" />
          <span className="size-1 shrink-0 rounded-full bg-blue-500" />
          <span className="h-[2.5px] flex-1 rounded-full bg-foreground/14" />
        </div>
        <div className="flex items-center gap-1.5">
          <HugeiconsIcon icon={News01Icon} className="size-2.5 shrink-0 text-muted-foreground" strokeWidth={2} />
          <span className="h-[3px] w-4.5 shrink-0 rounded-full bg-foreground/32" />
          <span className="size-1 shrink-0 rounded-full bg-emerald-500" />
          <span className="h-[2.5px] flex-1 rounded-full bg-foreground/14" />
        </div>
      </div>
    </div>
  )
}

function SplitPreview() {
  return (
    <div aria-hidden="true" className="flex h-[108px] w-full flex-col gap-2 px-2 pt-2.5 pb-4">
      <div className="flex items-center gap-1">
        <span className="h-3.5 w-7 rounded-full bg-primary/80" />
        <span className="h-3.5 w-6 rounded-full bg-violet-500/25" />
        <span className="h-3.5 w-6 rounded-full bg-amber-500/25" />
        <span className="h-3.5 w-5 rounded-full bg-muted" />
      </div>
      <div className="flex flex-1 flex-col justify-between px-0.5">
        {[
          { dot: 'bg-primary', w1: 'w-2/3', w2: 'w-full' },
          { dot: 'bg-violet-500', w1: 'w-3/5', w2: 'w-11/12' },
          { dot: 'bg-emerald-500', w1: 'w-1/2', w2: 'w-4/5' },
        ].map((row, idx) => (
          <div key={idx} className="flex items-center gap-1.5">
            <span className={cn('size-2 shrink-0 rounded-full', row.dot)} />
            <div className="flex min-w-0 flex-1 flex-col gap-0.5">
              <span className={cn('h-[3.5px] rounded-full bg-foreground/42', row.w1)} />
              <span className={cn('h-[2.5px] rounded-full bg-foreground/15', row.w2)} />
            </div>
          </div>
        ))}
      </div>
    </div>
  )
}

function SimplePreview() {
  const rows = [
    { dot: 'bg-blue-500', w1: 'w-2/3', w2: 'w-full' },
    { dot: 'bg-emerald-500', w1: 'w-1/2', w2: 'w-11/12' },
    { dot: 'bg-amber-500', w1: 'w-3/5', w2: 'w-5/6' },
    { dot: 'bg-blue-500', w1: 'w-7/12', w2: 'w-full' },
    { dot: 'bg-violet-500', w1: 'w-1/2', w2: 'w-4/5' },
  ]
  return (
    <div aria-hidden="true" className="flex h-[108px] w-full flex-col justify-between px-2.5 pt-3 pb-4">
      {rows.map((row, index) => (
        <div key={index} className="flex items-center gap-1.5 px-1.5">
          <span className={cn('size-2 shrink-0 rounded-full', row.dot)} />
          <div className="flex min-w-0 flex-1 flex-col gap-0.5">
            <span className={cn('h-[3.5px] rounded-full bg-foreground/40', row.w1)} />
            <span className={cn('h-[2.5px] rounded-full bg-foreground/15', row.w2)} />
          </div>
        </div>
      ))}
    </div>
  )
}

export function InboxViewCards({
  value,
  onChange,
  disabled = false,
  ariaLabel,
  className,
}: {
  value: InboxView
  onChange: (next: InboxView) => void
  disabled?: boolean
  ariaLabel: string
  className?: string
}) {
  useTranslation()
  return (
    <RadioGroup
      aria-label={ariaLabel}
      value={value}
      disabled={disabled}
      onValueChange={(next) => {
        if (next === 'focused' || next === 'split' || next === 'simple') {
          onChange(next)
        }
      }}
      className={cn('grid grid-cols-3 gap-2.5', className)}
    >
      {INBOX_VIEW_OPTIONS.map((option) => (
        <Radio.Root
          key={option.value}
          value={option.value}
          className={cn(
            'group/view flex cursor-pointer flex-col items-center rounded-xl p-1 text-center outline-none transition-colors',
            'focus-visible:ring-2 focus-visible:ring-ring',
            'disabled:cursor-not-allowed disabled:opacity-60',
          )}
        >
          <div className="relative w-full pb-3.5">
            <div
              className={cn(
                'overflow-hidden rounded-xl border-2 border-foreground/10 bg-card shadow-xs transition-colors duration-150',
                'group-hover/view:border-foreground/25',
                'group-data-checked/view:border-primary group-data-checked/view:group-hover/view:border-primary',
              )}
            >
              {option.value === 'focused' ? <FocusedPreview /> : option.value === 'split' ? <SplitPreview /> : <SimplePreview />}
            </div>
            <span
              aria-hidden="true"
              className={cn(
                'absolute bottom-0 left-1/2 flex size-7 -translate-x-1/2 items-center justify-center rounded-full border border-foreground/10 bg-background text-muted-foreground shadow-xs transition-colors duration-150',
                'group-hover/view:text-foreground',
                'group-data-checked/view:border-primary group-data-checked/view:bg-primary group-data-checked/view:text-primary-foreground',
                'group-data-checked/view:group-hover/view:border-primary group-data-checked/view:group-hover/view:bg-primary group-data-checked/view:group-hover/view:text-primary-foreground',
              )}
            >
              <HugeiconsIcon icon={option.icon} className="size-3.5" strokeWidth={2} />
            </span>
          </div>
          <span className="mt-1 text-[13px] leading-tight font-medium text-foreground/80 transition-colors duration-150 group-data-checked/view:text-foreground">
            {option.label()}
          </span>
          {option.subtitle && (
            <span className="mt-0.5 text-[11px] leading-tight text-muted-foreground">
              {option.subtitle()}
            </span>
          )}
        </Radio.Root>
      ))}
    </RadioGroup>
  )
}
