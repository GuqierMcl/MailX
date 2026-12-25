import { useMemo, useState, type ReactElement } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  ArrowLeft01Icon,
  ArrowRight01Icon,
  Bookmark02Icon,
  Calendar03Icon,
  Cancel01Icon,
  Clock01Icon,
  InboxIcon,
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
import { cn } from '@/lib/utils'
import { t } from '@/i18n'
import { dateGroupBoundaries } from './date-groups'
import { localDayKey } from './date-search'
import { formatFullTime, formatScheduledTime } from './format'
import { atLocalTime, buildSnoozePresets, snoozePresetLabelKey, validateSnoozeDate } from './snooze-presets'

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

type PickerBodyProps = {
  initialMode?: 'presets' | 'custom'
  currentUntil?: string | null
  isSetAside?: boolean
  weekStartsOn?: WeekStartsOn
  onPick: (date: Date) => void
  onUnsnooze?: () => void
  onSetAside?: () => void
  onUnsetAside?: () => void
  onDone: () => void
}

function SnoozePickerBody({
  initialMode = 'presets',
  currentUntil,
  isSetAside = false,
  weekStartsOn = 'monday',
  onPick,
  onUnsnooze,
  onSetAside,
  onUnsetAside,
  onDone,
}: PickerBodyProps) {
  const { i18n } = useTranslation()
  const [openedAt] = useState(() => new Date())
  const initialDate = useMemo(() => {
    if (currentUntil) {
      const parsed = new Date(currentUntil)
      if (!Number.isNaN(parsed.getTime())) return parsed
    }
    return atLocalTime(openedAt, 1, 9, 0)
  }, [currentUntil, openedAt])
  const [mode, setMode] = useState<'presets' | 'custom'>(initialMode)
  const [monthCursor, setMonthCursor] = useState(() => new Date(initialDate.getFullYear(), initialDate.getMonth(), 1))
  const [selectedDay, setSelectedDay] = useState(() => localDayKey(initialDate))
  const [timeText, setTimeText] = useState(() => toTimeInput(initialDate))
  const [problem, setProblem] = useState<string | null>(null)

  const presets = useMemo(() => buildSnoozePresets(openedAt), [openedAt])
  const locale = i18n.resolvedLanguage ?? i18n.language ?? 'zh-CN'

  const commitDate = (date: Date) => {
    const issue = validateSnoozeDate(date)
    if (issue === 'past') {
      setProblem(t('mail:snoozePastError'))
      return
    }
    if (issue === 'tooFar') {
      setProblem(t('mail:snoozeTooFarError'))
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
      setProblem(t('mail:snoozePastError'))
      return
    }
    const candidate = new Date(dayParts[0], dayParts[1] - 1, dayParts[2], parsedTime[0], parsedTime[1], 0, 0)
    commitDate(candidate)
  }

  const todayKey = localDayKey(openedAt)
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
      day,
      dayNumber: day.getDate(),
      inMonth: day.getMonth() === gridMonth,
      past: key < todayKey,
    }
  })

  if (mode === 'presets') {
    return (
      <div className="flex flex-col gap-0.5">
        <div className="px-2 py-1 text-xs font-medium text-muted-foreground">
          {t('mail:snoozeUntilTitle')}
        </div>
        {presets.map((preset) => (
          <button
            key={preset.id}
            type="button"
            onClick={() => commitDate(preset.date)}
            className="flex w-full items-center justify-between gap-3 rounded-md px-2 py-1.5 text-left text-sm transition-colors hover:bg-muted focus-visible:bg-muted focus-visible:outline-none"
          >
            <span>{t(snoozePresetLabelKey(preset.id))}</span>
            <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
              {formatScheduledTime(preset.date, openedAt)}
            </span>
          </button>
        ))}
        <button
          type="button"
          onClick={() => {
            setProblem(null)
            setMode('custom')
          }}
          className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm transition-colors hover:bg-muted focus-visible:bg-muted focus-visible:outline-none"
        >
          <HugeiconsIcon icon={Calendar03Icon} className="size-4 text-muted-foreground" aria-hidden="true" />
          <span>{t('mail:snoozeCustom')}</span>
        </button>
        {!isSetAside && onSetAside && (
          <>
            <div className="my-1 h-px bg-border/60" role="separator" />
            <button
              type="button"
              onClick={() => {
                onSetAside()
                onDone()
              }}
              className="flex w-full items-center justify-between gap-3 rounded-md px-2 py-1.5 text-left text-sm transition-colors hover:bg-muted focus-visible:bg-muted focus-visible:outline-none"
            >
              <span className="flex items-center gap-2">
                <HugeiconsIcon icon={Bookmark02Icon} className="size-4 text-muted-foreground" aria-hidden="true" />
                <span>{t('mail:setAside')}</span>
              </span>
              <span className="shrink-0 text-xs text-muted-foreground">
                {t('mail:setAsideNoReminder')}
              </span>
            </button>
          </>
        )}
        {isSetAside && onUnsetAside && (
          <>
            <div className="my-1 h-px bg-border/60" role="separator" />
            <button
              type="button"
              onClick={() => {
                onUnsetAside()
                onDone()
              }}
              className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm transition-colors hover:bg-muted focus-visible:bg-muted focus-visible:outline-none"
            >
              <HugeiconsIcon icon={InboxIcon} className="size-4 text-muted-foreground" aria-hidden="true" />
              <span>{t('mail:unsetAside')}</span>
            </button>
          </>
        )}
        {onUnsnooze && currentUntil && (
          <button
            type="button"
            onClick={() => {
              onUnsnooze()
              onDone()
            }}
            className="mt-1 flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm text-destructive transition-colors hover:bg-destructive/10 focus-visible:bg-destructive/10 focus-visible:outline-none"
          >
            <HugeiconsIcon icon={Cancel01Icon} className="size-4" aria-hidden="true" />
            <span>{t('mail:unsnooze')}</span>
          </button>
        )}
        {problem && <p role="alert" className="px-2 pt-1 text-xs text-destructive">{problem}</p>}
      </div>
    )
  }

  return (
    <div className="flex flex-col gap-2.5 p-1">
      <div className="flex items-center justify-between gap-1">
        {initialMode === 'presets' ? (
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            aria-label={t('mail:snoozeBackToPresets')}
            onClick={() => {
              setProblem(null)
              setMode('presets')
            }}
          >
            <HugeiconsIcon icon={ArrowLeft01Icon} className="size-3.5" aria-hidden="true" />
          </Button>
        ) : <span className="w-6" />}
        <span className="text-xs font-medium">{monthTitle}</span>
        <div className="flex items-center gap-0.5">
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            aria-label={t('mail:previousMonth')}
            onClick={() => setMonthCursor(new Date(gridYear, gridMonth - 1, 1))}
          >
            <HugeiconsIcon icon={ArrowLeft01Icon} className="size-3.5" aria-hidden="true" />
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            aria-label={t('mail:nextMonth')}
            onClick={() => setMonthCursor(new Date(gridYear, gridMonth + 1, 1))}
          >
            <HugeiconsIcon icon={ArrowRight01Icon} className="size-3.5" aria-hidden="true" />
          </Button>
        </div>
      </div>

      <div className="grid grid-cols-7 gap-0.5 text-center">
        {weekdayLabels.map((label, index) => (
          <div key={index} className="py-0.5 text-[11px] font-medium text-muted-foreground">
            {label}
          </div>
        ))}
        {cells.map((cell) => {
          const selected = cell.key === selectedDay
          const isToday = cell.key === todayKey
          const fullDateLabel = cell.day.toLocaleDateString(locale, {
            year: 'numeric',
            month: 'long',
            day: 'numeric',
            weekday: 'long',
          })
          return (
            <button
              key={cell.key}
              type="button"
              disabled={cell.past}
              aria-label={fullDateLabel}
              aria-pressed={selected}
              aria-current={isToday ? 'date' : undefined}
              onClick={() => {
                setSelectedDay(cell.key)
                setProblem(null)
              }}
              className={cn(
                'flex h-7 w-full items-center justify-center rounded-md text-xs tabular-nums transition-colors',
                cell.past && 'cursor-not-allowed text-muted-foreground/35',
                !cell.past && !selected && 'hover:bg-muted',
                !cell.inMonth && !cell.past && !selected && 'text-muted-foreground',
                selected && 'bg-primary font-medium text-primary-foreground',
              )}
            >
              {cell.dayNumber}
            </button>
          )
        })}
      </div>

      <div className="flex items-center gap-2">
        <label className="text-xs text-muted-foreground" htmlFor="snooze-custom-time">
          {t('mail:snoozeTimeLabel')}
        </label>
        <Input
          id="snooze-custom-time"
          type="time"
          value={timeText}
          onChange={(event) => {
            setTimeText(event.target.value)
            setProblem(null)
          }}
          onKeyDown={(event) => {
            if (event.key === 'Enter') {
              event.preventDefault()
              handleApplyCustom()
            }
          }}
          className="h-8 flex-1 text-xs tabular-nums"
        />
      </div>

      {problem && <p role="alert" className="text-xs text-destructive">{problem}</p>}

      <div className="flex items-center justify-end gap-1.5">
        <Button type="button" variant="ghost" size="sm" onClick={onDone}>
          {t('mail:cancel')}
        </Button>
        <Button type="button" size="sm" onClick={handleApplyCustom}>
          {t('mail:snoozeConfirm')}
        </Button>
      </div>
    </div>
  )
}

