import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { useEffect, useId, useState, type KeyboardEvent } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { Tick02Icon } from '@hugeicons/core-free-icons'
import { Radio } from '@base-ui/react/radio'
import { RadioGroup } from '@base-ui/react/radio-group'
import { cn } from 'cn'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { CustomColorSwatch } from '@/components/custom-color-swatch'
import { Button } from '@/components/ui/button'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Field, FieldDescription, FieldError, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { Delayed } from '@/components/ui/delayed'
import { Spinner } from '@/components/ui/spinner'
import type { AttachmentDisplay, AppearanceSettings, FontSize, ListDensity, MailboxLabel, MailTheme, PreviewLines, ReadingMode, ThemeMode, ThreadOrder, WeekStartsOn } from '@/generated/accounts'
import { ACCENT_PRESETS, DEFAULT_INTERFACE_FONTS, DEFAULT_MAIL_FONTS, fontFamilyCss, parseFontFamilies } from '@/lib/appearance'
import { clientFailure, type MailxClient } from '@/lib/mailx-client'
import { AccountBar, AccountTag } from '@/features/accounts/account-mark'
import { SettingsDisclosure, SettingsGroup, SettingsLoadError, SettingsPage, SettingsRow, SettingsSaveError, SettingsSegmentedControl } from './settings-layout'
import { useSettings, useUpdateAppearance, useUpdateLayout } from './settings-queries'

function AttachmentDisplayPreview({ mode }: { mode: AttachmentDisplay }) {
  const [open, setOpen] = useState(false)
  const label = t('mail:showFiles')
  const files = <div className="flex gap-2">{['report.pdf', 'photo.jpg'].map(name =>
    <span key={name} className="rounded-md bg-background px-2 py-1 ring-1 ring-border">{name}</span>)}</div>
  return <div className="mb-3.5 rounded-lg bg-muted p-3 text-xs" aria-label={t('settings:attachmentDisplay')}>
    <div className="flex flex-wrap items-center gap-2">
      <span>{t('mail:attachmentCount', { count: 2 })}</span>
      {mode !== 'full' && <span>· {t('mail:attachmentsTotal', { size: '1.2 MB' })}</span>}
      {mode === 'compact' && <Button size="xs" variant="ghost" aria-expanded={open} onClick={() => setOpen(!open)}>
        {open ? t('mail:hideFiles') : label}
      </Button>}
      {mode === 'hover' && <Popover>
        <PopoverTrigger openOnHover render={<Button size="xs" variant="ghost" />}>{label}</PopoverTrigger>
        <PopoverContent className="w-auto" aria-label={label}>{files}</PopoverContent>
      </Popover>}
    </div>
    {(mode === 'full' || open) && <div className="mt-2">{files}</div>}
  </div>
}

const FONT_PREVIEW = '敏捷的棕色狐狸跳过了懒狗 · The quick brown fox jumps over the lazy dog 0123456789'

