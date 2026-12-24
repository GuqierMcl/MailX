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
import { Textarea } from '@/components/ui/textarea'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { SettingsGroup } from '@/features/settings/settings-layout'
import { useSignatures } from '@/features/settings/signature-queries'
import { useTemplates } from '@/features/settings/template-queries'
import { ALL_TEMPLATE_KINDS } from '@/features/settings/template-defaults'
import { SentFolderField } from './sent-folder-field'
import type {
  Account, AccountTemplateMode, DraftKind, IdentityReplySignature, IdentitySignature, SavePrimaryIdentityRequest, SenderIdentity,
} from '@/generated/accounts'
import { clientFailure, type ClientFailure, type MailxClient } from '@/lib/mailx-client'
import { isGraphAccount } from './account-status'
import { AliasSmtpFields, AliasSmtpSummary } from './alias-smtp'
import { aliasSmtpDraft, smtpChange } from './alias-smtp-draft'
import { isValidIdentityAddress } from '@/lib/sender-identities'
import { isValidAddress, mergeRecipients, parseRecipients } from '@/features/composer/address-parse'
import {
  useDeleteIdentity, useDismissIdentitySuggestion, useIdentities, useIdentitySuggestions,
  useSaveIdentity, useSaveIdentitySmtp, useRemoveIdentitySmtp, useSavePrimaryIdentity, useSetDefaultIdentity,
} from './identity-queries'

