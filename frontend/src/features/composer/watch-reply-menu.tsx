import { useMemo, useState, type ReactElement } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  ArrowLeft01Icon,
  ArrowRight01Icon,
  Calendar03Icon,
  Cancel01Icon,
  MailReply01Icon,
} from '@hugeicons/core-free-icons'
import type { WeekStartsOn } from '@/generated/accounts'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { dateGroupBoundaries } from '@/features/mail/date-groups'
import { localDayKey } from '@/features/mail/date-search'
import { formatFullTime, formatScheduledTime } from '@/features/mail/format'
import { cn } from '@/lib/utils'
import { t } from '@/i18n'
import {
  addDaysAtMorningOrSameTime,
  buildWatchReplyPresets,
  validateWatchReplyDate,
  type WatchReplyPresetId,
} from './watch-reply-presets'

function pad2(value: number) {
  return String(value).padStart(2, '0')
}

function toTimeInput(date: Date) {
  return `${pad2(date.getHours())}:${pad2(date.getMinutes())}`
}

function parseTimeInput(value: string): [number, number] | null {
  const match = /^(\d{2}):(\d{2})$/.exec(value.trim())
  if (!match) return null
  const hours = Number(match[1])
  const minutes = Number(match[2])
  if (hours > 23 || minutes > 59) return null
  return [hours, minutes]
}

const PRESET_LABEL_KEY = {
  in1Day: 'composer:watchReply.in1Day',
  in2Days: 'composer:watchReply.in2Days',
  in3Days: 'composer:watchReply.in3Days',
  in1Week: 'composer:watchReply.in1Week',
} as const satisfies Record<WatchReplyPresetId, string>

type WatchReplyPickerBodyProps = {
  baseDate?: Date | null
  currentUntil?: string | null
  initialMode?: 'presets' | 'custom'
  weekStartsOn?: WeekStartsOn
  onPick: (date: Date) => void
  onClear?: () => void
  onDone: () => void
}