export function AppearancePane({ client }: { client: MailxClient }) {
  useTranslation()
  const [fontsOpen, setFontsOpen] = useState(false)
  const LIST_DENSITY_OPTIONS: { value: ListDensity; label: string }[] = [
    { value: 'compact', label: t('settings:listDensityCompact') },
    { value: 'default', label: t('settings:listDensityDefault') },
    { value: 'comfortable', label: t('settings:listDensityComfortable') },
  ]
  const PREVIEW_LINE_OPTIONS: { value: PreviewLines; label: string }[] = [
    { value: 'none', label: t('settings:previewNone') },
    { value: 'one', label: t('settings:previewOne') },
    { value: 'two', label: t('settings:previewTwo') },
    { value: 'three', label: t('settings:previewThree') },
  ]
  const MAILBOX_LABEL_OPTIONS: { value: MailboxLabel; label: string }[] = [
    { value: 'name', label: t('settings:mailboxLabelName') },
    { value: 'bar', label: t('settings:mailboxLabelBar') },
    { value: 'icon', label: t('settings:mailboxLabelIcon') },
  ]
  const THREAD_ORDER_OPTIONS: { value: ThreadOrder; label: string }[] = [
    { value: 'oldestFirst', label: t('settings:threadOrderOldestFirst') },
    { value: 'newestFirst', label: t('settings:threadOrderNewestFirst') },
  ]
  const FONT_SIZE_OPTIONS: { value: FontSize; label: string }[] = [
    { value: 'small', label: t('settings:fontSmall') },
    { value: 'default', label: t('settings:fontDefault') },
    { value: 'large', label: t('settings:fontLarge') },
  ]
  const MAIL_THEME_OPTIONS: { value: MailTheme; label: string }[] = [
    { value: 'follow', label: t('settings:mailThemeFollow') },
    { value: 'light', label: t('settings:mailThemeLight') },
  ]
  const WEEK_START_LABELS: Record<WeekStartsOn, string> = {
    monday: t('settings:weekdayMonday'),
    tuesday: t('settings:weekdayTuesday'),
    wednesday: t('settings:weekdayWednesday'),
    thursday: t('settings:weekdayThursday'),
    friday: t('settings:weekdayFriday'),
    saturday: t('settings:weekdaySaturday'),
    sunday: t('settings:weekdaySunday'),
  }
  const settings = useSettings(client)
  const update = useUpdateAppearance(client)
  const updateLayout = useUpdateLayout(client)

  if (settings.isPending) {
    return <Delayed><div className="flex justify-center p-10"><Spinner className="size-5 text-muted-foreground" /></div></Delayed>
  }
  if (settings.isError) return <SettingsLoadError error={settings.error} onRetry={() => void settings.refetch()} disabled={settings.isFetching} />

  const { appearance, layout } = settings.data.settings
  const change = (patch: Partial<AppearanceSettings>) => update.mutate(patch)
  const appearanceFailure = update.error ? clientFailure(update.error) : null
  const fontRejected = appearanceFailure?.field === 'appearance.interfaceFont'
  const mailFontRejected = appearanceFailure?.field === 'appearance.mailFont'
  const customFontParts = [appearance.interfaceFont, appearance.mailFont].filter(Boolean)
  const customFontsSummary = customFontParts.length > 0 ? customFontParts.join(' · ') : t('settings:customFontsDefault')

  return (
    <SettingsPage>
      {settings.data.recovered && (
        <Alert>
          <AlertTitle>{t('settings:recoveredTitle')}</AlertTitle>
          <AlertDescription>{t('settings:recoveredDescription')}</AlertDescription>
        </Alert>
      )}

      <SettingsGroup title={t('settings:color')}>
        <ThemeChoice value={appearance.theme} onChange={(theme) => change({ theme })} />
        <SettingsRow label={t('settings:accent')}>
          <AccentChoice value={appearance.accentColor} onChange={(accentColor) => change({ accentColor })} />
        </SettingsRow>
        <SettingsRow label={t('settings:mailDarkMode')} description={t('settings:mailDarkModeDescription')}>
          <SettingsSegmentedControl
            ariaLabel={t('settings:mailDarkMode')}
            value={appearance.mailTheme}
            options={MAIL_THEME_OPTIONS}
            onChange={(mailTheme) => change({ mailTheme })}
          />
        </SettingsRow>
        <SettingsSaveError update={update} fields={['theme', 'mailTheme', 'accentColor']} message={t('settings:saveFailed')} />
      </SettingsGroup>

      <SettingsGroup title={t('settings:mailList')}>
        <ReadingModeChoice value={layout.readingMode} onChange={(readingMode) => updateLayout.mutate({ readingMode })} />
        <MailListPreview
          groupByDate={appearance.groupByDate}
          listDensity={appearance.listDensity}
          previewLines={appearance.previewLines}
          mailboxLabel={appearance.mailboxLabel}
          fontSize={appearance.fontSize}
        />
        <SettingsRow label={t('settings:groupByDate')} htmlFor="appearance.groupByDate">
          <Switch id="appearance.groupByDate" checked={appearance.groupByDate}
            onCheckedChange={(groupByDate) => change({ groupByDate })} />
        </SettingsRow>
        <SettingsRow label={t('settings:weekStartsOn')} htmlFor="appearance.weekStartsOn">
          <Select value={appearance.weekStartsOn} items={WEEK_START_LABELS} disabled={!appearance.groupByDate}
            onValueChange={(weekStartsOn: WeekStartsOn | null) => { if (weekStartsOn) change({ weekStartsOn }) }}>
            <SelectTrigger id="appearance.weekStartsOn" className="w-32"><SelectValue /></SelectTrigger>
            <SelectContent>
              {Object.entries(WEEK_START_LABELS).map(([value, label]) => <SelectItem key={value} value={value}>{label}</SelectItem>)}
            </SelectContent>
          </Select>
        </SettingsRow>
        <SettingsRow label={t('settings:listDensity')}>
          <SettingsSegmentedControl
            ariaLabel={t('settings:listDensity')}
            value={appearance.listDensity}
            options={LIST_DENSITY_OPTIONS}
            onChange={(listDensity) => change({ listDensity })}
          />
        </SettingsRow>
        <SettingsRow label={t('settings:previewLines')}>
          <SettingsSegmentedControl
            ariaLabel={t('settings:previewLines')}
            value={appearance.previewLines}
            options={PREVIEW_LINE_OPTIONS}
            onChange={(previewLines) => change({ previewLines })}
          />
        </SettingsRow>
        <SettingsRow label={t('settings:mailboxLabel')}>
          <SettingsSegmentedControl
            ariaLabel={t('settings:mailboxLabel')}
            value={appearance.mailboxLabel}
            options={MAILBOX_LABEL_OPTIONS}
            onChange={(mailboxLabel) => change({ mailboxLabel })}
          />
        </SettingsRow>
        <SettingsSaveError update={update} fields={['groupByDate', 'weekStartsOn', 'listDensity', 'previewLines', 'mailboxLabel']} message={t('settings:saveFailed')} />
        <SettingsSaveError update={updateLayout} message={t('settings:saveFailed')} />
      </SettingsGroup>

      <SettingsGroup title={t('settings:readingPane')}>
        <SettingsRow label={t('settings:attachmentDisplay')}>
          <SettingsSegmentedControl ariaLabel={t('settings:attachmentDisplay')} value={appearance.attachmentDisplay}
            options={(['full', 'compact', 'hover'] as const).map(value => ({value, label: t(`settings:attachment_${value}`)}))}
            onChange={attachmentDisplay => change({ attachmentDisplay })} />
        </SettingsRow>
        <AttachmentDisplayPreview key={appearance.attachmentDisplay} mode={appearance.attachmentDisplay} />
        <SettingsSaveError update={update} fields={['attachmentDisplay']} />
      </SettingsGroup>

      <SettingsGroup title={t('settings:conversation')}>
        <SettingsRow label={t('settings:threadOrder')}>
          <SettingsSegmentedControl
            ariaLabel={t('settings:threadOrder')}
            value={appearance.threadOrder}
            options={THREAD_ORDER_OPTIONS}
            onChange={(threadOrder) => change({ threadOrder })}
          />
        </SettingsRow>
        <SettingsSaveError update={update} fields={['threadOrder']} message={t('settings:saveFailed')} />
      </SettingsGroup>

      <SettingsGroup title={t('settings:text')}>
        <SettingsRow label={t('settings:fontSize')}>
          <SettingsSegmentedControl
            ariaLabel={t('settings:fontSize')}
            value={appearance.fontSize}
            options={FONT_SIZE_OPTIONS}
            onChange={(fontSize) => change({ fontSize })}
          />
        </SettingsRow>
        <SettingsSaveError update={update} fields={['fontSize']} message={t('settings:saveFailed')} />
      </SettingsGroup>

      <SettingsDisclosure
        title={t('settings:customFonts')}
        summary={customFontsSummary}
        open={fontsOpen || fontRejected || mailFontRejected}
        onOpenChange={setFontsOpen}
      >
        <FontField
          id="appearance.interfaceFont"
          label={t('settings:interfaceFont')}
          value={appearance.interfaceFont}
          defaults={DEFAULT_INTERFACE_FONTS}
          rejected={fontRejected}
          onCommit={(interfaceFont) => change({ interfaceFont })}
        />
        <FontField
          id="appearance.mailFont"
          label={t('settings:mailFont')}
          value={appearance.mailFont}
          defaults={DEFAULT_MAIL_FONTS}
          rejected={mailFontRejected}
          resetLabel={t('settings:resetMailFont')}
          onCommit={(mailFont) => change({ mailFont })}
        />
        {!fontRejected && !mailFontRejected && <SettingsSaveError update={update} fields={['interfaceFont', 'mailFont']} message={t('settings:saveFailed')} />}
      </SettingsDisclosure>
    </SettingsPage>
  )
}

