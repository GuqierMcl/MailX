import { useId, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Spinner } from '@/components/ui/spinner'
import { toast } from '@/components/ui/toast'
import type {
  Account, OpenPgpKeyAlgorithm, OpenPgpKeyInfo, OpenPgpLookupResult, OpenPgpRevocationReason,
} from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import {
  formatFingerprint, useGenerateOpenPgpKey, useImportOpenPgpKeys, useLookupOpenPgpKey,
  useRevokeOpenPgpKey, useSetOpenPgpExpiry,
} from './openpgp-queries'

/** Matches the core's `MIN_BACKUP_PASSPHRASE_CHARS`. */
export const MIN_BACKUP_PASSPHRASE_CHARS = 8

/** Expiry choices, in days; `never` does not expire. Three years is Thunderbird's default. */
type ExpiryChoice = '365' | '730' | '1095' | '1825' | 'never'
const DEFAULT_EXPIRY: ExpiryChoice = '1095'

function expiryDays(choice: ExpiryChoice): number | null {
  return choice === 'never' ? null : Number(choice)
}

function expiryItems(): Record<ExpiryChoice, string> {
  return {
    365: t('settings:openpgpExpiry1y'),
    730: t('settings:openpgpExpiry2y'),
    1095: t('settings:openpgpExpiry3y'),
    1825: t('settings:openpgpExpiry5y'),
    never: t('settings:openpgpNeverExpires'),
  }
}

function SelectField<T extends string>({ id, label, value, items, onChange, disabled }: {
  id: string
  label: string
  value: T
  items: Record<T, string>
  onChange: (value: T) => void
  disabled?: boolean
}) {
  return (
    <div className="flex flex-col gap-1.5">
      <Label htmlFor={id}>{label}</Label>
      <Select value={value} items={items} disabled={disabled} onValueChange={(next: string | null) => next !== null && onChange(next as T)}>
        <SelectTrigger id={id} className="w-full"><SelectValue /></SelectTrigger>
        <SelectContent>{(Object.entries(items) as [T, string][]).map(([key, text]) => <SelectItem key={key} value={key}>{text}</SelectItem>)}</SelectContent>
      </Select>
    </div>
  )
}

/** The frame every key dialog shares: title, hint, fields, an error, Cancel and the submit action. */
function KeyFormDialog({ open, title, hint, busy, error, onClose, onSubmit, action, children }: {
  open: boolean
  title: string
  hint: string
  busy: boolean
  error?: ReactNode
  onClose: () => void
  onSubmit: () => void
  /** The submit button. */
  action: ReactNode
  children: ReactNode
}) {
  return (
    <Dialog open={open} onOpenChange={(next) => !next && onClose()}>
      <DialogContent>
        <form onSubmit={(event) => { event.preventDefault(); onSubmit() }} className="flex flex-col gap-4">
          <DialogHeader>
            <DialogTitle>{title}</DialogTitle>
            <DialogDescription>{hint}</DialogDescription>
          </DialogHeader>
          {children}
          {error}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose} disabled={busy}>{t('settings:openpgpCancel')}</Button>
            {action}
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}

function Failure({ when, message, cause }: { when: boolean; message: string; cause: unknown }) {
  return when ? <ErrorNotice message={message} detail={errorText(cause)} /> : null
}

