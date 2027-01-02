import { useState, type Ref } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { Calendar03Icon } from '@hugeicons/core-free-icons'
import { HugeiconsIcon } from '@hugeicons/react'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Select, SelectContent, SelectGroup, SelectItem, SelectLabel, SelectTrigger, SelectValue } from '@/components/ui/select'
import { SingleDayCalendar } from '@/features/mail/date-search-calendar'
import { localDateFromKey } from '@/features/mail/date-search'
import type { WeekStartsOn, SettingsSnapshot } from '@/generated/accounts'
import { settingsKeys } from '@/lib/query-client'

/** Refresh only reads. A failed write must be reviewed and retried explicitly. */
export function BackupError({ retry }: { retry?: () => void }) {
  const { t } = useTranslation('mail')
  return <ErrorNotice message={t('backup.refreshNeeded')} actionLabel={t('backup.refresh')} onAction={retry} />
}

export type Choice = { value: string; label: string; note?: string }
export function BackupSelect({ label, options, history, value, onChange, disabled, triggerRef }: {
  triggerRef?: Ref<HTMLButtonElement>
  label: string; options: Choice[]; history?: Choice[]; value?: string; disabled?: boolean; onChange: (value: string) => void
}) {
  const { t } = useTranslation('mail')
  const items = history?.length ? [...options, ...history] : options
  const render = (item: Choice) => <SelectItem key={item.value} value={item.value} className="pe-7 [&>span:first-child]:min-w-0">
    <bdi className="min-w-0 whitespace-normal wrap-anywhere">{item.label}</bdi>
    {item.note && <span className="ms-1 rounded bg-muted px-1 text-xs text-muted-foreground">{item.note}</span>}
  </SelectItem>
  return <Select items={items} value={value ?? null} onValueChange={v => { if (v !== null) onChange(v) }} disabled={disabled}>
    <SelectTrigger ref={triggerRef} className="w-full min-w-0 font-normal" aria-label={label}><SelectValue /></SelectTrigger>
    <SelectContent align="start" alignItemWithTrigger={false}>
      {options.map(render)}
      {!!history?.length && <SelectGroup><SelectLabel>{t('backup.history')}</SelectLabel>{history.map(render)}</SelectGroup>}
    </SelectContent>
  </Select>
}

type DayProps = { label: string; placeholder?: string; value: string; onChange: (value: string) => void; min?: string; max?: string; disabled?: boolean }
export function DateField(props: DayProps) {
  const cache = useQueryClient()
  const weekStartsOn = cache.getQueryData<SettingsSnapshot>(settingsKeys.all)?.settings.appearance.weekStartsOn ?? 'monday'
  return <CalendarField {...props} weekStartsOn={weekStartsOn} />
}

export function CalendarField({ label, placeholder, value, onChange, min, max, disabled, weekStartsOn }: DayProps & { weekStartsOn: WeekStartsOn }) {
  const { t, i18n } = useTranslation('mail')
  const [open, setOpen] = useState(false)
  const display = value ? localDateFromKey(value).toLocaleDateString(i18n.language, { year: 'numeric', month: '2-digit', day: '2-digit' }) : placeholder ?? t('backup.chooseDay')
  function choose(day: string) {
    if (!disabled) onChange(day)
    setOpen(false)
  }
  return <Popover open={open && !disabled} onOpenChange={setOpen}>
    <PopoverTrigger render={<Button type="button" variant="outline" disabled={disabled} aria-label={label} aria-description={display}
      className="w-full min-w-0 justify-between border-input bg-input/20 font-normal tabular-nums" />}>
      <span className={value ? 'truncate' : 'truncate text-muted-foreground'}>{display}</span>
      <HugeiconsIcon icon={Calendar03Icon} className="text-muted-foreground" aria-hidden="true" />
    </PopoverTrigger>
    <PopoverContent initialFocus={false} align="end" className="max-h-(--available-height) w-[min(19rem,calc(100vw-2rem))] gap-0 overflow-auto p-0" aria-label={label}>
      <SingleDayCalendar value={value} min={min} max={max} weekStartsOn={weekStartsOn} onPick={choose} onClose={() => setOpen(false)} />
      {value && <Button type="button" variant="ghost" className="mx-3 mb-2" onClick={() => choose('')}>{t('backup.clearDay', { label })}</Button>}
    </PopoverContent>
  </Popover>
}