function WatchReplyPickerBody({
  baseDate,
  currentUntil,
  initialMode = 'presets',
  weekStartsOn = 'monday',
  onPick,
  onClear,
  onDone,
}: WatchReplyPickerBodyProps) {
  const { i18n } = useTranslation()
  const [openedAt] = useState(() => new Date())
  const effectiveBase = baseDate && baseDate.getTime() > openedAt.getTime() ? baseDate : openedAt
  const initialDate = useMemo(() => {
    if (currentUntil) {
      const parsed = new Date(currentUntil)
      if (!Number.isNaN(parsed.getTime())) return parsed
    }
    return addDaysAtMorningOrSameTime(effectiveBase, 3)
  }, [currentUntil, effectiveBase])

  const [mode, setMode] = useState<'presets' | 'custom'>(initialMode)
  const [monthCursor, setMonthCursor] = useState(() => new Date(initialDate.getFullYear(), initialDate.getMonth(), 1))
  const [selectedDay, setSelectedDay] = useState(() => localDayKey(initialDate))
  const [timeText, setTimeText] = useState(() => toTimeInput(initialDate))
  const [problem, setProblem] = useState<string | null>(null)

  const presets = useMemo(() => buildWatchReplyPresets(effectiveBase), [effectiveBase])
  const locale = i18n.resolvedLanguage ?? i18n.language ?? 'zh-CN'

  const commitDate = (date: Date) => {
    const issue = validateWatchReplyDate(date, effectiveBase)
    if (issue === 'past') {
      setProblem(t('composer:watchReply.pastError'))
      return
    }
    if (issue === 'tooFar') {
      setProblem(t('composer:watchReply.tooFarError'))
      return
    }
    setProblem(null)
    onPick(date)
    onDone()
  }

  const handleApplyCustom = () => {
    const parsedTime = parseTimeInput(timeText)
    const dayParts = selectedDay.split('-').map(Number)
    if (!parsedTime || dayParts.length !== 3 || dayParts.some(Number.isNaN)) {
      setProblem(t('composer:watchReply.pastError'))
      return
    }
    const candidate = new Date(dayParts[0], dayParts[1] - 1, dayParts[2], parsedTime[0], parsedTime[1], 0, 0)
    commitDate(candidate)
  }

  const todayKey = localDayKey(effectiveBase)
  const gridYear = monthCursor.getFullYear()
  const gridMonth = monthCursor.getMonth()
  const firstOfMonth = new Date(gridYear, gridMonth, 1, 12, 0, 0, 0)
  const gridStart = new Date(dateGroupBoundaries(firstOfMonth, weekStartsOn).thisWeek)
  const monthTitle = firstOfMonth.toLocaleDateString(locale, { month: 'long', year: 'numeric' })
  const weekdayLabels = Array.from({ length: 7 }, (_, index) => {
    const day = new Date(gridStart.getFullYear(), gridStart.getMonth(), gridStart.getDate() + index, 12)
    return day.toLocaleDateString(locale, { weekday: 'narrow' })
  })
  const cells = Array.from({ length: 42 }, (_, index) => {
    const day = new Date(gridStart.getFullYear(), gridStart.getMonth(), gridStart.getDate() + index, 12)
    const key = localDayKey(day)
    return {
      key,
      dayNumber: day.getDate(),
      inMonth: day.getMonth() === gridMonth,
      past: key < todayKey,
    }
  })

  if (mode === 'presets') {
    return (
      <div className="flex flex-col gap-1">
        <div className="px-2 py-1 text-xs font-medium text-muted-foreground">
          {t('composer:watchReply.title')}
        </div>
        {presets.map((preset) => (
          <button
            key={preset.id}
            type="button"
            onClick={() => commitDate(preset.date)}
            className="flex w-full items-center justify-between gap-3 rounded-md px-2 py-1.5 text-left text-sm transition-colors hover:bg-accent hover:text-accent-foreground"
          >
            <span className="truncate">{t(PRESET_LABEL_KEY[preset.id])}</span>
            <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
              {formatScheduledTime(preset.date, openedAt)}
            </span>
          </button>
        ))}
        <button
          type="button"
          onClick={() => { setMode('custom'); setProblem(null) }}
          className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm transition-colors hover:bg-accent hover:text-accent-foreground"
        >
          <HugeiconsIcon icon={Calendar03Icon} className="size-3.5 text-muted-foreground" aria-hidden="true" />
          <span>{t('composer:watchReply.custom')}</span>
        </button>
        {onClear && (
          <button
            type="button"
            onClick={() => { onClear(); onDone() }}
            className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm text-destructive transition-colors hover:bg-destructive/10"
          >
            <HugeiconsIcon icon={Cancel01Icon} className="size-3.5" aria-hidden="true" />
            <span>{t('composer:watchReply.clear')}</span>
          </button>
        )}
      </div>
    )
  }

  return (
    <div className="flex flex-col gap-2.5 p-0.5">
      <div className="flex items-center justify-between">
        <Button
          type="button"
          variant="ghost"
          size="icon-xs"
          aria-label={t('composer:schedule.previousMonth')}
          onClick={() => setMonthCursor(new Date(gridYear, gridMonth - 1, 1))}
        >
          <HugeiconsIcon icon={ArrowLeft01Icon} className="size-3.5" />
        </Button>
        <span className="text-xs font-medium">{monthTitle}</span>
        <Button
          type="button"
          variant="ghost"
          size="icon-xs"
          aria-label={t('composer:schedule.nextMonth')}
          onClick={() => setMonthCursor(new Date(gridYear, gridMonth + 1, 1))}
        >
          <HugeiconsIcon icon={ArrowRight01Icon} className="size-3.5" />
        </Button>
      </div>
      <div className="grid grid-cols-7 gap-0.5 text-center text-[11px] text-muted-foreground">
        {weekdayLabels.map((label, idx) => (
          <span key={idx} className="py-0.5">{label}</span>
        ))}
        {cells.map((cell) => {
          const selected = cell.key === selectedDay
          return (
            <button
              key={cell.key}
              type="button"
              disabled={cell.past}
              onClick={() => { setSelectedDay(cell.key); setProblem(null) }}
              className={cn(
                'flex h-7 items-center justify-center rounded-md text-xs tabular-nums transition-colors',
                !cell.inMonth && 'text-muted-foreground/45',
                cell.past && 'cursor-not-allowed opacity-35',
                !cell.past && !selected && 'hover:bg-accent',
                selected && 'bg-primary font-medium text-primary-foreground',
              )}
            >
              {cell.dayNumber}
            </button>
          )
        })}
      </div>
      <div className="flex items-center gap-2">
        <label htmlFor="watch-reply-time-input" className="text-xs text-muted-foreground">
          {t('composer:schedule.timeLabel')}
        </label>
        <Input
          id="watch-reply-time-input"
          type="time"
          value={timeText}
          onChange={(e) => { setTimeText(e.target.value); setProblem(null) }}
          className="h-7 flex-1 text-xs tabular-nums"
        />
      </div>
      {problem && <p role="alert" className="text-xs text-destructive">{problem}</p>}
      <div className="flex items-center justify-between gap-2">
        {initialMode === 'presets' ? (
          <Button type="button" variant="ghost" size="xs" onClick={() => setMode('presets')}>
            {t('composer:schedule.backToPresets')}
          </Button>
        ) : <span />}
        <Button type="button" size="xs" onClick={handleApplyCustom}>
          {t('composer:watchReply.apply')}
        </Button>
      </div>
    </div>
  )
}

type WatchReplyMenuProps = {
  value: Date | null
  baseDate?: Date | null
  weekStartsOn?: WeekStartsOn
  disabled: boolean
  onChange: (next: Date | null) => void
}

/**
 * Composer bottom-bar control for enabling "Watch for Reply" before sending.
 */
