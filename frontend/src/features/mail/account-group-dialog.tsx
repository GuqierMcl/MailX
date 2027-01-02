import { useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Cancel01Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import type { Account, AccountGroup } from '@/generated/accounts'
import { CustomColorSwatch } from '@/components/custom-color-swatch'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { ACCOUNT_COLORS } from '@/features/accounts/account-color'
import { AccountAvatar } from '@/features/accounts/account-avatar'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { cn } from '@/lib/utils'
import { MAX_ACCOUNT_GROUP_NAME_CHARS } from './account-groups'

export function AccountGroupDialog({
  open,
  mode,
  accounts,
  allGroups,
  editingGroupId = null,
  initialName = '',
  initialColor = null,
  initialAccountIds = [],
  onClose,
  onSubmit,
}: {
  open: boolean
  mode: 'create' | 'edit'
  accounts: readonly Account[]
  allGroups: readonly AccountGroup[]
  editingGroupId?: string | null
  initialName?: string
  initialColor?: string | null
  initialAccountIds?: readonly string[]
  onClose: () => void
  onSubmit: (values: {
    name: string
    color: string | null
    accountIds: string[]
  }) => Promise<void> | void
}) {
  useTranslation()
  const [name, setName] = useState(initialName)
  const [color, setColor] = useState<string | null>(initialColor)
  const [selectedIds, setSelectedIds] = useState<string[]>(() => [...initialAccountIds])
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const normalizedColor = color ? color.toLowerCase() : null
  const isCustomColor = Boolean(
    normalizedColor && !ACCOUNT_COLORS.some((preset) => preset.value === normalizedColor),
  )

  const otherGroupByAccountId = new Map<string, AccountGroup>()
  for (const group of allGroups) {
    if (group.id === editingGroupId) continue
    for (const accountId of group.accountIds) {
      otherGroupByAccountId.set(accountId, group)
    }
  }

  const toggleAccount = (accountId: string) => {
    setSelectedIds((current) => (
      current.includes(accountId)
        ? current.filter((id) => id !== accountId)
        : [...current, accountId]
    ))
  }

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault()
    const trimmed = name.trim()
    if (!trimmed || busy) return
    setBusy(true)
    setError(null)
    void Promise.resolve(onSubmit({
      name: trimmed,
      color: normalizedColor,
      accountIds: selectedIds,
    }))
      .then(() => onClose())
      .catch((cause) => setError(errorText(cause)))
      .finally(() => setBusy(false))
  }

  return (
    <Dialog open={open} onOpenChange={(next) => !next && !busy && onClose()}>
      <DialogContent className="sm:max-w-sm">
        <DialogHeader>
          <DialogTitle>
            {mode === 'create' ? t('mail:accountGroupCreateTitle') : t('mail:accountGroupEditTitle')}
          </DialogTitle>
        </DialogHeader>
        <form onSubmit={handleSubmit} className="flex flex-col gap-4">
          <div className="flex flex-col gap-1.5">
            <Input
              autoFocus
              maxLength={MAX_ACCOUNT_GROUP_NAME_CHARS}
              value={name}
              onChange={(event) => {
                setName(event.target.value)
                if (error) setError(null)
              }}
              placeholder={t('mail:accountGroupNamePlaceholder')}
              aria-label={t('mail:accountGroupNamePlaceholder')}
              aria-invalid={error ? true : undefined}
              disabled={busy}
            />
            {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
          </div>

          <div className="flex flex-col gap-2">
            <span className="text-xs text-muted-foreground">{t('mail:accountGroupColorLabel')}</span>
            <div className="flex flex-wrap items-center gap-2" role="radiogroup" aria-label={t('mail:accountGroupColorLabel')}>
              <button
                type="button"
                role="radio"
                aria-checked={normalizedColor === null}
                aria-label={t('accounts:noColor')}
                title={t('accounts:noColor')}
                disabled={busy}
                onClick={() => setColor(null)}
                className={cn(
                  'flex size-6 items-center justify-center rounded-full border border-border bg-muted/60 text-muted-foreground outline-none transition-transform hover:scale-105 focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2',
                  normalizedColor === null && 'ring-2 ring-foreground/60 ring-offset-2 ring-offset-background',
                )}
              >
                <HugeiconsIcon icon={Cancel01Icon} className="size-3.5" aria-hidden="true" />
              </button>
              {ACCOUNT_COLORS.map((preset) => {
                const selected = preset.value === normalizedColor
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
                      'flex size-6 items-center justify-center rounded-full text-white outline-none transition-transform hover:scale-105 focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2',
                      selected && 'ring-2 ring-foreground/60 ring-offset-2 ring-offset-background',
                    )}
                  >
                    {selected && <HugeiconsIcon icon={Tick02Icon} className="size-3.5" aria-hidden="true" />}
                  </button>
                )
              })}
              <span className="h-4 w-px bg-border" aria-hidden="true" />
              <CustomColorSwatch
                value={normalizedColor ?? ACCOUNT_COLORS[0].value}
                checked={isCustomColor}
                label={t('mail:accountGroupCustomColorLabel')}
                disabled={busy}
                className="relative flex size-6 items-center justify-center rounded-full outline-none ring-offset-2 ring-offset-background transition-shadow focus-visible:ring-2 focus-visible:ring-ring"
                onChange={(next) => setColor(next.toLowerCase())}
                onCommit={(next) => setColor(next.toLowerCase())}
              />
            </div>
          </div>

          {accounts.length > 0 && (
            <div className="flex flex-col gap-1.5">
              <span className="text-xs text-muted-foreground">{t('mail:accountGroupMembersLabel')}</span>
              <div className="flex max-h-56 flex-col gap-0.5 overflow-y-auto rounded-lg p-1 ring-1 ring-border/60">
                {accounts.map((account) => {
                  const checked = selectedIds.includes(account.id)
                  const otherGroup = otherGroupByAccountId.get(account.id)
                  return (
                    <label
                      key={account.id}
                      data-slot="account-group-member-option"
                      className="flex cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-xs transition-colors hover:bg-muted/60"
                    >
                      <Checkbox
                        checked={checked}
                        disabled={busy}
                        onCheckedChange={() => toggleAccount(account.id)}
                      />
                      <AccountAvatar
                        accountId={account.id}
                        displayName={account.displayName}
                        color={account.color}
                        providerId={account.providerId}
                        useProviderIcon={account.useProviderIcon}
                        icon={account.icon}
                        showColorRing={false}
                        className="size-5 shrink-0 text-[10px]"
                      />
                      <span className="flex min-w-0 flex-1 flex-col">
                        <span className="truncate font-medium text-foreground">{account.displayName}</span>
                        <span className="truncate text-[11px] text-muted-foreground">{account.emailAddress}</span>
                      </span>
                      {otherGroup && (
                        <span
                          data-slot="account-group-existing-hint"
                          className="shrink-0 truncate max-w-[36%] text-[11px] text-muted-foreground"
                        >
                          {t('mail:accountGroupInOtherGroup', { name: otherGroup.name })}
                        </span>
                      )}
                    </label>
                  )
                })}
              </div>
            </div>
          )}

          <DialogFooter>
            <Button type="button" variant="outline" disabled={busy} onClick={onClose}>
              {t('mail:cancel')}
            </Button>
            <Button type="submit" disabled={busy || !name.trim()}>
              {mode === 'create' ? t('profiles:create') : t('profiles:save')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
