import { useState, type ReactNode, type Ref } from 'react'
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Clock01Icon,
  MailOpen01Icon,
} from '@hugeicons/core-free-icons'
import type { BodyFailureCode, EmailDetail, EmailSummary, MailTag, WeekStartsOn } from '@/generated/accounts'
import { Alert, AlertDescription } from '@/components/ui/alert'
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
import { ErrorNotice } from '@/components/error-notice'
import { FailureBoundary } from '@/components/failure-boundary'
import { reportFailureTo } from '@/lib/report-failure'
import { ReceivedAs } from './received-as'
import { Button } from '@/components/ui/button'
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { ScrollArea } from '@/components/ui/scroll-area'
import { Skeleton } from '@/components/ui/skeleton'
import { useDelayedFlag } from '@/hooks/use-delayed-flag'
import type { MailxClient } from '@/lib/mailx-client'
import { AttachmentList } from './attachment-list'
import { BodyDocument, BodySkeleton } from './body-document'
import { ImageDetailsSlot } from './image-status'
import { distinctReplyTo, formatFullTime, formatScheduledTime } from './format'
import { AddressBoundary, AddressChip, AddressListRow, type AddressActions } from './address-popover'
import { BlockedBannerSlot, PriorityMarkerSlot } from './blocked-sender-banner'
import { isSenderBlockedSafe } from './use-sender-rules'
import { LocalOnlyMarker } from './local-only-marker'
import { SenderAvatar } from './sender-avatar'
import { ReaderToolbar } from './reader-toolbar'
import { SnoozePopover } from './snooze-picker'
import { ReaderTagChips } from './tag-badge'
import { UnsubscribeButton } from './unsubscribe-button'
import type { MoveMenu } from './email-menu-actions'
import { useCloseOnEscape } from './use-close-on-escape'
import { ProviderAuthHelp } from '@/features/accounts/provider-auth-help'
import { TranslationBar } from './translation/translation-bar'
import type { EmailTranslation } from './translation/use-email-translation'
import { SummaryCard } from './summary/summary-panel'
import type { EmailSummaryState } from './summary/use-email-summary'
import { ActionItemDialog } from './action-items/action-item-dialog'
import { ActionItemsBar, ActionItemsPromptBanner } from './action-items/action-items-bar'
import { useEmailActionItems, type EmailActionItemsState } from './action-items/use-email-action-items'
import { AddonValue, ClearedAddon } from '@/components/addon-value'
import { usePublishAddon, useAddonSlot, type AddonSlot } from '@/lib/addon-slot'
import { VerificationCodeBar } from './verification-code-bar'
import type { VerificationCodes } from './use-verification-codes'
import type { OpenIntent } from '@/features/outbox/use-compose'

export function RemoveLocalCopyDialog({ open, onOpenChange, onConfirm }: { open: boolean; onOpenChange: (open: boolean) => void; onConfirm: () => void }) {
  return (
    <AlertDialog open={open} onOpenChange={onOpenChange}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t('mail:removeLocalCopyTitle')}</AlertDialogTitle>
          <AlertDialogDescription>{t('mail:removeLocalCopyDescription')}</AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>{t('mail:cancel')}</AlertDialogCancel>
          <AlertDialogAction variant="destructive" onClick={onConfirm}>{t('mail:removeLocalCopyConfirm')}</AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}