function ThemeChoice({ value, onChange }: { value: ThemeMode; onChange: (theme: ThemeMode) => void }) {
  useTranslation()
  const labelId = useId()
  const options: { value: ThemeMode; label: string }[] = [
    { value: 'system', label: t('settings:system') },
    { value: 'light', label: t('settings:light') },
    { value: 'dark', label: t('settings:dark') },
  ]
  return (
    <div role="group" aria-labelledby={labelId} className="flex flex-col gap-2.5">
      <p id={labelId} className="text-sm font-medium">{t('settings:colorMode')}</p>
      <RadioGroup
        aria-label={t('settings:colorMode')}
        value={value}
        onValueChange={(theme) => onChange(theme as ThemeMode)}
        className="grid grid-cols-3 gap-2.5"
      >
        {options.map((option) => (
          <Radio.Root
            key={option.value}
            value={option.value}
            className="group/theme flex flex-col gap-1.5 rounded-xl bg-muted/45 p-1.5 text-left outline-none transition-colors hover:bg-muted/70 focus-visible:ring-2 focus-visible:ring-ring data-checked:bg-muted/80 data-checked:ring-2 data-checked:ring-primary"
          >
            <ThemeThumbnail mode={option.value} />
            <span className="px-1 text-xs font-medium text-muted-foreground group-data-checked/theme:text-foreground">
              {option.label}
            </span>
          </Radio.Root>
        ))}
      </RadioGroup>
    </div>
  )
}