export type SnoozePopoverProps = {
  disabled?: boolean
  tip?: string
  label?: string
  currentUntil?: string | null
  isSetAside?: boolean
  weekStartsOn?: WeekStartsOn
  onPick: (date: Date) => void
  onUnsnooze?: () => void
  onSetAside?: () => void
  onUnsetAside?: () => void
  open?: boolean
  onOpenChange?: (open: boolean) => void
  align?: 'start' | 'center' | 'end'
  /** Custom labeled trigger (rendered directly as `PopoverTrigger`, without redundant tooltip). */
  trigger?: ReactElement
  buttonSize?: 'icon' | 'icon-sm' | 'icon-xs'
  buttonClassName?: string
}

/**
 * Toolbar snooze button with one-click preset popover and inline
 * custom date-time calendar.
 */
export function SnoozePopover({
  disabled = false,
  tip,
  label,
  currentUntil,
  isSetAside = false,
  weekStartsOn = 'monday',
  onPick,
  onUnsnooze,
  onSetAside,
  onUnsetAside,
  open: controlledOpen,
  onOpenChange,
  align = 'end',
  trigger,
  buttonSize = 'icon',
  buttonClassName,
}: SnoozePopoverProps) {
  useTranslation()
  const [uncontrolledOpen, setUncontrolledOpen] = useState(false)
  const open = controlledOpen ?? uncontrolledOpen
  const setOpen = (next: boolean) => {
    if (disabled && next) return
    if (controlledOpen === undefined) setUncontrolledOpen(next)
    onOpenChange?.(next)
  }

  const active = Boolean(currentUntil || isSetAside)
  const accessibleLabel = label ?? (currentUntil ? t('mail:snoozeChange') : isSetAside ? t('mail:setAsideActiveTip') : t('mail:snooze'))
  const tooltipText = tip ?? (currentUntil ? t('mail:snoozedUntilTip', { time: formatFullTime(currentUntil) }) : isSetAside ? t('mail:setAsideActiveTip') : accessibleLabel)

  return (
    <Popover open={open && !disabled} onOpenChange={setOpen}>
      {trigger ? (
        <PopoverTrigger render={trigger} />
      ) : (
        <Tooltip key={disabled ? 'disabled' : active ? 'set' : 'unset'}>
          {disabled ? (
            <TooltipTrigger render={<span tabIndex={0} className="inline-flex rounded-md focus-visible:ring-3 focus-visible:ring-ring/50 focus-visible:outline-none" />}>
              <Button
                type="button"
                variant="ghost"
                size={buttonSize}
                disabled
                aria-label={accessibleLabel}
                className={cn(active && 'text-primary hover:text-primary', buttonClassName)}
                onClick={(event) => event.stopPropagation()}
              >
                <HugeiconsIcon icon={Clock01Icon} />
              </Button>
            </TooltipTrigger>
          ) : (
            <TooltipTrigger
              render={(
                <PopoverTrigger
                  render={(
                    <Button
                      type="button"
                      variant="ghost"
                      size={buttonSize}
                      aria-label={accessibleLabel}
                      className={cn(active && 'text-primary hover:text-primary', buttonClassName)}
                      onClick={(event) => event.stopPropagation()}
                    />
                  )}
                />
              )}
            >
              <HugeiconsIcon icon={Clock01Icon} />
            </TooltipTrigger>
          )}
          <TooltipContent>{tooltipText}</TooltipContent>
        </Tooltip>
      )}
      <PopoverContent
        align={align}
        className="w-64 p-1.5"
        onClick={(event) => event.stopPropagation()}
      >
        {open && (
          <SnoozePickerBody
            currentUntil={currentUntil}
            isSetAside={isSetAside}
            weekStartsOn={weekStartsOn}
            onPick={onPick}
            onUnsnooze={onUnsnooze}
            onSetAside={onSetAside}
            onUnsetAside={onUnsetAside}
            onDone={() => setOpen(false)}
          />
        )}
      </PopoverContent>
    </Popover>
  )
}

