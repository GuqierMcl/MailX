import { useRef, useState, type FormEvent, type KeyboardEvent, type RefObject } from 'react'
import { useTranslation } from 'react-i18next'
import type { ContactSenderPreview } from '@/generated/accounts'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Field, FieldDescription, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { cn } from '@/lib/utils'

const MAX_CUSTOM_NAME_LENGTH = 120

function hasControlChars(value: string): boolean {
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i)
    if ((code >= 0 && code <= 31) || (code >= 127 && code <= 159)) return true
  }
  return false
}

export type ContactAggregationChoice = {
  scope: 'sender' | 'address'
  customName: string | null
  groupBySubject: boolean
}

export function GroupingModeSelect({ value, onChange, disabled, label }: {
  value: boolean
  onChange: (value: boolean) => void
  disabled?: boolean
  label?: string
}) {
  const items = { sender: t('mail:groupModeSender'), subject: t('mail:groupModeSubject') }
  return (
    <Select value={value ? 'subject' : 'sender'} items={items} disabled={disabled}
      onValueChange={(next: string | null) => { if (next) onChange(next === 'subject') }}>
      <SelectTrigger className="max-w-56" aria-label={label ?? t('mail:groupModeLabel')}><SelectValue className="min-w-0 overflow-hidden" /></SelectTrigger>
      <SelectContent className="min-w-64">
        <SelectItem value="sender">{items.sender}</SelectItem>
        <SelectItem value="subject">{items.subject}</SelectItem>
      </SelectContent>
    </Select>
  )
}

/**
 * Prompts the user when grouping a multi-sender or shared notification address so
 * MailX never silently widens a single-author action into a service-wide rule.
 */
