import { useLayoutEffect, useMemo, useRef, useState, type ReactNode, type Ref } from 'react'
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  MailOpen01Icon,
} from '@hugeicons/core-free-icons'
import type { Account, EmailDetail, EmailSummary, Folder, MailTag, WeekStartsOn } from '@/generated/accounts'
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
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { Skeleton } from '@/components/ui/skeleton'
import { useDelayedFlag } from '@/hooks/use-delayed-flag'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { AttachmentList } from './attachment-list'
import { PlainBodySurface } from './body-context-menu'
import { BodyMenuActionsContext, type BodyMenuActions } from './body-context-menu-context'
import { BodyDocument, BodySkeleton } from './body-document'
import { DecryptedBody, OpenPgpNotice } from './openpgp/openpgp-panel'
import { looksOpenPgp, toOpenPgpAttachmentSummaries, useOpenPgpMessage } from './openpgp/use-openpgp-message'
import { looksSmime, useSmimeMessage } from './smime/use-smime-message'
import { SignatureStatus, SmimeDecryptedBody, SmimeNotice } from './smime/smime-panel'
import { ImageDetailsSlot } from './image-status'
import type { AddressActions } from './address-popover'
import { BlockedBannerSlot } from './blocked-sender-banner'
import { isSenderBlockedSafe } from './use-sender-rules'
import { ReaderToolbar } from './reader-toolbar'
import { SnoozePickerDialog } from './snooze-picker'
import { ReaderReminderBanner } from '@/features/reminders/reader-reminder-banner'
import { ReaderTagChips } from './tag-badge'
import { TagPickerDialog } from './tag-picker'
import type { MoveMenu, RespondKind } from './email-menu-actions'
import { isSentLikeEmail } from './edit-as-new'
import { canArchive } from './use-archive-email'
import { canSetAsideEmail } from './use-set-aside-email'
import { canSnoozeEmail } from './use-snooze-email'
import { useCloseOnEscape } from './use-close-on-escape'
import { bodyFailureMessage, canRefetchEmailBody } from './use-email-body'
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
import { useBodyEnvironment } from './use-body-environment'
import { CardQuickReplyBar, MessageCardHeader, MessageCardSurface, ReaderStatusBand } from './reader-card-parts'
import { MessageHeadersDialog } from './message-headers-dialog'
import { useSettings } from '@/features/settings/settings-queries'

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