export type SnoozePickerDialogProps = {
  open: boolean
  initialMode?: 'presets' | 'custom'
  currentUntil?: string | null
  isSetAside?: boolean
  weekStartsOn?: WeekStartsOn
  count?: number
  onOpenChange: (open: boolean) => void
  onPick: (date: Date) => void
  onUnsnooze?: () => void
  onSetAside?: () => void
  onUnsetAside?: () => void
}

/**
 * Standalone snooze dialog opened by keyboard shortcut `B`, swipe action,
 * command palette, context-menu "Custom…", or overflow `···` "Custom…".
 */
export function SnoozePickerDialog({
  open,
  initialMode = 'presets',
  currentUntil,
  isSetAside = false,
  weekStartsOn = 'monday',
  count = 1,
  onOpenChange,
  onPick,
  onUnsnooze,
  onSetAside,
  onUnsetAside,
}: SnoozePickerDialogProps) {
  useTranslation()
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="w-76 p-4">
        <DialogHeader>
          <DialogTitle className="text-sm font-semibold">
            {count > 1 ? t('mail:snoozeBatchTitle', { count }) : t('mail:snooze')}
          </DialogTitle>
          <DialogDescription className="sr-only">
            {t('mail:snoozeUntilTitle')}
          </DialogDescription>
        </DialogHeader>
        {open && (
          <SnoozePickerBody
            initialMode={initialMode}
            currentUntil={currentUntil}
            isSetAside={isSetAside}
            weekStartsOn={weekStartsOn}
            onPick={onPick}
            onUnsnooze={onUnsnooze}
            onSetAside={onSetAside}
            onUnsetAside={onUnsetAside}
            onDone={() => onOpenChange(false)}
          />
        )}
      </DialogContent>
    </Dialog>
  )
}