type EmailViewProps = {
  attachmentDisplay?: import('@/generated/accounts').AttachmentDisplay
  client: MailxClient
  /** Marks the open message read or starred; the list shows it at once. */
  onFlag: (email: EmailSummary, flag: 'read' | 'starred', wanted: boolean) => void
  /** Closes the reader. Nothing else closes it except opening another message. */
  onClose: () => void
  /** Single-pane readers return to the list, which restores focus to the message row. */
  backButton?: Ref<HTMLButtonElement>
  downloading: boolean
  onDownload: () => void
  email: EmailDetail | null
  /** The owning account's saved provider; mail content cannot choose its help link. */
  providerId?: string | null
  loading: boolean
  error: string | null
  /** The reader is folded away: keys must not close a message nobody can see. */
  hidden?: boolean
  /** Starts a reply, reply-all or forward of the open message (opens the composer window). */
  /** `intent` carries a Shift-click (open the other way this once). */
  onRespond: (kind: 'reply' | 'replyAll' | 'forward', intent?: OpenIntent) => void
  /** Drops a local-only sent copy from this device after the user confirmed; the server is untouched. */
  onRemoveLocal?: (email: EmailSummary) => void
  /** Deletes a server email (to Trash, or for good after confirming), with undo. */
  onDelete?: (email: EmailSummary) => void
  /** Archives (or, with `false`, restores) the email locally; set only where the email is in an inbox. */
  onArchive?: (email: EmailSummary, archive: boolean) => void
  /** Snoozes the email locally until `until`; set only where the email is in an inbox. */
  onSnooze?: (email: EmailSummary, until: Date) => void
  /** Cancels an active snooze and returns the email to the inbox. */
  onUnsnooze?: (email: EmailSummary) => void
  weekStartsOn?: WeekStartsOn
  /** Moves the email to another folder; see `useMoveEmail`. */
  moving?: MoveMenu
  /** Translation of the open message, shared with the command palette; absent where nothing can be translated. */
  translation?: EmailTranslation
  /** The AI summary of the open message; absent where the assistant cannot summarize. */
  aiSummary?: EmailSummaryState
  /** Opens the assistant's island about the open message ("继续问" on the summary). */
  onAskAi?: () => void
  /** Opens the AI settings, from a summary that cannot run. */
  onOpenAiSettings?: () => void
  verification?: VerificationCodes
  /** Wraps the reader's content (everything under the toolbar), e.g. with the rest of a conversation. */
  frame?: (content: ReactNode) => ReactNode
  addressActions?: AddressActions
  onMailto?: (mailtoUrl: string) => void
  tags?: MailTag[]
  tagsById?: ReadonlyMap<string, MailTag>
  tagBusy?: boolean
  onToggleTag?: (email: EmailSummary, tagId: string, attach: boolean) => Promise<void>
  onCreateAndApplyTag?: (email: EmailSummary, name: string, color: string) => Promise<void>
  onSelectTag?: (tagId: string) => void
}

/** Runs the dates and to-dos hook on its own, so a failure there only takes that add-on away. */
function ActionItemsSource({ slot, client, email, summaryWorking }: {
  slot: AddonSlot<EmailActionItemsState>; client: MailxClient; email: EmailDetail | null; summaryWorking: boolean
}) {
  // Its functions only act; the state is in plain fields.
  usePublishAddon(slot, useEmailActionItems(client, email, summaryWorking), true)
  return null
}

