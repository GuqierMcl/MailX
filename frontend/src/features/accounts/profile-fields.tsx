import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Cancel01Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import { Field, FieldContent, FieldDescription, FieldError, FieldLabel, FieldTitle } from '@/components/ui/field'
import { CustomColorSwatch } from '@/components/custom-color-swatch'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import type { SyncWindow } from '@/generated/accounts'
import { cn } from '@/lib/utils'
import { ACCOUNT_COLORS } from './account-color'
import { AccountAvatar } from './account-avatar'
import { providerOf } from './providers'
import type { ClientFailure } from '@/lib/mailx-client'
import { errorText } from '@/i18n/errors'

type ProfileFieldsProps = {
  displayName: string
  color: string | null
  providerId?: string | null
  useProviderIcon?: boolean
  onUseProviderIconChange?(value: boolean): void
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
  disabled?: boolean
}

const SYNC_WINDOWS: SyncWindow[] = ['days30', 'days90', 'year1', 'all']
const FOLLOW_GLOBAL = 'follow'

/** Name and identification color: how the account looks in MailX, nothing more. */
export function ProfileFields({ displayName, color, providerId, useProviderIcon = true, onUseProviderIconChange, nameError, senderName, senderNameError, onSenderNameChange, onSenderNameCommit, onDisplayNameChange, onDisplayNameCommit, onColorChange, onColorPreview, syncWindow, globalSyncWindow, onSyncWindowChange, disabled }: ProfileFieldsProps) {
  useTranslation()
  const customColor = color !== null && !ACCOUNT_COLORS.some((preset) => preset.value === color)
  const choices: { value: string | null; name: string }[] = [{ value: null, name: t('accounts:noColor') }, ...ACCOUNT_COLORS]
  return (
    <div className="flex flex-col gap-6">
      <Field data-invalid={!!nameError}>
        <FieldLabel htmlFor="displayName" className="text-sm leading-snug font-medium">{t('accounts:accountName')}</FieldLabel>
        <div className="flex items-center gap-3">
          <AccountAvatar displayName={displayName} color={color} providerId={providerId} useProviderIcon={useProviderIcon} className="size-8 text-sm" />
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
        </div>
        {nameError ? <FieldError id="displayName-error">{errorText(nameError)}</FieldError> : <FieldDescription>{t('accounts:accountNameHint')}</FieldDescription>}
      </Field>
      <Field data-invalid={!!senderNameError}>
        <FieldLabel htmlFor="senderName" className="text-sm leading-snug font-medium">{t('accounts:senderName')}</FieldLabel>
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
        {senderNameError ? <FieldError id="senderName-error">{errorText(senderNameError)}</FieldError> : <FieldDescription>{t('accounts:senderNameHint')}</FieldDescription>}
      </Field>
      {providerId && providerOf(providerId).logo && onUseProviderIconChange && (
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
        <div role="radiogroup" aria-labelledby="account-color-label" className="flex flex-wrap gap-2">
          {choices.map((choice) => {
            const checked = choice.value === color
            // A pick confirms even the current default as the user's own choice.
            return (
              <button key={choice.value ?? 'none'} type="button" role="radio" aria-checked={checked} aria-label={choice.name} title={choice.name}
                disabled={disabled}
                onClick={() => onColorChange(choice.value)}
                style={choice.value ? { backgroundColor: choice.value } : undefined}
                className={cn(
                  'flex size-7 items-center justify-center rounded-full outline-none transition-shadow focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-(--settings-card) disabled:opacity-50',
                  choice.value ? 'text-white' : 'border border-border text-muted-foreground',
                  checked && 'ring-2 ring-foreground ring-offset-2 ring-offset-(--settings-card)',
                )}>
                {choice.value
                  ? checked && <HugeiconsIcon icon={Tick02Icon} aria-hidden className="size-4" strokeWidth={2.5} />
                  : <HugeiconsIcon icon={Cancel01Icon} aria-hidden className="size-4" strokeWidth={2} />}
              </button>
            )
          })}
          <CustomColorSwatch value={color ?? '#2563eb'} checked={customColor} label={t('accounts:customColor')} disabled={disabled}
            className="size-7 ring-offset-2 ring-offset-(--settings-card) data-checked:ring-2 data-checked:ring-foreground"
            onChange={onColorPreview ?? onColorChange} onCommit={onColorChange} />
        </div>
        <FieldDescription>{t('accounts:identificationColorHint')}</FieldDescription>
      </Field>
      {onSyncWindowChange && (() => {
        const followLabel = globalSyncWindow
          ? t('accounts:syncWindowFollowGlobal', { value: t(`settings:syncWindowOption.${globalSyncWindow}`) })
          : t('accounts:syncWindowFollow')
        const syncWindowItems: Record<string, string> = {
          [FOLLOW_GLOBAL]: followLabel,
          ...Object.fromEntries(SYNC_WINDOWS.map((option) => [option, t(`settings:syncWindowOption.${option}`)])),
        }
        return (
        <Field>
          <FieldLabel htmlFor="accountSyncWindow" className="text-sm leading-snug font-medium">{t('accounts:syncWindow')}</FieldLabel>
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
          <FieldDescription>{t('accounts:syncWindowHint')}</FieldDescription>
        </Field>
        )
      })()}
    </div>
  )
}
