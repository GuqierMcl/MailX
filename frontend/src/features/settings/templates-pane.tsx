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
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { DropdownMenu, DropdownMenuCheckboxItem, DropdownMenuContent, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Spinner } from '@/components/ui/spinner'
import { AccountAvatar } from '@/features/accounts/account-avatar'
import { sortAccountsForDisplay } from '@/features/accounts/account-order'
import { canSend } from '@/features/accounts/account-status'
import { loadMailTree } from '@/features/mail/mail-tree'
import type { Account, AccountTemplateMode, DraftKind, MailAddress, SetAccountTemplateRequest, SetDefaultTemplateRequest, Template, TemplatesState, UiArea } from '@/generated/accounts'
import { lazyWithRetry } from '@/lib/lazy-with-retry'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { reportFailureTo } from '@/lib/report-failure'
import { SettingsGroup, SettingsLoadError, SettingsRow } from './settings-layout'
import { useSettings } from './settings-queries'
import { subjectForDisplay, templatePreviewText } from '@/features/composer/template-variables'
import { ALL_TEMPLATE_KINDS, GLOBAL_TEMPLATE_KINDS, effectiveTemplateId } from './template-defaults'
import { useTemplateMutation, useTemplates } from './template-queries'

const TemplateDialog = lazyWithRetry(() =>
  import('./template-dialog').then((module) => ({ default: module.TemplateDialog })),
)

const FOLLOW = '__follow__'
const NONE = '__none__'

function kindLabel(kind: DraftKind): string {
  switch (kind) {
    case 'new': return t('settings:templatesKindNew')
    case 'reply': return t('settings:templatesKindReply')
    case 'replyAll': return t('settings:templatesKindReplyAll')
    case 'forward': return t('settings:templatesKindForward')
  }
}

function formatRecipientListPreview(entries: readonly MailAddress[]): string {
  if (entries.length === 0) return ''
  const labels = entries.slice(0, 2).map((entry) => entry.name?.trim() || entry.address)
  const joined = labels.join(t('settings:templatesKindSeparator'))
  if (entries.length <= 2) return joined
  return t('settings:templatesRecipientsMore', { names: joined, count: entries.length })
}

function templatePreview(template: Template): string {
  const text = templatePreviewText(template.bodyHtml)
  const subject = subjectForDisplay(template.subject).replace(/\{([^{}]+)\}/g, '[$1]')
  const toSummary = formatRecipientListPreview(template.to)
  const ccSummary = formatRecipientListPreview(template.cc)
  const bccSummary = formatRecipientListPreview(template.bcc)
  const parts = [
    toSummary && t('settings:templatesToPreview', { names: toSummary }),
    ccSummary && t('settings:templatesCcPreview', { names: ccSummary }),
    bccSummary && t('settings:templatesBccPreview', { names: bccSummary }),
    subject && t('settings:templatesSubjectPreview', { subject }),
    text,
    template.attachments.length > 0 && t('settings:templatesAttachmentCount', { count: template.attachments.length }),
  ].filter(Boolean)
  if (parts.length > 0) return parts.join(' · ')
  return template.images.length > 0 ? t('settings:templatesImageOnly') : ''
}

