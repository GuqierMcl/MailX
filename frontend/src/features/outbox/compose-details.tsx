import { errorText } from '@/i18n/errors'
import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { useEffect, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import { Cancel01Icon, Delete02Icon, File01Icon, MailUpload01Icon, PencilEdit02Icon, RefreshIcon, SentIcon } from '@hugeicons/core-free-icons'
import type { Account, DraftSummary, MailAddress, OutboxItem } from '@/generated/accounts'
import { ErrorNotice } from '@/components/error-notice'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Delayed } from '@/components/ui/delayed'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { IconButton } from '@/components/icon-button'
import { Button } from '@/components/ui/button'
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { ScrollArea } from '@/components/ui/scroll-area'
import { toast } from '@/components/ui/toast'
import { randomUuid } from '@/lib/uuid'
import { formatFullTime } from '@/features/mail/format'
import { BodySkeleton } from '@/features/mail/body-document'
import { clientFailureCode, type MailxClient } from '@/lib/mailx-client'
import { composeKeys } from '@/lib/query-client'
import { cn } from '@/lib/utils'
import { copyErrorText, copyStatusText, errorSummary, heldReason, recipientsPreview, STATE_LABELS } from './outbox-text'
import { DraftBodyPreview } from './draft-body-preview'
import { DraftAttachmentList } from './draft-attachment-list'
import { openIntent, type OpenIntent } from './use-compose'

const addressText = (list: MailAddress[]) => list.map((item) => (item.name ? `${item.name} <${item.address}>` : item.address)).join('，')

function Frame({ children, actions, scrollable = true }: { children: React.ReactNode; actions: React.ReactNode; scrollable?: boolean }) {
  useTranslation('composer')
  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex h-12 shrink-0 items-center gap-2 px-3" role="toolbar" aria-label={t('composer:detail.actions')}>{actions}</div>
      {scrollable ? <ScrollArea className="min-h-0 flex-1">{children}</ScrollArea> : children}
    </div>
  )
}

/** The reader pane is not a flex column by itself; this gives `Empty` (flex-1) the height to centre in. */
function CenteredPane({ children }: { children: React.ReactNode }) {
  return <div data-slot="detail-empty" className="flex h-full min-h-0 flex-col">{children}</div>
}

function Placeholder({ icon, title, description }: { icon: typeof File01Icon; title: string; description: string }) {
  return (
    <CenteredPane>
      <Empty>
        <EmptyHeader>
          <EmptyMedia variant="icon"><HugeiconsIcon icon={icon} /></EmptyMedia>
          <EmptyTitle>{title}</EmptyTitle>
          <EmptyDescription>{description}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    </CenteredPane>
  )
}

export function DraftPlaceholder() {
  useTranslation('composer')
  return <Placeholder icon={File01Icon} title={t('composer:detail.noDraft')} description={t('composer:detail.noDraftDescription')} />
}
export function OutboxPlaceholder() {
  useTranslation('composer')
  return <Placeholder icon={MailUpload01Icon} title={t('composer:detail.noMessage')} description={t('composer:detail.noMessageDescription')} />
}

type DraftDetailProps = {
  client: MailxClient
  draftId: string
  /** Cached summary from the draft list so Frame 0 renders subject & header without a blank flash. */
  fallbackSummary?: DraftSummary | null
  accounts: Account[]
  /** `intent` carries a Shift-click (open the other way this once). */
  onEdit: (draftId: string, intent?: OpenIntent) => void
  /** Opens a composer when a verified `mailto:` link in the draft preview is activated. */
  onMailto?: (mailtoUrl: string, accountId: string) => void
  /** The draft is gone (deleted here or sent elsewhere). */
  onGone: () => void
}

