import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Delete02Icon, Edit02Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent,
  AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Field, FieldDescription, FieldError, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { SettingsGroup } from '@/features/settings/settings-layout'
import { useSignatures } from '@/features/settings/signature-queries'
import type { Account, IdentitySignature, SenderIdentity } from '@/generated/accounts'
import { clientFailure, type MailxClient } from '@/lib/mailx-client'
import { useDeleteIdentity, useIdentities, useSaveIdentity, useSetDefaultIdentity } from './identity-queries'

const FOLLOW = '__follow__'
const NONE = '__none__'

const domainOf = (address: string) => address.slice(address.lastIndexOf('@') + 1).toLowerCase()

/**
 * The account's sending addresses (identities.md section 7): the primary address first, then the aliases the user
 * added. Aliases must already work at the provider; MailX only sends from them.
 */
export function SenderAddresses({ client, account }: { client: MailxClient; account: Account }) {
  useTranslation('accounts')
  const identities = useIdentities(client)
  const setDefault = useSetDefaultIdentity(client)
  const remove = useDeleteIdentity(client)
  const [editing, setEditing] = useState<{ kind: 'new' } | { kind: 'edit'; identity: SenderIdentity } | null>(null)
  const [removing, setRemoving] = useState<SenderIdentity | null>(null)
  const [problem, setProblem] = useState<string | null>(null)

  const own = (identities.data ?? []).filter((identity) => identity.accountId === account.id)
  const primary: SenderIdentity = own.find((identity) => identity.isPrimary) ?? {
    id: null, accountId: account.id, address: account.emailAddress, senderName: account.senderName, replyTo: null, bcc: [],
    isWildcard: false, signature: { mode: 'followAccount' }, hidden: false, isPrimary: true, isDefault: true,
  }
  const aliases = own.filter((identity) => !identity.isPrimary)
  const busy = !client.available || setDefault.isPending || remove.isPending

  const makeDefault = (identity: SenderIdentity) => {
    setProblem(null)
    setDefault.mutateAsync({ accountId: account.id, identityId: identity.id })
      .catch((cause: unknown) => setProblem(errorText(cause)))
  }

  const row = (identity: SenderIdentity) => {
    const name = identity.isPrimary ? account.senderName : identity.senderName ?? account.senderName
    return (
      <li key={identity.id ?? 'primary'} className="group -mx-2 flex items-center gap-2 rounded-lg px-2 py-2 transition-colors hover:bg-foreground/5">
        <div className="flex min-w-0 flex-1 flex-col gap-0.5">
          <div className="flex min-w-0 items-center gap-2">
            <span className="truncate text-sm">{identity.address}</span>
            {identity.isDefault && aliases.length > 0 && (
              <Badge variant="secondary" className="h-5 shrink-0 px-1.5 text-[11px] font-normal">{t('accounts:senderDefaultBadge')}</Badge>
            )}
            {identity.hidden && (
              <Badge variant="outline" className="h-5 shrink-0 px-1.5 text-[11px] font-normal">{t('accounts:senderHiddenBadge')}</Badge>
            )}
          </div>
          <span className="truncate text-xs text-muted-foreground">
            {[name, identity.replyTo && t('accounts:senderReplyToShort', { address: identity.replyTo }), identity.isPrimary && t('accounts:senderPrimary')]
              .filter(Boolean).join(' · ')}
          </span>
        </div>
        {!identity.isDefault && (
          <Button variant="ghost" size="xs" disabled={busy}
            className="shrink-0 text-muted-foreground opacity-0 transition-opacity hover:text-foreground group-hover:opacity-100 focus-visible:opacity-100"
            onClick={() => makeDefault(identity)}>
            {t('accounts:senderSetDefault')}
          </Button>
        )}
        {!identity.isPrimary && (
          <>
            <Button variant="ghost" size="icon-sm" disabled={!client.available} aria-label={t('accounts:senderEdit', { address: identity.address })}
              onClick={() => setEditing({ kind: 'edit', identity })}>
              <HugeiconsIcon icon={Edit02Icon} strokeWidth={2} />
            </Button>
            <Button variant="ghost" size="icon-sm" disabled={busy} aria-label={t('accounts:senderDelete', { address: identity.address })}
              onClick={() => setRemoving(identity)}>
              <HugeiconsIcon icon={Delete02Icon} strokeWidth={2} />
            </Button>
          </>
        )}
      </li>
    )
  }

  return (
    <SettingsGroup title={t('accounts:senderAddresses')} description={t('accounts:senderAddressesDescription')}>
      <ul className="flex flex-col gap-1 py-2">
        {row(primary)}
        {aliases.map(row)}
      </ul>
      <div className="pb-3">
        <Button variant="outline" size="sm" disabled={!client.available} onClick={() => setEditing({ kind: 'new' })}>
          {t('accounts:senderAdd')}
        </Button>
      </div>
      {identities.isError && <ErrorNotice message={t('accounts:senderReadFailed')} detail={errorText(identities.error)}
        actionLabel={t('accounts:retryLoad')} onAction={() => void identities.refetch()} />}
      {problem && <ErrorNotice message={t('accounts:profileNotSaved')} detail={problem} />}
      {editing && (
        <IdentityDialog client={client} account={account} editing={editing.kind === 'edit' ? editing.identity : null} onClose={() => setEditing(null)} />
      )}
      <AlertDialog open={removing !== null} onOpenChange={(open) => !open && setRemoving(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('accounts:senderDeleteTitle', { address: removing?.address ?? '' })}</AlertDialogTitle>
            <AlertDialogDescription>{t('accounts:senderDeleteDescription')}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('accounts:senderCancel')}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" onClick={() => {
              const target = removing
              setRemoving(null)
              if (!target?.id) return
              setProblem(null)
              remove.mutateAsync(target.id).catch((cause: unknown) => setProblem(errorText(cause)))
            }}>
              {t('accounts:senderDeleteConfirm')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SettingsGroup>
  )
}

