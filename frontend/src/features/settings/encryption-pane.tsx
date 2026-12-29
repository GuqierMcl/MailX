import { useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  ArrowRight01Icon, Copy01Icon, Delete02Icon, FileImportIcon, Key01Icon, Search01Icon,
} from '@hugeicons/core-free-icons'
import { i18n, t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { writeClipboardText } from '@/lib/clipboard'
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent,
  AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { ErrorNotice } from '@/components/error-notice'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { Delayed } from '@/components/ui/delayed'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import { toast } from '@/components/ui/toast'
import type { OpenPgpImportResult, OpenPgpKeyInfo, OpenPgpSubkey } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { openPgpKeys } from '@/lib/query-client'
import { OpenPgpImportDialog } from './openpgp-import-dialog'
import { BackupDialog, ExpiryDialog, GenerateKeyDialog, LookupDialog, RevokeDialog } from './openpgp-key-dialogs'
import {
  formatFingerprint, useDeleteOpenPgpKey, useOpenPgpState, useSetOpenPgpSenderDefaults, useSetOpenPgpSenderKey,
} from './openpgp-queries'
import { SettingsDisclosure, SettingsGroup, SettingsLoadError, SettingsPage, SettingsSaveError } from './settings-layout'
import { SmimePane } from './smime-pane'

/** Select value for "no personal key". Fingerprints are hex, so it cannot collide. */
const NO_KEY = 'none'

/**
 * OpenPGP key manager: generate or import keys, find a correspondent's key
 * online, see what each key can do, copy a public key to share it, change the
 * expiry of, back up, revoke or delete keys, and choose the personal key and
 * defaults of each of the user's addresses (docs/architecture/openpgp.md).
 */
export function EncryptionPane({ client }: { client: MailxClient }) {
  useTranslation()
  const state = useOpenPgpState(client)
  const setSenderKey = useSetOpenPgpSenderKey(client)
  const setDefaults = useSetOpenPgpSenderDefaults(client)
  const deleteKey = useDeleteOpenPgpKey(client)
  const [importing, setImporting] = useState(false)
  const [generating, setGenerating] = useState(false)
  const [lookingUp, setLookingUp] = useState(false)
  const [removing, setRemoving] = useState<OpenPgpKeyInfo | null>(null)
  const [extending, setExtending] = useState<OpenPgpKeyInfo | null>(null)
  const [revoking, setRevoking] = useState<OpenPgpKeyInfo | null>(null)
  const [backingUp, setBackingUp] = useState<OpenPgpKeyInfo | null>(null)
  const accounts = useQuery({ queryKey: [...openPgpKeys.all, 'accounts'], queryFn: () => client.listAccounts() })
  const remoteAccounts = (accounts.data ?? []).filter((account) => account.authentication.kind !== 'local')

  if (state.isPending) return <Delayed><div className="flex justify-center p-10"><Spinner className="size-5" /></div></Delayed>
  if (state.isError) return <SettingsLoadError error={state.error} onRetry={() => void state.refetch()} disabled={state.isFetching} />

  const { keys, ownAddresses, senderKeys } = state.data
  const personalKeys = keys.filter((key) => key.hasSecret && key.status !== 'revoked')
  const keyLabel = (key: OpenPgpKeyInfo) => `${key.userIds[0]?.value ?? key.keyId} · ${key.keyId.slice(-8)}`

  const copyPublicKey = async (key: OpenPgpKeyInfo) => {
    try {
      const publicKey = await client.exportOpenPgpPublicKey(key.fingerprint)
      if (await writeClipboardText(publicKey)) toast.success(t('settings:openpgpPublicKeyCopied'))
      else toast.error(t('settings:openpgpCopyFailed'))
    } catch (cause) {
      toast.error(t('settings:openpgpCopyFailed'), { description: errorText(cause) })
    }
  }

  const imported = (result: OpenPgpImportResult) => {
    setImporting(false)
    const changed = result.outcomes.filter((outcome) => outcome.change !== 'unchanged').length
    toast.success(changed === 0
      ? t('settings:openpgpImportNothingNew')
      : t('settings:openpgpImported', { count: changed }))
  }

  const confirmDelete = () => {
    if (!removing) return
    deleteKey.mutate({ fingerprint: removing.fingerprint, confirmSecret: removing.hasSecret }, {
      onSuccess: () => setRemoving(null),
    })
  }

  return (
    <SettingsPage>
      <SettingsGroup title={t('settings:openpgpPersonalKeys')} description={t('settings:openpgpPersonalKeysDescription')} anchor="encryption.personalKeys">
        {ownAddresses.length === 0 ? (
          <p className="py-3 text-sm text-muted-foreground">{t('settings:openpgpNoAddresses')}</p>
        ) : ownAddresses.map((address) => {
          const binding = senderKeys.find((entry) => entry.address === address)
          const bound = binding?.fingerprint ?? NO_KEY
          const items: Record<string, string> = { [NO_KEY]: t('settings:openpgpNoPersonalKey') }
          for (const key of personalKeys) items[key.fingerprint] = keyLabel(key)
          // A bound key that is now revoked still shows, so the row reflects what is stored.
          const boundKey = keys.find((key) => key.fingerprint === bound)
          if (boundKey && !(bound in items)) items[bound] = keyLabel(boundKey)
          const id = `openpgp.sender.${address}`
          return (
            <div key={address} data-settings-row="" className="flex flex-col gap-2.5">
              <div className="flex min-w-0 flex-col gap-2 @md/field-group:flex-row @md/field-group:items-center @md/field-group:justify-between @md/field-group:gap-x-6">
                <label htmlFor={id} title={address} className="min-w-0 flex-1 truncate text-sm leading-snug font-medium select-text">
                  {address}
                </label>
                <Select value={bound} items={items} disabled={setSenderKey.isPending}
                  onValueChange={(value: string | null) => {
                    if (value !== null && value !== bound) setSenderKey.mutate({ address, fingerprint: value === NO_KEY ? null : value })
                  }}>
                  <SelectTrigger id={id} className="w-full shrink-0 @md/field-group:w-56"><SelectValue /></SelectTrigger>
                  <SelectContent>{Object.entries(items).map(([value, label]) => <SelectItem key={value} value={value}>{label}</SelectItem>)}</SelectContent>
                </Select>
              </div>
              {binding && (
                <div className="flex flex-col gap-2 pl-4">
                  <label className="flex items-center justify-between gap-3 text-sm text-muted-foreground">
                    {t('settings:openpgpEncryptByDefault')}
                    <Switch checked={binding.encryptByDefault} disabled={setDefaults.isPending}
                      onCheckedChange={(checked: boolean) => setDefaults.mutate({ address, encryptByDefault: checked, signByDefault: binding.signByDefault })} />
                  </label>
                  <label className="flex items-center justify-between gap-3 text-sm text-muted-foreground">
                    {t('settings:openpgpSignByDefault')}
                    <Switch checked={binding.signByDefault} disabled={setDefaults.isPending}
                      onCheckedChange={(checked: boolean) => setDefaults.mutate({ address, encryptByDefault: binding.encryptByDefault, signByDefault: checked })} />
                  </label>
                </div>
              )}
            </div>
          )
        })}
        <SettingsSaveError update={setSenderKey} />
        <SettingsSaveError update={setDefaults} />
      </SettingsGroup>

      <SettingsDisclosure
        title={t('settings:openpgpKeyManager')}
        summary={keys.length === 0 ? t('settings:openpgpNoKeys') : t('settings:openpgpKeyCount', { count: keys.length })}
        anchor="encryption.keyManager"
        childAnchors={['encryption.keyManager']}
      >
        <p className="pt-3 pb-1 text-xs leading-relaxed text-muted-foreground">{t('settings:openpgpKeyManagerDescription')}</p>
        <div className="flex items-center justify-between gap-3 py-3">
          <p className="text-sm text-muted-foreground">
            {keys.length === 0 ? t('settings:openpgpNoKeys') : t('settings:openpgpKeyCount', { count: keys.length })}
          </p>
          <div className="flex flex-wrap justify-end gap-2">
            <Button variant="outline" size="sm" onClick={() => setGenerating(true)} disabled={ownAddresses.length === 0}>
              <HugeiconsIcon icon={Key01Icon} strokeWidth={2} />
              {t('settings:openpgpGenerateOpen')}
            </Button>
            <Button variant="outline" size="sm" onClick={() => setImporting(true)}>
              <HugeiconsIcon icon={FileImportIcon} strokeWidth={2} />
              {t('settings:openpgpImport')}
            </Button>
            <Button variant="outline" size="sm" onClick={() => setLookingUp(true)} disabled={accounts.isSuccess && remoteAccounts.length === 0}>
              <HugeiconsIcon icon={Search01Icon} strokeWidth={2} />
              {t('settings:openpgpLookupOpen')}
            </Button>
          </div>
        </div>
        {keys.length > 0 && (
          <ul className="-mx-2 flex flex-col gap-1 pb-3" aria-label={t('settings:openpgpKeyManager')}>
            {keys.map((key) => (
              <KeyRow key={key.fingerprint} openPgpKey={key}
                onCopy={() => void copyPublicKey(key)}
                onExtend={() => setExtending(key)}
                onBackup={() => setBackingUp(key)}
                onRevoke={() => setRevoking(key)}
                onDelete={() => {
                  deleteKey.reset()
                  setRemoving(key)
                }} />
            ))}
          </ul>
        )}
      </SettingsDisclosure>

      <SmimePane client={client} />

      <OpenPgpImportDialog client={client} open={importing} onClose={() => setImporting(false)} onImported={imported} />
      <GenerateKeyDialog client={client} open={generating} ownAddresses={ownAddresses} onClose={() => setGenerating(false)}
        onGenerated={() => {
          setGenerating(false)
          toast.success(t('settings:openpgpGenerated'))
        }} />
      <LookupDialog client={client} open={lookingUp} accounts={remoteAccounts} onClose={() => setLookingUp(false)} />
      <ExpiryDialog client={client} openPgpKey={extending} onClose={() => setExtending(null)} />
      <RevokeDialog client={client} openPgpKey={revoking} onClose={() => setRevoking(null)} />
      <BackupDialog client={client} openPgpKey={backingUp} onClose={() => setBackingUp(null)} />

      <AlertDialog open={removing !== null} onOpenChange={(open) => !open && setRemoving(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              {removing?.hasSecret ? t('settings:openpgpDeleteSecretTitle') : t('settings:openpgpDeleteTitle')}
            </AlertDialogTitle>
            <AlertDialogDescription>
              {removing?.hasSecret
                ? t('settings:openpgpDeleteSecretHint', { name: removing.userIds[0]?.value ?? removing.keyId })
                : t('settings:openpgpDeleteHint', { name: removing?.userIds[0]?.value ?? removing?.keyId ?? '' })}
            </AlertDialogDescription>
          </AlertDialogHeader>
          {deleteKey.isError && <ErrorNotice message={t('settings:openpgpDeleteFailed')} detail={errorText(deleteKey.error)} />}
          <AlertDialogFooter>
            <AlertDialogCancel disabled={deleteKey.isPending}>{t('settings:openpgpCancel')}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" disabled={deleteKey.isPending} onClick={confirmDelete}>
              {removing?.hasSecret ? t('settings:openpgpDeleteSecret') : t('settings:openpgpDelete')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SettingsPage>
  )
}

function formatDate(value: string): string {
  return new Intl.DateTimeFormat(i18n.language || undefined, { dateStyle: 'medium' }).format(new Date(value))
}

function usageLabel(item: { canEncrypt: boolean; canSign: boolean }): string {
  const parts = [item.canSign && t('settings:openpgpUsageSign'), item.canEncrypt && t('settings:openpgpUsageEncrypt')].filter(Boolean)
  return parts.length ? parts.join(' · ') : t('settings:openpgpUsageNone')
}

function KeyRow({ openPgpKey: key, onCopy, onExtend, onBackup, onRevoke, onDelete }: {
  openPgpKey: OpenPgpKeyInfo
  onCopy: () => void
  onExtend: () => void
  onBackup: () => void
  onRevoke: () => void
  onDelete: () => void
}) {
  useTranslation()
  const primary = key.userIds[0]
  return (
    <li className="rounded-lg transition-colors hover:bg-foreground/[0.03]">
      <Collapsible>
        <div className="flex items-center gap-2 px-2 py-2">
          <CollapsibleTrigger className="group/key flex min-w-0 flex-1 items-center gap-2 rounded-md text-left outline-none focus-visible:ring-2 focus-visible:ring-ring/30">
            <HugeiconsIcon icon={ArrowRight01Icon} strokeWidth={2} aria-hidden
              className="size-4 shrink-0 text-muted-foreground transition-transform group-data-[panel-open]/key:rotate-90" />
            <span className="flex min-w-0 flex-col">
              <span className="truncate text-sm font-medium">{primary?.name ?? primary?.value ?? key.keyId}</span>
              <span className="truncate text-xs text-muted-foreground">
                {[primary?.email, key.keyId.match(/.{1,4}/g)?.join(' ')].filter(Boolean).join(' · ')}
              </span>
            </span>
          </CollapsibleTrigger>
          <span className="flex shrink-0 items-center gap-1.5">
            {key.hasSecret && <Badge variant="secondary">{t('settings:openpgpSecretKey')}</Badge>}
            {key.status !== 'valid' && <Badge variant="destructive">{t(`settings:openpgpStatus_${key.status}`)}</Badge>}
          </span>
          <Button variant="ghost" size="icon-sm" aria-label={t('settings:openpgpCopyPublicKey')} title={t('settings:openpgpCopyPublicKey')} onClick={onCopy}>
            <HugeiconsIcon icon={Copy01Icon} strokeWidth={2} />
          </Button>
          <Button variant="ghost" size="icon-sm" aria-label={t('settings:openpgpDelete')} title={t('settings:openpgpDelete')} onClick={onDelete}>
            <HugeiconsIcon icon={Delete02Icon} strokeWidth={2} />
          </Button>
        </div>
        <CollapsibleContent>
          <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1.5 px-8 pb-3 text-xs select-text [&_dt]:select-none">
            <dt className="text-muted-foreground">{t('settings:openpgpFingerprint')}</dt>
            <dd className="font-mono break-all select-all">{formatFingerprint(key.fingerprint)}</dd>
            <dt className="text-muted-foreground">{t('settings:openpgpAlgorithm')}</dt>
            <dd>{key.algorithm}</dd>
            <dt className="text-muted-foreground">{t('settings:openpgpCreated')}</dt>
            <dd>{formatDate(key.createdAt)}</dd>
            <dt className="text-muted-foreground">{t('settings:openpgpExpires')}</dt>
            <dd>{key.expiresAt ? formatDate(key.expiresAt) : t('settings:openpgpNeverExpires')}</dd>
            <dt className="text-muted-foreground">{t('settings:openpgpUsage')}</dt>
            <dd>{usageLabel(key)}</dd>
            {key.userIds.length > 1 && (
              <>
                <dt className="text-muted-foreground">{t('settings:openpgpUserIds')}</dt>
                <dd className="flex flex-col gap-0.5">
                  {key.userIds.map((userId) => (
                    <span key={userId.value} className={userId.revoked ? 'text-muted-foreground line-through' : undefined}>{userId.value}</span>
                  ))}
                </dd>
              </>
            )}
            {key.subkeys.length > 0 && (
              <>
                <dt className="text-muted-foreground">{t('settings:openpgpSubkeys')}</dt>
                <dd className="flex flex-col gap-0.5">
                  {key.subkeys.map((subkey) => <SubkeyLine key={subkey.fingerprint} subkey={subkey} />)}
                </dd>
              </>
            )}
          </dl>
          {key.hasSecret && (
            <div className="flex flex-wrap gap-2 px-8 pb-3">
              {key.status !== 'revoked' && <Button variant="outline" size="xs" onClick={onExtend}>{t('settings:openpgpExpiryOpen')}</Button>}
              <Button variant="outline" size="xs" onClick={onBackup}>{t('settings:openpgpBackupOpen')}</Button>
              {key.status !== 'revoked' && <Button variant="outline" size="xs" onClick={onRevoke}>{t('settings:openpgpRevokeOpen')}</Button>}
            </div>
          )}
        </CollapsibleContent>
      </Collapsible>
    </li>
  )
}

function SubkeyLine({ subkey }: { subkey: OpenPgpSubkey }) {
  const parts = [
    subkey.algorithm,
    usageLabel(subkey),
    subkey.expiresAt ? t('settings:openpgpExpiresOn', { date: formatDate(subkey.expiresAt) }) : null,
    subkey.status !== 'valid' ? t(`settings:openpgpStatus_${subkey.status}`) : null,
  ].filter(Boolean)
  return <span>{parts.join(' · ')}</span>
}