/** A saved draft: what it says so far, "继续编辑" (opens the composer) and 删除. */
export function DraftDetail({ client, draftId, fallbackSummary = null, accounts, onEdit, onMailto, onGone }: DraftDetailProps) {
  useTranslation('composer')
  const queryClient = useQueryClient()
  const [confirming, setConfirming] = useState(false)
  const draft = useQuery({ queryKey: [...composeKeys.drafts(), draftId], queryFn: () => client.getDraft(draftId) })
  const remove = useMutation({
    mutationFn: () => client.deleteDraft(draftId),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: composeKeys.drafts() })
      onGone()
    },
    onError: (cause) => {
      setConfirming(false)
      toast.error(clientCode(cause) === 'draftLocked' ? t('composer:detail.lockedDelete') : t('composer:detail.deleteFailed'), {
        description: clientCode(cause) === 'draftLocked' ? undefined : errorText(cause),
      })
    },
  })

  // Deleted from the composer window or by the queue: drop the selection instead of showing "不存在".
  useEffect(() => client.onDrafts((change) => {
    if (change.draftId !== draftId) return
    if (change.change === 'deleted') onGone()
    else void queryClient.invalidateQueries({ queryKey: [...composeKeys.drafts(), draftId] })
  }), [client, draftId, onGone, queryClient])

  if (draft.isError) {
    return clientFailureCode(draft.error) === 'notFound'
      ? <Placeholder icon={File01Icon} title={t('composer:draft.gone')} description={t('composer:draft.goneDescription')} />
      : <CenteredPane><Empty><EmptyHeader><EmptyTitle>{t('composer:draft.openFailed')}</EmptyTitle><EmptyDescription className="select-text">{errorText(draft.error)}</EmptyDescription></EmptyHeader></Empty></CenteredPane>
  }
  const data = draft.data
  const headerSource = data ?? (fallbackSummary && fallbackSummary.id === draftId ? fallbackSummary : null)
  const account = accounts.find((row) => row.id === headerSource?.accountId)
  return (
    <Frame scrollable={false} actions={(
      <>
        <IconButton label={t('composer:action.continueEditing')} disabled={!headerSource} onClick={(event) => onEdit(draftId, openIntent(event))}>
          <HugeiconsIcon icon={PencilEdit02Icon} />
        </IconButton>
        <IconButton label={t('composer:action.delete')} disabled={!headerSource} onClick={() => setConfirming(true)}>
          <HugeiconsIcon icon={Delete02Icon} />
        </IconButton>
      </>
    )}>
      {headerSource && (
        <article className="flex min-h-0 flex-1 flex-col overflow-hidden">
          <ScrollArea className="max-h-[35%] shrink-0">
            <header className="flex flex-col gap-4 p-4">
              <h2 className={cn('text-lg font-semibold', headerSource.subject && 'select-text')}>{headerSource.subject || t('composer:list.noSubject')}</h2>
              <div className="grid gap-0.5 break-words text-xs text-muted-foreground select-text">
                {account && <div>{t('composer:detail.from')}{account.senderName ? `${account.senderName} <${account.emailAddress}>` : account.emailAddress}</div>}
                <div>{t('composer:detail.to')}{headerSource.to.length ? addressText(headerSource.to) : t('composer:detail.none')}</div>
                {data && data.cc.length > 0 && <div>{t('composer:detail.cc')}{addressText(data.cc)}</div>}
                {data && data.bcc.length > 0 && <div>{t('composer:detail.bcc')}{addressText(data.bcc)}</div>}
                <div>{t('composer:detail.modified')}{formatFullTime(headerSource.updatedAt)}</div>
              </div>
            </header>
          </ScrollArea>
          <div className="flex min-h-0 flex-1 flex-col p-4 text-sm">
            {!data ? (
              <Delayed><BodySkeleton immediate /></Delayed>
            ) : data.bodyText.trim() || /<img\b/i.test(data.bodyHtml)
              ? <DraftBodyPreview client={client} draft={data} onRefresh={() => { void draft.refetch() }} onMailto={onMailto ? (url) => onMailto(url, data.accountId) : undefined} />
              : <p className="text-muted-foreground">{t('composer:detail.emptyBody')}</p>}
          </div>
          {data && <DraftAttachmentList attachments={data.attachments} />}
        </article>
      )}
      <AlertDialog open={confirming} onOpenChange={setConfirming}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('composer:detail.deleteTitle')}</AlertDialogTitle>
            <AlertDialogDescription>{t('composer:draft.deleteDescription')}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('composer:action.cancel')}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" disabled={remove.isPending} onClick={() => remove.mutate()}>{t('composer:action.delete')}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </Frame>
  )
}