/** Creates a new key for one of the user's addresses (Thunderbird's "Create new OpenPGP key"). */
export function GenerateKeyDialog({ client, open, ownAddresses, onClose, onGenerated }: {
  client: MailxClient
  open: boolean
  ownAddresses: string[]
  onClose: () => void
  onGenerated: (fingerprint: string) => void
}) {
  useTranslation()
  const generate = useGenerateOpenPgpKey(client)
  const [address, setAddress] = useState('')
  const [name, setName] = useState('')
  const [algorithm, setAlgorithm] = useState<OpenPgpKeyAlgorithm>('curve25519')
  const [expiry, setExpiry] = useState<ExpiryChoice>(DEFAULT_EXPIRY)
  const ids = { address: useId(), name: useId(), algorithm: useId(), expiry: useId() }
  const chosen = address || ownAddresses[0] || ''

  const close = () => {
    if (generate.isPending) return
    generate.reset()
    setName('')
    setAddress('')
    onClose()
  }
  const submit = () => {
    generate.mutate({ address: chosen, name, algorithm, expiresInDays: expiryDays(expiry) }, {
      onSuccess: (result) => {
        setName('')
        setAddress('')
        onGenerated(result.fingerprint)
      },
    })
  }
  const addresses = Object.fromEntries(ownAddresses.map((value) => [value, value])) as Record<string, string>

  return (
    <KeyFormDialog open={open} title={t('settings:openpgpGenerateTitle')} hint={t('settings:openpgpGenerateHint')} busy={generate.isPending}
      onClose={close} onSubmit={submit}
      error={<Failure when={generate.isError} message={t('settings:openpgpGenerateFailed')} cause={generate.error} />}
      action={<Button type="submit" disabled={generate.isPending || !chosen}>
        {generate.isPending && <Spinner />}
        {generate.isPending ? t('settings:openpgpGenerating') : t('settings:openpgpGenerate')}
      </Button>}>
      <SelectField id={ids.address} label={t('settings:openpgpGenerateAddress')} value={chosen} items={addresses}
        onChange={setAddress} disabled={generate.isPending} />
      <div className="flex flex-col gap-1.5">
        <Label htmlFor={ids.name}>{t('settings:openpgpGenerateName')}</Label>
        <Input id={ids.name} value={name} maxLength={200} disabled={generate.isPending}
          placeholder={t('settings:openpgpGenerateNamePlaceholder')} onChange={(event) => setName(event.target.value)} />
      </div>
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
        <SelectField id={ids.algorithm} label={t('settings:openpgpGenerateAlgorithm')} value={algorithm}
          items={{ curve25519: t('settings:openpgpAlgorithmEcc'), rsa3072: 'RSA 3072', rsa4096: 'RSA 4096' }}
          onChange={setAlgorithm} disabled={generate.isPending} />
        <SelectField id={ids.expiry} label={t('settings:openpgpGenerateExpiry')} value={expiry} items={expiryItems()}
          onChange={setExpiry} disabled={generate.isPending} />
      </div>
    </KeyFormDialog>
  )
}

/** Moves the expiry of one of the user's keys. */
export function ExpiryDialog({ client, openPgpKey, onClose }: {
  client: MailxClient
  openPgpKey: OpenPgpKeyInfo | null
  onClose: () => void
}) {
  useTranslation()
  const setExpiry = useSetOpenPgpExpiry(client)
  const [expiry, setChoice] = useState<ExpiryChoice>(DEFAULT_EXPIRY)
  const id = useId()
  const close = () => {
    if (setExpiry.isPending) return
    setExpiry.reset()
    onClose()
  }
  const submit = () => {
    if (!openPgpKey) return
    setExpiry.mutate({ fingerprint: openPgpKey.fingerprint, expiresInDays: expiryDays(expiry) }, {
      onSuccess: () => {
        toast.success(t('settings:openpgpExpiryChanged'))
        onClose()
      },
    })
  }
  return (
    <KeyFormDialog open={openPgpKey !== null} title={t('settings:openpgpExpiryTitle')} hint={t('settings:openpgpExpiryHint')} busy={setExpiry.isPending}
      onClose={close} onSubmit={submit}
      error={<Failure when={setExpiry.isError} message={t('settings:openpgpExpiryFailed')} cause={setExpiry.error} />}
      action={<Button type="submit" disabled={setExpiry.isPending}>{setExpiry.isPending && <Spinner />}{t('settings:openpgpExpirySave')}</Button>}>
      <SelectField id={id} label={t('settings:openpgpExpiryNew')} value={expiry} items={expiryItems()} onChange={setChoice} disabled={setExpiry.isPending} />
    </KeyFormDialog>
  )
}