export function ContactAggregationDialog({
  open,
  address,
  senderName,
  preview,
  onClose,
  onConfirm,
}: {
  open: boolean
  address: string
  senderName: string | null
  preview: ContactSenderPreview
  onClose: () => void
  onConfirm: (choice: ContactAggregationChoice) => Promise<void>
}) {
  const { i18n } = useTranslation()
  const trimmedSender = senderName?.trim() || null
  const canChooseSender = Boolean(trimmedSender && (preview.isSharedAddress || preview.existingSubRuleCount > 0))
  const [scope, setScope] = useState<'sender' | 'address'>(canChooseSender ? 'sender' : 'address')
  const [customName, setCustomName] = useState('')
  const [groupBySubject, setGroupBySubject] = useState(false)
  const [validationError, setValidationError] = useState<string | null>(null)
  const [submitError, setSubmitError] = useState<unknown>(null)
  const [busy, setBusy] = useState(false)
  const senderRadioRef = useRef<HTMLButtonElement>(null)
  const addressRadioRef = useRef<HTMLButtonElement>(null)

  const effectiveScope: 'sender' | 'address' = canChooseSender ? scope : 'address'
  const listSeparator = i18n.language.toLowerCase().startsWith('zh') || i18n.language.toLowerCase().startsWith('ja') ? '、' : ', '
  const examples = preview.distinctSenderNames.slice(0, 3).join(listSeparator)
  const defaultAddressLabel = preview.distinctSenderCount >= 2 ? address : (trimmedSender ?? address)
  const description = canChooseSender
    ? preview.distinctSenderCount >= 2 && examples
      ? t('mail:contactGroupMultiSenderDesc', { address, examples })
      : t('mail:contactGroupRelayDesc', { address })
    : preview.distinctSenderCount >= 2 && examples
      ? t('mail:contactGroupMultiSenderAddressOnlyDesc', { address, examples })
      : preview.existingSubRuleCount > 0
        ? t('mail:contactGroupReplaceSubRulesDesc', { address })
        : t('mail:contactGroupSimpleDesc', { address })

  const handleRadioKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
    if (!canChooseSender || busy) return
    if (event.key === 'ArrowDown' || event.key === 'ArrowRight' || event.key === 'ArrowUp' || event.key === 'ArrowLeft') {
      event.preventDefault()
      const next = scope === 'sender' ? 'address' : 'sender'
      setScope(next)
      if (next === 'sender') {
        setValidationError(null)
        senderRadioRef.current?.focus()
      } else {
        addressRadioRef.current?.focus()
      }
    }
  }

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault()
    if (busy) return
    const trimmedCustom = effectiveScope === 'address' ? customName.trim() : ''
    if (trimmedCustom && hasControlChars(trimmedCustom)) {
      setValidationError(t('mail:contactRenameInvalidChars'))
      return
    }
    setValidationError(null)
    setSubmitError(null)
    setBusy(true)
    void onConfirm({
      scope: effectiveScope,
      customName: trimmedCustom || null,
      groupBySubject,
    })
      .then(() => onClose())
      .catch((cause) => setSubmitError(cause))
      .finally(() => setBusy(false))
  }

  return (
    <Dialog open={open} onOpenChange={(next) => { if (!next && !busy) onClose() }}>
      <DialogContent className="max-h-[88vh] overflow-y-auto wrap-anywhere sm:max-w-md">
        <DialogHeader>
          <DialogTitle>
            {canChooseSender ? t('mail:contactGroupScopeTitle') : t('mail:contactGroupConfirmAddressTitle')}
          </DialogTitle>
          <DialogDescription className="select-text">{description}</DialogDescription>
        </DialogHeader>
        <form onSubmit={handleSubmit} className="flex flex-col gap-4">
          {canChooseSender && trimmedSender && (
            <div
              role="radiogroup"
              aria-label={t('mail:contactGroupScopeTitle')}
              className="flex flex-col gap-2"
            >
              <ScopeOptionCard
                buttonRef={senderRadioRef}
                selected={scope === 'sender'}
                disabled={busy}
                title={t('mail:contactGroupScopeSenderTitle', { name: trimmedSender })}
                hint={t('mail:contactGroupScopeSenderHint', { address, name: trimmedSender })}
                onKeyDown={handleRadioKeyDown}
                onSelect={() => {
                  setScope('sender')
                  setValidationError(null)
                }}
              />
              <ScopeOptionCard
                buttonRef={addressRadioRef}
                selected={scope === 'address'}
                disabled={busy}
                title={t('mail:contactGroupScopeAddressTitle', { address })}
                hint={t('mail:contactGroupScopeAddressHint')}
                extraNote={preview.existingSubRuleCount > 0
                  ? t('mail:contactGroupMergeSubRules', { count: preview.existingSubRuleCount })
                  : undefined}
                onKeyDown={handleRadioKeyDown}
                onSelect={() => setScope('address')}
              />
            </div>
          )}

          {!canChooseSender && preview.existingSubRuleCount > 0 && (
            <p className="text-xs text-muted-foreground">
              {t('mail:contactGroupMergeSubRules', { count: preview.existingSubRuleCount })}
            </p>
          )}

          <Field>
            <FieldLabel>{t('mail:groupModeLabel')}</FieldLabel>
            <GroupingModeSelect value={groupBySubject} onChange={setGroupBySubject} disabled={busy} />
          </Field>

          {effectiveScope === 'address' && (
            <Field>
              <FieldLabel htmlFor="contact-group-custom-name">{t('mail:contactGroupCustomNameLabel')}</FieldLabel>
              <Input
                id="contact-group-custom-name"
                value={customName}
                maxLength={MAX_CUSTOM_NAME_LENGTH}
                placeholder={defaultAddressLabel}
                autoFocus={!canChooseSender}
                disabled={busy}
                aria-invalid={validationError ? true : undefined}
                onChange={(event) => {
                  setCustomName(event.target.value)
                  if (validationError) setValidationError(null)
                  if (submitError != null) setSubmitError(null)
                }}
              />
              <FieldDescription>
                {t('mail:contactGroupCustomNameHint', { defaultName: defaultAddressLabel })}
              </FieldDescription>
              {validationError && <p role="alert" className="text-xs text-destructive">{validationError}</p>}
            </Field>
          )}

          {submitError != null && (
            <ErrorNotice message={t('mail:groupContactFailed')} detail={errorText(submitError)} />
          )}

          <DialogFooter>
            <Button type="button" variant="outline" disabled={busy} onClick={onClose}>
              {t('mail:cancel')}
            </Button>
            <Button type="submit" disabled={busy}>
              {t('mail:contactGroupConfirm')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}

function ScopeOptionCard({
  buttonRef,
  selected,
  disabled,
  title,
  hint,
  extraNote,
  onKeyDown,
  onSelect,
}: {
  buttonRef: RefObject<HTMLButtonElement | null>
  selected: boolean
  disabled?: boolean
  title: string
  hint: string
  extraNote?: string
  onKeyDown: (event: KeyboardEvent<HTMLButtonElement>) => void
  onSelect: () => void
}) {
  return (
    <button
      ref={buttonRef}
      type="button"
      role="radio"
      tabIndex={selected ? 0 : -1}
      aria-checked={selected}
      disabled={disabled}
      onKeyDown={onKeyDown}
      onClick={onSelect}
      className={cn(
        'flex w-full cursor-pointer items-start gap-3 rounded-lg border px-3 py-2.5 text-left transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring',
        selected
          ? 'border-primary/60 bg-primary/5'
          : 'border-border/80 bg-transparent hover:bg-muted/40',
        disabled && 'cursor-not-allowed opacity-60',
      )}
    >
      <span
        aria-hidden
        className={cn(
          'mt-0.5 flex size-4 shrink-0 items-center justify-center rounded-full border transition-colors',
          selected ? 'border-primary bg-primary' : 'border-muted-foreground/40',
        )}
      >
        {selected && <span className="size-1.5 rounded-full bg-primary-foreground" />}
      </span>
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span className="text-sm font-medium text-foreground">{title}</span>
        <span className="text-xs leading-relaxed text-muted-foreground">{hint}</span>
        {extraNote && (
          <span className="text-xs leading-relaxed text-amber-700 dark:text-amber-400">{extraNote}</span>
        )}
      </span>
    </button>
  )
}

/**
 * Lightweight dialog to edit or clear the local custom display name of an
 * existing aggregated contact rule while always showing its real scope.
 */
export function RenameAggregationDialog({
  open,
  address,
  senderName,
  initialCustomName,
  defaultName,
  onClose,
  onSubmit,
}: {
  open: boolean
  address: string
  senderName: string | null
  initialCustomName: string | null
  defaultName: string
  onClose: () => void
  onSubmit: (customName: string | null) => Promise<void>
}) {
  useTranslation()
  const [name, setName] = useState(initialCustomName ?? '')
  const [validationError, setValidationError] = useState<string | null>(null)
  const [submitError, setSubmitError] = useState<unknown>(null)
  const [busy, setBusy] = useState(false)

  const trimmedSender = senderName?.trim() || null
  const scopeSummary = trimmedSender ? `${trimmedSender} <${address}>` : address

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault()
    if (busy) return
    const trimmed = name.trim()
    if (trimmed && hasControlChars(trimmed)) {
      setValidationError(t('mail:contactRenameInvalidChars'))
      return
    }
    setValidationError(null)
    setSubmitError(null)
    setBusy(true)
    void onSubmit(trimmed || null)
      .then(() => onClose())
      .catch((cause) => setSubmitError(cause))
      .finally(() => setBusy(false))
  }

  return (
    <Dialog open={open} onOpenChange={(next) => { if (!next && !busy) onClose() }}>
      <DialogContent className="max-h-[88vh] overflow-y-auto wrap-anywhere sm:max-w-sm">
        <DialogHeader>
          <DialogTitle>{t('mail:contactRenameTitle')}</DialogTitle>
          <DialogDescription className="select-text">
            {t('mail:contactRenameScopeLabel', { scope: scopeSummary })}
          </DialogDescription>
        </DialogHeader>
        <form onSubmit={handleSubmit} className="flex flex-col gap-4">
          <Field>
            <FieldLabel htmlFor="contact-rename-input">{t('mail:contactRenameInputLabel')}</FieldLabel>
            <Input
              id="contact-rename-input"
              autoFocus
              maxLength={MAX_CUSTOM_NAME_LENGTH}
              value={name}
              placeholder={defaultName}
              disabled={busy}
              aria-invalid={validationError ? true : undefined}
              onChange={(event) => {
                setName(event.target.value)
                if (validationError) setValidationError(null)
                if (submitError != null) setSubmitError(null)
              }}
            />
            <FieldDescription>
              {t('mail:contactRenameHint', { defaultName })}
            </FieldDescription>
            {validationError && <p role="alert" className="text-xs text-destructive">{validationError}</p>}
          </Field>

          {submitError != null && (
            <ErrorNotice message={t('mail:renameContactFailed')} detail={errorText(submitError)} />
          )}

          <DialogFooter>
            <Button type="button" variant="outline" disabled={busy} onClick={onClose}>
              {t('mail:cancel')}
            </Button>
            <Button type="submit" disabled={busy}>
              {t('mail:contactRenameSave')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
