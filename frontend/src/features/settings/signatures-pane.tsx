import { Suspense, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useQuery } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import { Delete02Icon, Edit02Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import { FailureBoundary } from '@/components/failure-boundary'
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent,
  AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import { AccountAvatar } from '@/features/accounts/account-avatar'
import { sortAccountsForDisplay } from '@/features/accounts/account-order'
import { canSend } from '@/features/accounts/account-status'
import { loadMailTree } from '@/features/mail/mail-tree'
import type {
  AccountReplySignatureMode,
  AccountSignatureMode,
  GlobalReplySignatureMode,
  Signature,
  UiArea,
} from '@/generated/accounts'
import { lazyWithRetry } from '@/lib/lazy-with-retry'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { reportFailureTo } from '@/lib/report-failure'
import { SettingsGroup, SettingsLoadError, SettingsRow, SettingsSaveError } from './settings-layout'
import { useSettings, useUpdateCompose } from './settings-queries'
import { resolveGlobalReplySignatureId } from './signature-defaults'
import { useDeleteSignature, useSetAccountSignature, useSetDefaultSignature, useSignatures } from './signature-queries'

const SignatureDialog = lazyWithRetry(() =>
  import('./signature-dialog').then((module) => ({ default: module.SignatureDialog })),
)

const FOLLOW = '__follow__'
const NONE = '__none__'
const AUTO = '__auto__'
const SAME_AS_NEW = '__same_as_new__'
const FOLLOW_GLOBAL = '__follow_global__'

function signaturePreview(sig: Signature): string {
  const text = sig.bodyText.replace(/\s+/g, ' ').trim()
  if (text) return text
  if (sig.images.length > 0) return t('settings:signaturesImageOnly')
  return ''
}

/** Signature management, shown as groups at the foot of the Compose page. */
export function SignaturesSection({ client }: { client: MailxClient }) {
  useTranslation(['settings', 'composer'])
  const signatures = useSignatures(client)
  const settings = useSettings(client)
  const updateCompose = useUpdateCompose(client)
  const accounts = useQuery({ queryKey: mailKeys.tree(), queryFn: () => loadMailTree(client), select: (tree) => tree.accounts })
  const remove = useDeleteSignature(client)
  const setGlobalDefault = useSetDefaultSignature(client)
  const setAccountDefault = useSetAccountSignature(client)

  const [dialog, setDialog] = useState<{ kind: 'new' } | { kind: 'edit'; signature: Signature } | null>(null)
  const [removing, setRemoving] = useState<Signature | null>(null)
  const [listError, setListError] = useState<{ message: string; detail?: string } | null>(null)
  const [globalDefaultError, setGlobalDefaultError] = useState<string | null>(null)
  const [accountDefaultError, setAccountDefaultError] = useState<string | null>(null)

  if (signatures.isPending) {
    return <Delayed><div className="flex justify-center p-10"><Spinner className="size-5" /></div></Delayed>
  }
  if (signatures.isError) {
    return (
      <SettingsLoadError
        message={t('settings:signaturesReadFailed')}
        error={signatures.error}
        onRetry={() => void signatures.refetch()}
        disabled={signatures.isFetching}
      />
    )
  }

  const state = signatures.data
  const globalDefault = state.signatures.find((sig) => sig.isDefault) ?? null
  const globalReplyMode: GlobalReplySignatureMode = state.replyDefault ?? { mode: 'followNew' }
  const globalReplySigId = resolveGlobalReplySignatureId(state)
  const globalReplySig = globalReplySigId
    ? state.signatures.find((sig) => sig.id === globalReplySigId) ?? null
    : null
  const replyDiffersFromNew =
    globalReplyMode.mode === 'none' ||
    (globalReplyMode.mode === 'specific' && globalReplyMode.signatureId !== globalDefault?.id)
  const accountOrder = settings.data?.settings.layout.accountOrder ?? []
  const sortedAccounts = sortAccountsForDisplay((accounts.data ?? []).filter(canSend), accountOrder)
  const overrideByAccount = new Map(state.accountDefaults.map((item) => [item.accountId, item.selection]))
  const replyOverrideByAccount = new Map(
    (state.accountReplyDefaults ?? []).map((item) => [item.accountId, item.selection]),
  )

  const globalNewItems: Record<string, string> = {
    [NONE]: t('settings:signaturesNone'),
    ...Object.fromEntries(state.signatures.map((sig) => [sig.id, sig.name])),
  }
  const globalReplyFollowLabel = globalDefault
    ? t('settings:signaturesFollowNewNamed', { name: globalDefault.name })
    : t('settings:signaturesFollowNew')
  const globalReplyItems: Record<string, string> = {
    [FOLLOW]: globalReplyFollowLabel,
    [NONE]: t('settings:signaturesNone'),
    ...Object.fromEntries(state.signatures.map((sig) => [sig.id, sig.name])),
  }

  const followLabel = globalDefault
    ? t('settings:signaturesFollowDefaultNamed', { name: globalDefault.name })
    : t('settings:signaturesFollowDefault')
  const signatureItems: Record<string, string> = {
    [FOLLOW]: followLabel,
    [NONE]: t('settings:signaturesNone'),
    ...Object.fromEntries(state.signatures.map((sig) => [sig.id, sig.name])),
  }
  const accountReplyFollowGlobalLabel = globalReplySig
    ? t('settings:signaturesReplyFollowGlobalNamed', { name: globalReplySig.name })
    : t('settings:signaturesReplyFollowGlobal')

  const openDialog = (next: { kind: 'new' } | { kind: 'edit'; signature: Signature }) => {
    setListError(null)
    setDialog(next)
  }

  const handleDialogFailure = (area: UiArea) => {
    reportFailureTo(client)(area)
    setDialog(null)
    setListError({ message: t('composer:editor.loadFailed') })
  }

  const addButton = (
    <Button variant="outline" size="sm" onClick={() => openDialog({ kind: 'new' })}>
      {t('settings:signaturesAdd')}
    </Button>
  )

  const removingInUse = removing !== null && (
    removing.isDefault ||
    (globalReplyMode.mode === 'specific' && globalReplyMode.signatureId === removing.id) ||
    state.accountDefaults.some((item) => item.selection.mode === 'specific' && item.selection.signatureId === removing.id) ||
    (state.accountReplyDefaults ?? []).some((item) => item.selection.mode === 'specific' && item.selection.signatureId === removing.id)
  )

  const toggleDefault = (sig: Signature) => {
    setListError(null)
    void setGlobalDefault
      .mutateAsync({ signatureId: sig.isDefault ? null : sig.id })
      .catch((error: unknown) => setListError({ message: t('settings:saveFailedTitle'), detail: errorText(error) }))
  }

  const selectValueFor = (selection: AccountSignatureMode | undefined): string => {
    if (!selection || selection.mode === 'followDefault') return FOLLOW
    if (selection.mode === 'none') return NONE
    return state.signatures.some((s) => s.id === selection.signatureId) ? selection.signatureId : FOLLOW
  }

  const globalReplySelectValue = (): string => {
    if (globalReplyMode.mode === 'followNew') return FOLLOW
    if (globalReplyMode.mode === 'none') return NONE
    return state.signatures.some((s) => s.id === globalReplyMode.signatureId) ? globalReplyMode.signatureId : FOLLOW
  }

  const replySelectValueFor = (selection: AccountReplySignatureMode | undefined): string => {
    if (!selection || selection.mode === 'auto') return AUTO
    if (selection.mode === 'sameAsNew') return SAME_AS_NEW
    if (selection.mode === 'followGlobal') return FOLLOW_GLOBAL
    if (selection.mode === 'none') return NONE
    return state.signatures.some((s) => s.id === selection.signatureId) ? selection.signatureId : AUTO
  }

  return (
    <>
      <SettingsGroup title={t('settings:signaturesList')} anchor="compose.signatures">
        {state.signatures.length === 0 ? (
          <div className="flex flex-col items-start gap-3">
            <p className="text-sm text-muted-foreground">{t('settings:signaturesEmpty')}</p>
            {addButton}
          </div>
        ) : (
          <>
            <ul className="flex flex-col gap-1">
              {state.signatures.map((sig) => {
                const preview = signaturePreview(sig)
                return (
                  <li key={sig.id} className="group flex items-center gap-2 rounded-lg px-2 py-2 -mx-2 transition-colors hover:bg-foreground/5">
                    <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                      <div className="flex min-w-0 items-center gap-2">
                        <span className="truncate text-sm font-medium">{sig.name}</span>
                        {sig.isDefault && (
                          <Badge variant="secondary" className="h-5 shrink-0 px-1.5 text-[11px] font-normal">
                            {replyDiffersFromNew ? t('settings:signaturesDefaultNewBadge') : t('settings:signaturesDefaultBadge')}
                          </Badge>
                        )}
                        {globalReplyMode.mode === 'specific' && globalReplyMode.signatureId === sig.id && !sig.isDefault && (
                          <Badge variant="secondary" className="h-5 shrink-0 px-1.5 text-[11px] font-normal">
                            {t('settings:signaturesDefaultReplyBadge')}
                          </Badge>
                        )}
                      </div>
                      {preview && <span className="truncate text-xs text-muted-foreground">{preview}</span>}
                    </div>
                    <Button
                      variant="ghost"
                      size="xs"
                      className="shrink-0 text-muted-foreground opacity-0 transition-opacity hover:text-foreground group-hover:opacity-100 focus-visible:opacity-100"
                      disabled={setGlobalDefault.isPending}
                      onClick={() => toggleDefault(sig)}
                    >
                      {sig.isDefault ? t('settings:signaturesClearDefault') : t('settings:signaturesSetDefault')}
                    </Button>
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      aria-label={t('settings:signaturesEdit', { name: sig.name })}
                      onClick={() => openDialog({ kind: 'edit', signature: sig })}
                    >
                      <HugeiconsIcon icon={Edit02Icon} strokeWidth={2} />
                    </Button>
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      aria-label={t('settings:signaturesDelete', { name: sig.name })}
                      onClick={() => setRemoving(sig)}
                    >
                      <HugeiconsIcon icon={Delete02Icon} strokeWidth={2} />
                    </Button>
                  </li>
                )
              })}
            </ul>
            <div>{addButton}</div>
          </>
        )}
        {listError && <ErrorNotice message={listError.message} detail={listError.detail} />}
      </SettingsGroup>

      {state.signatures.length > 0 && (
        <SettingsGroup title={t('settings:signaturesGlobalDefaults')} description={t('settings:signaturesGlobalDefaultsDescription')}>
          <SettingsRow htmlFor="signature.global.new" label={t('settings:signaturesNewMail')} anchor="compose.signatures.newMail">
            <Select
              value={globalDefault?.id ?? NONE}
              items={globalNewItems}
              disabled={setGlobalDefault.isPending}
              onValueChange={(next: string | null) => {
                if (!next) return
                setGlobalDefaultError(null)
                void setGlobalDefault
                  .mutateAsync({ signatureId: next === NONE ? null : next })
                  .catch((error: unknown) => setGlobalDefaultError(errorText(error)))
              }}
            >
              <SelectTrigger id="signature.global.new" className="w-52">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {Object.entries(globalNewItems).map(([id, label]) => (
                  <SelectItem key={id} value={id}>{label}</SelectItem>
                ))}
              </SelectContent>
            </Select>
          </SettingsRow>
          <SettingsRow htmlFor="signature.global.reply" label={t('settings:signaturesReplyForward')} anchor="compose.signatures.replyForward">
            <Select
              value={globalReplySelectValue()}
              items={globalReplyItems}
              disabled={setGlobalDefault.isPending}
              onValueChange={(next: string | null) => {
                if (!next) return
                setGlobalDefaultError(null)
                const replySelection: GlobalReplySignatureMode = next === FOLLOW
                  ? { mode: 'followNew' }
                  : next === NONE
                    ? { mode: 'none' }
                    : { mode: 'specific', signatureId: next }
                void setGlobalDefault
                  .mutateAsync({ signatureId: null, replySelection })
                  .catch((error: unknown) => setGlobalDefaultError(errorText(error)))
              }}
            >
              <SelectTrigger id="signature.global.reply" className="w-52">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {Object.entries(globalReplyItems).map(([id, label]) => (
                  <SelectItem key={id} value={id}>{label}</SelectItem>
                ))}
              </SelectContent>
            </Select>
          </SettingsRow>
          <SettingsRow
            htmlFor="compose.signatureDivider"
            label={t('settings:signaturesDivider')}
            description={t('settings:signaturesDividerDescription')}
            anchor="compose.signatures.divider"
          >
            <Switch
              id="compose.signatureDivider"
              checked={settings.data?.settings.compose.signatureDivider ?? true}
              disabled={settings.isPending || updateCompose.isPending}
              onCheckedChange={(signatureDivider) => updateCompose.mutate({ signatureDivider })}
            />
          </SettingsRow>
          <SettingsSaveError update={updateCompose} fields={['signatureDivider']} />
          {globalDefaultError && (
            <ErrorNotice message={t('settings:saveFailedTitle')} detail={globalDefaultError} />
          )}
        </SettingsGroup>
      )}

      {state.signatures.length > 0 && sortedAccounts.length > 0 && (
        <SettingsGroup title={t('settings:signaturesDefaults')} description={t('settings:signaturesDefaultsDescription')}>
          {sortedAccounts.map((account) => {
            const newOverride = overrideByAccount.get(account.id)
            const hasNewOverride = Boolean(newOverride && newOverride.mode !== 'followDefault')
            const value = selectValueFor(newOverride)
            const replyValue = replySelectValueFor(replyOverrideByAccount.get(account.id))
            const autoReplyLabel = hasNewOverride
              ? t('settings:signaturesReplyAutoSameAsNew')
              : globalReplySig
                ? t('settings:signaturesReplyAutoFollowGlobalNamed', { name: globalReplySig.name })
                : t('settings:signaturesReplyAutoFollowGlobal')
            const accountReplyItems: Record<string, string> = {
              [AUTO]: autoReplyLabel,
              [SAME_AS_NEW]: t('settings:signaturesReplySameAsNew'),
              [FOLLOW_GLOBAL]: accountReplyFollowGlobalLabel,
              [NONE]: t('settings:signaturesNone'),
              ...Object.fromEntries(state.signatures.map((sig) => [sig.id, sig.name])),
            }
            return (
              <div key={account.id} data-settings-row="" className="flex flex-col gap-2.5">
                <div className="flex min-w-0 items-center gap-2">
                  <AccountAvatar
                    accountId={account.id}
                    displayName={account.displayName}
                    color={account.color}
                    providerId={account.providerId}
                    useProviderIcon={account.useProviderIcon}
                    icon={account.icon}
                    className="size-5 shrink-0 text-[10px]"
                  />
                  <div className="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-2 gap-y-0.5">
                    <span className="truncate text-sm font-medium">{account.displayName}</span>
                    <span className="truncate text-xs text-muted-foreground select-text">{account.emailAddress}</span>
                  </div>
                </div>
                <div className="grid grid-cols-1 gap-2 @sm/field-group:grid-cols-2">
                  <div className="flex min-w-0 flex-col gap-1">
                    <label htmlFor={`signature.default.${account.id}`} className="text-[11px] text-muted-foreground">
                      {t('settings:signaturesNewMail')}
                    </label>
                    <Select
                      value={value}
                      items={signatureItems}
                      onValueChange={(next: string | null) => {
                        if (!next) return
                        setAccountDefaultError(null)
                        const selection: AccountSignatureMode = next === FOLLOW
                          ? { mode: 'followDefault' }
                          : next === NONE
                            ? { mode: 'none' }
                            : { mode: 'specific', signatureId: next }
                        void setAccountDefault
                          .mutateAsync({ accountId: account.id, selection })
                          .catch((error: unknown) => setAccountDefaultError(errorText(error)))
                      }}
                    >
                      <SelectTrigger id={`signature.default.${account.id}`} className="w-full min-w-0">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {Object.entries(signatureItems).map(([id, label]) => (
                          <SelectItem key={id} value={id}>{label}</SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                  <div className="flex min-w-0 flex-col gap-1">
                    <label htmlFor={`signature.replyDefault.${account.id}`} className="text-[11px] text-muted-foreground">
                      {t('settings:signaturesReplyForward')}
                    </label>
                    <Select
                      value={replyValue}
                      items={accountReplyItems}
                      onValueChange={(next: string | null) => {
                        if (!next) return
                        setAccountDefaultError(null)
                        const replySelection: AccountReplySignatureMode = next === AUTO
                          ? { mode: 'auto' }
                          : next === SAME_AS_NEW
                            ? { mode: 'sameAsNew' }
                            : next === FOLLOW_GLOBAL
                              ? { mode: 'followGlobal' }
                              : next === NONE
                                ? { mode: 'none' }
                                : { mode: 'specific', signatureId: next }
                        void setAccountDefault
                          .mutateAsync({ accountId: account.id, replySelection })
                          .catch((error: unknown) => setAccountDefaultError(errorText(error)))
                      }}
                    >
                      <SelectTrigger id={`signature.replyDefault.${account.id}`} className="w-full min-w-0">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {Object.entries(accountReplyItems).map(([id, label]) => (
                          <SelectItem key={id} value={id}>{label}</SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                </div>
              </div>
            )
          })}
          {accountDefaultError && <ErrorNotice message={t('settings:saveFailedTitle')} detail={accountDefaultError} />}
        </SettingsGroup>
      )}

      <FailureBoundary area="app" onFailure={handleDialogFailure} resetKey={dialog} fallback={() => null}>
        {dialog && (
          <Suspense fallback={null}>
            <SignatureDialog
              client={client}
              editing={dialog.kind === 'edit' ? dialog.signature : null}
              onClose={() => setDialog(null)}
            />
          </Suspense>
        )}
      </FailureBoundary>

      <AlertDialog open={removing !== null} onOpenChange={(open) => !open && setRemoving(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('settings:signaturesDeleteTitle', { name: removing?.name })}</AlertDialogTitle>
            <AlertDialogDescription>
              {removingInUse ? t('settings:signaturesDeleteInUse') : t('settings:signaturesDeleteBody')}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('settings:signaturesCancel')}</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              onClick={() => {
                if (!removing) return
                const id = removing.id
                setRemoving(null)
                setListError(null)
                void remove
                  .mutateAsync(id)
                  .catch((error: unknown) => setListError({ message: t('settings:saveFailedTitle'), detail: errorText(error) }))
              }}
            >
              {t('settings:signaturesDeleteConfirm')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  )
}