export function EmailView({ attachmentDisplay, email, providerId, loading, error, client, downloading, onDownload, onFlag, onClose, backButton, onRespond, onRemoveLocal, onDelete, onArchive, onSnooze, onUnsnooze, weekStartsOn, moving, hidden = false, frame, translation, verification, aiSummary, onAskAi, onOpenAiSettings, addressActions, onMailto, tags, tagsById, tagBusy, onToggleTag, onCreateAndApplyTag, onSelectTag }: EmailViewProps) {
  useTranslation()
  const [confirmingRemove, setConfirmingRemove] = useState(false)
  const showSkeleton = useDelayedFlag(loading)
  // Dates and to-dos run in their own component and boundary (see `ActionItemsSource`); the
  // toolbar, bars, body and dialog read them through `AddonValue`. This component never does.
  const actionSlot = useAddonSlot<EmailActionItemsState>()
  // A message is open while it is loading, shown, or failed to open. Only with
  // nothing open does the reader have no actions to offer.
  const open = Boolean(email) || loading || Boolean(error)
  useCloseOnEscape(open && !hidden, onClose)
  const content = loading || showSkeleton ? (
    showSkeleton ? (
      <div className="flex flex-col gap-3 p-4" role="status" aria-label={t('mail:loadingMail')}>
        <Skeleton className="h-6 w-2/3" />
        <Skeleton className="h-4 w-1/3" />
        <Skeleton className="h-40 w-full" />
      </div>
    ) : <div className="min-h-0 flex-1" />
  ) : error ? (
    <Empty>
      <EmptyHeader>
        <EmptyTitle>{t('mail:openMailFailed')}</EmptyTitle>
        <EmptyDescription>{error}</EmptyDescription>
      </EmptyHeader>
    </Empty>
  ) : email ? (
    <AddonValue slot={actionSlot}>{(actionItems) => (
      <EmailContent attachmentDisplay={attachmentDisplay} email={email} providerId={providerId} client={client} downloading={downloading} onDownload={onDownload} translation={translation} verification={verification} aiSummary={aiSummary} actionItems={actionItems} onAskAi={onAskAi} onOpenAiSettings={onOpenAiSettings} onSnooze={onSnooze} onUnsnooze={onUnsnooze} weekStartsOn={weekStartsOn} addressActions={addressActions} onMailto={onMailto} tagsById={tagsById} tagBusy={tagBusy} onToggleTag={onToggleTag} onSelectTag={onSelectTag} />
    )}</AddonValue>
  ) : (
    <Empty>
      <EmptyHeader>
        <EmptyMedia variant="icon">
          <HugeiconsIcon icon={MailOpen01Icon} />
        </EmptyMedia>
        <EmptyTitle>{t('mail:noMessageSelected')}</EmptyTitle>
        <EmptyDescription>{t('mail:selectMessageHint')}</EmptyDescription>
      </EmptyHeader>
    </Empty>
  )
  return (
    <div className="flex h-full min-h-0 flex-col">
      <FailureBoundary area="actionItems" onFailure={reportFailureTo(client)} resetKey={email?.summary.id ?? null} fallback={() => <ClearedAddon slot={actionSlot} />}>
        <ActionItemsSource slot={actionSlot} client={client} email={email} summaryWorking={aiSummary?.phase === 'working'} />
      </FailureBoundary>
      {open && <AddonValue slot={actionSlot}>{(actionItems) => (
        <ReaderToolbar
          summary={email?.summary ?? null}
          onFlag={onFlag}
          onClose={onClose}
          backButton={backButton}
          onRespond={onRespond}
          onRemoveLocal={onRemoveLocal ? () => setConfirmingRemove(true) : undefined}
          onDelete={onDelete}
          onArchive={onArchive}
          onSnooze={onSnooze}
          onUnsnooze={onUnsnooze}
          weekStartsOn={weekStartsOn}
          moving={moving}
          tags={tags}
          tagBusy={tagBusy}
          onToggleTag={onToggleTag}
          onCreateAndApplyTag={onCreateAndApplyTag}
          translation={translation}
          aiSummary={aiSummary}
          actionItems={actionItems ?? undefined}
          report={reportFailureTo(client)}
        />
      )}</AddonValue>}
      {email?.summary && onRemoveLocal && (
        <RemoveLocalCopyDialog
          open={confirmingRemove}
          onOpenChange={setConfirmingRemove}
          onConfirm={() => onRemoveLocal(email.summary)}
        />
      )}
      {frame ? frame(content) : content}
      {email && <AddonValue slot={actionSlot}>{(actionItems) => actionItems && (
        <FailureBoundary area="actionItems" onFailure={reportFailureTo(client)} resetKey={email.summary.id}>
        <ActionItemDialog
          client={client}
          emailSummary={email.summary}
          item={actionItems.editingItem}
          onClose={actionItems.closeDialog}
          onAdded={(itemId) => { void actionItems.markStatus(itemId, 'added') }}
        />
        </FailureBoundary>
      )}</AddonValue>}
    </div>
  )
}


type ContentProps = Pick<EmailViewProps, 'attachmentDisplay' | 'client' | 'downloading' | 'onDownload' | 'providerId' | 'translation' | 'verification' | 'aiSummary' | 'onAskAi' | 'onOpenAiSettings' | 'onSnooze' | 'onUnsnooze' | 'weekStartsOn' | 'addressActions' | 'onMailto' | 'tagsById' | 'tagBusy' | 'onToggleTag' | 'onSelectTag'> & { email: EmailDetail; actionItems: EmailActionItemsState | null }