/** Miniature MailX canvas + floating island thumbnail for each theme option. */
function ThemeThumbnail({ mode }: { mode: ThemeMode }) {
  if (mode === 'system') {
    return (
      <div aria-hidden="true" className="relative h-16 w-full overflow-hidden rounded-lg ring-1 ring-foreground/[0.08]">
        <div className="absolute inset-0">
          <ThemeSurface tone="light" />
        </div>
        <div className="absolute inset-0" style={{ clipPath: 'inset(0 0 0 50%)' }}>
          <ThemeSurface tone="dark" />
        </div>
        <span className="absolute inset-y-0 left-1/2 w-px -translate-x-1/2 bg-foreground/15" />
      </div>
    )
  }
  return (
    <div aria-hidden="true" className="h-16 w-full overflow-hidden rounded-lg ring-1 ring-foreground/[0.08]">
      <ThemeSurface tone={mode} />
    </div>
  )
}

function ThemeSurface({ tone }: { tone: 'light' | 'dark' }) {
  const light = tone === 'light'
  return (
    <div
      className="flex h-full w-full gap-1.5 p-1.5"
      style={{ backgroundColor: light ? '#ededef' : '#18181b' }}
    >
      {/* Sidebar rail */}
      <div className="flex w-7 shrink-0 flex-col gap-1 pt-1">
        <span className="h-1.5 w-4 rounded-full" style={{ backgroundColor: light ? '#c7c7cc' : '#3f3f46' }} />
        <span className="h-2 w-full rounded-[4px] bg-primary/80" />
        <span className="h-1.5 w-5 rounded-full" style={{ backgroundColor: light ? '#d4d4d8' : '#323238' }} />
        <span className="h-1.5 w-4 rounded-full" style={{ backgroundColor: light ? '#d4d4d8' : '#323238' }} />
      </div>
      {/* Floating island */}
      <div
        className="flex min-w-0 flex-1 overflow-hidden rounded-[6px]"
        style={{
          backgroundColor: light ? '#ffffff' : '#242428',
          boxShadow: light ? '0 0 0 1px rgba(0,0,0,0.06)' : '0 0 0 1px rgba(255,255,255,0.08)',
        }}
      >
        {/* List half */}
        <div
          className="flex w-[44%] flex-col gap-1.5 p-1.5"
          style={{ backgroundColor: light ? '#f6f6f7' : '#2b2b30' }}
        >
          <div className="flex items-center gap-1 rounded-[3px] px-1 py-0.5" style={{ backgroundColor: light ? 'rgba(59,130,246,0.14)' : 'rgba(96,165,250,0.18)' }}>
            <span className="size-1.5 shrink-0 rounded-full bg-blue-500" />
            <span className="h-1 flex-1 rounded-full" style={{ backgroundColor: light ? '#3f3f46' : '#e4e4e7' }} />
          </div>
          <span className="h-1 w-4/5 rounded-full" style={{ backgroundColor: light ? '#d4d4d8' : '#4a4a52' }} />
          <span className="h-1 w-3/5 rounded-full" style={{ backgroundColor: light ? '#e4e4e7' : '#3b3b42' }} />
        </div>
        {/* Reader half */}
        <div className="flex flex-1 flex-col gap-1.5 p-1.5">
          <span className="h-1.5 w-3/4 rounded-full" style={{ backgroundColor: light ? '#52525b' : '#d4d4d8' }} />
          <span className="h-1 w-full rounded-full" style={{ backgroundColor: light ? '#d4d4d8' : '#4a4a52' }} />
          <span className="h-1 w-5/6 rounded-full" style={{ backgroundColor: light ? '#e4e4e7' : '#3f3f46' }} />
          <span className="h-1 w-2/3 rounded-full" style={{ backgroundColor: light ? '#e4e4e7' : '#3f3f46' }} />
        </div>
      </div>
    </div>
  )
}