/** Revokes one of the user's keys; permanent, so it asks for a reason and a deliberate click. */
export function RevokeDialog({ client, openPgpKey, onClose }: {
  client: MailxClient
  openPgpKey: OpenPgpKeyInfo | null
  onClose: () => void
}) {
  useTranslation()
  const revoke = useRevokeOpenPgpKey(client)
  const [reason, setReason] = useState<OpenPgpRevocationReason>('retired')
  const id = useId()
  const close = () => {
    if (revoke.isPending) return
    revoke.reset()
    onClose()
  }
  const submit = () => {
    if (!openPgpKey) return
    revoke.mutate({ fingerprint: openPgpKey.fingerprint, reason, confirm: true }, {
      onSuccess: () => {
        toast.success(t('settings:openpgpRevoked'))
        onClose()
      },
    })
  }
  return (
    <KeyFormDialog open={openPgpKey !== null} title={t('settings:openpgpRevokeTitle')}
      hint={t('settings:openpgpRevokeHint', { name: openPgpKey?.userIds[0]?.value ?? openPgpKey?.keyId ?? '' })} busy={revoke.isPending}
      onClose={close} onSubmit={submit}
      error={<Failure when={revoke.isError} message={t('settings:openpgpRevokeFailed')} cause={revoke.error} />}
      action={<Button type="submit" variant="destructive" disabled={revoke.isPending}>{revoke.isPending && <Spinner />}{t('settings:openpgpRevoke')}</Button>}>
      <SelectField id={id} label={t('settings:openpgpRevokeReason')} value={reason} onChange={setReason} disabled={revoke.isPending}
        items={{
          retired: t('settings:openpgpRevokeRetired'),
          superseded: t('settings:openpgpRevokeSuperseded'),
          compromised: t('settings:openpgpRevokeCompromised'),
          noReason: t('settings:openpgpRevokeNoReason'),
        }} />
    </KeyFormDialog>
  )
}

/**
 * Saves a backup of a secret key, protected with a new passphrase the user
 * types twice. MailX's own protection passphrase never leaves the core.
 */
export function BackupDialog({ client, openPgpKey, onClose }: {
  client: MailxClient
  openPgpKey: OpenPgpKeyInfo | null
  onClose: () => void
}) {
  useTranslation()
  const [passphrase, setPassphrase] = useState('')
  const [repeat, setRepeat] = useState('')
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const ids = { passphrase: useId(), repeat: useId() }
  const tooShort = [...passphrase].length < MIN_BACKUP_PASSPHRASE_CHARS
  const mismatch = repeat.length > 0 && repeat !== passphrase
  const close = () => {
    if (saving) return
    setPassphrase('')
    setRepeat('')
    setError(null)
    onClose()
  }
  const submit = async () => {
    if (!openPgpKey || tooShort || repeat !== passphrase) return
    setSaving(true)
    setError(null)
    try {
      const outcome = await client.saveOpenPgpSecretKeyBackup({ fingerprint: openPgpKey.fingerprint, passphrase })
      if (outcome.status === 'cancelled') return
      toast.success(t('settings:openpgpBackupSaved'))
      setPassphrase('')
      setRepeat('')
      onClose()
    } catch (cause) {
      setError(cause)
    } finally {
      setSaving(false)
    }
  }
  return (
    <KeyFormDialog open={openPgpKey !== null} title={t('settings:openpgpBackupTitle')} hint={t('settings:openpgpBackupHint')} busy={saving}
      onClose={close} onSubmit={() => void submit()}
      error={<Failure when={error !== null} message={t('settings:openpgpBackupFailed')} cause={error} />}
      action={<Button type="submit" disabled={saving || tooShort || repeat !== passphrase}>{saving && <Spinner />}{t('settings:openpgpBackupSave')}</Button>}>
      <div className="flex flex-col gap-1.5">
        <Label htmlFor={ids.passphrase}>{t('settings:openpgpBackupPassphrase')}</Label>
        <Input id={ids.passphrase} type="password" autoComplete="new-password" value={passphrase} disabled={saving}
          onChange={(event) => setPassphrase(event.target.value)} />
        <p className="text-xs text-muted-foreground">{t('settings:openpgpBackupPassphraseHint', { count: MIN_BACKUP_PASSPHRASE_CHARS })}</p>
      </div>
      <div className="flex flex-col gap-1.5">
        <Label htmlFor={ids.repeat}>{t('settings:openpgpBackupRepeat')}</Label>
        <Input id={ids.repeat} type="password" autoComplete="new-password" value={repeat} disabled={saving}
          aria-invalid={mismatch || undefined} onChange={(event) => setRepeat(event.target.value)} />
        {mismatch && <p className="text-xs text-destructive">{t('settings:openpgpBackupMismatch')}</p>}
      </div>
    </KeyFormDialog>
  )
}