function EmailContent({ email, aiSummary, actionItems, onAskAi, onOpenAiSettings, onSnooze, onUnsnooze, weekStartsOn, ...props }: ContentProps) {
  useTranslation()
  const [imageDetailsSlot, setImageDetailsSlot] = useState<HTMLSpanElement | null>(null)
  const { summary, attachments } = email
  const report = reportFailureTo(props.client)
  const senderBlocked = isSenderBlockedSafe(summary, props.addressActions)
  return (
    <article className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <BlockedBannerSlot summary={summary} actions={props.addressActions} report={report} />
      {summary.snoozedUntil && (
        <div className="mx-4 mt-1 flex flex-wrap items-center justify-between gap-2 rounded-lg bg-muted/60 px-3 py-2 text-xs text-muted-foreground">
          <span className="flex items-center gap-1.5 text-foreground">
            <HugeiconsIcon icon={Clock01Icon} className="size-3.5 text-primary" aria-hidden="true" />
            <span>{t('mail:snoozedBanner', { time: formatScheduledTime(new Date(summary.snoozedUntil)) })}</span>
          </span>
          <div className="flex items-center gap-1">
            {onSnooze && (
              <SnoozePopover
                currentUntil={summary.snoozedUntil}
                weekStartsOn={weekStartsOn}
                onPick={(date) => onSnooze(summary, date)}
                onUnsnooze={onUnsnooze ? () => onUnsnooze(summary) : undefined}
                trigger={(
                  <Button type="button" variant="ghost" size="xs">
                    {t('mail:snoozeChange')}
                  </Button>
                )}
              />
            )}
            {onUnsnooze && (
              <Button type="button" variant="ghost" size="xs" onClick={() => onUnsnooze(summary)}>
                {t('mail:unsnooze')}
              </Button>
            )}
          </div>
        </div>
      )}
      <ScrollArea className="max-h-[35%] shrink-0">
        <header className="flex flex-col gap-4 p-4">
          <div className="flex flex-col gap-2">
            <h2 className="text-lg font-semibold" title={props.translation?.subject ? summary.subject : undefined}>{props.translation?.subject ?? (summary.subject || t('mail:noSubject'))}</h2>
            <FailureBoundary area="readingPane" onFailure={report} resetKey={summary.id}>
              <ReaderTagChips
                tagIds={summary.tagIds}
                tagsById={props.tagsById}
                busy={props.tagBusy}
                onSelectTag={props.onSelectTag}
                onRemoveTag={props.onToggleTag ? (tagId) => { void props.onToggleTag?.(summary, tagId, false) } : undefined}
              />
            </FailureBoundary>
          </div>
          <div className="flex items-start gap-3 text-sm">
            <SenderAvatar sender={summary.from} accountId={summary.accountId} size="lg" />
            <div className="grid min-w-0 flex-1 gap-0.5">
              <div className="flex min-w-0 items-baseline font-medium">
                <AddressBoundary
                  client={props.client}
                  address={summary.from}
                  resetKey={summary.id}
                  className="max-w-full truncate"
                >
                  <AddressChip
                    client={props.client}
                    accountId={summary.accountId}
                    address={summary.from}
                    variant="sender"
                    actions={props.addressActions}
                  />
                </AddressBoundary>
                <PriorityMarkerSlot summary={summary} actions={props.addressActions} report={report} className="ml-1.5 self-center" />
                <FailureBoundary area="readingPane" onFailure={report} resetKey={summary.id}>
                  <UnsubscribeButton
                    client={props.client}
                    accountId={summary.accountId}
                    unsubscribe={email.unsubscribe}
                    localOnly={summary.localOnly}
                    isOwnSender={Boolean(props.addressActions?.isOwnAddress?.(summary.from.address.trim().toLowerCase()))}
                    onMailto={props.onMailto ? (url) => props.onMailto?.(url) : undefined}
                    className="ml-1.5 self-center"
                  />
                </FailureBoundary>
              </div>
              <AddressListRow
                label={t('mail:toLabel')}
                addresses={email.to}
                client={props.client}
                accountId={summary.accountId}
                actions={props.addressActions}
                resetKey={summary.id}
              />
              <AddressListRow
                label={t('mail:ccLabel')}
                addresses={email.cc}
                client={props.client}
                accountId={summary.accountId}
                actions={props.addressActions}
                resetKey={summary.id}
              />
              <AddressListRow
                label={t('mail:replyToLabel')}
                addresses={distinctReplyTo(summary.from, email.replyTo)}
                client={props.client}
                accountId={summary.accountId}
                actions={props.addressActions}
                resetKey={summary.id}
              />
              <ReceivedAs email={email} client={props.client} />
            </div>
            {summary.localOnly && <LocalOnlyMarker />}
            <span ref={setImageDetailsSlot} className="shrink-0 empty:hidden" />
            <time dateTime={summary.receivedAt} className="shrink-0 text-xs text-muted-foreground">
              {formatFullTime(summary.receivedAt)}
            </time>
          </div>
        </header>
      </ScrollArea>
        <div className="flex min-h-0 flex-1 flex-col gap-2 p-4 text-sm">
          {aiSummary && <FailureBoundary area="summary" onFailure={report} resetKey={summary.id}><SummaryCard summary={aiSummary} client={props.client} onAsk={onAskAi} onOpenSettings={onOpenAiSettings ?? (() => undefined)} /></FailureBoundary>}
          {actionItems && <FailureBoundary area="actionItems" onFailure={report} resetKey={summary.id}>
            <ActionItemsPromptBanner state={actionItems} />
            <ActionItemsBar state={actionItems} client={props.client} suppressGlow={aiSummary?.phase === 'working'} onOpenSettings={onOpenAiSettings ?? (() => undefined)} />
          </FailureBoundary>}
          <FailureBoundary area="verificationCode" onFailure={report} resetKey={summary.id}><VerificationCodeBar emailId={summary.id} verification={summary.localOnly ? undefined : props.verification} /></FailureBoundary>
          <ImageDetailsSlot.Provider value={imageDetailsSlot}><Body email={email} actionItems={actionItems} senderBlocked={senderBlocked} {...props} /></ImageDetailsSlot.Provider>
        </div>
        {attachments.some((attachment) => !attachment.isInline) && <AttachmentList key={summary.id} mode={props.attachmentDisplay} client={props.client} emailId={summary.id} attachments={attachments} />}
    </article>
  )
}