const clientCode = clientFailureCode

type OutboxDetailProps = {
  client: MailxClient
  item: OutboxItem | null
  accounts: Account[]
  /** Opens the draft's composer (failed items: the draft is editable again). */
  onEdit: (draftId: string, intent?: OpenIntent) => void
  /** Only the main window supplies this action. */
  onRetryCopy?: (id: string) => Promise<OutboxItem>
  /** Routes `mailto:` links clicked in outbox draft previews to the in-app composer. */
  onMailto?: (mailtoUrl: string, accountId: string) => void
}

/** One unfinished send: status, who and what, why it stopped, and what can be done now. */
export function OutboxDetail({ client, item, accounts, onEdit, onRetryCopy, onMailto }: OutboxDetailProps) {
  useTranslation('composer')
  const queryClient = useQueryClient()
  const [confirmResend, setConfirmResend] = useState(false)
  const [confirmDelete, setConfirmDelete] = useState(false)
  const refresh = () => {
    void queryClient.invalidateQueries({ queryKey: composeKeys.outbox() })
    void queryClient.invalidateQueries({ queryKey: composeKeys.drafts() })
  }
  const draftId = item && item.state !== 'accepted' ? item.draftId : null
  const draft = useQuery({
    queryKey: [...composeKeys.drafts(), 'outbox-preview', draftId],
    queryFn: () => client.getDraft(draftId!),
    enabled: Boolean(draftId),
    retry: false,
  })
  const retryCopy = useMutation({
    mutationFn: (retry: () => Promise<OutboxItem>) => retry(),
    onSettled: refresh,
  })
  const act = useMutation({
    mutationFn: (action: { run: () => Promise<unknown>; sendNow?: boolean }) => action.run(),
    onSuccess: refresh,
    onError: (cause, action) => {
      refresh()
      if (action.sendNow && clientCode(cause) === 'alreadySending') {
        toast.info(t('composer:send.sending'))
        return
      }
      toast.error(clientCode(cause) === 'alreadySending' ? t('composer:detail.alreadySending') : t('composer:detail.actionFailed'), {
        description: clientCode(cause) === 'alreadySending' ? undefined : errorText(cause),
      })
    },
  })
  if (!item) return <OutboxPlaceholder />

  const account = accounts.find((row) => row.id === item.accountId)
  const isScheduled = item.state === 'queued' && item.scheduledAt !== null
  const canRetry = item.state === 'queued' && item.nextAttemptAt !== null
  const error = item.error
  const undo = () => act.mutate({
    run: async () => {
      await client.cancelOutbox(item.id)
      if (item.draftId) onEdit(item.draftId)
    },
  })
  const editScheduled = (intent?: OpenIntent) => act.mutate({
    run: async () => {
      await client.cancelOutbox(item.id)
      if (item.draftId) onEdit(item.draftId, intent)
    },
  })
  const cancelScheduled = () => act.mutate({
    run: async () => {
      await client.cancelOutbox(item.id)
      toast.info(t('composer:toast.scheduleCanceled'))
    },
  })
  const resolve = (resolution: 'markSent' | 'resend') => act.mutate({ run: () => client.resolveUnknown({ id: item.id, resolution, clientMutationId: randomUuid() }) })
  const previewDraft = draftId ? draft.data ?? null : null
  const showBodyPreview = Boolean(previewDraft && (previewDraft.bodyText.trim() || /<img\b/i.test(previewDraft.bodyHtml) || previewDraft.attachments.length > 0))
  const held = heldReason(item)
  const statusLabel = isScheduled && !item.nextAttemptAt && !held ? t('composer:state.scheduled') : STATE_LABELS[item.state]

  const headerAndStatus = (
    <div className="flex flex-col gap-4 p-4">
      <h2 className={cn('text-lg font-semibold', item.subject && 'select-text')}>{item.subject || t('composer:list.noSubject')}</h2>
      <div className="grid gap-0.5 text-xs text-muted-foreground select-text">
        <div>{t('composer:detail.status')}<span className="font-medium text-foreground">{statusLabel}</span></div>
        {account && <div>{t('composer:detail.sendingAccount')}{account.displayName}（{account.emailAddress}）</div>}
        <div>{t('composer:detail.to')}{recipientsPreview(item) || t('composer:detail.none')}</div>
        <div>{t('composer:detail.queuedAt')}{formatFullTime(item.firstQueuedAt)}</div>
        {item.attempts > 0 && <div>{t('composer:detail.attempts', { count: item.attempts })}</div>}
      </div>
      {item.state === 'accepted' && (
        <section aria-label={t('composer:sentCopy.label')} className="grid gap-1 text-sm">
          <h3 className="font-medium">{t('composer:sentCopy.label')}</h3>
          {item.copyStatus === 'failed' ? (
            <ErrorNotice message={copyStatusText(item)} detail={retryCopy.isError ? errorText(retryCopy.error) : copyErrorText(item.copyError)}
              actionLabel={t('composer:sentCopy.retry')} actionDisabled={retryCopy.isPending}
              onAction={onRetryCopy && (() => retryCopy.mutate(() => onRetryCopy(item.id)))} />
          ) : <p className="text-muted-foreground">{copyStatusText(item)}</p>}
        </section>
      )}
      {item.state === 'queued' && (
        <Alert role="status">
          <AlertTitle>
            {item.nextAttemptAt
              ? t('composer:detail.retryLater')
              : isScheduled && !held
                ? t('composer:detail.scheduledTitle')
                : t('composer:detail.waiting')}
          </AlertTitle>
          <AlertDescription className="select-text">
            {item.nextAttemptAt
              ? t('composer:detail.nextAttempt', { previous: error ? t('composer:detail.previousAttempt', { reason: errorSummary(error) }) : '', date: formatFullTime(item.nextAttemptAt) })
              : held
                ? held
                : isScheduled
                  ? t('composer:detail.scheduledDescription', { date: formatFullTime(item.scheduledAt!) })
                  : t('composer:detail.scheduledSend', { date: formatFullTime(item.notBefore) })}
          </AlertDescription>
        </Alert>
      )}
      {item.state === 'sending' && <Alert role="status"><AlertDescription>{t('composer:detail.connecting')}</AlertDescription></Alert>}
      {item.state === 'failed' && (
        <ErrorNotice message={t('composer:detail.notSent')} detail={(
          <div className="grid gap-1">
            <p>{errorSummary(error)}</p>
            {error?.text && error.reason !== 'unknown' && <p>{t('composer:detail.serverReply', { code: error.smtpCode ? `（${error.smtpCode}）` : '', text: error.text })}</p>}
            {error && error.rejected.length > 0 && (
              <ul aria-label={t('composer:detail.rejectedRecipients')} className="grid gap-1">
                {error.rejected.map((entry) => (
                  <li key={entry.address} className="break-words">
                    <span className="font-medium">{entry.address}</span>（{entry.code}）{entry.text}
                  </li>
                ))}
              </ul>
            )}
            <p>{t('composer:detail.editRetryDescription')}</p>
          </div>
        )} />
      )}
      {item.state === 'unknown' && (
        <Alert role="alert">
          <AlertTitle>{t('composer:detail.unknownTitle')}</AlertTitle>
          <AlertDescription>
            <p>{t('composer:detail.unknownDescription')}</p>
            <p className="mt-1">{t('composer:detail.unknownInstructions')}</p>
          </AlertDescription>
        </Alert>
      )}
    </div>
  )

  return (
    <Frame scrollable={false} actions={(
      <>
        {isScheduled && (
          <>
            <IconButton label={t('composer:schedule.edit')} disabled={act.isPending || !item.draftId} onClick={(event) => editScheduled(openIntent(event))}>
              <HugeiconsIcon icon={PencilEdit02Icon} />
            </IconButton>
            <IconButton label={t('composer:schedule.cancel')} disabled={act.isPending} onClick={cancelScheduled}>
              <HugeiconsIcon icon={Cancel01Icon} />
            </IconButton>
            {!canRetry && !held && (
              <IconButton label={t('composer:schedule.sendNow')} disabled={act.isPending} onClick={() => act.mutate({ run: () => client.sendOutboxNow(item.id), sendNow: true })}>
                <HugeiconsIcon icon={SentIcon} />
              </IconButton>
            )}
            {canRetry && (
              <IconButton label={t('composer:detail.retryNow')} disabled={act.isPending} onClick={() => act.mutate({ run: () => client.retryOutboxNow(item.id) })}>
                <HugeiconsIcon icon={RefreshIcon} />
              </IconButton>
            )}
            <IconButton label={t('composer:action.delete')} disabled={act.isPending} onClick={() => setConfirmDelete(true)}>
              <HugeiconsIcon icon={Delete02Icon} />
            </IconButton>
          </>
        )}
        {item.state === 'queued' && !isScheduled && (
          <>
            <Button disabled={act.isPending} onClick={undo}>{t('composer:action.undo')}</Button>
            {canRetry && <Button variant="outline" disabled={act.isPending} onClick={() => act.mutate({ run: () => client.retryOutboxNow(item.id) })}>{t('composer:detail.retryNow')}</Button>}
          </>
        )}
        {item.state === 'failed' && (
          <>
            <Button disabled={!item.draftId} title={item.draftId ? undefined : t('composer:detail.draftGone')} onClick={(event) => item.draftId && onEdit(item.draftId, openIntent(event))}>{t('composer:detail.editResend')}</Button>
            <IconButton label={t('composer:action.delete')} disabled={act.isPending} onClick={() => setConfirmDelete(true)}>
              <HugeiconsIcon icon={Delete02Icon} />
            </IconButton>
          </>
        )}
        {item.state === 'unknown' && (
          <>
            <Button disabled={act.isPending} onClick={() => resolve('markSent')}>{t('composer:detail.markSent')}</Button>
            <Button variant="outline" disabled={act.isPending} onClick={() => setConfirmResend(true)}>{t('composer:detail.resend')}</Button>
          </>
        )}
      </>
    )}>
      <article className="flex min-h-0 flex-1 flex-col overflow-hidden">
        <ScrollArea className={showBodyPreview ? 'max-h-[45%] shrink-0' : 'min-h-0 flex-1'}>
          {headerAndStatus}
        </ScrollArea>
        {showBodyPreview && previewDraft && (
          <>
            <div className="flex min-h-0 flex-1 flex-col p-4 pt-0 text-sm">
              {previewDraft.bodyText.trim() || /<img\b/i.test(previewDraft.bodyHtml)
                ? <DraftBodyPreview client={client} draft={previewDraft} onRefresh={() => { void draft.refetch() }} onMailto={onMailto ? (url) => onMailto(url, previewDraft.accountId) : undefined} />
                : <p className="text-muted-foreground">{t('composer:detail.emptyBody')}</p>}
            </div>
            <DraftAttachmentList attachments={previewDraft.attachments} />
          </>
        )}
      </article>
      <AlertDialog open={confirmResend} onOpenChange={setConfirmResend}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('composer:detail.resendTitle')}</AlertDialogTitle>
            <AlertDialogDescription>{t('composer:detail.resendDescription')}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('composer:action.cancel')}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" onClick={() => { setConfirmResend(false); resolve('resend') }}>{t('composer:detail.resend')}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
      <AlertDialog open={confirmDelete} onOpenChange={setConfirmDelete}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{item.state === 'queued' ? t('composer:detail.deleteQueuedTitle') : t('composer:detail.deleteFailedTitle')}</AlertDialogTitle>
            <AlertDialogDescription>
              {item.state === 'queued'
                ? t('composer:detail.deleteQueuedDescription')
                : item.draftId ? t('composer:detail.deleteFailedDescription') : t('composer:detail.deleteFailedNoDraftDescription')}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('composer:action.cancel')}</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              onClick={() => {
                setConfirmDelete(false)
                act.mutate({ run: () => item.state === 'failed' ? client.deleteFailedOutbox(item.id) : client.deleteOutbox(item.id) })
              }}
            >
              {t('composer:action.delete')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </Frame>
  )
}
