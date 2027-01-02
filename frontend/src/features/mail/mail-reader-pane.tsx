import { useCallback, useEffect, useMemo, useRef, useState, type Ref } from 'react'
import { useTranslation } from 'react-i18next'
import type {
  Account,
  AttachmentDisplay,
  AttachmentPosition,
  ConversationPage,
  EmailDetail,
  EmailSummary,
  Folder,
  MailAddress,
  MailTag,
  ThreadExpand,
  ThreadOrder,
  WeekStartsOn,
} from '@/generated/accounts'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { AddonValue, ClearedAddon } from '@/components/addon-value'
import { ErrorNotice } from '@/components/error-notice'
import { FailureBoundary } from '@/components/failure-boundary'
import type { OpenIntent } from '@/features/outbox/use-compose'
import { t } from '@/i18n'
import { useAddonSlot } from '@/lib/addon-slot'
import type { MailxClient } from '@/lib/mailx-client'
import { reportFailureTo } from '@/lib/report-failure'
import { ActionItemDialog } from './action-items/action-item-dialog'
import type { EmailActionItemsState } from './action-items/use-email-action-items'
import type { AddressActions } from './address-popover'
import type { BodyDownloadQueue } from './body-download-queue'
import type { SavedThreadUiState, ThreadMode } from './conversation-state'
import { ConversationView, type ActiveCardBody } from './conversation-view'
import { ContextInspector, type ContextAnchor } from './context-inspector'
import type { MoveMenu, RespondKind } from './email-menu-actions'
import { isSentLikeEmail } from './edit-as-new'
import { ActionItemsSource, EmailView, RemoveLocalCopyDialog } from './email-view'
import { MessageHeadersDialog } from './message-headers-dialog'
import { ReaderToolbar, type ReaderToolbarThreadControls } from './reader-toolbar'
import type { EmailSummaryState } from './summary/use-email-summary'
import type { EmailTranslation } from './translation/use-email-translation'
import { canArchive, isArchivedOrInArchiveFolder } from './use-archive-email'
import { useBodyEnvironment } from './use-body-environment'
import { useCloseOnEscape } from './use-close-on-escape'
import { canRefetchEmailBody, type OpenedEmail } from './use-email-body'
import { canSetAsideEmail } from './use-set-aside-email'
import { canSnoozeEmail } from './use-snooze-email'
import { canWatchReplyEmail } from './use-watch-reply-email'
import type { VerificationCodes } from './use-verification-codes'

const MAX_LIGHT_PREVIEW_IDS = 100