const BODY_FAILURE: Record<BodyFailureCode, string> = {
  get tooLarge() { return t('mail:messageTooLarge') },
  get corrupt() { return t('mail:bodyCorrupt') },
  get stale() { return t('mail:messageMovedOrDeleted') },
  get network() { return t('mail:mailConnectionFailed') },
  get authentication() { return t('mail:mailAuthenticationFailed') },
  get providerPolicy() { return t('mail:mailProviderPolicyFailed') },
  get protocol() { return t('mail:mailDownloadFailed') },
  get storage() { return t('mail:bodyStorageFailed') },
}

function Body({ email, providerId, client, downloading, onDownload, translation, actionItems, senderBlocked = false, onMailto }: ContentProps & { senderBlocked?: boolean }) {
  useTranslation()
  const { body, summary, bodyFailure } = email
  // A body that can never arrive (`bodyUnavailable`) must not wait on a download:
  // nothing would ever move it out of `missing`, so the skeleton would stay forever.
  const canRetry = summary.offlineState !== 'bodyUnavailable'
  if (downloading || (canRetry && !body && (summary.bodyState === 'missing' || summary.bodyState === 'fetching'))) return <BodySkeleton />
  if (!body) return (
    <ErrorNotice layout="centered" message={bodyFailure ? BODY_FAILURE[bodyFailure] : t('mail:bodyFetchFailed')}
      actionLabel={canRetry ? t('mail:retry') : undefined} onAction={canRetry ? onDownload : undefined}>
      {bodyFailure === 'providerPolicy' && <FailureBoundary area="providerHelp" onFailure={reportFailureTo(client)}><ProviderAuthHelp className="max-w-sm shrink-0 items-center" client={client} providerId={providerId ?? null} reason="providerPolicy" /></FailureBoundary>}
    </ErrorNotice>
  )
  return <div className="flex min-h-0 flex-1 flex-col gap-3">
    {body.truncated && <Alert><AlertDescription>{t('mail:bodyTruncated')}</AlertDescription></Alert>}
    {body.hasHtml
      ? <BodyDocument client={client} emailId={summary.id} senderAddress={summary.from.address} hasRemoteImages={body.remoteImagesBlocked > 0} forceBlockRemoteImages={senderBlocked}
        onDocumentActions={actionItems?.setL1Items} onActionItemClick={actionItems?.openItem} onMailto={onMailto}
        banner={translation?.available ? <FailureBoundary area="translation" onFailure={reportFailureTo(client)} resetKey={summary.id}><TranslationBar translation={translation} /></FailureBoundary> : undefined}
        translated={translation?.available && translation.status?.translation ? {
          target: translation.status.targetLanguage, version: translation.generation, showing: translation.translationVisible, onFailed: translation.failBody,
        } : null} />
      : <PlainText text={body.text} />}
  </div>
}

function PlainText({ text }: { text: string | null }) {
  useTranslation()
  return <ScrollArea className="h-full min-h-0 flex-1"><div className="whitespace-pre-wrap break-words">{text || t('mail:bodyEmpty')}</div></ScrollArea>
}
