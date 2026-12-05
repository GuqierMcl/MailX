import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowLeft01Icon, ArrowRight01Icon, Calendar03Icon, Clock01Icon } from '@hugeicons/core-free-icons'
import type { WeekStartsOn } from '@/generated/accounts'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { dateGroupBoundaries } from '@/features/mail/date-groups'
import { localDayKey } from '@/features/mail/date-search'
import { formatFullTime, formatScheduledTime } from '@/features/mail/format'
import { cn } from '@/lib/utils'
import { atLocalTime, buildSchedulePresets, validateScheduleDate } from './schedule-presets'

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

type ScheduleSendMenuProps = {
  value: Date | null
  weekStartsOn?: WeekStartsOn
  disabled: boolean
  onChange: (next: Date | null) => void
}

/**
 * Composer bottom-bar control for choosing a future send time.
 * Unset: icon-only button with global-delay tooltip. Set: compact pill showing the chosen time.
 */
export function ScheduleSendMenu({ value, weekStartsOn = 'monday', disabled, onChange }: ScheduleSendMenuProps) {
  const { t, i18n } = useTranslation('composer')
  const [open, setOpen] = useState(false)
  const [mode, setMode] = useState<'presets' | 'custom'>('presets')
  const [openedAt, setOpenedAt] = useState(() => new Date())
  const [monthCursor, setMonthCursor] = useState(() => new Date())
  const [selectedDay, setSelectedDay] = useState(() => localDayKey(new Date()))
  const [timeText, setTimeText] = useState('09:00')
  const [problem, setProblem] = useState<string | null>(null)

  const presets = useMemo(() => buildSchedulePresets(openedAt), [openedAt])
  const locale = i18n.resolvedLanguage ?? i18n.language ?? 'zh-CN'

  const handleOpenChange = (next: boolean) => {
    if (disabled && next) return
    setOpen(next)
    if (next) {
      const now = new Date()
      setOpenedAt(now)
      setMode('presets')
      setProblem(null)
      const seed = value ?? atLocalTime(now, 1, 9, 0)
      setMonthCursor(new Date(seed.getFullYear(), seed.getMonth(), 1))
      setSelectedDay(localDayKey(seed))
      setTimeText(toTimeInput(seed))
    }
  }

  const handlePick = (date: Date) => {
    const issue = validateScheduleDate(date)
    if (issue === 'past') {
      setProblem(t('schedule.pastError'))
      return
    }
    if (issue === 'tooFar') {
      setProblem(t('schedule.tooFarError'))
      return
    }
    setProblem(null)
    onChange(date)
    setOpen(false)
  }

  const handleApplyCustom = () => {
    const parsedTime = parseTimeInput(timeText)
    const dayParts = selectedDay.split('-').map(Number)
    if (!parsedTime || dayParts.length !== 3 || dayParts.some(Number.isNaN)) {
      setProblem(t('schedule.pastError'))
      return
    }
    const candidate = new Date(dayParts[0], dayParts[1] - 1, dayParts[2], parsedTime[0], parsedTime[1], 0, 0)
    handlePick(candidate)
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
      dayNumber: day.getDate(),
      inMonth: day.getMonth() === gridMonth,
      past: key < todayKey,
    }
  })

  const shortLabel = value ? formatScheduledTime(value, openedAt) : null
  const accessibleLabel = value ? t('schedule.current', { date: formatFullTime(value.toISOString()) }) : t('schedule.button')

  return (
    <Popover open={open && !disabled} onOpenChange={handleOpenChange}>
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
                value ? 'gap-1.5 bg-primary/10 px-2.5 text-sm text-primary' : 'w-8 text-muted-foreground',
              )}
            >
              <HugeiconsIcon icon={Clock01Icon} className="size-4 shrink-0" aria-hidden="true" />
              {shortLabel && <span className="max-w-36 truncate tabular-nums">{shortLabel}</span>}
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
                    size={value ? 'sm' : 'icon-sm'}
                    aria-label={accessibleLabel}
                    className={cn(
                      'h-8 font-normal',
                      value
                        ? 'gap-1.5 bg-primary/10 px-2.5 text-sm text-primary hover:bg-primary/15 hover:text-primary'
                        : 'w-8 text-muted-foreground hover:text-foreground',
                    )}
                  />
                )}
              />
            )}
          >
            <HugeiconsIcon icon={Clock01Icon} className="size-4 shrink-0" aria-hidden="true" />
            {shortLabel && <span className="max-w-36 truncate tabular-nums">{shortLabel}</span>}
          </TooltipTrigger>
        )}
        <TooltipContent>{accessibleLabel}</TooltipContent>
      </Tooltip>

      <PopoverContent
        side="top"
        align="start"
        aria-label={t('schedule.title')}
        className="w-72 gap-2 p-2.5"
      >
        {mode === 'presets' ? (
          <>
            <div className="px-1.5 text-xs font-medium text-foreground">{t('schedule.title')}</div>
            <div className="flex flex-col gap-0.5">
              {presets.map((preset) => (
                <button
                  key={preset.id}
                  type="button"
                  onClick={() => handlePick(preset.date)}
                  className="flex w-full items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-xs transition-colors hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
                >
                  <span className="font-medium text-foreground">{t(`schedule.${preset.id}`)}</span>
                  <span className="shrink-0 tabular-nums text-muted-foreground">{formatScheduledTime(preset.date, openedAt)}</span>
                </button>
              ))}
              <button
                type="button"
                onClick={() => { setMode('custom'); setProblem(null) }}
                className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs font-medium text-foreground transition-colors hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
              >
                <HugeiconsIcon icon={Calendar03Icon} className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
                <span>{t('schedule.custom')}</span>
              </button>
              {value && (
                <button
                  type="button"
                  onClick={() => { onChange(null); setOpen(false) }}
                  className="mt-0.5 flex w-full items-center rounded-md px-2 py-1.5 text-left text-xs text-destructive transition-colors hover:bg-destructive/10 focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
                >
                  {t('schedule.clear')}
                </button>
              )}
            </div>
            {problem && <p role="alert" className="px-1.5 text-xs text-destructive">{problem}</p>}
            <p className="px-1.5 text-[11px] leading-relaxed text-muted-foreground">{t('schedule.localHint')}</p>
          </>
        ) : (
          <div className="flex flex-col gap-2">
            <div className="flex items-center justify-between gap-1">
              <Button
                type="button"
                variant="ghost"
                size="icon-xs"
                aria-label={t('schedule.backToPresets')}
                onClick={() => { setMode('presets'); setProblem(null) }}
              >
                <HugeiconsIcon icon={ArrowLeft01Icon} className="size-3.5" aria-hidden="true" />
              </Button>
              <span className="text-xs font-medium">{monthTitle}</span>
              <div className="flex items-center gap-0.5">
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-xs"
                  aria-label={t('schedule.previousMonth')}
                  onClick={() => setMonthCursor(new Date(gridYear, gridMonth - 1, 1))}
                >
                  <HugeiconsIcon icon={ArrowLeft01Icon} className="size-3.5" aria-hidden="true" />
                </Button>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-xs"
                  aria-label={t('schedule.nextMonth')}
                  onClick={() => setMonthCursor(new Date(gridYear, gridMonth + 1, 1))}
                >
                  <HugeiconsIcon icon={ArrowRight01Icon} className="size-3.5" aria-hidden="true" />
                </Button>
              </div>
            </div>

            <div className="grid grid-cols-7 gap-0.5 text-center text-[11px] text-muted-foreground">
              {weekdayLabels.map((label, index) => (
                <div key={index} className="py-0.5">{label}</div>
              ))}
            </div>
            <div className="grid grid-cols-7 gap-0.5">
              {cells.map((cell) => {
                const selected = cell.key === selectedDay
                return (
                  <button
                    key={cell.key}
                    type="button"
                    disabled={cell.past}
                    data-day={cell.key}
                    aria-pressed={selected}
                    onClick={() => { setSelectedDay(cell.key); if (problem) setProblem(null) }}
                    className={cn(
                      'flex h-7 items-center justify-center rounded-md text-xs tabular-nums transition-colors focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none',
                      selected
                        ? 'bg-primary font-medium text-primary-foreground'
                        : cell.past
                          ? 'cursor-not-allowed text-muted-foreground/35'
                          : cell.inMonth
                            ? 'text-foreground hover:bg-muted'
                            : 'text-muted-foreground hover:bg-muted',
                    )}
                  >
                    {cell.dayNumber}
                  </button>
                )
              })}
            </div>

            <div className="flex items-center justify-between gap-2 pt-0.5">
              <label htmlFor="schedule-send-time" className="text-xs text-muted-foreground">{t('schedule.timeLabel')}</label>
              <Input
                id="schedule-send-time"
                type="time"
                value={timeText}
                onChange={(event) => { setTimeText(event.target.value); if (problem) setProblem(null) }}
                className="h-7 w-28 text-xs tabular-nums"
              />
            </div>

            {problem && <p role="alert" className="text-xs text-destructive">{problem}</p>}

            <div className="flex items-center justify-end gap-1.5 pt-0.5">
              <Button type="button" variant="ghost" size="xs" onClick={() => setMode('presets')}>{t('action.cancel')}</Button>
              <Button type="button" size="xs" onClick={handleApplyCustom}>{t('schedule.apply')}</Button>
            </div>
          </div>
        )}
      </PopoverContent>
    </Popover>
  )
}