export type MailReaderPaneProps = {
  client: MailxClient
  opened: OpenedEmail | null
  fallbackSummary: EmailSummary | null
  activeBody: ActiveCardBody
  identity: string
  accounts: Account[]
  folders: Folder[]
  downloadQueue: BodyDownloadQueue
  attachmentDisplay?: AttachmentDisplay
  attachmentPosition?: AttachmentPosition
  threaded: boolean
  conversationPending?: boolean
  threadPage: ConversationPage | null
  threadSession: { sessionId: number; anchorId: string; entryId: string; preferEntry?: boolean } | null
  threadMode: ThreadMode
  threadOrder: ThreadOrder
  threadExpand?: ThreadExpand
  collapseLongThreads?: boolean
  onThreadModeChange: (mode: ThreadMode) => void
  onThreadOrderChange: (order: ThreadOrder) => void
  savedThreadState?: SavedThreadUiState
  onSaveThreadState?: (state: SavedThreadUiState) => void
  onActivateInThread: (message: EmailSummary) => void
  onMarkReadInThread: (message: EmailSummary) => void
  autoMarkAsRead?: boolean | null
  autoMarkAsReadDelayMs?: number
  hidden?: boolean
  /** Suppresses Escape-to-close while a list multi-selection owns Escape first. */
  escapeDisabled?: boolean
  backButton?: Ref<HTMLButtonElement>
  onClose: () => void
  onFlag: (email: EmailSummary, flag: 'read' | 'starred', wanted: boolean) => void
  onRespond: (emailId: string, kind: RespondKind, intent?: OpenIntent) => void
  /** Whether the sender is one of the account's own addresses (sent-like "Edit as New"). */
  isOwnSender?: (email: EmailSummary) => boolean
  onDelete: (email: EmailSummary) => void
  onRemoveLocal: (email: EmailSummary) => void
  onArchive?: (email: EmailSummary, archive: boolean) => void
  inServerArchiveView?: boolean
  onSnooze: (email: EmailSummary, until: Date) => void
  onUnsnooze: (email: EmailSummary) => void
  onSetAside?: (email: EmailSummary) => void
  onUnsetAside?: (email: EmailSummary) => void
  onAcknowledgeSnooze?: (email: EmailSummary) => void
  onWatchReply?: (email: EmailSummary, until: Date) => void
  onUnwatchReply?: (email: EmailSummary) => void
  weekStartsOn?: WeekStartsOn
  moving?: MoveMenu
  /** Conversation-level top-toolbar triage actions when viewing a multi-message thread. */
  toolbarConversation?: {
    labelAsConversation: boolean
    archived?: boolean
    allLocalOnly?: boolean
    onDelete?: () => void
    onRemoveLocal?: () => void
    onArchive?: () => void
    moving?: MoveMenu
  }
  onRequestPreviews: (ids: string[]) => void
  translation?: EmailTranslation
  aiSummary?: EmailSummaryState
  verification?: VerificationCodes
  onAskAi?: () => void
  onAskAiSelection?: (selection: string, targetEmail?: EmailSummary) => void
  onSearchSelection?: (query: string) => void
  onOpenAiSettings?: () => void
  addressActions?: AddressActions
  onMailto?: (mailtoUrl: string, accountId?: string) => void
  tags?: MailTag[]
  tagsById?: ReadonlyMap<string, MailTag>
  tagBusy?: boolean
  onToggleTag?: (email: EmailSummary, tagId: string, attach: boolean) => Promise<void>
  onCreateAndApplyTag?: (email: EmailSummary, name: string, color: string) => Promise<void>
  onSelectTag?: (tagId: string) => void
  onCreateRule?: (email: EmailSummary) => void
  onAiCreateRule?: (email: EmailSummary) => void
  /** Prints one message or a list of expanded conversation messages. */
  onPrintMessages?: (messages: EmailSummary[]) => void
  /** Expanded conversation messages reported by `ConversationView` in display order. */
  expandedThreadMessages?: EmailSummary[] | null
  onExpandedThreadMessagesChange?: (messages: EmailSummary[] | null) => void
  /** Active account scope for the Context Inspector queries. */
  contextAccountIds?: string[] | null
  contextInspectorOpen?: boolean
  onToggleContextInspector?: () => void
  assistantOpen?: boolean
  contextAnchorStack?: readonly ContextAnchor[]
  onBackToContextAnchor?: () => void
  onOpenRelatedEmail?: (email: EmailSummary) => void
  onOpenContact?: (contactId: string, edit?: boolean) => void
  onComposeToAddress?: (recipient: MailAddress, accountId?: string) => void
}

/**
 * Persistent reader shell for `Workbench`: mounts a single un-keyed
 * `ReaderToolbar` across every single-message and conversation transition so
 * switching threads or toggling Single/Conversation never unmounts the toolbar,
 * never flashes overflow button recalculations, and renders Frame 0 headers
 * immediately from cached `EmailSummary`.
 */
