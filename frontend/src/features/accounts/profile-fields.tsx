import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Cancel01Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import { Field, FieldContent, FieldDescription, FieldError, FieldLabel, FieldTitle } from '@/components/ui/field'
import { CustomColorSwatch } from '@/components/custom-color-swatch'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { SettingsRow } from '@/features/settings/settings-layout'
import { OFFLINE_WINDOWS, offlineExceedsSync } from '@/features/mail/offline-window'
import type { AccountIcon, AccountIconInput, OfflineWindow, SyncInterval, SyncWindow } from '@/generated/accounts'
import { cn } from '@/lib/utils'
import { ACCOUNT_COLORS } from './account-color'
import { AccountAvatar } from './account-avatar'
import { AccountIconPicker } from './account-icon-picker'
import { providerOf } from './providers'
import type { ClientFailure } from '@/lib/mailx-client'
import { errorText } from '@/i18n/errors'

type ProfileFieldsProps = {
  /** `form` stacks full-width inputs (add wizard); `rows` aligns right-hand controls inside a settings card. */
  layout?: 'form' | 'rows'
  accountId?: string
  displayName: string
  color: string | null
  providerId?: string | null
  useProviderIcon?: boolean
  onUseProviderIconChange?(value: boolean): void
  icon?: AccountIcon | null
  iconBusy?: boolean
  onIconSelect?(next: AccountIconInput | null): Promise<void> | void
  nameError?: ClientFailure | null
  /** The name recipients see in `From`; empty sends with the bare address. */
  senderName: string
  senderNameError?: ClientFailure | null
  onSenderNameChange(value: string): void
  /** Called when editing the sender name settles (blur or Enter). */
  onSenderNameCommit?(): void
  onDisplayNameChange(value: string): void
  /** Called when editing the name settles (blur or Enter). */
  onDisplayNameCommit?(): void
  /** A choice that settles: a preset, none, or a custom color once the picker closes. */
  onColorChange(color: string | null): void
  /** Every step of the custom color picker, to preview before it settles; defaults to `onColorChange`. */
  onColorPreview?(color: string): void
  syncWindow?: SyncWindow | null
  globalSyncWindow?: SyncWindow
  onSyncWindowChange?(value: SyncWindow | null): void
  offlineWindow?: OfflineWindow | null
  globalOfflineWindow?: OfflineWindow
  onOfflineWindowChange?(value: OfflineWindow | null): void
  syncInterval?: SyncInterval | null
  globalSyncInterval?: SyncInterval
  onSyncIntervalChange?(value: SyncInterval | null): void
  disabled?: boolean
}

const SYNC_WINDOWS: SyncWindow[] = ['days30', 'days90', 'year1', 'all']
const SYNC_INTERVALS: SyncInterval[] = ['seconds30', 'minute1', 'minutes3', 'minutes5', 'minutes15', 'manual']
const FOLLOW_GLOBAL = 'follow'

