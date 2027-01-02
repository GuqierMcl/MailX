import { useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type PointerEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { ArrowLeft01Icon, ArrowLeft02Icon, ArrowRight01Icon } from '@hugeicons/core-free-icons'
import { HugeiconsIcon } from '@hugeicons/react'
import { IconButton } from '@/components/icon-button'
import type { WeekStartsOn } from '@/generated/accounts'
import { dateGroupBoundaries } from './date-groups'
import { dateSearchLabel, localDateFromKey, localDayKey, resolveDateSearch, type DateSearchFilter } from './date-search'

type CalendarProps = {
  date: DateSearchFilter | null
  weekStartsOn: WeekStartsOn
  onBack: () => void
  onApply: (date: DateSearchFilter) => void
}

const presets: DateSearchFilter[] = [{ kind: 'today' }, { kind: 'lastDays', days: 7 }, { kind: 'lastDays', days: 30 }]
const arrowSteps: Record<string, number> = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -7, ArrowDown: 7 }
const periodSteps: Record<string, number> = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -3, ArrowDown: 3 }
const choiceClass = 'rounded-md text-xs hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring'

function calendarDate(year: number, month: number, day: number) {
  const date = new Date(0)
  date.setHours(12, 0, 0, 0)
  date.setFullYear(year, month, day)
  return date
}

function validYear(date: Date) {
  return date.getFullYear() >= 0 && date.getFullYear() <= 9999
}

function selection(first: string, last: string): DateSearchFilter {
  if (first === last) return { kind: 'day', day: first }
  return { kind: 'range', startDay: first < last ? first : last, endDay: first < last ? last : first }
}

function dayAtPointer(event: PointerEvent<HTMLDivElement>) {
  // Capturing on the grid keeps the release even if the pointer leaves a cell.
  const target = document.elementFromPoint?.(event.clientX, event.clientY) ?? event.target
  return target instanceof HTMLElement && event.currentTarget.contains(target) ? target.closest<HTMLButtonElement>('button[data-day]')?.dataset.day : undefined
}

export function DateSearchCalendar(props: CalendarProps) {
  return <CalendarGrid {...props} />
}

type DayLimits = { min?: string; max?: string }

/** A form picks one local day. Month and year cells only navigate. */
export function SingleDayCalendar({ value, weekStartsOn, onPick, onClose, ...limits }: DayLimits & {
  value: string
  weekStartsOn: WeekStartsOn
  onPick: (day: string) => void
  onClose: () => void
}) {
  return <CalendarGrid date={value ? { kind: 'day', day: value } : null} weekStartsOn={weekStartsOn}
    single={limits} onBack={onClose} onApply={filter => { if (filter.kind === 'day') onPick(filter.day) }} />
}