function ReadingModeChoice({ value, onChange }: { value: ReadingMode; onChange: (mode: ReadingMode) => void }) {
  useTranslation()
  const labelId = useId()
  const options: { value: ReadingMode; label: string }[] = [
    { value: 'split', label: t('settings:readingModeSplit') },
    { value: 'single', label: t('settings:readingModeSingle') },
  ]
  return (
    <div role="group" aria-labelledby={labelId} className="flex flex-col gap-2.5">
      <p id={labelId} className="text-sm font-medium">{t('settings:readingMode')}</p>
      <RadioGroup
        aria-label={t('settings:readingMode')}
        value={value}
        onValueChange={(next) => onChange(next as ReadingMode)}
        className="grid grid-cols-2 gap-2.5"
      >
        {options.map((option) => (
          <Radio.Root
            key={option.value}
            value={option.value}
            className="group/layout flex flex-col gap-1.5 rounded-xl bg-muted/45 p-1.5 text-left outline-none transition-colors hover:bg-muted/70 focus-visible:ring-2 focus-visible:ring-ring data-checked:bg-muted/80 data-checked:ring-2 data-checked:ring-primary"
          >
            <div aria-hidden="true" className="flex h-16 w-full gap-1.5 overflow-hidden rounded-lg bg-(--settings-canvas) p-1.5 ring-1 ring-foreground/[0.06]">
              {/* Mini nav rail */}
              <div className="flex w-5 shrink-0 flex-col gap-1 pt-0.5">
                <span className="h-1.5 w-3.5 rounded-full bg-foreground/20" />
                <span className="h-1.5 w-full rounded-[3px] bg-primary/70" />
                <span className="h-1.5 w-4 rounded-full bg-foreground/12" />
              </div>
              {/* Island preview */}
              {option.value === 'split' ? (
                <div className="flex min-w-0 flex-1 overflow-hidden rounded-[6px] bg-(--settings-card) ring-1 ring-foreground/[0.06]">
                  <div className="flex w-[44%] flex-col gap-1.5 bg-muted/50 p-1.5">
                    <div className="flex items-center gap-1 rounded-[3px] bg-primary/12 px-1 py-0.5">
                      <span className="size-1.5 shrink-0 rounded-full bg-blue-500" />
                      <span className="h-1 flex-1 rounded-full bg-foreground/45" />
                    </div>
                    <span className="h-1 w-4/5 rounded-full bg-foreground/18" />
                    <span className="h-1 w-3/5 rounded-full bg-foreground/12" />
                  </div>
                  <div className="flex flex-1 flex-col gap-1.5 p-2">
                    <span className="h-1.5 w-2/3 rounded-full bg-foreground/35" />
                    <span className="h-1 w-full rounded-full bg-foreground/15" />
                    <span className="h-1 w-5/6 rounded-full bg-foreground/12" />
                    <span className="h-1 w-1/2 rounded-full bg-foreground/12" />
                  </div>
                </div>
              ) : (
                <div className="flex min-w-0 flex-1 flex-col justify-center gap-2 overflow-hidden rounded-[6px] bg-(--settings-card) p-2 ring-1 ring-foreground/[0.06]">
                  <div className="flex items-center gap-1.5">
                    <span className="size-1.5 shrink-0 rounded-full bg-blue-500" />
                    <span className="h-1.5 w-10 rounded-full bg-foreground/35" />
                    <span className="h-1 flex-1 rounded-full bg-foreground/15" />
                  </div>
                  <div className="flex items-center gap-1.5">
                    <span className="size-1.5 shrink-0 rounded-full bg-transparent" />
                    <span className="h-1.5 w-8 rounded-full bg-foreground/25" />
                    <span className="h-1 flex-1 rounded-full bg-foreground/12" />
                  </div>
                  <div className="flex items-center gap-1.5">
                    <span className="size-1.5 shrink-0 rounded-full bg-transparent" />
                    <span className="h-1.5 w-12 rounded-full bg-foreground/20" />
                    <span className="h-1 w-2/3 rounded-full bg-foreground/10" />
                  </div>
                </div>
              )}
            </div>
            <span className="px-1 text-xs font-medium text-muted-foreground group-data-checked/layout:text-foreground">
              {option.label}
            </span>
          </Radio.Root>
        ))}
      </RadioGroup>
    </div>
  )
}