/** Template management, shown below the signatures on the Compose page. */
export function TemplatesSection({ client }: { client: MailxClient }) {
  useTranslation(['settings', 'composer'])
  const templates = useTemplates(client)
  const settings = useSettings(client)
  const accounts = useQuery({ queryKey: mailKeys.tree(), queryFn: () => loadMailTree(client), select: (tree) => tree.accounts })
  const remove = useTemplateMutation((id: string) => client.deleteTemplate(id))
  const setDefault = useTemplateMutation((request: SetDefaultTemplateRequest) => client.setDefaultTemplate(request))

  const [dialog, setDialog] = useState<{ kind: 'new' } | { kind: 'edit'; template: Template } | null>(null)
  const [removing, setRemoving] = useState<Template | null>(null)
  const [accountDialog, setAccountDialog] = useState<Account | null>(null)
  const [listError, setListError] = useState<{ message: string; detail?: string } | null>(null)

  if (templates.isPending) {
    return <Delayed><div className="flex justify-center p-10"><Spinner className="size-5" /></div></Delayed>
  }
  if (templates.isError) {
    return (
      <SettingsLoadError
        message={t('settings:templatesReadFailed')}
        error={templates.error}
        onRetry={() => void templates.refetch()}
        disabled={templates.isFetching}
      />
    )
  }

  const state = templates.data
  const sortedAccounts = sortAccountsForDisplay((accounts.data ?? []).filter(canSend), settings.data?.settings.layout.accountOrder ?? [])
  const defaultKinds = (id: string) => GLOBAL_TEMPLATE_KINDS.filter((kind) => state.defaults.some((item) => item.kind === kind && item.templateId === id))
  const removingInUse = removing !== null && (
    defaultKinds(removing.id).length > 0 ||
    state.accountDefaults.some((item) => item.selection.mode === 'specific' && item.selection.templateId === removing.id)
  )

  const openDialog = (next: { kind: 'new' } | { kind: 'edit'; template: Template }) => {
    setListError(null)
    setDialog(next)
  }

  const handleDialogFailure = (area: UiArea) => {
    reportFailureTo(client)(area)
    setDialog(null)
    setListError({ message: t('composer:editor.loadFailed') })
  }

  const toggleDefault = (template: Template, kind: DraftKind, checked: boolean) => {
    setListError(null)
    void setDefault
      .mutateAsync({ kind, templateId: checked ? template.id : null })
      .catch((error: unknown) => setListError({ message: t('settings:saveFailedTitle'), detail: errorText(error) }))
  }

  const changeGlobalDefault = (kind: DraftKind, next: string) => {
    setListError(null)
    void setDefault
      .mutateAsync({ kind, templateId: next === NONE ? null : next })
      .catch((error: unknown) => setListError({ message: t('settings:saveFailedTitle'), detail: errorText(error) }))
  }

  const globalDefaultValue = (kind: DraftKind): string => {
    const id = state.defaults.find((item) => item.kind === kind)?.templateId
    return id && state.templates.some((item) => item.id === id) ? id : NONE
  }

  const globalDefaultItems: Record<string, string> = {
    [NONE]: t('settings:templatesNone'),
    ...Object.fromEntries(state.templates.map((item) => [item.id, item.name])),
  }

  const addButton = (
    <Button variant="outline" size="sm" onClick={() => openDialog({ kind: 'new' })}>
      {t('settings:templatesAdd')}
    </Button>
  )

  return (
    <>
      <SettingsGroup title={t('settings:templates')} description={t('settings:templatesDescription')} anchor="compose.templates">
        {state.templates.length === 0 ? (
          <div className="flex flex-col items-start gap-3">
            <p className="text-sm text-muted-foreground">{t('settings:templatesEmpty')}</p>
            {addButton}
          </div>
        ) : (
          <>
            <ul aria-label={t('settings:templates')} className="flex flex-col gap-1">
              {state.templates.map((template) => {
                const preview = templatePreview(template)
                const kinds = defaultKinds(template.id)
                return (
                  <li key={template.id} data-settings-anchor={`template:${template.id}`} className="group -mx-2 flex items-center gap-2 rounded-lg px-2 py-2 transition-colors hover:bg-foreground/5">
                    <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                      <div className="flex min-w-0 items-center gap-2">
                        <span className="truncate text-sm font-medium">{template.name}</span>
                        {kinds.length > 0 && (
                          <Badge variant="secondary" className="h-5 shrink-0 px-1.5 text-[11px] font-normal">
                            {t('settings:templatesDefaultFor', { kinds: kinds.map(kindLabel).join(t('settings:templatesKindSeparator')) })}
                          </Badge>
                        )}
                      </div>
                      {preview && <span className="truncate text-xs text-muted-foreground">{preview}</span>}
                    </div>
                    <DropdownMenu>
                      <DropdownMenuTrigger
                        render={
                          <Button
                            variant="ghost"
                            size="xs"
                            className="shrink-0 text-muted-foreground opacity-0 transition-opacity group-hover:opacity-100 hover:text-foreground focus-visible:opacity-100 data-popup-open:opacity-100"
                            disabled={setDefault.isPending}
                          />
                        }
                      >
                        {t('settings:templatesUseAsDefault')}
                      </DropdownMenuTrigger>
                      <DropdownMenuContent align="end" className="min-w-40">
                        {GLOBAL_TEMPLATE_KINDS.map((kind) => (
                          <DropdownMenuCheckboxItem
                            key={kind}
                            checked={kinds.includes(kind)}
                            onCheckedChange={(checked) => toggleDefault(template, kind, checked)}
                          >
                            {kind === 'reply' ? t('settings:templatesKindReplyAndAll') : kindLabel(kind)}
                          </DropdownMenuCheckboxItem>
                        ))}
                      </DropdownMenuContent>
                    </DropdownMenu>
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      aria-label={t('settings:templatesEdit', { name: template.name })}
                      onClick={() => openDialog({ kind: 'edit', template })}
                    >
                      <HugeiconsIcon icon={Edit02Icon} strokeWidth={2} />
                    </Button>
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      aria-label={t('settings:templatesDelete', { name: template.name })}
                      onClick={() => setRemoving(template)}
                    >
                      <HugeiconsIcon icon={Delete02Icon} strokeWidth={2} />
                    </Button>
                  </li>
                )
              })}
            </ul>
            <div>{addButton}</div>
            <div className="mt-2 flex flex-col gap-2.5 pt-2">
              <div className="text-xs font-medium text-muted-foreground">{t('settings:templatesDefaultsHeading')}</div>
              {GLOBAL_TEMPLATE_KINDS.map((kind) => {
                const controlId = `template.default.${kind}`
                const label = kind === 'reply' ? t('settings:templatesKindReplyAndAll') : kindLabel(kind)
                return (
                  <div key={kind} className="flex items-center justify-between gap-4">
                    <label htmlFor={controlId} className="text-sm">{label}</label>
                    <Select
                      value={globalDefaultValue(kind)}
                      items={globalDefaultItems}
                      disabled={setDefault.isPending}
                      onValueChange={(next: string | null) => next && changeGlobalDefault(kind, next)}
                    >
                      <SelectTrigger id={controlId} className="w-56"><SelectValue /></SelectTrigger>
                      <SelectContent>
                        {Object.entries(globalDefaultItems).map(([value, name]) => (
                          <SelectItem key={value} value={value}>{name}</SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                )
              })}
            </div>
          </>
        )}
        {listError && <ErrorNotice message={listError.message} detail={listError.detail} />}
      </SettingsGroup>

      {/* With one mailbox the defaults above already say everything. */}
      {state.templates.length > 0 && sortedAccounts.length > 1 && (
        <SettingsGroup title={t('settings:templatesAccounts')} description={t('settings:templatesAccountsDescription')} anchor="compose.templatesAccounts">
          {sortedAccounts.map((account) => (
            <SettingsRow
              key={account.id}
              label={
                <span className="flex min-w-0 items-center gap-2">
                  <AccountAvatar
                    accountId={account.id}
                    displayName={account.displayName}
                    color={account.color}
                    providerId={account.providerId}
                    useProviderIcon={account.useProviderIcon}
                    icon={account.icon}
                    className="size-5 shrink-0 text-[10px]"
                  />
                  <span className="truncate">{account.displayName}</span>
                </span>
              }
              description={accountSummary(state, account.id)}
            >
              <Button variant="outline" size="sm" onClick={() => setAccountDialog(account)}>
                {t('settings:templatesAccountsEdit')}
              </Button>
            </SettingsRow>
          ))}
        </SettingsGroup>
      )}

      <FailureBoundary area="app" onFailure={handleDialogFailure} resetKey={dialog} fallback={() => null}>
        {dialog && (
          <Suspense fallback={null}>
            <TemplateDialog
              client={client}
              editing={dialog.kind === 'edit' ? dialog.template : null}
              onClose={() => setDialog(null)}
            />
          </Suspense>
        )}
      </FailureBoundary>

      {accountDialog && (
        <AccountTemplatesDialog client={client} account={accountDialog} state={state} onClose={() => setAccountDialog(null)} />
      )}

      <AlertDialog open={removing !== null} onOpenChange={(open) => !open && setRemoving(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('settings:templatesDeleteTitle', { name: removing?.name })}</AlertDialogTitle>
            <AlertDialogDescription>
              {removingInUse ? t('settings:templatesDeleteInUse') : t('settings:templatesDeleteBody')}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('settings:templatesCancel')}</AlertDialogCancel>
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
              {t('settings:templatesDeleteConfirm')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  )
}

/** "跟随默认", or what this mailbox sets for itself. */
function accountSummary(state: TemplatesState, accountId: string): string {
  const own = ALL_TEMPLATE_KINDS.flatMap((kind) => {
    const selection = state.accountDefaults.find((item) => item.accountId === accountId && item.kind === kind)?.selection
    if (!selection || selection.mode === 'followDefault') return []
    const name = selection.mode === 'none'
      ? t('settings:templatesNone')
      : state.templates.find((item) => item.id === selection.templateId)?.name ?? t('settings:templatesNone')
    return [t('settings:templatesKindValue', { kind: kindLabel(kind), name })]
  })
  return own.length > 0 ? own.join(' · ') : t('settings:templatesAccountsFollow')
}

/** One mailbox's template for each kind of mail; reply-all follows reply unless set. */
function AccountTemplatesDialog({ client, account, state, onClose }: {
  client: MailxClient
  account: Account
  state: TemplatesState
  onClose: () => void
}) {
  const setAccountDefault = useTemplateMutation((request: SetAccountTemplateRequest) => client.setAccountDefaultTemplate(request))
  const [problem, setProblem] = useState<string | null>(null)
  const nameOf = (id: string | null) => (id ? state.templates.find((item) => item.id === id)?.name : undefined)

  const valueFor = (kind: DraftKind): string => {
    const selection = state.accountDefaults.find((item) => item.accountId === account.id && item.kind === kind)?.selection
    if (!selection || selection.mode === 'followDefault') return FOLLOW
    if (selection.mode === 'none') return NONE
    return state.templates.some((item) => item.id === selection.templateId) ? selection.templateId : FOLLOW
  }
  const followLabel = (kind: DraftKind) => {
    const name = nameOf(kind === 'replyAll'
      ? effectiveTemplateId(state, account.id, 'reply')
      : state.defaults.find((item) => item.kind === kind)?.templateId ?? null)
    if (kind === 'replyAll') return name ? t('settings:templatesSameAsReplyNamed', { name }) : t('settings:templatesSameAsReply')
    return name ? t('settings:templatesFollowDefaultNamed', { name }) : t('settings:templatesFollowDefault')
  }

  const change = (kind: DraftKind, next: string) => {
    setProblem(null)
    const selection: AccountTemplateMode = next === FOLLOW
      ? { mode: 'followDefault' }
      : next === NONE ? { mode: 'none' } : { mode: 'specific', templateId: next }
    void setAccountDefault
      .mutateAsync({ accountId: account.id, kind, selection })
      .catch((error: unknown) => setProblem(errorText(error)))
  }

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="sm:max-w-[460px]">
        <DialogHeader>
          <DialogTitle>{t('settings:templatesAccountDialogTitle', { name: account.displayName })}</DialogTitle>
          <DialogDescription><span className="select-text">{account.emailAddress}</span></DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-3">
          {ALL_TEMPLATE_KINDS.map((kind) => {
            const items: Record<string, string> = {
              [FOLLOW]: followLabel(kind),
              [NONE]: t('settings:templatesNone'),
              ...Object.fromEntries(state.templates.map((item) => [item.id, item.name])),
            }
            const id = `template.account.${kind}`
            return (
              <div key={kind} className="flex items-center justify-between gap-4">
                <label htmlFor={id} className="text-sm">{kindLabel(kind)}</label>
                <Select value={valueFor(kind)} items={items} onValueChange={(next: string | null) => next && change(kind, next)}>
                  <SelectTrigger id={id} className="w-56"><SelectValue /></SelectTrigger>
                  <SelectContent>
                    {Object.entries(items).map(([value, label]) => <SelectItem key={value} value={value}>{label}</SelectItem>)}
                  </SelectContent>
                </Select>
              </div>
            )
          })}
          {problem && <ErrorNotice message={t('settings:saveFailedTitle')} detail={problem} />}
        </div>
        <DialogFooter>
          <Button type="button" onClick={onClose}>{t('settings:templatesDone')}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
