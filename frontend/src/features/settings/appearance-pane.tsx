import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { useEffect, useId, useRef, useState, type CSSProperties, type KeyboardEvent } from 'react'
import { useQuery } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import { Add01Icon, MinusSignIcon, Tick02Icon } from '@hugeicons/core-free-icons'
import { MailForwardIcon, ReplyIcon } from '@/features/mail/mail-action-icons'
import { Radio } from '@base-ui/react/radio'
import { RadioGroup } from '@base-ui/react/radio-group'
import { cn } from 'cn'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { CustomColorSwatch } from '@/components/custom-color-swatch'
import { Button } from '@/components/ui/button'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { Delayed } from '@/components/ui/delayed'
import { Spinner } from '@/components/ui/spinner'
import type { AppIcon, AppearanceSettings, ListDensity, MailboxLabel, MailTheme, PreviewLines, ReadingMode, TagIndicatorStyle, ThemeMode, WeekStartsOn } from '@/generated/accounts'
import {
  ACCENT_PRESETS,
  DEFAULT_MAIL_FONTS,
  INTERFACE_FONT_SIZE_DEFAULT,
  INTERFACE_FONT_SIZE_MAX,
  INTERFACE_FONT_SIZE_MIN,
  MAIL_FONT_SIZE_DEFAULT,
  MAIL_FONT_SIZE_MAX,
  MAIL_FONT_SIZE_MIN,
  appLogoUrl,
  defaultInterfaceFonts,
} from '@/lib/appearance'
import { supports } from '@/lib/host'
import { clientFailure, type MailxClient } from '@/lib/mailx-client'
import { AccountBar, AccountTag } from '@/features/accounts/account-mark'
import { SettingsGroup, SettingsLoadError, SettingsPage, SettingsRow, SettingsSaveError, SettingsSegmentedControl } from './settings-layout'
import { useSettings, useUpdateAppearance, useUpdateLayout } from './settings-queries'
import { FontPicker } from './font-picker'
import { SidebarCustomization } from './sidebar-customization'