const PREVIEW_LINE_CLAMP: Record<Exclude<PreviewLines, 'none'>, string> = {
  one: 'line-clamp-1',
  two: 'line-clamp-2',
  three: 'line-clamp-3',
}

const PREVIEW_DENSITY: Record<ListDensity, { listGap: string; row: string; avatar: string; contentGap: string }> = {
  compact: { listGap: 'gap-0.5', row: 'py-1', avatar: 'size-6 text-[10px]', contentGap: 'gap-0' },
  default: { listGap: 'gap-1', row: 'py-2', avatar: 'size-7 text-[11px]', contentGap: 'gap-0.5' },
  comfortable: { listGap: 'gap-2', row: 'py-2.5', avatar: 'size-7 text-[11px]', contentGap: 'gap-1' },
}

/** Live decorative preview reflecting list density, date grouping, mailbox badge, and font size. */
function MailListPreview({ groupByDate, listDensity, previewLines, mailboxLabel, fontSize }: {
  groupByDate: boolean
  listDensity: ListDensity
  previewLines: PreviewLines
  mailboxLabel: MailboxLabel
  fontSize: FontSize
}) {
  useTranslation()
  const density = PREVIEW_DENSITY[listDensity]
  const scale = fontSize === 'small' ? 'text-[11px]' : fontSize === 'large' ? 'text-[13px]' : 'text-xs'
  const rows = [
    {
      unread: true,
      initial: t('settings:previewSample1Sender').slice(0, 1),
      avatarBg: 'hsl(214 55% 46%)',
      mailboxColor: '#2563eb',
      sender: t('settings:previewSample1Sender'),
      mailbox: t('settings:previewSample1Mailbox'),
      time: groupByDate ? '14:20' : '11/30',
      subject: t('settings:previewSample1Subject'),
      snippet: t('settings:previewSample1Snippet'),
    },
    {
      unread: false,
      initial: t('settings:previewSample2Sender').slice(0, 1),
      avatarBg: 'hsl(158 45% 40%)',
      mailboxColor: '#16a34a',
      sender: t('settings:previewSample2Sender'),
      mailbox: t('settings:previewSample2Mailbox'),
      time: groupByDate ? '11:05' : '11/29',
      subject: t('settings:previewSample2Subject'),
      snippet: t('settings:previewSample2Snippet'),
    },
  ]
  return (
    <div aria-hidden="true">
      <div className={cn('overflow-hidden rounded-xl bg-(--settings-canvas) px-3 py-2.5 ring-1 ring-foreground/[0.05] dark:ring-white/[0.06]', scale)}>
        {groupByDate && (
          <p className="mb-1.5 pl-4 text-[11px] font-medium text-muted-foreground">{t('settings:previewGroupToday')}</p>
        )}
        <div className={cn('flex flex-col', density.listGap)}>
          {rows.map((row, index) => (
            <div
              key={index}
              className={cn(
                'relative flex items-center gap-2.5 rounded-lg px-2',
                density.row,
                index === 0 && 'bg-(--settings-card) shadow-[0_1px_2px_rgb(0_0_0/0.03)] ring-1 ring-foreground/[0.05] dark:shadow-none',
              )}
            >
              {mailboxLabel === 'bar' && (
                <AccountBar color={row.mailboxColor} className="pointer-events-none absolute top-1/2 left-0.5 h-[56%] w-[3px] -translate-y-1/2" />
              )}
              <span className="flex w-2 shrink-0 justify-center">
                {row.unread && <span className="size-1.5 rounded-full bg-blue-500 dark:bg-blue-400" />}
              </span>
              <span className={cn('relative flex shrink-0 items-center justify-center rounded-full font-medium text-white', density.avatar)} style={{ backgroundColor: row.avatarBg }}>
                {row.initial}
                {mailboxLabel === 'icon' && (
                  <span
                    className="absolute -right-0.5 -bottom-0.5 flex size-[14px] items-center justify-center rounded-full text-[7px] font-semibold text-white ring-2 ring-(--settings-card)"
                    style={{ backgroundColor: row.mailboxColor }}
                  >
                    {row.mailbox.slice(0, 1)}
                  </span>
                )}
              </span>
              <div className={cn('flex min-w-0 flex-1 flex-col', density.contentGap)}>
                <div className="flex items-center gap-1.5">
                  <span className="truncate font-medium text-foreground">{row.sender}</span>
                  {mailboxLabel === 'name' && (
                    <AccountTag name={row.mailbox} color={row.mailboxColor} variant="inline" className="shrink-0 text-[11px]" />
                  )}
                  <span className="ml-auto shrink-0 text-[11px] text-muted-foreground tabular-nums">{row.time}</span>
                </div>
                <p className="truncate text-foreground/90">{row.subject}</p>
                {previewLines !== 'none' && (
                  <p className={cn('text-[11px] leading-snug text-muted-foreground', PREVIEW_LINE_CLAMP[previewLines])}>
                    {row.snippet}
                  </p>
                )}
              </div>
            </div>
          ))}
        </div>
      </div>
    </div>
  )
}

