import { useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Tick02Icon } from '@hugeicons/core-free-icons'
import type { Account, CategoryAutoRule, CategoryIcon, MailCategoryDef } from '@/generated/accounts'
import { CustomColorSwatch } from '@/components/custom-color-swatch'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { cn } from '@/lib/utils'
import {
  builtinCategoryDefaultName,
  CATEGORY_COLOR_PRESETS,
  CATEGORY_ICON_LIST,
} from './category-utils'

export type CategoryDialogSubmitValues = {
  name: string
  icon: CategoryIcon
  color: string
  foldInFocused: boolean
  muteNotifications: boolean
  autoRule: CategoryAutoRule | null
  applyToExisting: boolean
}

function splitTokens(raw: string): string[] {
  return raw
    .split(/[,，;\n]+/)
    .map((part) => part.trim())
    .filter(Boolean)
}

export function CategoryDialog({
  open,
  title,
  description,
  editing,
  initialName = '',
  initialIcon = 'folder',
  initialColor = CATEGORY_COLOR_PRESETS[0].value,
  accounts = [],
  submitLabel,
  onClose,
  onSubmit,
}: {
  open: boolean
  title: string
  description?: string
  editing?: MailCategoryDef | null
  initialName?: string
  initialIcon?: CategoryIcon
  initialColor?: string
  accounts?: Account[]
  submitLabel: string
  onClose: () => void
  onSubmit: (values: CategoryDialogSubmitValues) => Promise<void>
}) {
  useTranslation(['mail', 'settings'])
  const isBuiltin = Boolean(editing?.isBuiltin)
  const isPersonal = editing?.id === 'personal'
  const [name, setName] = useState(editing ? editing.name : initialName)
  const [icon, setIcon] = useState<CategoryIcon>(editing?.icon ?? initialIcon)
  const [color, setColor] = useState(editing?.color ?? initialColor)
  const [foldInFocused, setFoldInFocused] = useState(editing ? editing.foldInFocused : true)
  const [muteNotifications, setMuteNotifications] = useState(editing ? editing.muteNotifications : false)
  const [sendersText, setSendersText] = useState(
    editing?.autoRule?.sendersAndDomains.join(', ') ?? '',
  )
  const [keywordsText, setKeywordsText] = useState(
    editing?.autoRule?.subjectKeywords.join(', ') ?? '',
  )
  const [selectedAccounts, setSelectedAccounts] = useState<string[]>(
    editing?.autoRule?.accountIds ?? [],
  )
  const [applyToExisting, setApplyToExisting] = useState(true)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const remoteAccounts = accounts.filter((a) => a.authentication.kind !== 'local')
  const isCustomColor = !CATEGORY_COLOR_PRESETS.some((p) => p.value === color.toLowerCase())

  const toggleAccount = (accountId: string) => {
    setSelectedAccounts((prev) => (
      prev.includes(accountId) ? prev.filter((id) => id !== accountId) : [...prev, accountId]
    ))
  }

  const parsedSenders = splitTokens(sendersText)
  const parsedKeywords = splitTokens(keywordsText)
  const hasAutoConditions = parsedSenders.length > 0 || parsedKeywords.length > 0 || selectedAccounts.length > 0
  const canSubmit = !busy && (isBuiltin || name.trim().length > 0)

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault()
    if (!canSubmit) return
    const autoRule: CategoryAutoRule | null = !isPersonal && hasAutoConditions
      ? {
          sendersAndDomains: parsedSenders,
          subjectKeywords: parsedKeywords,
          accountIds: selectedAccounts,
        }
      : null
    setBusy(true)
    setError(null)
    void onSubmit({
      name: name.trim(),
      icon,
      color: color.trim().toLowerCase(),
      foldInFocused: isPersonal ? false : foldInFocused,
      muteNotifications: isPersonal ? false : muteNotifications,
      autoRule,
      applyToExisting: !isPersonal && (applyToExisting && hasAutoConditions),
    })
      .then(() => onClose())
      .catch((cause) => setError(errorText(cause)))
      .finally(() => setBusy(false))
  }

  const namePlaceholder = isBuiltin && editing
    ? builtinCategoryDefaultName(editing.id)
    : t('mail:categoryNamePlaceholder')

  return (
    <Dialog open={open} onOpenChange={(next) => !next && !busy && onClose()}>
      <DialogContent className="max-h-[88vh] overflow-y-auto sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          {description && <DialogDescription>{description}</DialogDescription>}
        </DialogHeader>
        <form onSubmit={handleSubmit} className="flex flex-col gap-4">
          <div className="flex flex-col gap-1.5">
            <label htmlFor="category-name-input" className="text-xs font-medium text-muted-foreground">
              {t('mail:categoryNameLabel')}
            </label>
            <Input
              id="category-name-input"
              autoFocus
              maxLength={48}
              value={name}
              onChange={(event) => {
                setName(event.target.value)
                if (error) setError(null)
              }}
              placeholder={namePlaceholder}
              aria-invalid={error ? true : undefined}
              disabled={busy}
            />
            {isBuiltin && (
              <p className="text-[11px] text-muted-foreground">{t('mail:categoryBuiltinNameHint')}</p>
            )}
            {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
          </div>

          <div className="flex flex-col gap-2">
            <span className="text-xs font-medium text-muted-foreground">{t('mail:categoryIconLabel')}</span>
            <div className="grid grid-cols-8 gap-1.5" role="radiogroup" aria-label={t('mail:categoryIconLabel')}>
              {CATEGORY_ICON_LIST.map((item) => {
                const selected = item.id === icon
                return (
                  <button
                    key={item.id}
                    type="button"
                    role="radio"
                    aria-checked={selected}
                    aria-label={t(item.labelKey as never)}
                    title={t(item.labelKey as never)}
                    disabled={busy}
                    onClick={() => setIcon(item.id)}
                    style={selected ? { color, backgroundColor: `${color}18` } : undefined}
                    className={cn(
                      'flex size-8 cursor-pointer items-center justify-center rounded-lg border border-transparent text-muted-foreground outline-none transition-colors hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring',
                      selected && 'border-current/25 font-medium',
                    )}
                  >
                    <HugeiconsIcon icon={item.icon} className="size-4" strokeWidth={1.8} />
                  </button>
                )
              })}
            </div>
          </div>

          <div className="flex flex-col gap-2">
            <span className="text-xs font-medium text-muted-foreground">{t('mail:categoryColorLabel')}</span>
            <div className="flex flex-wrap items-center gap-2" role="radiogroup" aria-label={t('mail:categoryColorLabel')}>
              {CATEGORY_COLOR_PRESETS.map((preset) => {
                const selected = preset.value === color.toLowerCase()
                return (
                  <button
                    key={preset.value}
                    type="button"
                    role="radio"
                    aria-checked={selected}
                    aria-label={preset.name}
                    title={preset.name}
                    disabled={busy}
                    onClick={() => setColor(preset.value)}
                    style={{ backgroundColor: preset.value }}
                    className={cn(
                      'flex size-6 cursor-pointer items-center justify-center rounded-full text-white outline-none transition-transform hover:scale-105 focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2',
                      selected && 'ring-2 ring-foreground/60 ring-offset-2 ring-offset-background',
                    )}
                  >
                    {selected && <HugeiconsIcon icon={Tick02Icon} className="size-3.5" aria-hidden="true" />}
                  </button>
                )
              })}
              <span className="h-4 w-px bg-border" aria-hidden="true" />
              <CustomColorSwatch
                value={color}
                checked={isCustomColor}
                label={t('settings:customAccent')}
                className="relative flex size-6 items-center justify-center rounded-full outline-none ring-offset-2 ring-offset-background transition-shadow focus-visible:ring-2 focus-visible:ring-ring"
                onChange={(next) => setColor(next.toLowerCase())}
              />
            </div>
          </div>

          {!isPersonal && (
            <div className="flex flex-col gap-3 rounded-lg bg-muted/45 p-3">
              <label className="flex cursor-pointer items-center justify-between gap-3">
                <span className="flex flex-col gap-0.5">
                  <span className="text-xs font-medium">{t('mail:categoryFoldInFocused')}</span>
                  <span className="text-[11px] text-muted-foreground">{t('mail:categoryFoldInFocusedHint')}</span>
                </span>
                <Switch
                  checked={foldInFocused}
                  disabled={busy}
                  onCheckedChange={setFoldInFocused}
                />
              </label>
              <label className="flex cursor-pointer items-center justify-between gap-3">
                <span className="flex flex-col gap-0.5">
                  <span className="text-xs font-medium">{t('mail:categoryMuteNotifications')}</span>
                  <span className="text-[11px] text-muted-foreground">{t('mail:categoryMuteNotificationsHint')}</span>
                </span>
                <Switch
                  checked={muteNotifications}
                  disabled={busy}
                  onCheckedChange={setMuteNotifications}
                />
              </label>
            </div>
          )}

          {!isPersonal && (
            <div className="flex flex-col gap-3 rounded-lg border border-border/60 p-3">
              <div className="flex flex-col gap-0.5">
                <span className="text-xs font-medium">{t('mail:categoryAutoRuleTitle')}</span>
                <span className="text-[11px] leading-relaxed text-muted-foreground">
                  {t('mail:categoryAutoRuleHint')}
                </span>
              </div>
              <div className="flex flex-col gap-1.5">
                <label htmlFor="category-auto-senders" className="text-[11px] font-medium text-muted-foreground">
                  {t('mail:categoryAutoSendersLabel')}
                </label>
                <Input
                  id="category-auto-senders"
                  value={sendersText}
                  disabled={busy}
                  onChange={(e) => setSendersText(e.target.value)}
                  placeholder={t('mail:categoryAutoSendersPlaceholder')}
                  className="h-8 text-xs"
                />
              </div>
              <div className="flex flex-col gap-1.5">
                <label htmlFor="category-auto-keywords" className="text-[11px] font-medium text-muted-foreground">
                  {t('mail:categoryAutoKeywordsLabel')}
                </label>
                <Input
                  id="category-auto-keywords"
                  value={keywordsText}
                  disabled={busy}
                  onChange={(e) => setKeywordsText(e.target.value)}
                  placeholder={t('mail:categoryAutoKeywordsPlaceholder')}
                  className="h-8 text-xs"
                />
              </div>
              {remoteAccounts.length > 1 && (
                <div className="flex flex-col gap-1.5">
                  <span className="text-[11px] font-medium text-muted-foreground">
                    {t('mail:categoryAutoAccountsLabel')}
                  </span>
                  <div className="flex flex-wrap gap-1.5">
                    {remoteAccounts.map((acct) => {
                      const active = selectedAccounts.includes(acct.id)
                      return (
                        <button
                          key={acct.id}
                          type="button"
                          disabled={busy}
                          onClick={() => toggleAccount(acct.id)}
                          className={cn(
                            'inline-flex cursor-pointer items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-[11px] transition-colors',
                            active
                              ? 'border-primary/40 bg-primary/10 font-medium text-primary'
                              : 'border-border/70 bg-background text-muted-foreground hover:text-foreground',
                          )}
                        >
                          <span className="size-1.5 rounded-full" style={{ backgroundColor: acct.color ?? undefined }} />
                          <span className="max-w-32 truncate">{acct.displayName}</span>
                        </button>
                      )
                    })}
                  </div>
                </div>
              )}
              {hasAutoConditions && (
                <label className="flex cursor-pointer items-center justify-between gap-2 pt-0.5">
                  <span className="text-xs text-foreground/90">{t('mail:categoryApplyToExisting')}</span>
                  <Switch
                    size="sm"
                    checked={applyToExisting}
                    disabled={busy}
                    onCheckedChange={setApplyToExisting}
                  />
                </label>
              )}
            </div>
          )}

          <DialogFooter>
            <Button type="button" variant="outline" disabled={busy} onClick={onClose}>
              {t('mail:cancel')}
            </Button>
            <Button type="submit" disabled={!canSubmit}>
              {submitLabel}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
