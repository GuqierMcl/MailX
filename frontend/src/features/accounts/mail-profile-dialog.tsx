import { useId, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { ErrorNotice } from '@/components/error-notice'
import { profileShortcutPrefix } from '@/features/mail/profile-shortcuts'
import type { Account, MailProfile } from '@/generated/accounts'
import { errorText } from '@/i18n/errors'
import { ACCOUNT_COLORS, nextAccountColor } from './account-color'
import { canSend } from './account-status'

const SHORTCUT_NUMBERS = [1, 2, 3, 4, 5, 6]

type MailProfileDialogProps = {
  profile: MailProfile | null
  accounts: readonly Account[]
  profiles: readonly MailProfile[]
  shortcutSlots?: readonly (string | null)[]
  onSave: (profile: MailProfile, shortcutSlots?: (string | null)[]) => Promise<void>
  onDelete?: (id: string) => Promise<void>
  onClose: () => void
}

export function MailProfileDialog({ profile, accounts, profiles, shortcutSlots, onSave, onDelete, onClose }: MailProfileDialogProps) {
  const { t } = useTranslation('profiles')
  const form = useId()
  const nameInput = useRef<HTMLInputElement>(null)
  const cancelButton = useRef<HTMLButtonElement>(null)
  const [name, setName] = useState(profile?.name ?? '')
  const [color, setColor] = useState(() => profile?.color ?? nextAccountColor([...profiles]))
  const [members, setMembers] = useState(() => new Set(profile?.accountIds))
  const [sender, setSender] = useState(profile?.defaultSenderAccountId ?? '')
  const assignedShortcut = profile ? (shortcutSlots?.indexOf(profile.id) ?? -1) + 1 : 0
  const [shortcutChoice, setShortcutChoice] = useState<number | null>(null)
  // Automatic assignment appends a slot. A cleared number stays free until chosen explicitly.
  const automaticShortcut = !profile && shortcutSlots && shortcutSlots.length < SHORTCUT_NUMBERS.length
    ? shortcutSlots.length + 1 : assignedShortcut
  const shortcut = shortcutChoice ?? automaticShortcut
  const shortcutPrefix = profileShortcutPrefix()
  const [deleting, setDeleting] = useState(false)
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const selected = accounts.filter(({ id }) => members.has(id))
  const eligible = selected.filter(canSend)
  const senderChoices = eligible.map(({ id, displayName, emailAddress }) => ({
    value: id,
    label: displayName === emailAddress ? emailAddress : `${displayName} (${emailAddress})`,
  }))
  const shortcutChoices = SHORTCUT_NUMBERS.map((number) => {
    const id = shortcutSlots?.[number - 1]
    const other = id && id !== profile?.id && profiles.find((item) => item.id === id)
    const label = `${shortcutPrefix}${number}`
    return { value: String(number), label: other ? `${label} · ${other.name}` : label, disabled: !!other }
  })
  const trimmedName = name.trim()
  const normalizedName = trimmedName.toLowerCase()
  const nameTaken = normalizedName === 'all accounts' || normalizedName === '全部账号'
    || profiles.some((other) => other.id !== profile?.id && other.name.toLowerCase() === normalizedName)
  const title = profile ? t('editTitle') : t('createTitle')

  const toggleAccount = (id: string, checked: boolean) => {
    setMembers((previous) => {
      const next = new Set(previous)
      if (checked) next.add(id)
      else next.delete(id)
      return next
    })
    if (!checked && sender === id) setSender('')
  }

  // A saved profile whose mailboxes disappeared can still be edited.
  const needsMailbox = !profile || accounts.some(({ id }) => profile.accountIds.includes(id))
  const canSave = !!trimmedName && !nameTaken && (selected.length > 0 || !needsMailbox)
  const shortcutOwner = shortcut ? shortcutSlots?.[shortcut - 1] : null
  const shortcutTaken = !!shortcutOwner && shortcutOwner !== profile?.id
  const save = async () => {
    if (pending || !canSave || shortcutTaken) return
    setError(null)
    setPending(true)
    try {
      const fields: MailProfile = {
        id: profile?.id ?? crypto.randomUUID(),
        name: trimmedName,
        color,
        accountIds: selected.map(({ id }) => id),
        defaultSenderAccountId: eligible.some(({ id }) => id === sender) ? sender : null,
      }
      if (shortcutSlots && shortcut !== automaticShortcut) {
        const next = [...shortcutSlots]
        if (assignedShortcut) next[assignedShortcut - 1] = null
        while (next.length < shortcut) next.push(null)
        if (shortcut) next[shortcut - 1] = fields.id
        await onSave(fields, next)
      } else {
        await onSave(fields)
      }
      onClose()
    } catch (cause) {
      setError(errorText(cause))
      setPending(false)
    }
  }

  const remove = async () => {
    if (pending || !profile || !onDelete) return
    setError(null)
    setPending(true)
    try {
      await onDelete(profile.id)
      onClose()
    } catch (cause) {
      setError(errorText(cause))
      setPending(false)
    }
  }

  return (
    <Dialog open onOpenChange={(open) => { if (!open && !pending) onClose() }}>
      <DialogContent initialFocus={nameInput} showCloseButton={!pending} className="max-h-[calc(100dvh-2rem)] grid-rows-[auto_minmax(0,1fr)_auto] sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{deleting && profile ? t('deleteTitle', { name: profile.name }) : title}</DialogTitle>
          <DialogDescription className={deleting ? undefined : 'sr-only'}>
            {deleting ? t('deleteDescription') : t('emptyList')}
          </DialogDescription>
        </DialogHeader>
        {deleting ? (
          <div>{error && <ErrorNotice message={t('deleteFailed')} detail={error} />}</div>
        ) : (
          <form id={form} onSubmit={(event) => { event.preventDefault(); void save() }}
            className="grid min-h-0 gap-4 overflow-y-auto px-1 pt-1 pb-2">
            <label className="grid gap-1.5 text-sm font-medium">
              {t('name')}
              <Input ref={nameInput} value={name} maxLength={80} aria-invalid={nameTaken || undefined} disabled={pending}
                onChange={(event) => setName(event.target.value)} />
              {nameTaken && <span className="text-xs text-destructive">{t('nameTaken')}</span>}
            </label>
            <fieldset disabled={pending} className="min-w-0">
              <legend className="mb-2 text-sm font-medium">{t('color')}</legend>
              <div className="flex flex-wrap gap-2">
                {ACCOUNT_COLORS.map((choice) => (
                  <label key={choice.value} className="relative" title={choice.name}>
                    <input type="radio" name={`${form}-color`} value={choice.value} aria-label={choice.name} checked={color === choice.value}
                      onChange={() => setColor(choice.value)} className="peer sr-only" />
                    <span className="block size-5 rounded-full ring-offset-2 ring-offset-popover peer-checked:ring-2 peer-checked:ring-foreground peer-focus-visible:ring-2 peer-focus-visible:ring-ring peer-disabled:opacity-50"
                      style={{ backgroundColor: choice.value }} />
                  </label>
                ))}
              </div>
            </fieldset>
            <fieldset disabled={pending} className="min-w-0">
              <legend className="mb-1 text-sm font-medium">{t('accounts')}</legend>
              {accounts.length === 0 && <p className="text-sm text-muted-foreground">{t('emptyProfile')}</p>}
              {accounts.map((account) => (
                <label key={account.id} className="flex min-w-0 items-center gap-3 rounded-md px-1.5 py-1 hover:bg-accent">
                  <input type="checkbox" checked={members.has(account.id)} onChange={(event) => toggleAccount(account.id, event.target.checked)}
                    className="size-4 shrink-0 accent-primary focus-visible:outline-ring" />
                  <span className="min-w-0">
                    <span className="block truncate text-sm">{account.displayName}</span>
                    {account.emailAddress !== account.displayName && <span className="block truncate text-xs text-muted-foreground">{account.emailAddress}</span>}
                  </span>
                </label>
              ))}
            </fieldset>
            {eligible.length > 1 && (
              <div className="grid gap-1.5 text-sm font-medium">
                <span id={`${form}-sender`}>{t('sender')}</span>
                <Select value={eligible.some(({ id }) => id === sender) ? sender : ''} disabled={pending}
                  items={[{ value: '', label: t('automatic') }, ...senderChoices]}
                  onValueChange={(value) => setSender(value ?? '')}>
                  <SelectTrigger aria-labelledby={`${form}-sender`} className="w-full min-w-0 font-normal">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent alignItemWithTrigger={false}>
                    <SelectItem value="">{t('automatic')}</SelectItem>
                    {senderChoices.map(({ value, label }) => (
                      <SelectItem key={value} value={value}>{label}</SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
            )}
            {shortcutSlots && (
              <div className="grid gap-1.5 text-sm font-medium">
                <span id={`${form}-shortcut`}>{t('shortcut')}</span>
                <Select value={String(shortcut)} disabled={pending}
                  items={[{ value: '0', label: t('noShortcut') }, ...shortcutChoices]}
                  onValueChange={(value) => { if (value !== null) setShortcutChoice(Number(value)) }}>
                  <SelectTrigger aria-labelledby={`${form}-shortcut`} aria-invalid={shortcutTaken || undefined} className="w-full min-w-0 font-normal">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent alignItemWithTrigger={false}>
                    <SelectItem value="0">{t('noShortcut')}</SelectItem>
                    {shortcutChoices.map(({ value, label, disabled }) => (
                      <SelectItem key={value} value={value} disabled={disabled}>{label}</SelectItem>
                    ))}
                  </SelectContent>
                </Select>
                {shortcutTaken && <span className="text-xs text-destructive">{t('shortcutTaken')}</span>}
              </div>
            )}
            {error && <ErrorNotice message={t('saveFailed')} detail={error} />}
          </form>
        )}
        <DialogFooter className="flex-row flex-wrap items-center justify-end gap-2">
          {!deleting && profile && onDelete && (
            <Button type="button" variant="ghost" disabled={pending} className="mr-auto text-destructive"
              onClick={() => { setError(null); setDeleting(true); cancelButton.current?.focus() }}>{t('delete')}</Button>
          )}
          <Button ref={cancelButton} type="button" variant="outline" disabled={pending} onClick={deleting ? () => { setError(null); setDeleting(false) } : onClose}>
            {t('cancel')}
          </Button>
          {deleting
            ? <Button type="button" variant="destructive" disabled={pending} onClick={() => void remove()}>{t('delete')}</Button>
            : <Button type="submit" form={form} disabled={pending || !canSave || shortcutTaken}>{profile ? t('save') : t('create')}</Button>}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