const FOLLOW = '__follow__'
const NONE = '__none__'
const AUTO = '__auto__'
const SAME_AS_NEW = '__same_as_new__'
const FOLLOW_ACCOUNT = '__follow_account__'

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
  const [editing, setEditing] = useState<{ kind: 'new'; address?: string } | { kind: 'edit'; identity: SenderIdentity } | null>(null)
  const [removing, setRemoving] = useState<SenderIdentity | null>(null)
  const [problem, setProblem] = useState<string | null>(null)

  const own = (identities.data ?? []).filter((identity) => identity.accountId === account.id)
  const primary: SenderIdentity = own.find((identity) => identity.isPrimary) ?? {
    id: null, accountId: account.id, address: account.emailAddress, senderName: account.senderName, replyTo: null, bcc: [],
    smtp: null, sentFolder: null, isWildcard: false, signature: { mode: 'followAccount' }, replySignature: { mode: 'auto' }, template: [], hidden: false, isPrimary: true, isDefault: true,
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
            <span className="truncate text-sm select-text">{identity.address}</span>
            {identity.isWildcard && <Badge variant="secondary" className="h-5 shrink-0 px-1.5 text-[11px] font-normal">{t('accounts:senderWildcard')}</Badge>}
            {identity.isDefault && aliases.length > 0 && (
              <Badge variant="secondary" className="h-5 shrink-0 px-1.5 text-[11px] font-normal">{t('accounts:senderDefaultBadge')}</Badge>
            )}
            {identity.hidden && (
              <Badge variant="outline" className="h-5 shrink-0 px-1.5 text-[11px] font-normal">{t('accounts:senderHiddenBadge')}</Badge>
            )}
          </div>
          <span className="truncate text-xs text-muted-foreground select-text">
            {[name, identity.replyTo && t('accounts:senderReplyToShort', { address: identity.replyTo }),
              identity.bcc.length > 0 && t('accounts:senderBccCount', { count: identity.bcc.length }), identity.isPrimary && t('accounts:senderPrimary')]
              .filter(Boolean).join(' · ')}
          </span>
          {!('ews' in account) && !isGraphAccount(account) && !identity.isPrimary && identity.id && identity.smtp && !editing && (
            <AliasSmtpSummary key={JSON.stringify([account.revision, identity.smtp])} client={client}
              target={{ accountId: account.id, identityId: identity.id }} smtp={identity.smtp} />
          )}
        </div>
        {!identity.isDefault && !identity.isWildcard && (
          <Button variant="ghost" size="xs" disabled={busy}
            className="shrink-0 text-muted-foreground opacity-0 transition-opacity hover:text-foreground group-hover:opacity-100 focus-visible:opacity-100"
            onClick={() => makeDefault(identity)}>
            {t('accounts:senderSetDefault')}
          </Button>
        )}
        <Button variant="ghost" size="icon-sm" disabled={!client.available || !own.length} aria-label={t('accounts:senderEdit', { address: identity.address })}
          onClick={() => setEditing({ kind: 'edit', identity })}>
          <HugeiconsIcon icon={Edit02Icon} strokeWidth={2} />
        </Button>
        {!identity.isPrimary && (
          <Button variant="ghost" size="icon-sm" disabled={busy} aria-label={t('accounts:senderDelete', { address: identity.address })}
            onClick={() => setRemoving(identity)}>
            <HugeiconsIcon icon={Delete02Icon} strokeWidth={2} />
          </Button>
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
      <IdentitySuggestions client={client} accountId={account.id} onAdd={(address) => setEditing({ kind: 'new', address })} />
      {identities.isError && <ErrorNotice message={t('accounts:senderReadFailed')} detail={errorText(identities.error)}
        actionLabel={t('accounts:retryLoad')} onAction={() => void identities.refetch()} />}
      {problem && <ErrorNotice message={t('accounts:profileNotSaved')} detail={problem} />}
      {editing && (
        <IdentityDialog client={client} account={account} editing={editing.kind === 'edit' ? editing.identity : null}
          initialAddress={editing.kind === 'new' ? editing.address : undefined} onClose={() => setEditing(null)} />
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

function IdentitySuggestions({ client, accountId, onAdd }: {
  client: MailxClient; accountId: string; onAdd: (address: string) => void
}) {
  const suggestions = useIdentitySuggestions(client)
  const dismiss = useDismissIdentitySuggestion(client)
  const own = suggestions.data?.filter((item) => item.accountId === accountId)
  if (suggestions.isError || !own?.length) return null
  return (
    <div className="pb-3">
      <p className="text-xs text-muted-foreground">{t('accounts:senderSuggestions')}</p>
      <ul>
        {own.map(({ address, count }) => (
          <li className="flex flex-wrap items-center gap-2 py-1" key={address}>
            <span className="min-w-0 flex-1 truncate text-sm select-text">{address}</span>
            <span className="text-xs text-muted-foreground">{t('accounts:senderSuggestionCount', { count })}</span>
            <Button variant="ghost" size="xs" onClick={() => onAdd(address)}>{t('accounts:senderSuggestionAdd')}</Button>
            <Button variant="ghost" size="xs" disabled={dismiss.isPending}
              onClick={() => dismiss.mutate({ accountId, address })}>{t('accounts:senderSuggestionDismiss')}</Button>
          </li>
        ))}
      </ul>
      {dismiss.isError && <ErrorNotice message={t('accounts:senderDismissFailed')} detail={errorText(dismiss.error)} />}
    </div>
  )
}

function signatureValue(signature: IdentitySignature) {
  return signature.mode === 'followAccount' ? FOLLOW : signature.mode === 'none' ? NONE : signature.signatureId
}

function replySignatureValue(signature: IdentityReplySignature | undefined) {
  if (!signature || signature.mode === 'auto') return AUTO
  if (signature.mode === 'sameAsNew') return SAME_AS_NEW
  if (signature.mode === 'followAccount') return FOLLOW_ACCOUNT
  return signature.mode === 'none' ? NONE : signature.signatureId
}

function templateValue(selection: AccountTemplateMode | undefined) {
  if (!selection || selection.mode === 'followDefault') return FOLLOW
  return selection.mode === 'none' ? NONE : selection.templateId
}

/** The four kinds of mail, named as the template settings name them. */
function kindLabel(kind: DraftKind): string {
  switch (kind) {
    case 'new': return t('settings:templatesKindNew')
    case 'reply': return t('settings:templatesKindReply')
    case 'replyAll': return t('settings:templatesKindReplyAll')
    case 'forward': return t('settings:templatesKindForward')
  }
}

function IdentityDialog({ client, account, editing, initialAddress, onClose }: {
  client: MailxClient
  account: Account
  editing: SenderIdentity | null
  initialAddress?: string
  onClose: () => void
}) {
  useTranslation('accounts')
  const save = useSaveIdentity(client)
  const savePrimary = useSavePrimaryIdentity(client)
  const saveSmtp = useSaveIdentitySmtp(client)
  const removeSmtp = useRemoveIdentitySmtp(client)
  const [smtp, setSmtp] = useState(() => aliasSmtpDraft(editing?.smtp))
  const [smtpError, setSmtpError] = useState<ClientFailure | null>(null)
  const [aliasSaved, setAliasSaved] = useState(false)
  const [identityId, setIdentityId] = useState(editing?.id ?? undefined)
  const [savingServer, setSavingServer] = useState(false)
  const primary = editing?.isPrimary === true
  const supportsServer = !primary && !('ews' in account) && !isGraphAccount(account)
  const saving = save.isPending || savePrimary.isPending || savingServer
  const signatures = useSignatures(client).data?.signatures ?? []
  const templateList = useTemplates(client).data?.templates ?? []
  const [address, setAddress] = useState(editing?.address ?? initialAddress ?? '')
  const [senderName, setSenderName] = useState(editing?.senderName ?? '')
  const [replyTo, setReplyTo] = useState(editing?.replyTo ?? '')
  const [bccText, setBccText] = useState(editing?.bcc.join(', ') ?? '')
  const [sentFolder, setSentFolder] = useState(editing?.sentFolder ?? null)
  const [savedFolder, setSavedFolder] = useState(sentFolder)
  const folderChanged = sentFolder !== savedFolder
  const [signature, setSignature] = useState(signatureValue(editing?.signature ?? { mode: 'followAccount' }))
  const [replySignature, setReplySignature] = useState(replySignatureValue(editing?.replySignature))
  const [templateByKind, setTemplateByKind] = useState<Record<DraftKind, string>>(() => {
    const initial = {} as Record<DraftKind, string>
    for (const kind of ALL_TEMPLATE_KINDS) {
      initial[kind] = templateValue(editing?.template?.find((item) => item.kind === kind)?.selection)
    }
    return initial
  })
  const [hidden, setHidden] = useState(editing?.hidden ?? false)
  const [error, setError] = useState<{ field: string | null; text: string } | null>(null)

  const trimmed = address.trim()
  const domain = trimmed.includes('@') ? domainOf(trimmed) : ''
  const wildcard = trimmed.startsWith('*@') && domain.length > 0
  const otherDomain = domain.length > 0 && domain !== domainOf(account.emailAddress)
  const fieldError = (field: string) => (error?.field === field ? error.text : null)

  const submit = async () => {
    if (saving) return
    if (!primary && !isValidIdentityAddress(trimmed)) {
      setError({ field: 'address', text: t(trimmed ? 'accounts:senderAddressInvalid' : 'accounts:senderAddressRequired') })
      return
    }
    if (replyTo.trim() && !isValidAddress(replyTo.trim())) {
      setError({ field: 'replyTo', text: t('accounts:invalidEmail') })
      return
    }
    const recipients = parseRecipients(bccText)
    const bcc = mergeRecipients([], recipients).map((item) => item.address)
    if (recipients.some((item) => !item.valid) || bcc.length > 5) {
      setError({ field: 'bcc', text: t('accounts:senderBccInvalid') })
      return
    }
    setError(null)
    setSmtpError(null)
    let change: ReturnType<typeof smtpChange> = null
    if (supportsServer) {
      try { change = smtpChange(smtp, trimmed, editing?.smtp) }
      catch (cause) { setSmtpError(clientFailure(cause)); return }
    }
    try {
      if (primary) {
        const patch: SavePrimaryIdentityRequest = { accountId: account.id }
        const nextReplyTo = replyTo.trim() || null
        if (nextReplyTo !== editing.replyTo) patch.replyTo = nextReplyTo
        if (bcc.length !== editing.bcc.length || bcc.some((value, index) => value !== editing.bcc[index])) patch.bcc = bcc
        if (folderChanged) patch.sentFolder = sentFolder
        if ('replyTo' in patch || 'bcc' in patch || 'sentFolder' in patch) await savePrimary.mutateAsync(patch)
      } else {
        const next = await save.mutateAsync({
          accountId: account.id,
          id: identityId,
          address: trimmed,
          senderName: senderName.trim() || undefined,
          replyTo: replyTo.trim() || undefined,
          bcc,
          ...(folderChanged ? { sentFolder } : {}),
          signature: signature === FOLLOW ? { mode: 'followAccount' } : signature === NONE ? { mode: 'none' } : { mode: 'specific', signatureId: signature },
          replySignature: replySignature === AUTO
            ? { mode: 'auto' }
            : replySignature === SAME_AS_NEW
              ? { mode: 'sameAsNew' }
              : replySignature === FOLLOW_ACCOUNT
                ? { mode: 'followAccount' }
                : replySignature === NONE
                  ? { mode: 'none' }
                  : { mode: 'specific', signatureId: replySignature },
          template: ALL_TEMPLATE_KINDS.map((kind) => {
            const choice = templateChoice(kind)
            return {
              kind,
              selection: (choice === FOLLOW
                ? { mode: 'followDefault' }
                : choice === NONE ? { mode: 'none' } : { mode: 'specific', templateId: choice }) as AccountTemplateMode,
            }
          }),
          hidden,
        })
        if (change) {
          setSavedFolder(sentFolder)
          const savedId = identityId ?? next.find((item) => item.accountId === account.id && !item.isPrimary
            && item.address.toLowerCase() === trimmed.toLowerCase())?.id
          setAliasSaved(true)
          if (!savedId) throw new Error('Saved alias missing from identity list')
          setIdentityId(savedId)
          setSavingServer(true)
          setSmtp((current) => ({ ...current, password: { ...current.password, value: '' } }))
          const target = { accountId: account.id, identityId: savedId }
          try {
            if (change === 'remove') await removeSmtp.mutateAsync(target)
            else await saveSmtp({ ...target, ...change })
          } catch (cause) {
            const failure = clientFailure(cause)
            setSmtpError(failure.field === 'password' ? { ...failure, field: 'smtpPassword' } : failure)
            return
          } finally {
            setSavingServer(false)
          }
        }
      }
      onClose()
    } catch (cause) {
      const failure = clientFailure(cause)
      const field = failure.code === 'validation' && ['address', 'senderName', 'replyTo', 'bcc', 'sentFolder'].includes(failure.field ?? '') ? failure.field : null
      const text = field === 'address' ? t('accounts:senderAddressInvalid') : field === 'bcc' ? t('accounts:senderBccInvalid')
        : field === 'replyTo' ? t('accounts:invalidEmail') : field === 'sentFolder' ? t('accounts:sentFolderUnavailable') : errorText(cause)
      setError({ field, text })
    }
  }

  const signatureItems: Record<string, string> = {
    [FOLLOW]: t('accounts:senderSignatureFollow'),
    [NONE]: t('accounts:senderSignatureNone'),
    ...Object.fromEntries(signatures.map((item) => [item.id, item.name])),
  }
  const replySignatureItems: Record<string, string> = {
    [AUTO]: signature === FOLLOW
      ? t('accounts:senderReplySignatureAutoFollowAccount')
      : t('accounts:senderReplySignatureAutoSameAsNew'),
    [SAME_AS_NEW]: t('accounts:senderReplySignatureSameAsNew'),
    [FOLLOW_ACCOUNT]: t('accounts:senderReplySignatureFollowAccount'),
    [NONE]: t('accounts:senderSignatureNone'),
    ...Object.fromEntries(signatures.map((item) => [item.id, item.name])),
  }
  const templateItems: Record<string, string> = {
    [FOLLOW]: t('accounts:senderTemplateFollow'),
    [NONE]: t('accounts:senderTemplateNone'),
    ...Object.fromEntries(templateList.map((item) => [item.id, item.name])),
  }
  // A template deleted since it was chosen falls back to following the account.
  const templateChoice = (kind: DraftKind) => (templateByKind[kind] in templateItems ? templateByKind[kind] : FOLLOW)

  return (
    <Dialog open onOpenChange={(open) => !open && !saving && onClose()}>
      <DialogContent className="flex max-h-[min(680px,calc(100dvh-4rem))] flex-col gap-0 overflow-hidden p-0 sm:max-w-[460px]">
        <DialogHeader className="shrink-0 px-4 pt-4 pb-3 pr-10">
          <DialogTitle>{primary ? t('accounts:senderPrimaryEdit') : editing ? t('accounts:senderDialogEdit') : t('accounts:senderDialogNew')}</DialogTitle>
          <DialogDescription className={primary ? 'select-text' : undefined}>{primary ? t('accounts:senderPrimaryHint', { address: account.emailAddress }) : t('accounts:senderDialogDescription')}</DialogDescription>
        </DialogHeader>
        <form noValidate className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-4 pt-1 pb-4" onSubmit={(event) => { event.preventDefault(); void submit() }}>
          {!primary && <>
            <Field data-invalid={fieldError('address') ? true : undefined}>
              <FieldLabel htmlFor="identity.address">{t('accounts:senderAddressLabel')}</FieldLabel>
              <Input id="identity.address" type="email" value={address} autoFocus spellCheck={false} autoComplete="off"
                aria-invalid={fieldError('address') ? true : undefined}
                onChange={(event) => { setAddress(event.target.value); if (error) setError(null) }} />
              {fieldError('address')
                ? <FieldError>{fieldError('address')}</FieldError>
                : (wildcard || otherDomain) && <FieldDescription>{[
                  wildcard && t('accounts:senderWildcardHint', { domain }),
                  otherDomain && t('accounts:senderOtherDomain'),
                ].filter(Boolean).join(' ')}</FieldDescription>}
            </Field>
            <Field data-invalid={fieldError('senderName') ? true : undefined}>
              <FieldLabel htmlFor="identity.name">{t('accounts:senderName')}</FieldLabel>
              <Input id="identity.name" value={senderName} maxLength={128} placeholder={account.senderName ?? t('accounts:senderNamePlaceholder')}
                onChange={(event) => { setSenderName(event.target.value); if (error) setError(null) }} />
              {fieldError('senderName')
                ? <FieldError>{fieldError('senderName')}</FieldError>
                : <FieldDescription>{t('accounts:senderAliasNameHint')}</FieldDescription>}
            </Field>
          </>}
          <Field data-invalid={fieldError('replyTo') ? true : undefined}>
            <FieldLabel htmlFor="identity.replyTo">{t('accounts:senderReplyTo')}</FieldLabel>
            <Input id="identity.replyTo" type="email" value={replyTo} autoFocus={primary} aria-invalid={fieldError('replyTo') ? true : undefined}
              spellCheck={false} autoComplete="off" placeholder={t('accounts:senderReplyToPlaceholder')}
              onChange={(event) => { setReplyTo(event.target.value); if (error) setError(null) }} />
            {fieldError('replyTo')
              ? <FieldError>{fieldError('replyTo')}</FieldError>
              : <FieldDescription>{t('accounts:senderReplyToHint')}</FieldDescription>}
          </Field>
          <SentFolderField client={client} account={account} value={sentFolder} error={fieldError('sentFolder')}
            onChange={(value) => { setSentFolder(value); setError(null) }} />
          <Field data-invalid={fieldError('bcc') ? true : undefined}>
            <FieldLabel htmlFor="identity.bcc">{t('accounts:senderBcc')}</FieldLabel>
            <Textarea id="identity.bcc" value={bccText} rows={2} spellCheck={false} autoComplete="off"
              aria-invalid={fieldError('bcc') ? true : undefined}
              onChange={(event) => { setBccText(event.target.value); if (error) setError(null) }} />
            {fieldError('bcc') ? <FieldError>{fieldError('bcc')}</FieldError> : <FieldDescription>{t('accounts:senderBccHint')}</FieldDescription>}
          </Field>
          {!primary && <>
            <div className="grid grid-cols-2 gap-2">
              <Field>
                <FieldLabel htmlFor="identity.signature">{t('accounts:senderNewSignature')}</FieldLabel>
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
              <Field>
                <FieldLabel htmlFor="identity.replySignature">{t('accounts:senderReplySignature')}</FieldLabel>
                <Select value={replySignature in replySignatureItems ? replySignature : AUTO} items={replySignatureItems}
                  onValueChange={(next: string | null) => next && setReplySignature(next)}>
                  <SelectTrigger id="identity.replySignature" className="w-full"><SelectValue /></SelectTrigger>
                  <SelectContent>
                    {Object.entries(replySignatureItems).map(([value, label]) => (
                      <SelectItem key={value} value={value}>{label}</SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </Field>
            </div>
            <div className="flex flex-col gap-2">
              <span className="text-sm font-medium">{t('accounts:senderTemplates')}</span>
              <div className="grid grid-cols-2 gap-2">
                {ALL_TEMPLATE_KINDS.map((kind) => (
                  <Field key={kind}>
                    <FieldLabel className="text-xs font-normal" htmlFor={`identity.template.${kind}`}>{kindLabel(kind)}</FieldLabel>
                    <Select
                      value={templateChoice(kind)}
                      items={templateItems}
                      onValueChange={(next: string | null) => next && setTemplateByKind((current) => ({ ...current, [kind]: next }))}
                    >
                      <SelectTrigger id={`identity.template.${kind}`} className="w-full"><SelectValue /></SelectTrigger>
                      <SelectContent>
                        {Object.entries(templateItems).map(([value, label]) => (
                          <SelectItem key={value} value={value}>{label}</SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </Field>
                ))}
              </div>
              <p className="text-xs text-muted-foreground">{t('accounts:senderTemplatesHint')}</p>
            </div>
            <Field orientation="horizontal">
              <Switch id="identity.hidden" checked={hidden} onCheckedChange={setHidden} />
              <FieldLabel htmlFor="identity.hidden" className="font-normal">{t('accounts:senderHidden')}</FieldLabel>
            </Field>
          </>}
          {supportsServer && <AliasSmtpFields saved={editing?.smtp} draft={smtp} address={trimmed} error={smtpError}
            onChange={(draft) => { setSmtp(draft); setSmtpError(null) }} />}
          {smtpError && (aliasSaved || !smtpError.field) && <ErrorNotice message={t(aliasSaved ? 'accounts:aliasSmtpPartialSave' : 'accounts:profileNotSaved')} detail={errorText(smtpError)} />}
          {error && !error.field && <ErrorNotice message={t('accounts:profileNotSaved')} detail={error.text} />}
          <DialogFooter>
            <Button type="button" variant="ghost" disabled={saving} onClick={onClose}>{t('accounts:senderCancel')}</Button>
            <Button type="submit" disabled={saving}>{saving ? t('accounts:savingStatus') : t('accounts:senderSave')}</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