export type EmailViewProps = {
  attachmentDisplay?: import('@/generated/accounts').AttachmentDisplay
  attachmentPosition?: import('@/generated/accounts').AttachmentPosition
  client: MailxClient
  /** Marks the open message read or starred; the list shows it at once. */
  onFlag: (email: EmailSummary, flag: 'read' | 'starred', wanted: boolean) => void
  /** Closes the reader. Nothing else closes it except opening another message. */
  onClose: () => void
  /** Single-pane readers return to the list, which restores focus to the message row. */
  backButton?: Ref<HTMLButtonElement>
  downloading: boolean
  onDownload: () => void
  onRefetchBody?: () => void
  refetchingBody?: boolean
  bodyReloadVersion?: number
  email: EmailDetail | null
  /** Cached summary from the message list so Frame 0 renders subject & header without blank flash. */
  fallbackSummary?: EmailSummary | null
  /** Accounts & folders for displaying mailbox/folder location inside expanded header details. */
  accounts?: Account[]
  folders?: Folder[]
  /** The owning account's saved provider; mail content cannot choose its help link. */
  providerId?: string | null
  loading: boolean
  error: string | null
  /** The reader is folded away: keys must not close a message nobody can see. */
  hidden?: boolean
  /** Suppresses the internal toolbar when a persistent parent shell renders `ReaderToolbar`. */
  hideToolbar?: boolean
  /** Pinned right-hand toolbar controls (e.g., Single / Thread tabs) when toolbar is rendered here. */
  toolbarPinnedRight?: ReactNode
  /** External override for dark-mode original-light viewing (managed by Workbench when toolbar is lifted). */
  forceLight?: boolean
  onToggleForceLight?: () => void
  /** External action-items state when the persistent parent shell owns the toolbar & ActionItemsSource. */
  externalActionItems?: EmailActionItemsState | null
  /** Starts a reply, reply-all, forward or edit-as-new draft of the open message (opens the composer window). */
  /** `intent` carries a Shift-click (open the other way this once). */
  onRespond: (kind: RespondKind, intent?: OpenIntent) => void
  /** Whether the sender is one of the account's own addresses (sent-like "Edit as New"). */
  isOwnSender?: (email: EmailSummary) => boolean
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
  /** Parks the email locally outside the inbox without a reminder. */
  onSetAside?: (email: EmailSummary) => void
  /** Returns a set-aside email back to the inbox. */
  onUnsetAside?: (email: EmailSummary) => void
  /** Explicitly acknowledges an awakened snooze reminder from the reader banner. */
  onAcknowledgeSnooze?: (email: EmailSummary) => void
  /** Sets or updates Watch-for-Reply on a sent / own-sent message. */
  onWatchReply?: (email: EmailSummary, until: Date) => void
  /** Cancels or ends Watch-for-Reply on a sent / own-sent message. */
  onUnwatchReply?: (email: EmailSummary) => void
  weekStartsOn?: WeekStartsOn
  /** Moves the email to another folder; see `useMoveEmail`. */
  moving?: MoveMenu
  /** Translation of the open message, shared with the command palette; absent where nothing can be translated. */
  translation?: EmailTranslation
  /** The AI summary of the open message; absent where the assistant cannot summarize. */
  aiSummary?: EmailSummaryState
  /** Opens the assistant's island about the open message ("继续问" on the summary). */
  onAskAi?: () => void
  /** Opens the assistant's island prefilled with a selected excerpt from the body. */
  onAskAiSelection?: (selection: string) => void
  /** Applies a selected excerpt from the body to the main mail search box. */
  onSearchSelection?: (query: string) => void
  /** Opens the AI settings, from a summary that cannot run. */
  onOpenAiSettings?: () => void
  verification?: VerificationCodes
  /** Optional wrapper around the reader's content under the toolbar. */
  frame?: (content: ReactNode) => ReactNode
  addressActions?: AddressActions
  onMailto?: (mailtoUrl: string) => void
  tags?: MailTag[]
  tagsById?: ReadonlyMap<string, MailTag>
  tagBusy?: boolean
  onToggleTag?: (email: EmailSummary, tagId: string, attach: boolean) => Promise<void>
  onCreateAndApplyTag?: (email: EmailSummary, name: string, color: string) => Promise<void>
  onSelectTag?: (tagId: string) => void
  onCreateRule?: (email: EmailSummary) => void
  /** Opens the offline RFC 5322 headers & delivery-source inspector dialog. */
  onInspectHeaders?: (email: EmailSummary) => void
  /** Prints the opened message. */
  onPrint?: (email: EmailSummary) => void
  /** Switches from Single view to Conversation view when the message belongs to a multi-message thread. */
  onViewConversation?: () => void
}

/** Runs the dates and to-dos hook on its own, so a failure there only takes that add-on away. */
export function ActionItemsSource({ slot, client, email, summaryWorking }: {
  slot: AddonSlot<EmailActionItemsState>; client: MailxClient; email: EmailDetail | null; summaryWorking: boolean
}) {
  // Its functions only act; the state is in plain fields.
  usePublishAddon(slot, useEmailActionItems(client, email, summaryWorking), true)
  return null
}