export function MailReaderPane({
  client,
  opened,
  fallbackSummary,
  activeBody,
  identity,
  accounts,
  folders,
  downloadQueue,
  attachmentDisplay,
  attachmentPosition = 'bottom',
  threaded,
  conversationPending = false,
  threadPage,
  threadSession,
  threadMode,
  threadOrder,
  threadExpand = 'all',
  collapseLongThreads = true,
  onThreadModeChange,
  onThreadOrderChange,
  savedThreadState,
  onSaveThreadState,
  onActivateInThread,
  onMarkReadInThread,
  autoMarkAsRead = true,
  autoMarkAsReadDelayMs = 0,
  hidden = false,
  escapeDisabled = false,
  backButton,
  onClose,
  onFlag,
  onRespond,
  isOwnSender,
  onDelete,
  onRemoveLocal,
  onArchive,
  inServerArchiveView = false,
  onSnooze,
  onUnsnooze,
  onSetAside,
  onUnsetAside,
  onAcknowledgeSnooze,
  onWatchReply,
  onUnwatchReply,
  weekStartsOn,
  moving,
  toolbarConversation,
  onRequestPreviews,
  translation,
  aiSummary,
  verification,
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
  onAiCreateRule,
  onPrintMessages,
  expandedThreadMessages,
  onExpandedThreadMessagesChange,
  contextAccountIds,
  contextInspectorOpen = false,
  onToggleContextInspector,
  assistantOpen = false,
  contextAnchorStack = [],
  onBackToContextAnchor,
  onOpenRelatedEmail,
  onOpenContact,
  onComposeToAddress,
}: MailReaderPaneProps) {
  useTranslation()
  const report = reportFailureTo(client)
  const paneRef = useRef<HTMLDivElement>(null)
  const [paneWidth, setPaneWidth] = useState(0)
  useEffect(() => {
    const node = paneRef.current
    if (!node) return
    const update = () => setPaneWidth(Math.floor(node.clientWidth))
    update()
    if (typeof ResizeObserver === 'undefined') return
    const observer = new ResizeObserver((entries) => {
      const width = entries[0]?.contentRect.width ?? node.clientWidth
      setPaneWidth(Math.floor(width))
    })
    observer.observe(node)
    return () => observer.disconnect()
  }, [])
  const actionSlot = useAddonSlot<EmailActionItemsState>()
  const { dark: bodyDark } = useBodyEnvironment(client)
  const [threadControls, setThreadControls] = useState<ReaderToolbarThreadControls | null>(null)
  const [confirmRemoveLocal, setConfirmRemoveLocal] = useState<EmailSummary | null>(null)
  const [headersTarget, setHeadersTarget] = useState<EmailSummary | null>(null)
  const [forceLightIds, setForceLightIds] = useState<ReadonlySet<string>>(() => new Set())
  const [wasThreaded, setWasThreaded] = useState(threaded)
  if (!opened && wasThreaded) {
    setWasThreaded(false)
  } else if (opened && !conversationPending && wasThreaded !== threaded) {
    setWasThreaded(threaded)
  }

  const toggleForceLight = useCallback((emailId: string) => {
    setForceLightIds((current) => {
      const next = new Set(current)
      if (next.has(emailId)) {
        next.delete(emailId)
      } else {
        next.add(emailId)
        while (next.size > MAX_LIGHT_PREVIEW_IDS) {
          const oldest = next.values().next().value
          if (oldest === undefined) break
          next.delete(oldest)
        }
      }
      return next
    })
  }, [])

  const isThreadView = Boolean(threaded && threadPage && threadSession && opened && threadMode === 'thread')
  const holdThreadChrome = Boolean(opened && wasThreaded && conversationPending && threadMode === 'thread')
  const waitingThreadResolution = Boolean(holdThreadChrome && !activeBody.error && !isThreadView)
  const activeEmail: EmailDetail | null = opened && activeBody.email?.summary.id === opened.id ? activeBody.email : null
  let activeSummary: EmailSummary | null = fallbackSummary
  if (activeEmail) {
    activeSummary = activeEmail.summary
  } else if (isThreadView && threadPage && opened) {
    activeSummary = threadPage.messages.find((m) => m.id === opened.id)
      ?? threadPage.messages[threadPage.messages.length - 1]
      ?? fallbackSummary
  }

  const open = Boolean(opened) || Boolean(activeSummary) || Boolean(activeBody.error)
  useCloseOnEscape(open && !hidden && !escapeDisabled, onClose)

  const owningAccount = useMemo(
    () => (opened ? accounts.find((account) => account.id === opened.accountId) ?? null : null),
    [accounts, opened],
  )
  const activeLocalOnly = activeSummary?.localOnly === true
  const activeArchivable = Boolean(activeSummary && !activeLocalOnly && canArchive(activeSummary, folders, inServerArchiveView))
  const activeSnoozable = Boolean(activeSummary && !activeLocalOnly && canSnoozeEmail(activeSummary, folders))
  const activeSetAsideable = Boolean(activeSummary && !activeLocalOnly && canSetAsideEmail(activeSummary, folders))
  const activeWatchable = Boolean(activeSummary && onWatchReply && canWatchReplyEmail(activeSummary, folders, isOwnSender))
  const canRefetchActive = canRefetchEmailBody(activeSummary, accounts, folders)

  const lightPreview = useMemo(() => {
    if (!bodyDark || !activeSummary || !activeEmail?.body?.hasHtml) return undefined
    const targetId = activeSummary.id
    return {
      active: forceLightIds.has(targetId),
      onToggle: () => toggleForceLight(targetId),
    }
  }, [activeEmail?.body?.hasHtml, activeSummary, bodyDark, forceLightIds, toggleForceLight])

  const threadPrintTargets = useMemo(() => {
    if (!isThreadView) return activeSummary ? [activeSummary] : []
    if (expandedThreadMessages && expandedThreadMessages.length > 0) return expandedThreadMessages
    return activeSummary ? [activeSummary] : []
  }, [activeSummary, expandedThreadMessages, isThreadView])

  const pinnedRight = (threaded && threadPage) || holdThreadChrome ? (
    <div className="flex shrink-0 items-center gap-2">
      {threadMode === 'single' && threadPage && (
        <span className="shrink-0 text-xs text-muted-foreground">
          {t('mail:threadCount', { count: threadPage.messages.length })}
        </span>
      )}
      <Tabs className="ml-0.5 shrink-0" value={threadMode} onValueChange={(value) => onThreadModeChange(value as ThreadMode)}>
        <TabsList aria-label={t('mail:threadViewLabel')}>
          <TabsTrigger value="single">{t('mail:threadViewSingle')}</TabsTrigger>
          <TabsTrigger value="thread">{t('mail:threadViewConversation')}</TabsTrigger>
        </TabsList>
      </Tabs>
    </div>
  ) : undefined

  const inspectorTarget = activeSummary
    ? { id: activeSummary.id, accountId: activeSummary.accountId }
    : opened
      ? { id: opened.id, accountId: opened.accountId }
      : null
  const showContextInspector = Boolean(contextInspectorOpen && open && inspectorTarget && onToggleContextInspector && onOpenRelatedEmail)
  const inspectorMode: 'docked' | 'overlay' = (paneWidth === 0 || paneWidth >= 680) && !assistantOpen ? 'docked' : 'overlay'

  return (
    <div ref={paneRef} className="flex h-full min-h-0 flex-col bg-background">
      <FailureBoundary area="actionItems" onFailure={report} resetKey={activeSummary?.id ?? null} fallback={() => <ClearedAddon slot={actionSlot} />}>
        <ActionItemsSource slot={actionSlot} client={client} email={activeEmail} summaryWorking={aiSummary?.phase === 'working'} />
      </FailureBoundary>

      {open && (
        <FailureBoundary area="readingPane" onFailure={report}>
          <AddonValue slot={actionSlot}>{(actionItems) => (
            <ReaderToolbar
              summary={activeSummary}
              backButton={backButton}
              onClose={onClose}
              onFlag={onFlag}
              onRespond={(kind, intent) => {
                const targetId = activeSummary?.id ?? opened?.id
                if (targetId) onRespond(targetId, kind, intent)
              }}
              editAsNewProminent={activeSummary ? isSentLikeEmail(activeSummary, folders, isOwnSender) : false}
              onDelete={isThreadView && toolbarConversation ? (toolbarConversation.onDelete ? () => toolbarConversation.onDelete?.() : undefined) : onDelete}
              onRemoveLocal={isThreadView && toolbarConversation?.onRemoveLocal
                ? () => toolbarConversation.onRemoveLocal?.()
                : (activeSummary ? () => setConfirmRemoveLocal(activeSummary) : undefined)}
              onArchive={isThreadView && toolbarConversation
                ? (toolbarConversation.onArchive ? () => toolbarConversation.onArchive?.() : undefined)
                : (activeArchivable ? onArchive : undefined)}
              onSnooze={activeSnoozable ? onSnooze : undefined}
              onUnsnooze={activeSummary?.snoozedUntil ? onUnsnooze : undefined}
              onSetAside={activeSetAsideable ? onSetAside : undefined}
              onUnsetAside={activeSummary?.setAside ? onUnsetAside : undefined}
              onWatchReply={activeWatchable ? onWatchReply : undefined}
              onUnwatchReply={activeSummary?.watchReplyUntil || activeSummary?.watchReplyPending ? onUnwatchReply : undefined}
              weekStartsOn={weekStartsOn}
              moving={isThreadView && toolbarConversation?.moving ? toolbarConversation.moving : moving}
              conversationTriage={isThreadView && toolbarConversation
                ? {
                    active: toolbarConversation.labelAsConversation,
                    archived: toolbarConversation.archived,
                    allLocalOnly: toolbarConversation.allLocalOnly,
                  }
                : undefined}
              isArchived={activeSummary ? isArchivedOrInArchiveFolder(activeSummary, folders, inServerArchiveView) : false}
              tags={tags}
              tagBusy={tagBusy}
              onToggleTag={onToggleTag}
              onCreateAndApplyTag={onCreateAndApplyTag}
              onCreateRule={onCreateRule}
              onAiCreateRule={onAiCreateRule}
              translation={translation}
              aiSummary={aiSummary}
              actionItems={actionItems ?? undefined}
              threadControls={isThreadView || holdThreadChrome ? (threadControls ?? undefined) : undefined}
              lightPreview={lightPreview}
              onRefetchBody={canRefetchActive ? activeBody.onRefetch : undefined}
              refetchingBody={activeBody.refetching}
              onViewHeaders={activeSummary ? () => setHeadersTarget(activeSummary) : undefined}
              onPrint={onPrintMessages && threadPrintTargets.length > 0 ? () => onPrintMessages(threadPrintTargets) : undefined}
              printConversation={isThreadView && threadPrintTargets.length > 1}
              pinnedRight={pinnedRight}
              contextInspector={onToggleContextInspector ? { open: contextInspectorOpen, onToggle: onToggleContextInspector } : undefined}
              report={report}
            />
          )}</AddonValue>
        </FailureBoundary>
      )}

      <div className="relative flex min-h-0 flex-1 overflow-hidden">
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
        {isThreadView && threadPage && threadSession && opened ? (
          <FailureBoundary
            area="readingPane"
            onFailure={report}
            resetKey={`thread:${threadSession.sessionId}`}
            fallback={(retry) => <ErrorNotice layout="centered" message={t('mail:readingPaneFailed')} actionLabel={t('mail:retry')} onAction={retry} />}
          >
            <AddonValue slot={actionSlot}>{(actionItems) => (
              <ConversationView
                key={`thread-body:${threadSession.sessionId}`}
                hideToolbar
                onThreadControlsChange={setThreadControls}
                externalActionItems={actionItems}
                forceLightIds={forceLightIds}
                onToggleForceLight={toggleForceLight}
                attachmentDisplay={attachmentDisplay}
                attachmentPosition={attachmentPosition}
                page={threadPage}
                entryId={threadSession.entryId}
                preferEntry={threadSession.preferEntry}
                activeMessageId={opened.id}
                activeBody={activeBody}
                identity={identity}
                selfAddress={owningAccount?.emailAddress ?? null}
                providerId={owningAccount?.providerId ?? null}
                accounts={accounts}
                folders={folders}
                client={client}
                downloadQueue={downloadQueue}
                threadOrder={threadOrder}
                threadExpand={threadExpand}
                collapseLongThreads={collapseLongThreads}
                onThreadOrderChange={onThreadOrderChange}
                hidden={hidden}
                escapeDisabled={escapeDisabled}
                backButton={backButton}
                savedState={savedThreadState}
                onSaveState={onSaveThreadState}
                onModeChange={onThreadModeChange}
                onActivate={onActivateInThread}
                onClose={onClose}
                onFlag={onFlag}
                onMarkRead={onMarkReadInThread}
                autoMarkAsRead={autoMarkAsRead}
                autoMarkAsReadDelayMs={autoMarkAsReadDelayMs}
                onRespond={onRespond}
                isOwnSender={isOwnSender}
                onDelete={onDelete}
                onRemoveLocal={onRemoveLocal}
                onArchive={onArchive}
                inServerArchiveView={inServerArchiveView}
                onSnooze={onSnooze}
                onUnsnooze={onUnsnooze}
                onSetAside={onSetAside}
                onUnsetAside={onUnsetAside}
                onAcknowledgeSnooze={onAcknowledgeSnooze}
                onWatchReply={onWatchReply}
                onUnwatchReply={onUnwatchReply}
                weekStartsOn={weekStartsOn}
                moving={moving}
                onRequestPreviews={onRequestPreviews}
                translation={translation}
                aiSummary={aiSummary}
                verification={verification}
                onAskAi={onAskAi}
                onAskAiSelection={onAskAiSelection}
                onSearchSelection={onSearchSelection}
                onOpenAiSettings={onOpenAiSettings}
                addressActions={addressActions}
                onMailto={onMailto}
                tags={tags}
                tagsById={tagsById}
                onCreateRule={onCreateRule}
                onAiCreateRule={onAiCreateRule}
                tagBusy={tagBusy}
                onToggleTag={onToggleTag}
                onCreateAndApplyTag={onCreateAndApplyTag}
                onSelectTag={onSelectTag}
                onInspectHeaders={setHeadersTarget}
                onPrintMessage={onPrintMessages ? (message) => onPrintMessages([message]) : undefined}
                onPrintConversation={onPrintMessages}
                onExpandedMessagesChange={onExpandedThreadMessagesChange}
              />
            )}</AddonValue>
          </FailureBoundary>
        ) : waitingThreadResolution ? (
          <div className="flex min-h-0 flex-1 flex-col overflow-y-auto px-4 pt-1 pb-6">
            {activeSummary && (
              <div className="flex w-full flex-col gap-1 px-1">
                <h2 className="min-w-0 text-base leading-snug font-semibold break-words">
                  {activeSummary.subject || t('mail:noSubject')}
                </h2>
              </div>
            )}
          </div>
        ) : (
          <FailureBoundary
            area="readingPane"
            onFailure={report}
            resetKey={`${opened?.id ?? ''}:${identity}`}
            fallback={(retry) => <ErrorNotice layout="centered" message={t('mail:readingPaneFailed')} actionLabel={t('mail:retry')} onAction={retry} />}
          >
            <AddonValue slot={actionSlot}>{(actionItems) => (
              <EmailView
                hideToolbar
                externalActionItems={actionItems}
                attachmentDisplay={attachmentDisplay}
                attachmentPosition={attachmentPosition}
                verification={verification}
                hidden={hidden}
                escapeDisabled={escapeDisabled}
                backButton={backButton}
                client={client}
                onFlag={onFlag}
                onClose={onClose}
                email={activeEmail}
                fallbackSummary={fallbackSummary}
                accounts={accounts}
                folders={folders}
                providerId={owningAccount?.providerId ?? null}
                loading={opened !== null && activeBody.loading}
                error={opened ? activeBody.error : null}
                downloading={activeBody.downloading}
                onDownload={activeBody.onDownload}
                onRefetchBody={canRefetchActive ? activeBody.onRefetch : undefined}
                refetchingBody={activeBody.refetching}
                bodyReloadVersion={activeBody.reloadVersion}
                forceLight={activeSummary ? forceLightIds.has(activeSummary.id) : false}
                onToggleForceLight={activeSummary ? () => toggleForceLight(activeSummary.id) : undefined}
                onRespond={(kind, intent) => {
                  if (opened) onRespond(opened.id, kind, intent)
                }}
                isOwnSender={isOwnSender}
                onRemoveLocal={onRemoveLocal}
                translation={translation}
                aiSummary={aiSummary}
                onAskAi={onAskAi}
                onAskAiSelection={onAskAiSelection ? (sel) => onAskAiSelection(sel, activeSummary ?? undefined) : undefined}
                onSearchSelection={onSearchSelection}
                onOpenAiSettings={onOpenAiSettings}
                onDelete={onDelete}
                moving={moving}
                onArchive={activeArchivable ? onArchive : undefined}
                inServerArchiveView={inServerArchiveView}
                onSnooze={activeSnoozable ? onSnooze : undefined}
                onUnsnooze={activeSummary?.snoozedUntil ? onUnsnooze : undefined}
                onSetAside={activeSetAsideable ? onSetAside : undefined}
                onUnsetAside={activeSummary?.setAside ? onUnsetAside : undefined}
                onAcknowledgeSnooze={onAcknowledgeSnooze}
                onWatchReply={activeWatchable ? onWatchReply : undefined}
                onUnwatchReply={activeSummary?.watchReplyUntil || activeSummary?.watchReplyPending ? onUnwatchReply : undefined}
                weekStartsOn={weekStartsOn}
                addressActions={addressActions}
                onMailto={onMailto ? (url) => onMailto(url, activeEmail?.summary.accountId ?? opened?.accountId) : undefined}
                tags={tags}
                tagsById={tagsById}
                onCreateRule={onCreateRule}
                onAiCreateRule={onAiCreateRule}
                tagBusy={tagBusy}
                onToggleTag={onToggleTag}
                onCreateAndApplyTag={onCreateAndApplyTag}
                onSelectTag={onSelectTag}
                onInspectHeaders={setHeadersTarget}
                onPrint={onPrintMessages ? (message) => onPrintMessages([message]) : undefined}
                onViewConversation={threaded && threadPage && threadPage.messages.length > 1
                  ? () => onThreadModeChange('thread')
                  : undefined}
              />
            )}</AddonValue>
          </FailureBoundary>
        )}
      </div>
      {showContextInspector && inspectorTarget && onToggleContextInspector && onOpenRelatedEmail && (
        <FailureBoundary
          area="contextInspector"
          onFailure={report}
          resetKey={inspectorTarget.id}
        >
          <ContextInspector
            client={client}
            emailId={inspectorTarget.id}
            accountId={inspectorTarget.accountId}
            accountIds={contextAccountIds}
            mode={inspectorMode}
            anchorStack={contextAnchorStack}
            onBackToAnchor={onBackToContextAnchor ?? (() => {})}
            onClose={onToggleContextInspector}
            onOpenRelatedEmail={onOpenRelatedEmail}
            onComposeTo={onComposeToAddress}
            onOpenContact={onOpenContact}
          />
        </FailureBoundary>
      )}
      </div>

      {activeEmail && (
        <AddonValue slot={actionSlot}>{(actionItems) => actionItems && (
          <FailureBoundary area="actionItems" onFailure={report} resetKey={activeEmail.summary.id}>
            <ActionItemDialog
              client={client}
              emailSummary={activeEmail.summary}
              item={actionItems.editingItem}
              onClose={actionItems.closeDialog}
              onAdded={(itemId, saved) => { void actionItems.markStatus(itemId, 'added', saved) }}
            />
          </FailureBoundary>
        )}</AddonValue>
      )}
      {confirmRemoveLocal && (
        <RemoveLocalCopyDialog
          open
          onOpenChange={(next) => { if (!next) setConfirmRemoveLocal(null) }}
          onConfirm={() => {
            const target = confirmRemoveLocal
            setConfirmRemoveLocal(null)
            onRemoveLocal(target)
          }}
        />
      )}
      <MessageHeadersDialog
        open={headersTarget !== null}
        onOpenChange={(next) => { if (!next) setHeadersTarget(null) }}
        client={client}
        summary={headersTarget
          ? (activeSummary?.id === headersTarget.id
              ? activeSummary
              : threadPage?.messages.find((item) => item.id === headersTarget.id) ?? headersTarget)
          : null}
        bodyReloadVersion={headersTarget?.id === activeSummary?.id ? activeBody.reloadVersion : 0}
        downloading={headersTarget?.id === activeSummary?.id ? activeBody.downloading : false}
        onDownload={headersTarget?.id === activeSummary?.id ? activeBody.onDownload : undefined}
      />
    </div>
  )
}