/** Name and identification color: how the account looks in MailX, nothing more. */
export function ProfileFields({ layout = 'form', accountId, displayName, color, providerId, useProviderIcon = true, onUseProviderIconChange, icon, iconBusy = false, onIconSelect, nameError, senderName, senderNameError, onSenderNameChange, onSenderNameCommit, onDisplayNameChange, onDisplayNameCommit, onColorChange, onColorPreview, syncWindow, globalSyncWindow, onSyncWindowChange, offlineWindow, globalOfflineWindow, onOfflineWindowChange, syncInterval, globalSyncInterval, onSyncIntervalChange, disabled }: ProfileFieldsProps) {
  useTranslation()
  const customColor = color !== null && !ACCOUNT_COLORS.some((preset) => preset.value === color)
  const choices: { value: string | null; name: string }[] = [{ value: null, name: t('accounts:noColor') }, ...ACCOUNT_COLORS]
  const hasProviderLogo = Boolean(providerId && providerOf(providerId).logo && onUseProviderIconChange)
  const followLabel = globalSyncWindow
    ? t('accounts:syncWindowFollowGlobal', { value: t(`settings:syncWindowOption.${globalSyncWindow}`) })
    : t('accounts:syncWindowFollow')
  const syncWindowItems: Record<string, string> = {
    [FOLLOW_GLOBAL]: followLabel,
    ...Object.fromEntries(SYNC_WINDOWS.map((option) => [option, t(`settings:syncWindowOption.${option}`)])),
  }
  const followOfflineLabel = globalOfflineWindow
    ? t('accounts:offlineWindowFollowGlobal', { value: t(`settings:offlineWindowOption.${globalOfflineWindow}`) })
    : t('accounts:offlineWindowFollow')
  const offlineWindowItems: Record<string, string> = {
    [FOLLOW_GLOBAL]: followOfflineLabel,
    ...Object.fromEntries(OFFLINE_WINDOWS.map((option) => [option, t(`settings:offlineWindowOption.${option}`)])),
  }
  const effectiveSyncWindow: SyncWindow = syncWindow ?? globalSyncWindow ?? 'days90'
  const effectiveOfflineWindow: OfflineWindow = offlineWindow ?? globalOfflineWindow ?? 'off'
  const showOfflineExceedsSync =
    Boolean(onOfflineWindowChange)
    && (syncWindow != null || globalSyncWindow != null)
    && offlineExceedsSync(effectiveOfflineWindow, effectiveSyncWindow)
  const followIntervalLabel = globalSyncInterval
    ? t('accounts:syncIntervalFollowGlobal', { value: t(`settings:syncIntervalOption.${globalSyncInterval}`) })
    : t('accounts:syncIntervalFollow')
  const syncIntervalItems: Record<string, string> = {
    [FOLLOW_GLOBAL]: followIntervalLabel,
    ...Object.fromEntries(SYNC_INTERVALS.map((option) => [option, t(`settings:syncIntervalOption.${option}`)])),
  }

  const swatches = (size: 'sm' | 'md') => {
    const dim = size === 'sm' ? 'size-6' : 'size-7'
    const iconDim = size === 'sm' ? 'size-3.5' : 'size-4'
    return (
      <div role="radiogroup" aria-labelledby="account-color-label" className={cn('flex flex-wrap items-center gap-2', size === 'sm' && 'justify-end')}>
        {choices.map((choice) => {
          const checked = choice.value === color
          // A pick confirms even the current default as the user's own choice.
          return (
            <button key={choice.value ?? 'none'} type="button" role="radio" aria-checked={checked} aria-label={choice.name} title={choice.name}
              disabled={disabled}
              onClick={() => onColorChange(choice.value)}
              style={choice.value ? { backgroundColor: choice.value } : undefined}
              className={cn(
                'flex items-center justify-center rounded-full outline-none transition-shadow focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-(--settings-card) disabled:opacity-50',
                dim,
                choice.value ? 'text-white' : 'border border-border text-muted-foreground',
                checked && 'ring-2 ring-foreground ring-offset-2 ring-offset-(--settings-card)',
              )}>
              {choice.value
                ? checked && <HugeiconsIcon icon={Tick02Icon} aria-hidden className={iconDim} strokeWidth={2.5} />
                : <HugeiconsIcon icon={Cancel01Icon} aria-hidden className={iconDim} strokeWidth={2} />}
            </button>
          )
        })}
        <CustomColorSwatch value={color ?? '#2563eb'} checked={customColor} label={t('accounts:customColor')} disabled={disabled}
          className={cn(dim, 'ring-offset-2 ring-offset-(--settings-card) data-checked:ring-2 data-checked:ring-foreground')}
          onChange={onColorPreview ?? onColorChange} onCommit={onColorChange} />
      </div>
    )
  }

  if (layout === 'rows') {
    return (
      <>
        <SettingsRow label={t('accounts:accountName')} description={t('accounts:accountNameHint')} htmlFor="displayName">
          <div className="flex w-full flex-col items-end gap-1 sm:w-56">
            <Input id="displayName" value={displayName} disabled={disabled} placeholder={t('accounts:accountNamePlaceholder')}
              aria-invalid={!!nameError} aria-describedby={nameError ? 'displayName-error' : undefined}
              onChange={(event) => onDisplayNameChange(event.target.value)}
              onBlur={() => onDisplayNameCommit?.()}
              onKeyDown={(event) => {
                if (event.key === 'Enter') {
                  event.preventDefault()
                  onDisplayNameCommit?.()
                }
              }} />
            {nameError && <FieldError id="displayName-error" className="w-full text-right">{errorText(nameError)}</FieldError>}
          </div>
        </SettingsRow>
        <SettingsRow label={t('accounts:senderName')} description={t('accounts:senderNameHint')} htmlFor="senderName">
          <div className="flex w-full flex-col items-end gap-1 sm:w-56">
            <Input id="senderName" value={senderName} disabled={disabled} placeholder={t('accounts:senderNamePlaceholder')} maxLength={128}
              autoComplete="off"
              aria-invalid={!!senderNameError} aria-describedby={senderNameError ? 'senderName-error' : undefined}
              onChange={(event) => onSenderNameChange(event.target.value)}
              onBlur={() => onSenderNameCommit?.()}
              onKeyDown={(event) => {
                if (event.key === 'Enter') {
                  event.preventDefault()
                  onSenderNameCommit?.()
                }
              }} />
            {senderNameError && <FieldError id="senderName-error" className="w-full text-right">{errorText(senderNameError)}</FieldError>}
          </div>
        </SettingsRow>
        {onIconSelect && (
          <SettingsRow label={t('accounts:accountIcon')} description={t('accounts:accountIconHint')}>
            <div className="flex items-center gap-2">
              <AccountAvatar
                accountId={accountId}
                displayName={displayName}
                color={color}
                providerId={providerId}
                useProviderIcon={useProviderIcon}
                icon={icon}
                showColorRing={false}
                className="size-7 text-xs"
              />
              <AccountIconPicker icon={icon} disabled={disabled} busy={iconBusy} onSelect={onIconSelect} />
            </div>
          </SettingsRow>
        )}
        {hasProviderLogo && onUseProviderIconChange && !icon && (
          <SettingsRow label={t('accounts:useProviderIcon')} description={t('accounts:useProviderIconHint')} htmlFor="useProviderIcon">
            <Switch id="useProviderIcon" checked={useProviderIcon} onCheckedChange={onUseProviderIconChange} disabled={disabled} />
          </SettingsRow>
        )}
        <SettingsRow label={<span id="account-color-label">{t('accounts:identificationColor')}</span>} description={t('accounts:identificationColorHint')}>
          {swatches('sm')}
        </SettingsRow>
        {onSyncWindowChange && (
          <SettingsRow label={t('accounts:syncWindow')} description={t('accounts:syncWindowHint')} htmlFor="accountSyncWindow">
            <Select
              value={syncWindow ?? FOLLOW_GLOBAL}
              items={syncWindowItems}
              disabled={disabled}
              onValueChange={(value) => onSyncWindowChange(value === FOLLOW_GLOBAL ? null : value as SyncWindow)}
            >
              <SelectTrigger id="accountSyncWindow" aria-label={t('accounts:syncWindow')} className="w-56">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value={FOLLOW_GLOBAL}>
                  {followLabel}
                </SelectItem>
                {SYNC_WINDOWS.map((option) => (
                  <SelectItem key={option} value={option}>
                    {syncWindowItems[option]}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </SettingsRow>
        )}
        {onOfflineWindowChange && (
          <>
            <SettingsRow label={t('accounts:offlineWindow')} description={t('accounts:offlineWindowHint')} htmlFor="accountOfflineWindow">
              <Select
                value={offlineWindow ?? FOLLOW_GLOBAL}
                items={offlineWindowItems}
                disabled={disabled}
                onValueChange={(value) => onOfflineWindowChange(value === FOLLOW_GLOBAL ? null : value as OfflineWindow)}
              >
                <SelectTrigger id="accountOfflineWindow" aria-label={t('accounts:offlineWindow')} className="w-56">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value={FOLLOW_GLOBAL}>
                    {followOfflineLabel}
                  </SelectItem>
                  {OFFLINE_WINDOWS.map((option) => (
                    <SelectItem key={option} value={option}>
                      {offlineWindowItems[option]}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </SettingsRow>
            {showOfflineExceedsSync && (
              <p className="pb-2 text-xs leading-relaxed text-muted-foreground">
                {t('accounts:offlineWindowExceedsSyncHint')}
              </p>
            )}
          </>
        )}
        {onSyncIntervalChange && (
          <SettingsRow label={t('accounts:syncInterval')} description={t('accounts:syncIntervalHint')} htmlFor="accountSyncInterval">
            <Select
              value={syncInterval ?? FOLLOW_GLOBAL}
              items={syncIntervalItems}
              disabled={disabled}
              onValueChange={(value) => onSyncIntervalChange(value === FOLLOW_GLOBAL ? null : value as SyncInterval)}
            >
              <SelectTrigger id="accountSyncInterval" aria-label={t('accounts:syncInterval')} className="w-56">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value={FOLLOW_GLOBAL}>
                  {followIntervalLabel}
                </SelectItem>
                {SYNC_INTERVALS.map((option) => (
                  <SelectItem key={option} value={option}>
                    {syncIntervalItems[option]}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </SettingsRow>
        )}
      </>
    )
  }

  return (
    <div className="flex flex-col gap-6">
      <Field data-invalid={!!nameError}>
        <FieldLabel htmlFor="displayName" className="text-sm leading-snug font-medium">{t('accounts:accountName')}</FieldLabel>
        <div className="flex items-center gap-3">
          <AccountAvatar displayName={displayName} color={color} providerId={providerId} useProviderIcon={useProviderIcon} className="size-[32px] text-sm" />
          <Input id="displayName" value={displayName} disabled={disabled} placeholder={t('accounts:accountNamePlaceholder')}
            className="h-8"
            aria-invalid={!!nameError} aria-describedby={nameError ? 'displayName-error' : undefined}
            onChange={(event) => onDisplayNameChange(event.target.value)}
            onBlur={() => onDisplayNameCommit?.()}
            onKeyDown={(event) => {
              if (event.key === 'Enter') {
                event.preventDefault()
                onDisplayNameCommit?.()
              }
            }} />
        </div>
        {nameError ? <FieldError id="displayName-error">{errorText(nameError)}</FieldError> : <FieldDescription>{t('accounts:accountNameHint')}</FieldDescription>}
      </Field>
      <Field data-invalid={!!senderNameError}>
        <FieldLabel htmlFor="senderName" className="text-sm leading-snug font-medium">{t('accounts:senderName')}</FieldLabel>
        <Input id="senderName" value={senderName} disabled={disabled} placeholder={t('accounts:senderNamePlaceholder')} maxLength={128}
          className="h-8"
          autoComplete="off"
          aria-invalid={!!senderNameError} aria-describedby={senderNameError ? 'senderName-error' : undefined}
          onChange={(event) => onSenderNameChange(event.target.value)}
          onBlur={() => onSenderNameCommit?.()}
          onKeyDown={(event) => {
            if (event.key === 'Enter') {
              event.preventDefault()
              onSenderNameCommit?.()
            }
          }} />
        {senderNameError ? <FieldError id="senderName-error">{errorText(senderNameError)}</FieldError> : <FieldDescription>{t('accounts:senderNameHint')}</FieldDescription>}
      </Field>
      {hasProviderLogo && onUseProviderIconChange && (
        <Field orientation="horizontal" className="items-center gap-x-6">
          <FieldContent className="gap-1">
            <FieldLabel htmlFor="useProviderIcon" className="text-sm leading-snug font-medium">{t('accounts:useProviderIcon')}</FieldLabel>
            <FieldDescription>{t('accounts:useProviderIconHint')}</FieldDescription>
          </FieldContent>
          <Switch id="useProviderIcon" checked={useProviderIcon} onCheckedChange={onUseProviderIconChange} disabled={disabled} />
        </Field>
      )}
      <Field>
        <FieldTitle id="account-color-label" className="text-sm leading-snug font-medium">{t('accounts:identificationColor')}</FieldTitle>
        {swatches('md')}
        <FieldDescription>{t('accounts:identificationColorHint')}</FieldDescription>
      </Field>
      {onSyncWindowChange && (
        <Field>
          <FieldLabel htmlFor="accountSyncWindow" className="text-sm leading-snug font-medium">{t('accounts:syncWindow')}</FieldLabel>
          <Select
            value={syncWindow ?? FOLLOW_GLOBAL}
            items={syncWindowItems}
            disabled={disabled}
            onValueChange={(value) => onSyncWindowChange(value === FOLLOW_GLOBAL ? null : value as SyncWindow)}
          >
            <SelectTrigger id="accountSyncWindow" aria-label={t('accounts:syncWindow')} className="w-56 data-[size=default]:h-8">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value={FOLLOW_GLOBAL}>
                {followLabel}
              </SelectItem>
              {SYNC_WINDOWS.map((option) => (
                <SelectItem key={option} value={option}>
                  {syncWindowItems[option]}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <FieldDescription>{t('accounts:syncWindowHint')}</FieldDescription>
        </Field>
      )}
      {onSyncIntervalChange && (
        <Field>
          <FieldLabel htmlFor="accountSyncInterval" className="text-sm leading-snug font-medium">{t('accounts:syncInterval')}</FieldLabel>
          <Select
            value={syncInterval ?? FOLLOW_GLOBAL}
            items={syncIntervalItems}
            disabled={disabled}
            onValueChange={(value) => onSyncIntervalChange(value === FOLLOW_GLOBAL ? null : value as SyncInterval)}
          >
            <SelectTrigger id="accountSyncInterval" aria-label={t('accounts:syncInterval')} className="w-56 data-[size=default]:h-8">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value={FOLLOW_GLOBAL}>
                {followIntervalLabel}
              </SelectItem>
              {SYNC_INTERVALS.map((option) => (
                <SelectItem key={option} value={option}>
                  {syncIntervalItems[option]}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <FieldDescription>{t('accounts:syncIntervalHint')}</FieldDescription>
        </Field>
      )}
    </div>
  )
}