/**
 * Finds a correspondent's public key online (their domain's key directory,
 * then keys.openpgp.org) and imports it after the user checks it. Only runs
 * when asked, through the chosen account's connection settings.
 */
export function LookupDialog({ client, open, accounts, onClose }: {
  client: MailxClient
  open: boolean
  accounts: Account[]
  onClose: () => void
}) {
  useTranslation()
  const lookup = useLookupOpenPgpKey(client)
  const importKeys = useImportOpenPgpKeys(client)
  const [address, setAddress] = useState('')
  const [accountId, setAccountId] = useState('')
  const [result, setResult] = useState<OpenPgpLookupResult | null>(null)
  const ids = { address: useId(), account: useId() }
  const chosenAccount = (accountId && accounts.some((account) => account.id === accountId) ? accountId : accounts[0]?.id) ?? ''
  const busy = lookup.isPending || importKeys.isPending

  const close = () => {
    if (busy) return
    lookup.reset()
    importKeys.reset()
    setResult(null)
    setAddress('')
    onClose()
  }
  const search = () => {
    setResult(null)
    importKeys.reset()
    lookup.mutate({ accountId: chosenAccount, address: address.trim() }, { onSuccess: setResult })
  }
  const importFound = () => {
    if (result?.status !== 'found') return
    importKeys.mutate({
      source: { kind: 'armored', text: result.armored },
      fingerprints: result.preview.candidates.map((candidate) => candidate.key.fingerprint),
      passphrase: null,
    }, {
      onSuccess: () => {
        toast.success(t('settings:openpgpLookupImported'))
        lookup.reset()
        setResult(null)
        onClose()
      },
    })
  }
  const accountItems = Object.fromEntries(accounts.map((account) => [account.id, account.emailAddress || account.displayName])) as Record<string, string>

  return (
    <KeyFormDialog open={open} title={t('settings:openpgpLookupTitle')} hint={t('settings:openpgpLookupHint')} busy={busy}
      onClose={close} onSubmit={result?.status === 'found' ? importFound : search}
      error={<>
        <Failure when={lookup.isError} message={t('settings:openpgpLookupFailed')} cause={lookup.error} />
        <Failure when={importKeys.isError} message={t('settings:openpgpImportFailed')} cause={importKeys.error} />
      </>}
      action={result?.status === 'found'
        ? <Button type="submit" disabled={busy}>{importKeys.isPending && <Spinner />}{t('settings:openpgpLookupImport')}</Button>
        : <Button type="submit" disabled={busy || !address.trim() || !chosenAccount}>{lookup.isPending && <Spinner />}{t('settings:openpgpLookupSearch')}</Button>}>
      <div className="flex flex-col gap-1.5">
        <Label htmlFor={ids.address}>{t('settings:openpgpLookupAddress')}</Label>
        <Input id={ids.address} type="email" value={address} disabled={busy} autoFocus
          onChange={(event) => setAddress(event.target.value)} placeholder="name@example.com" />
      </div>
      {accounts.length > 1 && (
        <SelectField id={ids.account} label={t('settings:openpgpLookupAccount')} value={chosenAccount} items={accountItems}
          onChange={setAccountId} disabled={busy} />
      )}
      {result?.status === 'notFound' && <p role="status" className="text-sm text-muted-foreground select-text">{t('settings:openpgpLookupNotFound', { address: address.trim() })}</p>}
      {result?.status === 'found' && (
        <div role="status" className="flex flex-col gap-2 rounded-lg bg-foreground/[0.03] p-3 text-sm">
          <span className="text-xs text-muted-foreground">
            {result.source === 'wkd' ? t('settings:openpgpLookupFromWkd') : t('settings:openpgpLookupFromKoo')}
          </span>
          {result.preview.candidates.map(({ key, existing }) => (
            <div key={key.fingerprint} className="flex flex-col gap-0.5">
              <span className="font-medium select-text">{key.userIds[0]?.value ?? key.keyId}</span>
              <span className="font-mono text-xs break-all text-muted-foreground select-all">{formatFingerprint(key.fingerprint)}</span>
              {existing !== 'none' && <span className="text-xs text-muted-foreground">{t('settings:openpgpLookupKnown')}</span>}
            </div>
          ))}
          <span className="text-xs text-muted-foreground">{t('settings:openpgpLookupVerify')}</span>
        </div>
      )}
    </KeyFormDialog>
  )
}