function AccentChoice({ value: saved, onChange }: { value: string; onChange: (accentColor: string) => void }) {
  useTranslation()
  // The native picker reports every drag step; save once it settles.
  const [picking, setPicking] = useState<string | null>(null)
  useEffect(() => {
    if (picking === null) return
    const timer = setTimeout(() => {
      onChange(picking)
      setPicking(null)
    }, 250)
    return () => clearTimeout(timer)
  }, [picking, onChange])
  const value = picking ?? saved
  const custom = value !== '' && !ACCENT_PRESETS.some((preset) => preset.value === value)
  const swatch = 'relative flex size-6 items-center justify-center rounded-full outline-none ring-offset-2 ring-offset-(--settings-card) transition-shadow focus-visible:ring-3 focus-visible:ring-ring/50 data-checked:ring-2 data-checked:ring-foreground/70'
  const tick = <HugeiconsIcon icon={Tick02Icon} strokeWidth={3} className="size-3.5 text-white mix-blend-difference" />
  return (
    <div className="flex flex-wrap items-center gap-2.5">
      <RadioGroup aria-label={t('settings:accent')} value={custom ? null : value} onValueChange={(next) => onChange(next as string)}
        className="flex flex-wrap items-center gap-2.5">
        {ACCENT_PRESETS.map((preset) => {
          const color = t(preset.label)
          const label = preset.value ? color : t('settings:defaultAccent', { color })
          return (
            <Radio.Root key={preset.value || 'default'} value={preset.value} aria-label={label} title={label}
              className={cn(swatch, !preset.value && 'bg-neutral-900 dark:bg-neutral-100')}
              style={preset.value ? { backgroundColor: preset.value } : undefined}>
              <Radio.Indicator>{tick}</Radio.Indicator>
            </Radio.Root>
          )
        })}
      </RadioGroup>
      <span className="h-5 w-px bg-border" aria-hidden />
      <CustomColorSwatch value={value} checked={custom} label={t('settings:customAccent')} className={swatch} onChange={setPicking} />
    </div>
  )
}