export function AppearancePane({ client, focusRequest }: { client: MailxClient; focusRequest?: { section: 'sidebar'; nonce: number } }) {
  useTranslation()
  // Keep the value a rejected write tried to apply, so it can be corrected in
  // the text field instead of being lost with the rolled-back setting.
  const [interfaceFontAttempt, setInterfaceFontAttempt] = useState('')
  const [mailFontAttempt, setMailFontAttempt] = useState('')
  const sidebarSectionRef = useRef<HTMLDivElement>(null)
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
  const TAG_INDICATOR_OPTIONS: { value: TagIndicatorStyle; label: string }[] = [
    { value: 'dotAndName', label: t('settings:tagIndicatorDotAndName') },
    { value: 'dotOnly', label: t('settings:tagIndicatorDotOnly') },
    { value: 'hidden', label: t('settings:tagIndicatorHidden') },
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
  // The picker falls back to a text field, so a failed listing is not an error
  // worth showing: it just means this build cannot read the font catalogue.
  const systemFonts = useQuery({
    queryKey: ['system-fonts'],
    queryFn: () => client.listSystemFonts(),
    staleTime: Infinity,
    gcTime: Infinity,
    retry: false,
  })
  const ready = settings.isSuccess
  useEffect(() => {
    if (!ready || focusRequest?.section !== 'sidebar') return
    sidebarSectionRef.current?.scrollIntoView?.({ block: 'start' })
  }, [ready, focusRequest?.section, focusRequest?.nonce])

  if (settings.isPending) {
    return <Delayed><div className="flex justify-center p-10"><Spinner className="size-5 text-muted-foreground" /></div></Delayed>
  }
  if (settings.isError) return <SettingsLoadError error={settings.error} onRetry={() => void settings.refetch()} disabled={settings.isFetching} />

  const { appearance, layout } = settings.data.settings
  const change = (patch: Partial<AppearanceSettings>) => {
    if (patch.interfaceFont !== undefined) setInterfaceFontAttempt(patch.interfaceFont)
    if (patch.mailFont !== undefined) setMailFontAttempt(patch.mailFont)
    update.mutate(patch)
  }
  const appearanceFailure = update.error ? clientFailure(update.error) : null
  const fontRejected = appearanceFailure?.field === 'appearance.interfaceFont'
  const mailFontRejected = appearanceFailure?.field === 'appearance.mailFont'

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
        <AppIconChoice value={appearance.appIcon} onChange={(appIcon) => change({ appIcon })} />
        <SettingsRow label={t('settings:accent')} anchor="appearance.accent">
          <AccentChoice value={appearance.accentColor} onChange={(accentColor) => change({ accentColor })} />
        </SettingsRow>
        {supports('windowTranslucency') && (
          <SettingsRow label={t('settings:windowTranslucency')} description={t('settings:windowTranslucencyHint')}
            htmlFor="appearance.windowTranslucency" anchor="appearance.windowTranslucency">
            <Switch id="appearance.windowTranslucency" checked={appearance.windowTranslucency}
              onCheckedChange={(windowTranslucency) => change({ windowTranslucency })} />
          </SettingsRow>
        )}
        <SettingsRow label={t('settings:mailDarkMode')} description={t('settings:mailDarkModeDescription')} anchor="appearance.mailTheme">
          <SettingsSegmentedControl
            ariaLabel={t('settings:mailDarkMode')}
            value={appearance.mailTheme}
            options={MAIL_THEME_OPTIONS}
            onChange={(mailTheme) => change({ mailTheme })}
          />
        </SettingsRow>
        <SettingsSaveError update={update} fields={['theme', 'appIcon', 'mailTheme', 'accentColor', 'windowTranslucency']} message={t('settings:saveFailed')} />
      </SettingsGroup>

      <SidebarCustomization
        sectionRef={sidebarSectionRef}
        sidebar={layout.sidebar}
        sidebarMotion={appearance.sidebarMotion}
        folderStyle={appearance.sidebarFolderStyle}
        onChange={(sidebar) => updateLayout.mutate({ sidebar })}
        onMotionChange={(sidebarMotion) => change({ sidebarMotion })}
        onFolderStyleChange={(sidebarFolderStyle) => change({ sidebarFolderStyle })}
        saveError={(
          <>
            <SettingsSaveError update={update} fields={['sidebarMotion', 'sidebarFolderStyle']} message={t('settings:saveFailed')} />
            <SettingsSaveError update={updateLayout} fields={['sidebar']} message={t('settings:saveFailed')} />
          </>
        )}
      />

      <SettingsGroup title={t('settings:mailList')}>
        <ReadingModeChoice value={layout.readingMode} onChange={(readingMode) => updateLayout.mutate({ readingMode })} />
        <MailListPreview
          groupByDate={appearance.groupByDate}
          listDensity={appearance.listDensity}
          listDividers={appearance.listDividers}
          previewLines={appearance.previewLines}
          mailboxLabel={appearance.mailboxLabel}
          tagIndicator={appearance.tagIndicator}
        />
        <SettingsRow label={t('settings:groupByDate')} htmlFor="appearance.groupByDate" anchor="appearance.groupByDate">
          <Switch id="appearance.groupByDate" checked={appearance.groupByDate}
            onCheckedChange={(groupByDate) => change({ groupByDate })} />
        </SettingsRow>
        <SettingsRow label={t('settings:weekStartsOn')} htmlFor="appearance.weekStartsOn" anchor="appearance.weekStartsOn">
          <Select value={appearance.weekStartsOn} items={WEEK_START_LABELS} disabled={!appearance.groupByDate}
            onValueChange={(weekStartsOn: WeekStartsOn | null) => { if (weekStartsOn) change({ weekStartsOn }) }}>
            <SelectTrigger id="appearance.weekStartsOn" className="w-32"><SelectValue /></SelectTrigger>
            <SelectContent>
              {Object.entries(WEEK_START_LABELS).map(([value, label]) => <SelectItem key={value} value={value}>{label}</SelectItem>)}
            </SelectContent>
          </Select>
        </SettingsRow>
        <SettingsRow label={t('settings:listDensity')} anchor="appearance.listDensity">
          <SettingsSegmentedControl
            ariaLabel={t('settings:listDensity')}
            value={appearance.listDensity}
            options={LIST_DENSITY_OPTIONS}
            onChange={(listDensity) => change({ listDensity })}
          />
        </SettingsRow>
        <SettingsRow label={t('settings:listDividers')} htmlFor="appearance.listDividers" anchor="appearance.listDividers">
          <Switch
            id="appearance.listDividers"
            checked={appearance.listDividers}
            onCheckedChange={(listDividers) => change({ listDividers })}
          />
        </SettingsRow>
        <SettingsRow label={t('settings:previewLines')} anchor="appearance.previewLines">
          <SettingsSegmentedControl
            ariaLabel={t('settings:previewLines')}
            value={appearance.previewLines}
            options={PREVIEW_LINE_OPTIONS}
            onChange={(previewLines) => change({ previewLines })}
          />
        </SettingsRow>
        <SettingsRow label={t('settings:mailboxLabel')} anchor="appearance.mailboxLabel">
          <SettingsSegmentedControl
            ariaLabel={t('settings:mailboxLabel')}
            value={appearance.mailboxLabel}
            options={MAILBOX_LABEL_OPTIONS}
            onChange={(mailboxLabel) => change({ mailboxLabel })}
          />
        </SettingsRow>
        <SettingsRow label={t('settings:tagIndicator')} description={t('settings:tagIndicatorDescription')} anchor="appearance.tagIndicator">
          <SettingsSegmentedControl
            ariaLabel={t('settings:tagIndicator')}
            value={appearance.tagIndicator}
            options={TAG_INDICATOR_OPTIONS}
            onChange={(tagIndicator) => change({ tagIndicator })}
          />
        </SettingsRow>
        <SettingsSaveError update={update} fields={['groupByDate', 'weekStartsOn', 'listDensity', 'listDividers', 'previewLines', 'mailboxLabel', 'tagIndicator']} message={t('settings:saveFailed')} />
        <SettingsSaveError update={updateLayout} fields={['readingMode']} message={t('settings:saveFailed')} />
      </SettingsGroup>

      <SettingsGroup title={t('settings:interfaceText')}>
        <SettingsRow
          label={t('settings:interfaceFontSize')}
          description={t('settings:interfaceFontSizeDescription', { min: INTERFACE_FONT_SIZE_MIN, max: INTERFACE_FONT_SIZE_MAX })}
          anchor="appearance.interfaceFontSize"
        >
          <FontSizeStepper
            label={t('settings:interfaceFontSize')}
            resetLabel={t('settings:resetInterfaceFontSize')}
            value={appearance.interfaceFontSize}
            min={INTERFACE_FONT_SIZE_MIN}
            max={INTERFACE_FONT_SIZE_MAX}
            defaultValue={INTERFACE_FONT_SIZE_DEFAULT}
            onChange={(interfaceFontSize) => change({ interfaceFontSize })}
          />
        </SettingsRow>
        <FontPicker
          id="appearance.interfaceFont"
          anchor="appearance.interfaceFont"
          label={t('settings:interfaceFont')}
          value={appearance.interfaceFont}
          defaults={defaultInterfaceFonts()}
          fonts={systemFonts.data}
          loading={systemFonts.isPending}
          rejected={fontRejected}
          rejectedValue={fontRejected ? interfaceFontAttempt : undefined}
          onCommit={(interfaceFont) => change({ interfaceFont })}
        />
        {!fontRejected && <SettingsSaveError update={update} fields={['interfaceFontSize', 'interfaceFont']} message={t('settings:saveFailed')} />}
      </SettingsGroup>

      <SettingsGroup title={t('settings:mailText')}>
        <SettingsRow
          label={t('settings:mailFontSize')}
          description={t('settings:mailFontSizeDescription', { min: MAIL_FONT_SIZE_MIN, max: MAIL_FONT_SIZE_MAX })}
          anchor="appearance.mailFontSize"
        >
          <FontSizeStepper
            label={t('settings:mailFontSize')}
            resetLabel={t('settings:resetMailFontSize')}
            value={appearance.mailFontSize}
            min={MAIL_FONT_SIZE_MIN}
            max={MAIL_FONT_SIZE_MAX}
            defaultValue={MAIL_FONT_SIZE_DEFAULT}
            onChange={(mailFontSize) => change({ mailFontSize })}
          />
        </SettingsRow>
        <FontPicker
          id="appearance.mailFont"
          anchor="appearance.mailFont"
          label={t('settings:mailFont')}
          value={appearance.mailFont}
          defaults={DEFAULT_MAIL_FONTS}
          fonts={systemFonts.data}
          loading={systemFonts.isPending}
          rejected={mailFontRejected}
          rejectedValue={mailFontRejected ? mailFontAttempt : undefined}
          resetLabel={t('settings:resetMailFont')}
          onCommit={(mailFont) => change({ mailFont })}
        />
        {!mailFontRejected && <SettingsSaveError update={update} fields={['mailFontSize', 'mailFont']} message={t('settings:saveFailed')} />}
      </SettingsGroup>
    </SettingsPage>
  )
}