function signatureValue(signature: IdentitySignature) {
  return signature.mode === 'followAccount' ? FOLLOW : signature.mode === 'none' ? NONE : signature.signatureId
}

/** Adds or edits one alias; nothing is saved until the user confirms. */
function IdentityDialog({ client, account, editing, onClose }: {
  client: MailxClient
  account: Account
  editing: SenderIdentity | null
  onClose: () => void
}) {
  useTranslation('accounts')
  const save = useSaveIdentity(client)
  const signatures = useSignatures(client).data?.signatures ?? []
  const [address, setAddress] = useState(editing?.address ?? '')
  const [senderName, setSenderName] = useState(editing?.senderName ?? '')
  const [replyTo, setReplyTo] = useState(editing?.replyTo ?? '')
  const [signature, setSignature] = useState(signatureValue(editing?.signature ?? { mode: 'followAccount' }))
  const [hidden, setHidden] = useState(editing?.hidden ?? false)
  const [error, setError] = useState<{ field: string | null; text: string } | null>(null)

  const trimmed = address.trim()
  const otherDomain = trimmed.includes('@') && domainOf(trimmed) !== domainOf(account.emailAddress)
  const fieldError = (field: string) => (error?.field === field ? error.text : null)

  const submit = async () => {
    if (!trimmed) {
      setError({ field: 'address', text: t('accounts:senderAddressRequired') })
      return
    }
    setError(null)
    try {
      await save.mutateAsync({
        accountId: account.id,
        id: editing?.id ?? undefined,
        address: trimmed,
        senderName: senderName.trim() || undefined,
        replyTo: replyTo.trim() || undefined,
        signature: signature === FOLLOW ? { mode: 'followAccount' } : signature === NONE ? { mode: 'none' } : { mode: 'specific', signatureId: signature },
        hidden,
      })
      onClose()
    } catch (cause) {
      const failure = clientFailure(cause)
      const field = failure.code === 'validation' ? failure.field : null
      setError({ field, text: field === 'address' ? t('accounts:senderAddressInvalid') : errorText(cause) })
    }
  }

  const signatureItems: Record<string, string> = {
    [FOLLOW]: t('accounts:senderSignatureFollow'),
    [NONE]: t('accounts:senderSignatureNone'),
    ...Object.fromEntries(signatures.map((item) => [item.id, item.name])),
  }

  return (
    <Dialog open onOpenChange={(open) => !open && !save.isPending && onClose()}>
      <DialogContent className="sm:max-w-[460px]">
        <DialogHeader>
          <DialogTitle>{editing ? t('accounts:senderDialogEdit') : t('accounts:senderDialogNew')}</DialogTitle>
          <DialogDescription>{t('accounts:senderDialogDescription')}</DialogDescription>
        </DialogHeader>
        <form className="flex flex-col gap-4" onSubmit={(event) => { event.preventDefault(); void submit() }}>
          <Field data-invalid={fieldError('address') ? true : undefined}>
            <FieldLabel htmlFor="identity.address">{t('accounts:senderAddressLabel')}</FieldLabel>
            <Input id="identity.address" type="email" value={address} autoFocus spellCheck={false} autoComplete="off"
              aria-invalid={fieldError('address') ? true : undefined}
              onChange={(event) => { setAddress(event.target.value); if (error) setError(null) }} />
            {fieldError('address')
              ? <FieldError>{fieldError('address')}</FieldError>
              : otherDomain && <FieldDescription>{t('accounts:senderOtherDomain')}</FieldDescription>}
          </Field>
          <Field data-invalid={fieldError('senderName') ? true : undefined}>
            <FieldLabel htmlFor="identity.name">{t('accounts:senderName')}</FieldLabel>
            <Input id="identity.name" value={senderName} maxLength={128} placeholder={account.senderName ?? t('accounts:senderNamePlaceholder')}
              onChange={(event) => { setSenderName(event.target.value); if (error) setError(null) }} />
            {fieldError('senderName')
              ? <FieldError>{fieldError('senderName')}</FieldError>
              : <FieldDescription>{t('accounts:senderAliasNameHint')}</FieldDescription>}
          </Field>
          <Field data-invalid={fieldError('replyTo') ? true : undefined}>
            <FieldLabel htmlFor="identity.replyTo">{t('accounts:senderReplyTo')}</FieldLabel>
            <Input id="identity.replyTo" type="email" value={replyTo} spellCheck={false} autoComplete="off" placeholder={t('accounts:senderReplyToPlaceholder')}
              onChange={(event) => { setReplyTo(event.target.value); if (error) setError(null) }} />
            {fieldError('replyTo')
              ? <FieldError>{t('accounts:senderAddressInvalid')}</FieldError>
              : <FieldDescription>{t('accounts:senderReplyToHint')}</FieldDescription>}
          </Field>
          <Field>
            <FieldLabel htmlFor="identity.signature">{t('accounts:senderSignature')}</FieldLabel>
            <Select value={signature in signatureItems ? signature : FOLLOW} items={signatureItems}
              onValueChange={(next: string | null) => next && setSignature(next)}>
              <SelectTrigger id="identity.signature" className="w-full"><SelectValue /></SelectTrigger>
              <SelectContent>
                {Object.entries(signatureItems).map(([value, label]) => (
                  <SelectItem key={value} value={value}>{label}</SelectItem>
                ))}
              </SelectContent>
            </Select>
          </Field>
          <Field orientation="horizontal">
            <Switch id="identity.hidden" checked={hidden} onCheckedChange={setHidden} />
            <FieldLabel htmlFor="identity.hidden" className="font-normal">{t('accounts:senderHidden')}</FieldLabel>
          </Field>
          {error && !error.field && <ErrorNotice message={t('accounts:profileNotSaved')} detail={error.text} />}
          <DialogFooter>
            <Button type="button" variant="ghost" disabled={save.isPending} onClick={onClose}>{t('accounts:senderCancel')}</Button>
            <Button type="submit" disabled={save.isPending}>{save.isPending ? t('accounts:savingStatus') : t('accounts:senderSave')}</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