function FontField({ id, label, value, defaults, rejected, resetLabel, onCommit }: {
  id: string
  label: string
  value: string
  defaults: string[]
  rejected: boolean
  resetLabel?: string
  onCommit: (font: string) => void
}) {
  useTranslation()
  // Only this field edits the font, so the draft is local; a rejected list
  // stays in the input for correction while the applied font rolls back.
  const [draft, setDraft] = useState(value)
  const commit = () => {
    const normalized = parseFontFamilies(draft).join(', ')
    setDraft(normalized)
    if (normalized !== value) onCommit(normalized)
  }
  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === 'Enter') commit()
    if (event.key === 'Escape' && draft !== value) {
      // Discard the edit instead of letting the dialog close.
      event.stopPropagation()
      setDraft(value)
    }
  }
  return (
    <Field data-invalid={rejected || undefined}>
      <FieldLabel htmlFor={id} className="text-sm leading-snug font-medium">{label}</FieldLabel>
      <div className="flex gap-2">
        <Input id={id} value={draft} placeholder={t('settings:defaultFont', { fonts: defaults.slice(0, 2).join(', ') })}
          spellCheck={false} autoComplete="off" aria-invalid={rejected || undefined}
          onChange={(event) => setDraft(event.target.value)} onBlur={commit} onKeyDown={onKeyDown} />
        <Button variant="outline" aria-label={resetLabel} disabled={!value && !draft} onClick={() => { setDraft(''); if (value) onCommit('') }}>{t('settings:reset')}</Button>
      </div>
      <FieldDescription>{t('settings:fontHint')}</FieldDescription>
      {rejected && <FieldError>{t('settings:fontError')}</FieldError>}
      <p className="rounded-lg border bg-muted/40 px-3 py-2.5 text-sm text-foreground" style={{ fontFamily: fontFamilyCss(draft, defaults) }}>
        {FONT_PREVIEW}
      </p>
    </Field>
  )
}