function AppIconChoice({ value, onChange }: { value: AppIcon; onChange: (icon: AppIcon) => void }) {
  useTranslation()
  const labelId = useId()
  const descId = useId()
  const options: { value: AppIcon; label: string }[] = [
    { value: 'dark', label: t('settings:appIconDark') },
    { value: 'light', label: t('settings:appIconLight') },
  ]
  return (
    <div role="group" aria-labelledby={labelId} aria-describedby={descId} data-settings-anchor="appearance.appIcon" className="flex flex-col gap-2.5">
      <div className="flex flex-col gap-0.5">
        <p id={labelId} className="text-sm font-medium">{t('settings:appIcon')}</p>
        <p id={descId} className="text-xs text-muted-foreground">
          {supports('tray') ? t('settings:appIconDesktopHint') : t('settings:appIconWebHint')}
        </p>
      </div>
      <RadioGroup
        aria-labelledby={labelId}
        aria-describedby={descId}
        value={value}
        onValueChange={(next) => onChange(next as AppIcon)}
        className="grid grid-cols-2 gap-2.5"
      >
        {options.map((option) => (
          <Radio.Root
            key={option.value}
            value={option.value}
            className="group/app-icon flex flex-col gap-1.5 rounded-xl bg-muted/45 p-1.5 text-left outline-none transition-colors hover:bg-muted/70 focus-visible:ring-2 focus-visible:ring-ring data-checked:bg-muted/80 data-checked:ring-2 data-checked:ring-primary"
          >
            <div
              aria-hidden="true"
              className="flex h-16 w-full items-center justify-center rounded-lg bg-(--settings-canvas) ring-1 ring-foreground/[0.06]"
            >
              <img
                src={appLogoUrl(option.value)}
                alt=""
                width={44}
                height={44}
                draggable={false}
                className="size-11 drop-shadow-xs"
              />
            </div>
            <span className="px-1 text-xs font-medium text-muted-foreground group-data-checked/app-icon:text-foreground">
              {option.label}
            </span>
          </Radio.Root>
        ))}
      </RadioGroup>
    </div>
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
    <div role="group" aria-labelledby={labelId} data-settings-anchor="appearance.theme" className="flex flex-col gap-2.5">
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
    <div role="group" aria-labelledby={labelId} data-settings-anchor="appearance.readingMode" className="flex flex-col gap-2.5">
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

const PREVIEW_DENSITY: Record<ListDensity, { listGap: string; row: string; avatar: string; contentGap: string; divider: string }> = {
  compact: { listGap: 'gap-0.5', row: 'py-1', avatar: 'size-6 text-[10px]', contentGap: 'gap-0', divider: 'mt-px' },
  default: { listGap: 'gap-1', row: 'py-2', avatar: 'size-7 text-[11px]', contentGap: 'gap-0.5', divider: 'mt-0.5' },
  comfortable: { listGap: 'gap-2', row: 'py-2.5', avatar: 'size-7 text-[11px]', contentGap: 'gap-1', divider: 'mt-1' },
}

/** Live decorative preview reflecting list density, dividers, date grouping, mailbox badge, tag indicator, and root font size. */
function MailListPreview({ groupByDate, listDensity, listDividers, previewLines, mailboxLabel, tagIndicator }: {
  groupByDate: boolean
  listDensity: ListDensity
  listDividers: boolean
  previewLines: PreviewLines
  mailboxLabel: MailboxLabel
  tagIndicator: TagIndicatorStyle
}) {
  useTranslation()
  const density = PREVIEW_DENSITY[listDensity]
  const rows = [
    {
      unread: true,
      replied: false,
      forwarded: false,
      initial: t('settings:previewSample1Sender').slice(0, 1),
      avatarBg: 'hsl(214 55% 46%)',
      mailboxColor: '#2563eb',
      sender: t('settings:previewSample1Sender'),
      mailbox: t('settings:previewSample1Mailbox'),
      time: groupByDate ? '14:20' : '11/30',
      subject: t('settings:previewSample1Subject'),
      snippet: t('settings:previewSample1Snippet'),
      tags: [
        { name: t('mail:tagStarterToReply'), color: '#d97706' },
        { name: t('mail:tagStarterToDo'), color: '#2563eb' },
      ],
    },
    {
      unread: false,
      replied: true,
      forwarded: false,
      initial: t('settings:previewSample2Sender').slice(0, 1),
      avatarBg: 'hsl(158 45% 40%)',
      mailboxColor: '#16a34a',
      sender: t('settings:previewSample2Sender'),
      mailbox: t('settings:previewSample2Mailbox'),
      time: groupByDate ? '11:05' : '11/29',
      subject: t('settings:previewSample2Subject'),
      snippet: t('settings:previewSample2Snippet'),
      tags: [{ name: t('mail:tagStarterFollowUp'), color: '#7c3aed' }],
    },
    {
      unread: false,
      replied: false,
      forwarded: true,
      initial: t('settings:previewSample3Sender').slice(0, 1),
      avatarBg: 'hsl(262 45% 48%)',
      mailboxColor: '#7c3aed',
      sender: t('settings:previewSample3Sender'),
      mailbox: t('settings:previewSample3Mailbox'),
      time: groupByDate ? '09:15' : '11/28',
      subject: t('settings:previewSample3Subject'),
      snippet: t('settings:previewSample3Snippet'),
      tags: [] as Array<{ name: string; color: string }>,
    },
  ]
  return (
    <div aria-hidden="true">
      <div className="overflow-hidden rounded-xl bg-(--settings-canvas) px-3 py-2.5 text-xs ring-1 ring-foreground/[0.05] dark:ring-white/[0.06]">
        {groupByDate && (
          <p className="mb-1.5 pl-4 text-[0.6875rem] font-medium text-muted-foreground">{t('settings:previewGroupToday')}</p>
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
              <span className="flex h-2 w-3 shrink-0 items-center justify-center">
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
                    <AccountTag name={row.mailbox} color={row.mailboxColor} variant="inline" className="shrink-0 text-[0.6875rem]" />
                  )}
                  <span className="ml-auto shrink-0 text-[0.6875rem] text-muted-foreground tabular-nums">{row.time}</span>
                </div>
                <div className="flex min-w-0 items-center gap-1 text-foreground/90">
                  {(row.replied || row.forwarded) && (
                    <HugeiconsIcon
                      icon={row.replied ? ReplyIcon : MailForwardIcon}
                      className={cn(
                        'size-3 shrink-0',
                        row.replied
                          ? 'text-violet-600/75 dark:text-violet-400/75'
                          : 'text-orange-600/75 dark:text-orange-400/75',
                      )}
                    />
                  )}
                  {tagIndicator === 'dotAndName' && row.tags.length > 0 && (
                    <span className="inline-flex shrink-0 items-center gap-1 leading-none">
                      <span
                        style={{ '--tag-color': row.tags[0].color } as CSSProperties}
                        className="mail-tag-pill inline-flex h-4 items-center gap-1 rounded-sm px-1.5 text-[10px] font-medium leading-none"
                      >
                        <span className="size-1.5 rounded-full" style={{ backgroundColor: row.tags[0].color }} />
                        <span>{row.tags[0].name}</span>
                      </span>
                      {row.tags.length > 1 && (
                        <span className="inline-flex h-4 items-center rounded-sm bg-foreground/6 px-1 text-[9px] font-medium text-muted-foreground tabular-nums leading-none">
                          +{row.tags.length - 1}
                        </span>
                      )}
                    </span>
                  )}
                  {tagIndicator === 'dotOnly' && row.tags.length > 0 && (
                    <span className="inline-flex shrink-0 items-center gap-1 leading-none">
                      {row.tags.map((tag, tagIdx) => (
                        <span key={tagIdx} className="size-2 rounded-full" style={{ backgroundColor: tag.color }} />
                      ))}
                    </span>
                  )}
                  <p className="min-w-0 truncate">{row.subject}</p>
                </div>
                {previewLines !== 'none' && (
                  <p className={cn('text-[0.6875rem] leading-snug text-muted-foreground', PREVIEW_LINE_CLAMP[previewLines])}>
                    {row.snippet}
                  </p>
                )}
              </div>
              {listDividers && index < rows.length - 1 && (
                <span
                  aria-hidden="true"
                  data-slot="mail-list-divider"
                  data-hidden={index === 0 ? '' : undefined}
                  className={cn('mail-list-divider pointer-events-none absolute inset-x-2 top-full h-px', density.divider)}
                />
              )}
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

/** Bounded pixel stepper (`[ − | 16 px | + ]` + Reset) so out-of-range sizes can never be entered. */
function FontSizeStepper({ label, resetLabel, value, min, max, defaultValue, onChange }: {
  label: string
  resetLabel: string
  value: number
  min: number
  max: number
  defaultValue: number
  onChange: (size: number) => void
}) {
  useTranslation()
  const stepTo = (next: number) => {
    const clamped = Math.min(max, Math.max(min, Math.round(next)))
    if (clamped !== value) onChange(clamped)
  }
  const onKeyDown = (event: KeyboardEvent<HTMLSpanElement>) => {
    if (event.key === 'ArrowUp' || event.key === 'ArrowRight') {
      event.preventDefault()
      stepTo(value + 1)
    } else if (event.key === 'ArrowDown' || event.key === 'ArrowLeft') {
      event.preventDefault()
      stepTo(value - 1)
    } else if (event.key === 'Home') {
      event.preventDefault()
      stepTo(min)
    } else if (event.key === 'End') {
      event.preventDefault()
      stepTo(max)
    }
  }
  const text = t('settings:fontSizePx', { size: value })
  return (
    <div className="flex items-center gap-2">
      <div className="inline-flex h-8 items-center rounded-lg bg-muted p-0.5">
        <button
          type="button"
          aria-label={t('settings:fontSizeDecrease', { label })}
          disabled={value <= min}
          onClick={() => stepTo(value - 1)}
          className="inline-flex size-7 items-center justify-center rounded-md text-muted-foreground outline-none transition-colors hover:bg-background hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 disabled:pointer-events-none disabled:opacity-40"
        >
          <HugeiconsIcon icon={MinusSignIcon} strokeWidth={2} aria-hidden className="size-3.5" />
        </button>
        <span
          role="spinbutton"
          tabIndex={0}
          aria-label={label}
          aria-valuemin={min}
          aria-valuemax={max}
          aria-valuenow={value}
          aria-valuetext={text}
          onKeyDown={onKeyDown}
          className="inline-flex h-7 min-w-14 items-center justify-center rounded-md px-2 text-xs font-medium text-foreground tabular-nums outline-none select-none focus-visible:ring-2 focus-visible:ring-ring/50"
        >
          {text}
        </span>
        <button
          type="button"
          aria-label={t('settings:fontSizeIncrease', { label })}
          disabled={value >= max}
          onClick={() => stepTo(value + 1)}
          className="inline-flex size-7 items-center justify-center rounded-md text-muted-foreground outline-none transition-colors hover:bg-background hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 disabled:pointer-events-none disabled:opacity-40"
        >
          <HugeiconsIcon icon={Add01Icon} strokeWidth={2} aria-hidden className="size-3.5" />
        </button>
      </div>
      <Button
        type="button"
        variant="outline"
        aria-label={resetLabel}
        disabled={value === defaultValue}
        onClick={() => stepTo(defaultValue)}
      >
        {t('settings:reset')}
      </Button>
    </div>
  )
}