export function WatchReplyMenu({
  value,
  baseDate,
  weekStartsOn = 'monday',
  disabled,
  onChange,
}: WatchReplyMenuProps) {
  useTranslation()
  const [open, setOpen] = useState(false)
  const shortLabel = value ? formatScheduledTime(value) : null
  const accessibleLabel = value
    ? t('composer:watchReply.current', { date: formatFullTime(value.toISOString()) })
    : t('composer:watchReply.button')

  return (
    <Popover open={open && !disabled} onOpenChange={(next) => { if (!disabled || !next) setOpen(next) }}>
      <Tooltip key={disabled ? 'disabled' : value ? 'set' : 'unset'}>
        {disabled ? (
          <TooltipTrigger
            render={<span tabIndex={0} className="inline-flex rounded-md focus-visible:ring-3 focus-visible:ring-ring/50 focus-visible:outline-none" />}
          >
            <Button
              type="button"
              variant="ghost"
              size={value ? 'sm' : 'icon-sm'}
              disabled
              aria-label={accessibleLabel}
              className={cn(
                'h-8 font-normal',
                value ? 'gap-1.5 bg-amber-500/12 px-2.5 text-sm text-amber-700 dark:bg-amber-400/15 dark:text-amber-300' : 'w-8 text-muted-foreground',
              )}
            >
              <HugeiconsIcon icon={MailReply01Icon} className="size-4 shrink-0" aria-hidden="true" />
              {shortLabel && <span className="max-w-36 truncate tabular-nums">{shortLabel}</span>}
            </Button>
          </TooltipTrigger>
        ) : (
          <TooltipTrigger
            render={
              <PopoverTrigger
                render={
                  <Button
                    type="button"
                    variant="ghost"
                    size={value ? 'sm' : 'icon-sm'}
                    data-slot="composer-watch-reply-button"
                    aria-label={accessibleLabel}
                    className={cn(
                      'h-8 font-normal',
                      value
                        ? 'gap-1.5 bg-amber-500/12 px-2.5 text-sm text-amber-700 hover:bg-amber-500/18 dark:bg-amber-400/15 dark:text-amber-300'
                        : 'w-8 text-muted-foreground',
                    )}
                  />
                }
              />
            }
          >
            <HugeiconsIcon icon={MailReply01Icon} className="size-4 shrink-0" aria-hidden="true" />
            {shortLabel && <span className="max-w-36 truncate tabular-nums">{shortLabel}</span>}
          </TooltipTrigger>
        )}
        <TooltipContent side="top">
          {value ? accessibleLabel : t('composer:watchReply.tooltip')}
        </TooltipContent>
      </Tooltip>
      <PopoverContent align="start" side="top" className="w-64 p-2">
        <WatchReplyPickerBody
          baseDate={baseDate}
          currentUntil={value ? value.toISOString() : null}
          weekStartsOn={weekStartsOn}
          onPick={(date) => onChange(date)}
          onClear={value ? () => onChange(null) : undefined}
          onDone={() => setOpen(false)}
        />
      </PopoverContent>
    </Popover>
  )
}

export type WatchReplyPopoverProps = {
  currentUntil?: string | null
  weekStartsOn?: WeekStartsOn
  disabled?: boolean
  onPick: (date: Date) => void
  onClear?: () => void
  children: ReactElement
}

export function WatchReplyPopover({
  currentUntil,
  weekStartsOn = 'monday',
  disabled = false,
  onPick,
  onClear,
  children,
}: WatchReplyPopoverProps) {
  const [open, setOpen] = useState(false)
  return (
    <Popover open={open && !disabled} onOpenChange={(next) => { if (!disabled || !next) setOpen(next) }}>
      <PopoverTrigger render={children} />
      <PopoverContent align="end" className="w-64 p-2">
        <WatchReplyPickerBody
          currentUntil={currentUntil}
          weekStartsOn={weekStartsOn}
          onPick={onPick}
          onClear={onClear}
          onDone={() => setOpen(false)}
        />
      </PopoverContent>
    </Popover>
  )
}

export type WatchReplyPickerDialogProps = {
  open: boolean
  initialMode?: 'presets' | 'custom'
  currentUntil?: string | null
  weekStartsOn?: WeekStartsOn
  onOpenChange: (open: boolean) => void
  onPick: (date: Date) => void
  onClear?: () => void
}

export function WatchReplyPickerDialog({
  open,
  initialMode = 'presets',
  currentUntil,
  weekStartsOn = 'monday',
  onOpenChange,
  onPick,
  onClear,
}: WatchReplyPickerDialogProps) {
  useTranslation()
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-xs p-4">
        <DialogHeader>
          <DialogTitle>{t('composer:watchReply.title')}</DialogTitle>
          <DialogDescription>{t('composer:watchReply.description')}</DialogDescription>
        </DialogHeader>
        <WatchReplyPickerBody
          initialMode={initialMode}
          currentUntil={currentUntil}
          weekStartsOn={weekStartsOn}
          onPick={onPick}
          onClear={onClear}
          onDone={() => onOpenChange(false)}
        />
      </DialogContent>
    </Dialog>
  )
}