function CalendarGrid({ date, weekStartsOn, onBack, onApply, single }: CalendarProps & { single?: DayLimits }) {
  function unavailable(key: string) {
    return !!single && ((!!single.min && key < single.min) || (!!single.max && key > single.max))
  }
  const { t, i18n } = useTranslation('mail')
  const locale = i18n.language
  const dayLabel = useMemo(() => new Intl.DateTimeFormat(locale, { dateStyle: 'long' }), [locale])
  const hintId = useId()
  const [zoom, setZoom] = useState<'day' | 'month' | 'year'>('day')
  const [initial] = useState(() => {
    if (date?.kind === 'day') return { focus: localDateFromKey(date.day), start: date.day, end: date.day }
    if (date?.kind === 'range') return { focus: localDateFromKey(date.startDay), start: date.startDay, end: date.endDay }
    const now = new Date()
    if (single) {
      const today = localDayKey(now)
      const key = single.min && today < single.min ? single.min : single.max && today > single.max ? single.max : today
      return { focus: localDateFromKey(key), start: null, end: null }
    }
    const { receivedAfter, receivedBefore } = resolveDateSearch(date, now, weekStartsOn)
    const first = receivedAfter ? new Date(receivedAfter) : null
    const last = receivedBefore ? new Date(Date.parse(receivedBefore) - 1) : null
    const focus = first ?? last ?? now
    return {
      focus: validYear(focus) ? focus : focus.getFullYear() < 0 ? calendarDate(0, 0, 1) : calendarDate(9999, 11, 31),
      start: first && localDayKey(first),
      end: last && localDayKey(last),
    }
  })
  const [cursor, setCursor] = useState(initial.focus)
  const [preview, setPreview] = useState<{ first: string; last: string } | null>(null)
  const drag = useRef<{ pointerId: number; first: string; last: string } | null>(null)
  const activeCell = useRef<HTMLButtonElement>(null)
  const moveFocus = useRef(true)
  useLayoutEffect(() => {
    if (moveFocus.current) activeCell.current?.focus()
    moveFocus.current = false
  }, [cursor, zoom])

  const year = cursor.getFullYear()
  const month = cursor.getMonth()
  const cursorKey = localDayKey(cursor)
  const yearStart = Math.min(9988, year - year % 12)
  const firstOfMonth = calendarDate(year, month, 1)
  const gridStart = new Date(dateGroupBoundaries(firstOfMonth, weekStartsOn).thisWeek)
  const monthTitle = year === 0 ? cursorKey.slice(0, 7) : cursor.toLocaleDateString(locale, { month: 'long', year: 'numeric' })
  const today = localDayKey(new Date())
  const anchor = useRef(initial.start === initial.end ? initial.start : null)
  const [selectedStart, selectedEnd] = preview
    ? [preview.first, preview.last].sort()
    : [initial.start, initial.end]

  function page(direction: number) {
    const next = zoom === 'day' ? calendarDate(year, month + direction, 1) : calendarDate(year + direction * (zoom === 'year' ? 12 : 1), month, 1)
    if (!validYear(next)) return
    setCursor(next)
    setPreview(null)
  }

  function navigate(event: KeyboardEvent<HTMLButtonElement>, day: Date) {
    const key = localDayKey(day)
    if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault()
      if (!unavailable(key)) onApply(selection(preview?.first ?? key, key))
      return
    }
    const step = arrowSteps[event.key]
    if (!step) return
    event.preventDefault()
    const next = calendarDate(day.getFullYear(), day.getMonth(), day.getDate() + step)
    if (!validYear(next)) return
    moveFocus.current = true
    setCursor(next)
    const nextKey = localDayKey(next)
    if (single) return
    anchor.current = event.shiftKey ? preview?.first ?? key : nextKey
    setPreview(event.shiftKey ? { first: anchor.current, last: nextKey } : null)
  }

  function navigatePeriod(event: KeyboardEvent<HTMLButtonElement>, target: Date) {
    const step = periodSteps[event.key]
    if (!step) return
    event.preventDefault()
    const next = zoom === 'month'
      ? calendarDate(year, target.getMonth() + step, 1)
      : calendarDate(target.getFullYear() + step, month, 1)
    if (!validYear(next)) return
    moveFocus.current = true
    setCursor(next)
  }

  function dragStart(event: PointerEvent<HTMLDivElement>) {
    const day = dayAtPointer(event)
    if (!day || event.button !== 0 || drag.current) return
    event.preventDefault()
    const first = event.shiftKey ? anchor.current ?? day : day
    drag.current = { pointerId: event.pointerId, first, last: day }
    event.currentTarget.setPointerCapture?.(event.pointerId)
    setPreview({ first, last: day })
  }

  function dragMove(event: PointerEvent<HTMLDivElement>) {
    const gesture = drag.current
    if (!gesture || gesture.pointerId !== event.pointerId) return
    const day = dayAtPointer(event)
    if (day && gesture.last !== day) {
      gesture.last = day
      setPreview({ first: gesture.first, last: day })
    }
  }

  function dragEnd(event: PointerEvent<HTMLDivElement>) {
    const gesture = drag.current
    if (!gesture || gesture.pointerId !== event.pointerId) return
    drag.current = null
    onApply(selection(gesture.first, dayAtPointer(event) ?? gesture.last))
  }

  function cancelDrag() {
    if (!drag.current) return
    drag.current = null
    setPreview(null)
  }

  return (
    <div
      className="mx-auto w-full max-w-[19rem] overflow-y-auto px-3 py-3 text-popover-foreground"
      style={{ maxHeight: '75svh' }}
      onKeyDown={(event) => {
        if (event.key !== 'Escape') return
        event.preventDefault()
        event.stopPropagation()
        if (zoom === 'day') onBack()
        else {
          moveFocus.current = true
          setZoom(zoom === 'year' ? 'month' : 'day')
        }
      }}
    >
      {!single && <div className="flex items-center justify-between gap-1">
        <IconButton size="icon-sm" label={t('calendarBack')} onClick={onBack}>
          <HugeiconsIcon icon={ArrowLeft02Icon} />
        </IconButton>
        {presets.map((preset) => (
          <button key={dateSearchLabel(preset, locale)} type="button" className={`${choiceClass} px-1.5 py-1.5 text-muted-foreground`} onClick={() => onApply(preset)}>
            {dateSearchLabel(preset, locale)}
          </button>
        ))}
      </div>}
      <div className="my-2 flex items-center justify-between">
        <IconButton size="icon-sm" label={t('calendarPrevious')} onClick={() => page(-1)}><HugeiconsIcon icon={ArrowLeft01Icon} /></IconButton>
        {zoom === 'year' ? <span className="text-sm font-medium">{yearStart}–{yearStart + 11}</span> : (
          <button type="button" className={`${choiceClass} px-2 py-1 font-medium`} onClick={() => {
            moveFocus.current = true
            setZoom(zoom === 'day' ? 'month' : 'year')
            setPreview(null)
          }}>
            {zoom === 'day' ? monthTitle : year}
          </button>
        )}
        <IconButton size="icon-sm" label={t('calendarNext')} onClick={() => page(1)}><HugeiconsIcon icon={ArrowRight01Icon} /></IconButton>
      </div>
      {zoom === 'day' ? (
        <div role="group" aria-label={monthTitle} aria-describedby={single ? undefined : hintId}
          className={single ? 'grid select-none grid-cols-7 text-center' : 'grid touch-none select-none grid-cols-7 text-center'}
          {...(!single && { onPointerDown: dragStart, onPointerMove: dragMove, onPointerUp: dragEnd, onPointerCancel: cancelDrag, onLostPointerCapture: cancelDrag })}>
          {Array.from({ length: 7 }, (_, i) => {
            const day = calendarDate(gridStart.getFullYear(), gridStart.getMonth(), gridStart.getDate() + i)
            return <span key={i} className="py-1 text-xs text-muted-foreground">{day.toLocaleDateString(locale, { weekday: 'short' })}</span>
          })}
          {Array.from({ length: 42 }, (_, i) => {
            const day = calendarDate(gridStart.getFullYear(), gridStart.getMonth(), gridStart.getDate() + i)
            const key = localDayKey(day)
            const selected = !!(date || preview) && (!selectedStart || selectedStart <= key) && (!selectedEnd || key <= selectedEnd)
            if (!validYear(day)) return <span key={i} />
            return (
              <button
                key={key}
                type="button"
                data-day={key}
                aria-disabled={unavailable(key) || undefined}
                tabIndex={key === cursorKey ? 0 : -1}
                ref={key === cursorKey ? activeCell : undefined}
                aria-label={day.getFullYear() === 0 ? key : dayLabel.format(day)}
                aria-current={key === today ? 'date' : undefined}
                aria-pressed={selected}
                className={`${choiceClass} h-8 tabular-nums aria-disabled:opacity-35 aria-disabled:hover:bg-transparent aria-[current=date]:font-semibold aria-pressed:bg-accent aria-pressed:text-accent-foreground ${day.getMonth() !== month ? 'text-muted-foreground' : ''}`}
                onKeyDown={(event) => navigate(event, day)}
                onClick={(event) => {
                  if (single) {
                    if (!unavailable(key)) onApply({ kind: 'day', day: key })
                    return
                  }
                  // Virtual clicks from assistive technology have no pointer sequence.
                  if (event.detail === 0) onApply(selection(event.shiftKey ? anchor.current ?? key : key, key))
                }}
              >
                {day.getDate()}
              </button>
            )
          })}
        </div>
      ) : (
        <div className="grid grid-cols-3 gap-1">
          {Array.from({ length: 12 }, (_, i) => {
            const target = zoom === 'month' ? calendarDate(year, i, 1) : calendarDate(yearStart + i, 0, 1)
            const first = localDayKey(target)
            const last = localDayKey(calendarDate(target.getFullYear(), target.getMonth() + (zoom === 'month' ? 1 : 12), 0))
            const filter: DateSearchFilter = zoom === 'month' ? { kind: 'month', month: first.slice(0, 7) } : { kind: 'year', year: first.slice(0, 4) }
            const focused = zoom === 'month' ? i === month : yearStart + i === year
            const selected = !!date && (!selectedStart || selectedStart <= first) && (!selectedEnd || last <= selectedEnd)
            return (
              <button
                key={i}
                type="button"
                ref={focused ? activeCell : undefined}
                tabIndex={focused ? 0 : -1}
                aria-pressed={selected}
                aria-current={first <= today && today <= last ? 'date' : undefined}
                className={`${choiceClass} h-9 aria-[current=date]:font-semibold aria-pressed:bg-accent aria-pressed:text-accent-foreground`}
                onKeyDown={(event) => navigatePeriod(event, target)}
                onClick={() => {
                  if (!single) return onApply(filter)
                  moveFocus.current = true
                  setCursor(target)
                  setZoom(zoom === 'year' ? 'month' : 'day')
                }}
              >
                {zoom === 'month' ? target.toLocaleDateString(locale, { month: 'short' }) : target.getFullYear()}
              </button>
            )
          })}
        </div>
      )}
      {!single && zoom === 'day' && <p id={hintId} className="mt-3 text-center text-xs text-muted-foreground">{t('calendarRangeHint')}</p>}
    </div>
  )
}