export function EmailView({
  attachmentDisplay,
  attachmentPosition = 'bottom',
  email,
  fallbackSummary = null,
  accounts,
  folders,
  providerId,
  loading,
  error,
  client,
  downloading,
  onDownload,
  onRefetchBody,
  refetchingBody = false,
  bodyReloadVersion = 0,
  onFlag,
  onClose,
  backButton,
  onRespond,
  isOwnSender,
  onRemoveLocal,
  onDelete,
  onArchive,
  onSnooze,
  onUnsnooze,
  onSetAside,
  onUnsetAside,
  onAcknowledgeSnooze,
  onWatchReply,
  onUnwatchReply,
  weekStartsOn,
  moving,
  hidden = false,
  hideToolbar = false,
  toolbarPinnedRight,
  forceLight: externalForceLight,
  onToggleForceLight,
  externalActionItems,
  frame,
  translation,
  verification,
  aiSummary,
  onAskAi,
  onAskAiSelection,
  onSearchSelection,
  onOpenAiSettings,
  addressActions,
  onMailto,
  tags,
  tagsById,
  tagBusy,
  onToggleTag,
  onCreateAndApplyTag,
  onSelectTag,
  onCreateRule,
  onInspectHeaders,
  onPrint,
  onViewConversation,
}: EmailViewProps) {
  useTranslation()
  const [confirmingRemoveTarget, setConfirmingRemoveTarget] = useState<EmailSummary | null>(null)
  const [customSnoozeTarget, setCustomSnoozeTarget] = useState<EmailSummary | null>(null)
  const [tagDialogTarget, setTagDialogTarget] = useState<EmailSummary | null>(null)
  const [localHeadersTarget, setLocalHeadersTarget] = useState<EmailSummary | null>(null)
  const [localLightId, setLocalLightId] = useState<string | null>(null)
  const showSkeleton = useDelayedFlag(loading && !fallbackSummary)
  const actionSlot = useAddonSlot<EmailActionItemsState>()
  const { dark: bodyDark } = useBodyEnvironment(client)

  const displaySummary = email?.summary ?? fallbackSummary
  const sentLike = displaySummary ? isSentLikeEmail(displaySummary, folders, isOwnSender) : false
  const open = Boolean(displaySummary) || loading || Boolean(error)
  useCloseOnEscape(open && !hidden && !hideToolbar, onClose)

  const effectiveForceLight = externalForceLight !== undefined
    ? externalForceLight
    : Boolean(displaySummary && localLightId === displaySummary.id)

  const lightPreview = useMemo(() => (
    bodyDark && email?.body?.hasHtml
      ? {
          active: effectiveForceLight,
          onToggle: onToggleForceLight ?? (() => {
            if (!displaySummary) return
            setLocalLightId((curr) => (curr === displaySummary.id ? null : displaySummary.id))
          }),
        }
      : undefined
  ), [bodyDark, displaySummary, effectiveForceLight, email?.body?.hasHtml, onToggleForceLight])

  const refetchBodyAction = onRefetchBody && displaySummary && !displaySummary.localOnly &&
    (!accounts || canRefetchEmailBody(displaySummary, accounts, folders ?? []))
    ? onRefetchBody
    : undefined

  const bodyMenuActions = useMemo<BodyMenuActions | null>(() => {
    if (!displaySummary) return null
    const localOnly = displaySummary.localOnly === true
    return {
      summary: displaySummary,
      onRespond,
      onFlag,
      onArchive,
      canArchive: Boolean(onArchive && !localOnly && (!folders || canArchive(displaySummary, folders))),
      onSnooze,
      onUnsnooze,
      onOpenCustomSnooze: onSnooze ? () => setCustomSnoozeTarget(displaySummary) : undefined,
      canSnooze: Boolean(onSnooze && !localOnly && (!folders || canSnoozeEmail(displaySummary, folders))),
      onSetAside,
      onUnsetAside,
      canSetAside: Boolean(onSetAside && !localOnly && (!folders || canSetAsideEmail(displaySummary, folders))),
      moving,
      tags,
      onToggleTag: onToggleTag ? (target, tagId, attach) => { void onToggleTag(target, tagId, attach) } : undefined,
      onOpenTagPicker: tags && onToggleTag && onCreateAndApplyTag ? () => setTagDialogTarget(displaySummary) : undefined,
      onCreateRule,
      onDelete,
      onRemoveLocal: onRemoveLocal ? () => setConfirmingRemoveTarget(displaySummary) : undefined,
      translation,
      lightPreview,
      onRefetchBody: refetchBodyAction,
      refetchingBody,
      onViewHeaders: () => {
        if (onInspectHeaders) onInspectHeaders(displaySummary)
        else setLocalHeadersTarget(displaySummary)
      },
      onPrint: onPrint ? () => onPrint(displaySummary) : undefined,
      onSearchSelection,
      onAskAiSelection,
    }
  }, [
    displaySummary,
    onRespond,
    onFlag,
    onArchive,
    folders,
    onSnooze,
    onUnsnooze,
    onSetAside,
    onUnsetAside,
    moving,
    tags,
    onToggleTag,
    onCreateAndApplyTag,
    onCreateRule,
    onDelete,
    onRemoveLocal,
    translation,
    lightPreview,
    refetchBodyAction,
    refetchingBody,
    onInspectHeaders,
    onPrint,
    onSearchSelection,
    onAskAiSelection,
  ])

  const renderBody = (actionItems: EmailActionItemsState | null) => {
    if (error && !email) {
      return (
        <Empty>
          <EmptyHeader>
            <EmptyTitle>{t('mail:openMailFailed')}</EmptyTitle>
            <EmptyDescription>{error}</EmptyDescription>
          </EmptyHeader>
        </Empty>
      )
    }
    if (displaySummary) {
      return (
        <BodyMenuActionsContext.Provider value={bodyMenuActions}>
          <EmailCardContent
            attachmentDisplay={attachmentDisplay}
            attachmentPosition={attachmentPosition}
            summary={displaySummary}
            email={email}
            loading={loading}
            error={error}
            accounts={accounts}
            folders={folders}
            providerId={providerId}
            client={client}
            downloading={downloading}
            onDownload={onDownload}
            bodyReloadVersion={bodyReloadVersion}
            forceLight={effectiveForceLight}
            translation={translation}
            verification={verification}
            aiSummary={aiSummary}
            actionItems={actionItems}
            onAskAi={onAskAi}
            onOpenAiSettings={onOpenAiSettings}
            onRespond={onRespond}
            isOwnSender={isOwnSender}
            onSnooze={onSnooze}
            onUnsnooze={onUnsnooze}
            onAcknowledgeSnooze={onAcknowledgeSnooze}
            onWatchReply={onWatchReply}
            onUnwatchReply={onUnwatchReply}
            weekStartsOn={weekStartsOn}
            addressActions={addressActions}
            onMailto={onMailto}
            tagsById={tagsById}
            tagBusy={tagBusy}
            onToggleTag={onToggleTag}
            onSelectTag={onSelectTag}
            onViewConversation={onViewConversation}
            onViewHeaders={() => {
              if (onInspectHeaders) onInspectHeaders(displaySummary)
              else setLocalHeadersTarget(displaySummary)
            }}
          />
        </BodyMenuActionsContext.Provider>
      )
    }
    if (loading) {
      return showSkeleton ? (
        <div className="flex w-full flex-col gap-3 p-4" role="status" aria-label={t('mail:loadingMail')}>
          <Skeleton className="h-6 w-2/3" />
          <Skeleton className="h-4 w-1/3" />
          <Skeleton className="h-40 w-full rounded-xl" />
        </div>
      ) : <div className="min-h-0 flex-1" />
    }
    return (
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
  }

  const content = externalActionItems !== undefined
    ? renderBody(externalActionItems)
    : <AddonValue slot={actionSlot}>{(actionItems) => renderBody(actionItems)}</AddonValue>

  return (
    <div className="flex h-full min-h-0 flex-col bg-background">
      {externalActionItems === undefined && (
        <FailureBoundary area="actionItems" onFailure={reportFailureTo(client)} resetKey={displaySummary?.id ?? null} fallback={() => <ClearedAddon slot={actionSlot} />}>
          <ActionItemsSource slot={actionSlot} client={client} email={email} summaryWorking={aiSummary?.phase === 'working'} />
        </FailureBoundary>
      )}
      {!hideToolbar && open && (
        <AddonValue slot={actionSlot}>{(actionItems) => (
          <ReaderToolbar
            summary={displaySummary}
            onFlag={onFlag}
            onClose={onClose}
            backButton={backButton}
            onRespond={onRespond}
            editAsNewProminent={sentLike}
            onRemoveLocal={onRemoveLocal && displaySummary ? () => setConfirmingRemoveTarget(displaySummary) : undefined}
            onDelete={onDelete}
            onArchive={onArchive}
            onSnooze={onSnooze}
            onUnsnooze={onUnsnooze}
            onSetAside={onSetAside}
            onUnsetAside={onUnsetAside}
            onWatchReply={onWatchReply}
            onUnwatchReply={onUnwatchReply}
            weekStartsOn={weekStartsOn}
            moving={moving}
            tags={tags}
            tagBusy={tagBusy}
            onToggleTag={onToggleTag}
            onCreateAndApplyTag={onCreateAndApplyTag}
            onCreateRule={onCreateRule}
            translation={translation}
            aiSummary={aiSummary}
            actionItems={externalActionItems !== undefined ? (externalActionItems ?? undefined) : (actionItems ?? undefined)}
            lightPreview={lightPreview}
            onRefetchBody={refetchBodyAction}
            refetchingBody={refetchingBody}
            onViewHeaders={displaySummary ? () => {
              if (onInspectHeaders) onInspectHeaders(displaySummary)
              else setLocalHeadersTarget(displaySummary)
            } : undefined}
            onPrint={onPrint && displaySummary ? () => onPrint(displaySummary) : undefined}
            pinnedRight={toolbarPinnedRight}
            report={reportFailureTo(client)}
          />
        )}</AddonValue>
      )}
      {confirmingRemoveTarget && onRemoveLocal && (
        <RemoveLocalCopyDialog
          open
          onOpenChange={(next) => { if (!next) setConfirmingRemoveTarget(null) }}
          onConfirm={() => {
            const target = confirmingRemoveTarget
            setConfirmingRemoveTarget(null)
            return onRemoveLocal(target)
          }}
        />
      )}
      {customSnoozeTarget && onSnooze && (
        <SnoozePickerDialog
          open
          initialMode="custom"
          currentUntil={customSnoozeTarget.snoozedUntil ?? null}
          isSetAside={Boolean(customSnoozeTarget.setAside)}
          weekStartsOn={weekStartsOn}
          onOpenChange={(next) => { if (!next) setCustomSnoozeTarget(null) }}
          onPick={(date) => {
            const target = customSnoozeTarget
            setCustomSnoozeTarget(null)
            onSnooze(target, date)
          }}
          onUnsnooze={customSnoozeTarget.snoozedUntil && onUnsnooze ? () => {
            const target = customSnoozeTarget
            setCustomSnoozeTarget(null)
            onUnsnooze(target)
          } : undefined}
          onSetAside={!customSnoozeTarget.setAside && onSetAside ? () => {
            const target = customSnoozeTarget
            setCustomSnoozeTarget(null)
            onSetAside(target)
          } : undefined}
          onUnsetAside={customSnoozeTarget.setAside && onUnsetAside ? () => {
            const target = customSnoozeTarget
            setCustomSnoozeTarget(null)
            onUnsetAside(target)
          } : undefined}
        />
      )}
      {tagDialogTarget && tags && onToggleTag && onCreateAndApplyTag && (
        <TagPickerDialog
          open
          onOpenChange={(next) => { if (!next) setTagDialogTarget(null) }}
          tags={tags}
          targets={[tagDialogTarget]}
          busy={tagBusy}
          onToggleTag={(tagId, attach) => onToggleTag(tagDialogTarget, tagId, attach)}
          onCreateAndApply={(name, color) => onCreateAndApplyTag(tagDialogTarget, name, color)}
        />
      )}
      {!onInspectHeaders && (
        <MessageHeadersDialog
          open={localHeadersTarget !== null}
          onOpenChange={(next) => { if (!next) setLocalHeadersTarget(null) }}
          client={client}
          summary={localHeadersTarget && displaySummary && localHeadersTarget.id === displaySummary.id ? displaySummary : localHeadersTarget}
          bodyReloadVersion={localHeadersTarget && displaySummary && localHeadersTarget.id === displaySummary.id ? bodyReloadVersion : 0}
          downloading={localHeadersTarget && displaySummary && localHeadersTarget.id === displaySummary.id ? downloading : false}
          onDownload={localHeadersTarget && displaySummary && localHeadersTarget.id === displaySummary.id ? onDownload : undefined}
        />
      )}
      {frame ? frame(content) : content}
      {externalActionItems === undefined && email && (
        <AddonValue slot={actionSlot}>{(actionItems) => actionItems && (
          <FailureBoundary area="actionItems" onFailure={reportFailureTo(client)} resetKey={email.summary.id}>
            <ActionItemDialog
              client={client}
              emailSummary={email.summary}
              item={actionItems.editingItem}
              onClose={actionItems.closeDialog}
              onAdded={(itemId, saved) => { void actionItems.markStatus(itemId, 'added', saved) }}
            />
          </FailureBoundary>
        )}</AddonValue>
      )}
    </div>
  )
}

type CardContentProps = Pick<
  EmailViewProps,
  | 'attachmentDisplay'
  | 'attachmentPosition'
  | 'accounts'
  | 'folders'
  | 'client'
  | 'downloading'
  | 'onDownload'
  | 'bodyReloadVersion'
  | 'providerId'
  | 'translation'
  | 'verification'
  | 'aiSummary'
  | 'onAskAi'
  | 'onOpenAiSettings'
  | 'onRespond'
  | 'isOwnSender'
  | 'onSnooze'
  | 'onUnsnooze'
  | 'onAcknowledgeSnooze'
  | 'onWatchReply'
  | 'onUnwatchReply'
  | 'weekStartsOn'
  | 'addressActions'
  | 'onMailto'
  | 'tagsById'
  | 'tagBusy'
  | 'onToggleTag'
  | 'onSelectTag'
  | 'onViewConversation'
> & {
  summary: EmailSummary
  email: EmailDetail | null
  loading: boolean
  error: string | null
  forceLight: boolean
  actionItems: EmailActionItemsState | null
  onViewHeaders?: () => void
}

function EmailCardContent({
  summary,
  email,
  loading,
  error,
  accounts,
  folders,
  forceLight,
  aiSummary,
  actionItems,
  onAskAi,
  onOpenAiSettings,
  onRespond,
  isOwnSender,
  onSnooze,
  onUnsnooze,
  onAcknowledgeSnooze,
  onWatchReply,
  onUnwatchReply,
  weekStartsOn,
  ...props
}: CardContentProps) {
  useTranslation()
  const editAsNew = isSentLikeEmail(summary, folders, isOwnSender)
  const scrollRef = useRef<HTMLDivElement | null>(null)
  const [imageDetailsSlot, setImageDetailsSlot] = useState<HTMLSpanElement | null>(null)
  const report = reportFailureTo(props.client)
  const settings = useSettings(props.client)
  const showQuickReplyBar = settings.data?.settings.mail.quickReplyBar ?? true
  const senderBlocked = isSenderBlockedSafe(summary, props.addressActions)
  // A skeleton that showed while the message was being read hands over to the
  // body, which then shows its own at once instead of a blank gap first.
  const detailSkeletonShown = useDelayedFlag(!email && loading, 150, 0)
  const [skeletonShownFor, setSkeletonShownFor] = useState<string | null>(null)
  if (detailSkeletonShown && skeletonShownFor !== summary.id) setSkeletonShownFor(summary.id)
  const attachments = email?.attachments ?? []
  const recipientCount = email ? email.to.length + email.cc.length : summary.to.total
  // Decrypts in memory when the message is OpenPGP-encrypted; ordinary mail never asks.
  const openPgp = useOpenPgpMessage(props.client, email)
  const decrypted = openPgp.data?.status === 'decrypted' ? openPgp.data.message : null
  // S/MIME plaintext is also transient and only requested for protected mail.
  const smime = useSmimeMessage(props.client, email)
  const smimeMessage = smime.data?.status === 'decrypted' ? smime.data.message : null

  useLayoutEffect(() => {
    if (scrollRef.current) scrollRef.current.scrollTop = 0
  }, [summary.id])

  return (
    <div ref={scrollRef} className="flex min-h-0 flex-1 flex-col overflow-y-auto px-4 pt-1 pb-6">
      <div className="flex w-full flex-col gap-3">
        <BlockedBannerSlot summary={summary} actions={props.addressActions} report={report} className="mx-0" />
        {error && <ErrorNotice message={error} />}
        <FailureBoundary area="readingPane" onFailure={report} resetKey={summary.id}>
          <ReaderReminderBanner
            summary={summary}
            weekStartsOn={weekStartsOn}
            onSnooze={onSnooze}
            onUnsnooze={onUnsnooze}
            onAcknowledgeSnooze={onAcknowledgeSnooze}
            onWatchReply={onWatchReply}
            onUnwatchReply={onUnwatchReply}
            onFollowUp={() => onRespond('reply')}
          />
        </FailureBoundary>

        {/* Unified top subject & tag chips — wraps naturally without clipping. */}
        <div className="flex flex-col gap-2 px-1">
          <h2
            className="text-base leading-snug font-semibold break-words select-text"
            title={decrypted?.subject || smimeMessage?.subject || props.translation?.subject ? summary.subject : undefined}
          >
            {decrypted?.subject ?? smimeMessage?.subject ?? props.translation?.subject ?? (summary.subject || t('mail:noSubject'))}
          </h2>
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

        {/* Unified single-message card inside the single outer scroll stream. */}
        <article data-message-id={summary.id}>
          <MessageCardSurface>
            <MessageCardHeader
              summary={summary}
              email={email}
              client={props.client}
              report={report}
              timeFormat="full"
              showInlineStar
              accounts={accounts}
              folders={folders}
              addressActions={props.addressActions}
              onMailto={props.onMailto}
              setImageDetailsSlot={setImageDetailsSlot}
              attachmentsOverride={decrypted ? toOpenPgpAttachmentSummaries(decrypted) : undefined}
              saveOneAttachment={decrypted ? (attachment, options) => props.client.saveOpenPgpAttachment(summary.id, Number(attachment.id), options) : undefined}
              hideAttachmentButton={props.attachmentPosition === 'top'}
              onViewConversation={props.onViewConversation}
              bodyReloadVersion={props.bodyReloadVersion}
              onViewHeaders={props.onViewHeaders}
            />

            {props.attachmentPosition === 'top' && !decrypted && attachments.some((attachment) => !attachment.isInline) && (
              <AttachmentList key={summary.id} mode={props.attachmentDisplay} position="top" client={props.client} emailId={summary.id} attachments={attachments} />
            )}

            <div className="flex flex-col gap-2 pb-1 text-sm">
              {aiSummary && (
                <div className="px-4 empty:hidden">
                  <FailureBoundary area="summary" onFailure={report} resetKey={summary.id}>
                    <SummaryCard summary={aiSummary} client={props.client} onAsk={onAskAi} onOpenSettings={onOpenAiSettings ?? (() => undefined)} />
                  </FailureBoundary>
                </div>
              )}

              <ReaderStatusBand>
                {actionItems && (
                  <FailureBoundary area="actionItems" onFailure={report} resetKey={summary.id}>
                    <ActionItemsPromptBanner state={actionItems} embedded />
                    <ActionItemsBar state={actionItems} client={props.client} suppressGlow={aiSummary?.phase === 'working'} embedded onOpenSettings={onOpenAiSettings ?? (() => undefined)} />
                  </FailureBoundary>
                )}
                <FailureBoundary area="verificationCode" onFailure={report} resetKey={summary.id}>
                  <VerificationCodeBar emailId={summary.id} verification={summary.localOnly ? undefined : props.verification} embedded />
                </FailureBoundary>
                {props.translation?.available && (
                  <FailureBoundary area="translation" onFailure={report} resetKey={summary.id}>
                    <TranslationBar translation={props.translation} embedded />
                  </FailureBoundary>
                )}
              </ReaderStatusBand>

              <ImageDetailsSlot.Provider value={imageDetailsSlot}>
                {!email && loading ? (
                  <div className="min-h-[140px] px-4 py-2">
                    <BodySkeleton />
                  </div>
                ) : email ? (() => {
                  const body = (
                    <Body
                      email={email}
                      providerId={props.providerId}
                      client={props.client}
                      downloading={props.downloading}
                      onDownload={props.onDownload}
                      reloadVersion={props.bodyReloadVersion}
                      translation={props.translation}
                      actionItems={actionItems}
                      senderBlocked={senderBlocked}
                      forceLight={forceLight}
                      onMailto={props.onMailto}
                      skeletonShown={skeletonShownFor === summary.id}
                    />
                  )
                  // A failing panel falls back to the original protected body.
                  if (smimeMessage) {
                    return (
                      <FailureBoundary area="smime" onFailure={report} resetKey={summary.id} fallback={() => body}>
                        <div className="flex flex-col gap-2">
                          <div className="px-4"><SignatureStatus signature={smimeMessage.signature} client={props.client} encrypted /></div>
                          <SmimeDecryptedBody client={props.client} emailId={summary.id} text={smimeMessage.text} html={smimeMessage.html} attachments={smimeMessage.attachments} />
                        </div>
                      </FailureBoundary>
                    )
                  }
                  if (decrypted) {
                    return (
                      <FailureBoundary area="openPgp" onFailure={report} resetKey={summary.id} fallback={() => body}>
                        <DecryptedBody client={props.client} emailId={summary.id} sender={summary.from.address} message={decrypted} attachmentDisplay={props.attachmentDisplay} attachmentPosition={props.attachmentPosition} forceLight={forceLight} />
                      </FailureBoundary>
                    )
                  }
                  const pgpKind = looksOpenPgp(email)
                  const decryptingEmptyPgpContainer =
                    pgpKind === 'encrypted'
                    && openPgp.isPending
                    && openPgp.fetchStatus === 'fetching'
                    && !email.body?.hasHtml
                    && !email.body?.text?.trim()
                  return (
                    <>
                      {looksSmime(email) && (
                        <div className="px-4 empty:hidden">
                          <FailureBoundary area="smime" onFailure={report} resetKey={summary.id}>
                            <SmimeNotice query={smime} client={props.client} />
                          </FailureBoundary>
                        </div>
                      )}
                      <div className="px-4 empty:hidden">
                        <FailureBoundary area="openPgp" onFailure={report} resetKey={summary.id}>
                          <OpenPgpNotice query={openPgp} kind={pgpKind} sender={summary.from.address} />
                        </FailureBoundary>
                      </div>
                      {!decryptingEmptyPgpContainer && body}
                    </>
                  )
                })() : null}
              </ImageDetailsSlot.Provider>
            </div>

            {props.attachmentPosition !== 'top' && !decrypted && attachments.some((attachment) => !attachment.isInline) && (
              <AttachmentList key={summary.id} mode={props.attachmentDisplay} position="bottom" client={props.client} emailId={summary.id} attachments={attachments} />
            )}

            {showQuickReplyBar && (
              <CardQuickReplyBar
                variant="pills"
                recipientCount={recipientCount}
                onRespond={onRespond}
                editAsNew={editAsNew}
              />
            )}
          </MessageCardSurface>
        </article>
      </div>
    </div>
  )
}

function Body({
  email,
  providerId,
  client,
  downloading,
  onDownload,
  reloadVersion = 0,
  translation,
  actionItems,
  senderBlocked = false,
  forceLight = false,
  onMailto,
  skeletonShown = false,
}: {
  email: EmailDetail
  providerId?: string | null
  client: MailxClient
  downloading: boolean
  onDownload: () => void
  reloadVersion?: number
  translation?: EmailTranslation
  actionItems: EmailActionItemsState | null
  senderBlocked?: boolean
  forceLight?: boolean
  onMailto?: (mailtoUrl: string) => void
  /** A skeleton already showed for this message while it was being read. */
  skeletonShown?: boolean
}) {
  useTranslation()
  const { body, summary, bodyFailure } = email
  const canRetry = summary.offlineState !== 'bodyUnavailable'
  const waitingDownload = !body && (downloading || (canRetry && (summary.bodyState === 'missing' || summary.bodyState === 'fetching')))
  const downloadSkeletonShown = useDelayedFlag(waitingDownload, 150, 0)
  const [skeletonHandoffId, setSkeletonHandoffId] = useState<string | null>(null)
  if (downloadSkeletonShown && skeletonHandoffId !== summary.id) {
    setSkeletonHandoffId(summary.id)
  } else if (!waitingDownload && !downloadSkeletonShown && skeletonHandoffId !== null && skeletonHandoffId !== summary.id) {
    setSkeletonHandoffId(null)
  }
  if (waitingDownload) {
    return <div className="min-h-[140px] px-4 py-2"><BodySkeleton /></div>
  }
  if (!body) {
    return (
      <div className="px-4 py-4">
        <ErrorNotice
          layout="centered"
          message={bodyFailure ? bodyFailureMessage(bodyFailure) : t('mail:bodyFetchFailed')}
          actionLabel={canRetry ? t('mail:retry') : undefined}
          onAction={canRetry ? onDownload : undefined}
        >
          {bodyFailure === 'providerPolicy' && (
            <FailureBoundary area="providerHelp" onFailure={reportFailureTo(client)}>
              <ProviderAuthHelp className="max-w-sm shrink-0 items-center" client={client} providerId={providerId ?? null} reason="providerPolicy" />
            </FailureBoundary>
          )}
        </ErrorNotice>
      </div>
    )
  }
  return (
    <div className="flex flex-col gap-2">
      {body.truncated && <div className="px-4"><Alert><AlertDescription>{t('mail:bodyTruncated')}</AlertDescription></Alert></div>}
      {body.hasHtml ? (
        <BodyDocument
          client={client}
          emailId={summary.id}
          senderAddress={summary.from.address}
          hasRemoteImages={body.remoteImagesBlocked > 0}
          sparseText={!body.text?.trim()}
          reloadVersion={reloadVersion}
          forceBlockRemoteImages={senderBlocked}
          forceLight={forceLight}
          autoHeight
          immediateSkeleton={skeletonHandoffId === summary.id || skeletonShown}
          onDocumentActions={actionItems?.setL1Items}
          onActionItemClick={actionItems?.openItem}
          onMailto={onMailto}
          translated={translation?.available && translation.status?.translation ? {
            target: translation.status.targetLanguage,
            version: translation.generation,
            showing: translation.translationVisible,
            comparing: translation.comparing,
            comparisonLayout: translation.comparisonLayout,
            comparisonStyle: translation.comparisonStyle,
            onFailed: translation.failBody,
          } : null}
        />
      ) : (
        <PlainBodySurface client={client} resetKey={summary.id} className={cn('px-4 py-2 leading-relaxed whitespace-pre-wrap break-words', body.text && 'select-text')}>
          {body.text || t('mail:bodyEmpty')}
        </PlainBodySurface>
      )}
    </div>
  )
}
