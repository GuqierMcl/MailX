import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type Ref } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Archive03Icon,
  ArrowUp01Icon,
  Attachment01Icon,
  Delete02Icon,
  MoreHorizontalIcon,
  PencilEdit02Icon,
  PrinterIcon,
  RefreshIcon,
  SourceCodeIcon,
  StarIcon,
  Unarchive03Icon,
} from '@hugeicons/core-free-icons'
import { MailForwardIcon, ReplyAllIcon, ReplyIcon } from './mail-action-icons'
import type { MoveMenu, RespondKind } from './email-menu-actions'
import { isSentLikeEmail } from './edit-as-new'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type {
  Account,
  ConversationPage,
  DetectedActionItem,
  EmailDetail,
  EmailSummary,
  Folder,
  MailTag,
  AttachmentDisplay,
  AttachmentPosition,
  ThreadExpand,
  ThreadOrder,
  WeekStartsOn,
} from '@/generated/accounts'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Skeleton } from '@/components/ui/skeleton'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { toast } from '@/components/ui/toast'
import { ErrorNotice } from '@/components/error-notice'
import { FailureBoundary } from '@/components/failure-boundary'
import { IconButton } from '@/components/icon-button'
import { ProviderAuthHelp } from '@/features/accounts/provider-auth-help'
import { openIntent, type OpenIntent } from '@/features/outbox/use-compose'
import { useDelayedFlag } from '@/hooks/use-delayed-flag'
import type { MailxClient } from '@/lib/mailx-client'
import { reportFailureTo } from '@/lib/report-failure'
import { cn } from '@/lib/utils'
import { ActionItemDialog } from './action-items/action-item-dialog'
import { ActionItemsBar, ActionItemsPromptBanner } from './action-items/action-items-bar'
import { useEmailActionItems, type EmailActionItemsState } from './action-items/use-email-action-items'
import { AttachmentList } from './attachment-list'
import { PlainBodySurface } from './body-context-menu'
import { BodyMenuActionsContext, type BodyMenuActions } from './body-context-menu-context'
import { BodyDocument, BodySkeleton } from './body-document'
import { bodyHeightCacheKey, getCachedBodyHeight } from './body-height'
import type { BodyDownloadQueue } from './body-download-queue'
import {
  MAX_EXPANDED_CARDS,
  buildVisibleItems,
  displayOrder,
  initialExpandedIds,
  initialScrollTarget,
  type SavedThreadUiState,
  type StreamItem,
  type ThreadMode,
} from './conversation-state'
import { RemoveLocalCopyDialog } from './email-view'
import type { AddressActions } from './address-popover'
import { BlockedBannerSlot } from './blocked-sender-banner'
import { isSenderBlockedSafe } from './use-sender-rules'
import { displayName, formatFullTime, formatListTime, normalizeThreadSubject, threadSubject } from './format'
import { ImageDetailsSlot } from './image-status'
import { ReaderToolbar, type ReaderToolbarThreadControls } from './reader-toolbar'
import { SnoozePickerDialog } from './snooze-picker'
import { ReaderReminderBanner } from '@/features/reminders/reader-reminder-banner'
import { TagPickerDialog } from './tag-picker'
import { SenderAvatar } from './sender-avatar'
import { useContactDirectory, withContactName } from '@/features/contacts/contact-directory'
import { SummaryCard } from './summary/summary-panel'
import type { EmailSummaryState } from './summary/use-email-summary'
import { TranslationBar } from './translation/translation-bar'
import type { EmailTranslation } from './translation/use-email-translation'
import { canArchive, isArchivedOrInArchiveFolder } from './use-archive-email'
import { canSetAsideEmail } from './use-set-aside-email'
import { canSnoozeEmail } from './use-snooze-email'
import { canWatchReplyEmail } from './use-watch-reply-email'
import { useCloseOnEscape } from './use-close-on-escape'
import { bodyFailureMessage, canRefetchEmailBody, useConversationCardBody } from './use-email-body'
import { readyVerificationCode, type VerificationCodes } from './use-verification-codes'
import { VerificationCodeBar } from './verification-code-bar'
import { useBodyEnvironment } from './use-body-environment'
import { CardQuickReplyBar, MessageCardHeader, ReaderStatusBand } from './reader-card-parts'
import { MessageHeadersDialog } from './message-headers-dialog'
import { useQueryClient } from '@tanstack/react-query'
import { useSettings } from '@/features/settings/settings-queries'
import { committedSettings } from '@/lib/settings-cache'
import { ResponseMarker } from './response-marker'

/** Reading this close to the top with newest-on-top means new mail may move the view. */
const NEW_MAIL_TOP_OFFSET = 120

export type ActiveCardBody = {
  email: EmailDetail | null
  loading: boolean
  error: string | null
  downloading: boolean
  refetching?: boolean
  reloadVersion?: number
  onDownload: () => void
  onRefetch?: () => void
  onRetryDetail: () => void
}

export type ConversationViewProps = {
  page: ConversationPage
  entryId: string
  /** Whether to anchor on `entryId` (e.g. search hit / notification) instead of the newest message when all messages are read. */
  preferEntry?: boolean
  activeMessageId: string
  activeBody: ActiveCardBody
  identity: string
  selfAddress: string | null
  providerId: string | null
  accounts?: Account[]
  folders: Folder[]
  client: MailxClient
  downloadQueue: BodyDownloadQueue
  attachmentDisplay?: AttachmentDisplay
  attachmentPosition?: AttachmentPosition
  /** Which end of the conversation shows the newest message. */
  threadOrder: ThreadOrder
  /** Which messages expand automatically on initial open. */
  threadExpand?: ThreadExpand
  /** Whether consecutive collapsed middle rows fold into a single pill in long threads. */
  collapseLongThreads?: boolean
  onThreadOrderChange?: (order: ThreadOrder) => void
  hidden?: boolean
  /** Suppresses Escape-to-close while a list multi-selection owns Escape first. */
  escapeDisabled?: boolean
  /** Suppresses the internal toolbar when a persistent parent shell renders `ReaderToolbar`. */
  hideToolbar?: boolean
  /** Publishes thread expand/order controls to a persistent parent toolbar. */
  onThreadControlsChange?: (controls: ReaderToolbarThreadControls | null) => void
  /** External action-items state owned by the persistent parent shell. */
  externalActionItems?: EmailActionItemsState | null
  /** Per-message dark-mode original-light overrides. */
  forceLightIds?: ReadonlySet<string>
  onToggleForceLight?: (emailId: string) => void
  backButton?: Ref<HTMLButtonElement>
  savedState?: SavedThreadUiState
  onSaveState?: (state: SavedThreadUiState) => void
  onModeChange: (mode: ThreadMode) => void
  onActivate: (message: EmailSummary) => void
  onClose: () => void
  onFlag: (email: EmailSummary, flag: 'read' | 'starred', wanted: boolean) => void
  onMarkRead: (email: EmailSummary) => void
  autoMarkAsRead?: boolean | null
  autoMarkAsReadDelayMs?: number
  onRespond: (emailId: string, kind: RespondKind, intent?: OpenIntent) => void
  /** Whether the sender is one of the account's own addresses (sent-like "Edit as New"). */
  isOwnSender?: (email: EmailSummary) => boolean
  onDelete?: (email: EmailSummary) => void
  onRemoveLocal?: (email: EmailSummary) => void
  onArchive?: (email: EmailSummary, archive: boolean) => void
  inServerArchiveView?: boolean
  onSnooze?: (email: EmailSummary, until: Date) => void
  onUnsnooze?: (email: EmailSummary) => void
  onSetAside?: (email: EmailSummary) => void
  onUnsetAside?: (email: EmailSummary) => void
  onAcknowledgeSnooze?: (email: EmailSummary) => void
  onWatchReply?: (email: EmailSummary, until: Date) => void
  onUnwatchReply?: (email: EmailSummary) => void
  weekStartsOn?: WeekStartsOn
  /** Moves the active message to another folder; see `useMoveEmail`. */
  moving?: MoveMenu
  onRequestPreviews: (ids: string[]) => void
  translation?: EmailTranslation
  aiSummary?: EmailSummaryState
  verification?: VerificationCodes
  onAskAi?: () => void
  onAskAiSelection?: (selection: string, message: EmailSummary) => void
  onSearchSelection?: (query: string) => void
  onOpenAiSettings?: () => void
  addressActions?: AddressActions
  onMailto?: (mailtoUrl: string, accountId: string) => void
  tags?: MailTag[]
  tagsById?: ReadonlyMap<string, MailTag>
  tagBusy?: boolean
  onToggleTag?: (email: EmailSummary, tagId: string, attach: boolean) => Promise<void>
  onCreateAndApplyTag?: (email: EmailSummary, name: string, color: string) => Promise<void>
  onSelectTag?: (tagId: string) => void
  onCreateRule?: (email: EmailSummary) => void
  onAiCreateRule?: (email: EmailSummary) => void
  onInspectHeaders?: (email: EmailSummary) => void
  onPrintMessage?: (email: EmailSummary) => void
  onPrintConversation?: (messages: EmailSummary[]) => void
  onExpandedMessagesChange?: (messages: EmailSummary[] | null) => void
}

export function ConversationView({
  page,
  entryId,
  preferEntry = true,
  activeMessageId,
  activeBody,
  identity,
  selfAddress,
  providerId,
  accounts,
  folders,
  client,
  downloadQueue,
  attachmentDisplay,
  attachmentPosition = 'bottom',
  threadOrder,
  threadExpand = 'all',
  collapseLongThreads = true,
  onThreadOrderChange,
  hidden = false,
  escapeDisabled = false,
  hideToolbar = false,
  onThreadControlsChange,
  externalActionItems,
  forceLightIds,
  onToggleForceLight,
  backButton,
  savedState,
  onSaveState,
  onModeChange,
  onActivate,
  onClose,
  onFlag,
  onMarkRead,
  autoMarkAsRead = true,
  autoMarkAsReadDelayMs = 0,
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
  onInspectHeaders,
  onPrintMessage,
  onPrintConversation,
  onExpandedMessagesChange,
}: ConversationViewProps) {
  useTranslation()
  useCloseOnEscape(!hidden && !hideToolbar && !escapeDisabled, onClose)
  const report = reportFailureTo(client)
  // Read the quick-reply preference once per conversation: every expanded card
  // needs it, and each card subscribing on its own would duplicate the query.
  const queryClient = useQueryClient()
  const settings = useSettings(client)
  const authoritativeSettings = committedSettings(queryClient) ?? settings.data?.settings
  const showQuickReplyBar = settings.data?.settings.mail.quickReplyBar ?? true
  const foldMode = authoritativeSettings?.appearance.foldQuotedReplies ?? 'always'
  const foldQuotedReplies = foldMode !== 'never'
  const { dark: bodyDark } = useBodyEnvironment(client)
  const { messages } = page
  const displayed = useMemo(() => displayOrder(messages, threadOrder), [messages, threadOrder])
  const activeEmail = activeBody.email
  const localActionItems = useEmailActionItems(client, externalActionItems !== undefined ? null : activeEmail, aiSummary?.phase === 'working')
  const actionItems = externalActionItems !== undefined ? externalActionItems : localActionItems
  const [confirmRemoveLocal, setConfirmRemoveLocal] = useState<EmailSummary | null>(null)
  const [customSnoozeTarget, setCustomSnoozeTarget] = useState<EmailSummary | null>(null)
  const [tagDialogTarget, setTagDialogTarget] = useState<EmailSummary | null>(null)
  const [localHeadersTarget, setLocalHeadersTarget] = useState<EmailSummary | null>(null)
  const [localLightIds, setLocalLightIds] = useState<ReadonlySet<string>>(() => new Set())
  const effectiveForceLightIds = forceLightIds ?? localLightIds
  const [expandedOrder, setExpandedOrder] = useState<string[]>(() => {
    if (savedState?.expandedIds.length) {
      const valid = savedState.expandedIds.filter((id) => messages.some((m) => m.id === id))
      if (valid.length > 0) return valid
    }
    return initialExpandedIds(messages, entryId, threadExpand, preferEntry)
  })
  const [showAllMiddle, setShowAllMiddle] = useState<boolean>(() => savedState?.showAllMiddle ?? false)
  const messageIdKey = messages.map((m) => m.id).join('|')
  const [threadTrack, setThreadTrack] = useState(() => ({
    seenKey: messageIdKey,
    knownIds: messages.map((m) => m.id),
    recentlyRemovedExpanded: savedState?.recentlyRemovedExpanded ?? [],
  }))
  const scrollRef = useRef<HTMLDivElement | null>(null)
  const contentRef = useRef<HTMLDivElement | null>(null)
  const cardRefs = useRef(new Map<string, HTMLElement>())
  const requestedPreviewsRef = useRef(new Set<string>())
  const initialScrolledRef = useRef(false)
  /** Card the opening scroll is keeping in view while bodies load; cleared once the user scrolls. */
  const pinnedTargetRef = useRef<string | null>(null)
  /** First shown card and its content offset, for keeping the reading position when mail arrives at the top. */
  const displayTrackRef = useRef<{ ids: Set<string>; anchor: { id: string; offset: number } | null }>({
    ids: new Set(),
    anchor: null,
  })
  const lastScrollTopRef = useRef(savedState?.scrollTop ?? 0)
  const prevOrderRef = useRef(threadOrder)

  const expandedIds = useMemo(() => new Set(expandedOrder), [expandedOrder])

  // Reconcile expanded cards when messages are removed or restored via undo,
  // while leaving newly arrived IDLE replies collapsed so they never steal focus.
  if (threadTrack.seenKey !== messageIdKey) {
    const currentIds = messages.map((m) => m.id)
    const currentSet = new Set(currentIds)
    const knownSet = new Set(threadTrack.knownIds)
    const removedNow = expandedOrder.filter((id) => !currentSet.has(id))
    let nextRemoved = removedNow.length > 0
      ? [...new Set([...threadTrack.recentlyRemovedExpanded, ...removedNow])].slice(-10)
      : threadTrack.recentlyRemovedExpanded
    const restored = currentIds.filter((id) => !knownSet.has(id) && nextRemoved.includes(id))
    if (restored.length > 0) {
      nextRemoved = nextRemoved.filter((id) => !restored.includes(id))
    }
    setThreadTrack({
      seenKey: messageIdKey,
      knownIds: currentIds,
      recentlyRemovedExpanded: nextRemoved,
    })
    let next = expandedOrder.filter((id) => currentSet.has(id))
    for (const id of restored) {
      if (!next.includes(id)) next.push(id)
    }
    if (activeMessageId && currentSet.has(activeMessageId) && !next.includes(activeMessageId)) {
      next.push(activeMessageId)
    }
    if (next.length > MAX_EXPANDED_CARDS) {
      next = next.slice(-MAX_EXPANDED_CARDS)
    }
    if (next.join('|') !== expandedOrder.join('|')) {
      setExpandedOrder(next)
    }
  }

  // Persist ephemeral UI state for multi-select exit recovery (including final scrollTop on unmount).
  const latestUiStateRef = useRef<SavedThreadUiState>({
    expandedIds: expandedOrder,
    showAllMiddle,
    scrollTop: savedState?.scrollTop ?? 0,
    recentlyRemovedExpanded: threadTrack.recentlyRemovedExpanded,
  })
  const onSaveStateRef = useRef(onSaveState)
  useEffect(() => {
    onSaveStateRef.current = onSaveState
  })
  useEffect(() => {
    const snapshot: SavedThreadUiState = {
      expandedIds: expandedOrder,
      showAllMiddle,
      scrollTop: lastScrollTopRef.current,
      recentlyRemovedExpanded: threadTrack.recentlyRemovedExpanded,
    }
    latestUiStateRef.current = snapshot
    onSaveStateRef.current?.(snapshot)
  }, [expandedOrder, showAllMiddle, threadTrack.recentlyRemovedExpanded])
  useEffect(() => () => {
    onSaveStateRef.current?.({
      ...latestUiStateRef.current,
      scrollTop: lastScrollTopRef.current,
    })
  }, [])

  // Bring one card to the top of the reader. Scroll strictly inside `scrollRef.current`
  // (NEVER `scrollIntoView`, which scrolls ancestor `overflow:hidden` panel containers
  // and clips the header). Cards that already fit stay put because the browser clamps
  // `scrollTop` to the scrollable range.
  const scrollCardToTop = useCallback((messageId: string) => {
    const container = scrollRef.current
    const card = cardRefs.current.get(messageId)
    if (!container || !card) return
    const top = card.getBoundingClientRect().top - container.getBoundingClientRect().top + container.scrollTop - 8
    if (top <= 0 || Math.abs(top - container.scrollTop) < 1) return
    container.scrollTop = top
    lastScrollTopRef.current = container.scrollTop
    latestUiStateRef.current.scrollTop = container.scrollTop
  }, [])

  // Open the conversation where the user will read it synchronously before
  // paint (`useLayoutEffect`) so frame 1 never flashes the top of the thread.
  useLayoutEffect(() => {
    if (initialScrolledRef.current) return
    initialScrolledRef.current = true
    const container = scrollRef.current
    if (!container) return
    if (savedState && savedState.scrollTop > 0) {
      container.scrollTop = savedState.scrollTop
      return
    }
    // Newest-on-top already starts with the newest message in view.
    if (threadOrder === 'newestFirst') return
    const target = initialScrollTarget(messages, expandedIds, entryId, preferEntry)
    if (!target) return
    pinnedTargetRef.current = target
    scrollCardToTop(target)
  }, [entryId, expandedIds, messages, preferEntry, savedState, scrollCardToTop, threadOrder])

  // Keep the opening target in view while card bodies finish loading, giving way as
  // soon as the user takes over scrolling or clicking.
  useEffect(() => {
    const container = scrollRef.current
    if (!container || typeof ResizeObserver !== 'function') return
    const content = contentRef.current
    if (!content) return
    const release = () => { pinnedTargetRef.current = null }
    const observer = new ResizeObserver(() => {
      const target = pinnedTargetRef.current
      if (target) scrollCardToTop(target)
    })
    observer.observe(content)
    const options = { passive: true } as const
    container.addEventListener('wheel', release, options)
    container.addEventListener('touchstart', release, options)
    container.addEventListener('pointerdown', release, options)
    container.addEventListener('keydown', release)
    return () => {
      observer.disconnect()
      container.removeEventListener('wheel', release)
      container.removeEventListener('touchstart', release)
      container.removeEventListener('pointerdown', release)
      container.removeEventListener('keydown', release)
    }
  }, [scrollCardToTop])

  // Keep the reading position sensible when the user flips conversation order:
  // newest-on-top jumps to the top; oldest-first brings the active (or newest) card into view.
  useLayoutEffect(() => {
    if (prevOrderRef.current === threadOrder) return
    prevOrderRef.current = threadOrder
    pinnedTargetRef.current = null
    const container = scrollRef.current
    if (!container) return
    if (threadOrder === 'newestFirst') {
      container.scrollTop = 0
      lastScrollTopRef.current = 0
      latestUiStateRef.current.scrollTop = 0
      return
    }
    const target = expandedIds.has(activeMessageId)
      ? activeMessageId
      : messages[messages.length - 1]?.id
    if (target) scrollCardToTop(target)
  }, [activeMessageId, expandedIds, messages, scrollCardToTop, threadOrder])

  // With newest-on-top, a reply that arrives while the user reads further down is
  // inserted above the viewport, so keep the text they were reading in place. Near
  // the top, let it through: new mail should be what they see next.
  useLayoutEffect(() => {
    const container = scrollRef.current
    const content = contentRef.current
    if (!container || !content) return
    const firstId = displayed[0]?.id ?? null
    const previous = displayTrackRef.current
    const prepended = Boolean(
      firstId
      && previous.anchor
      && previous.ids.size > 0
      && !previous.ids.has(firstId)
      && displayed.some((message) => message.id === previous.anchor?.id),
    )
    if (threadOrder === 'newestFirst' && prepended && previous.anchor) {
      const anchorEl = content.querySelector<HTMLElement>(`[data-message-id="${previous.anchor.id}"]`)
      if (anchorEl && container.scrollTop > NEW_MAIL_TOP_OFFSET) {
        const offset = anchorEl.getBoundingClientRect().top - container.getBoundingClientRect().top + container.scrollTop
        const delta = offset - previous.anchor.offset
        if (delta > 0) {
          container.scrollTop += delta
          lastScrollTopRef.current = container.scrollTop
          latestUiStateRef.current.scrollTop = container.scrollTop
        }
      }
    }
    const firstEl = firstId ? content.querySelector<HTMLElement>(`[data-message-id="${firstId}"]`) : null
    displayTrackRef.current = {
      ids: new Set(displayed.map((message) => message.id)),
      anchor: firstEl && firstId
        ? {
            id: firstId,
            offset: firstEl.getBoundingClientRect().top - container.getBoundingClientRect().top + container.scrollTop,
          }
        : null,
    }
  }, [displayed, threadOrder])

  const items = useMemo(
    () => buildVisibleItems(displayed, expandedIds, showAllMiddle || !collapseLongThreads),
    [displayed, expandedIds, showAllMiddle, collapseLongThreads],
  )

  // Request previews for visible collapsed messages whose preview is not yet cached.
  useEffect(() => {
    const missing = items
      .filter((item): item is Extract<StreamItem, { kind: 'message' }> =>
        item.kind === 'message'
        && !expandedIds.has(item.message.id)
        && item.message.bodyState !== 'ready'
        && item.message.previewState === 'missing'
        && !requestedPreviewsRef.current.has(item.message.id),
      )
      .map((item) => item.message.id)
    if (missing.length === 0) return
    for (const id of missing) requestedPreviewsRef.current.add(id)
    onRequestPreviews(missing)
  }, [items, expandedIds, onRequestPreviews])

  const expandCard = useCallback((message: EmailSummary) => {
    onActivate(message)
    setExpandedOrder((current) => {
      if (current.includes(message.id)) return current
      const next = [...current, message.id]
      if (next.length > MAX_EXPANDED_CARDS) {
        const dropIndex = next.findIndex((id) => id !== message.id && id !== activeMessageId)
        if (dropIndex >= 0) next.splice(dropIndex, 1)
        else next.shift()
      }
      return next
    })
  }, [activeMessageId, onActivate])

  const collapseCard = useCallback((message: EmailSummary) => {
    const remaining = expandedOrder.filter((id) => id !== message.id)
    setExpandedOrder(remaining)
    // If the user collapsed the active card, shift focus to another open card so
    // toolbar actions, shortcuts, translation, and AI summary stay attached to a visible card.
    if (message.id === activeMessageId && remaining.length > 0) {
      const nextActiveId = remaining[remaining.length - 1]
      const nextMessage = messages.find((m) => m.id === nextActiveId)
      if (nextMessage) onActivate(nextMessage)
    }
  }, [activeMessageId, expandedOrder, messages, onActivate])

  const allExpanded = messages.length > 0 && expandedOrder.length >= Math.min(messages.length, MAX_EXPANDED_CARDS)
  const toggleExpandAll = useCallback(() => {
    if (allExpanded) {
      const keepId = messages.some((m) => m.id === activeMessageId)
        ? activeMessageId
        : messages[messages.length - 1]?.id
      setExpandedOrder(keepId ? [keepId] : [])
    } else {
      setShowAllMiddle(true)
      const tail = messages.slice(-MAX_EXPANDED_CARDS).map((m) => m.id)
      const keepActive = messages.some((m) => m.id === activeMessageId) && !tail.includes(activeMessageId)
      const target = keepActive
        ? [activeMessageId, ...messages.slice(-(MAX_EXPANDED_CARDS - 1)).map((m) => m.id)]
        : tail
      setExpandedOrder(target)
      if (messages.length > MAX_EXPANDED_CARDS) {
        toast.info(t('mail:threadExpandCapNotice', { count: MAX_EXPANDED_CARDS }))
      }
    }
  }, [activeMessageId, allExpanded, messages])

  const threadControls = useMemo<ReaderToolbarThreadControls>(() => ({
    canExpandAll: messages.length >= 3,
    allExpanded,
    onToggleExpandAll: toggleExpandAll,
    threadOrder,
    onThreadOrderChange,
  }), [allExpanded, messages.length, onThreadOrderChange, threadOrder, toggleExpandAll])

  const expandedMessages = useMemo(
    () => displayed.filter((message) => expandedIds.has(message.id)),
    [displayed, expandedIds],
  )

  useLayoutEffect(() => {
    if (!onExpandedMessagesChange) return
    onExpandedMessagesChange(expandedMessages)
    return () => { onExpandedMessagesChange(null) }
  }, [onExpandedMessagesChange, expandedMessages])

  useLayoutEffect(() => {
    if (!onThreadControlsChange) return
    onThreadControlsChange(threadControls)
    return () => { onThreadControlsChange(null) }
  }, [onThreadControlsChange, threadControls])

  // Manual scroll anchor compensation for WebKit/WKWebView/WebView2: only shift
  // scrollTop when the card sat completely above the viewport BEFORE its height
  // changed, so expanding a quote or loading an image inside the card in view
  // never pushes the newly revealed content off-screen.
  const handleCardHeightDelta = useCallback((messageId: string, delta: number) => {
    if (delta === 0) return
    const container = scrollRef.current
    const card = cardRefs.current.get(messageId)
    if (!container || !card) return
    const containerRect = container.getBoundingClientRect()
    const cardRect = card.getBoundingClientRect()
    if (cardRect.bottom - delta <= containerRect.top + 1) {
      container.scrollTop += delta
      lastScrollTopRef.current = container.scrollTop
    }
  }, [])

  // Handle L1 inline action click from any expanded card: activate it and open the unified dialog.
  const handleActionClickFromCard = useCallback((message: EmailSummary, item: DetectedActionItem) => {
    if (message.id !== activeMessageId) onActivate(message)
    actionItems?.openItem(item)
  }, [actionItems, activeMessageId, onActivate])

  const activeSummary = (activeEmail?.summary.id === activeMessageId ? activeEmail.summary : null)
    ?? messages.find((m) => m.id === activeMessageId)
    ?? messages[messages.length - 1]
    ?? null
  // Show a reader reminder banner if the active message (or any message in the thread)
  // has a due or upcoming reminder, instead of silently auto-clearing on open.
  const reminderSummary = (
    activeSummary && (
      activeSummary.snoozePending
      || activeSummary.watchReplyPending
      || activeSummary.watchReplyUntil
      || activeSummary.snoozedUntil
    )
  )
    ? activeSummary
    : messages.find((m) => m.snoozePending || m.watchReplyPending)
      ?? messages.find((m) => m.watchReplyUntil || m.snoozedUntil)
      ?? null
  const activeLocalOnly = activeSummary?.localOnly === true
  const activeArchivable = Boolean(activeSummary && !activeLocalOnly && onArchive && canArchive(activeSummary, folders, inServerArchiveView))
  const activeSnoozable = Boolean(activeSummary && !activeLocalOnly && onSnooze && canSnoozeEmail(activeSummary, folders))
  const activeSetAsideable = Boolean(activeSummary && !activeLocalOnly && onSetAside && canSetAsideEmail(activeSummary, folders))
  const latestSubjectMessage = [...messages].reverse().find((m) => threadSubject(m.subject) !== '')
  const entryMessage = messages.find((m) => m.id === entryId)
  const anchorMessage = (preferEntry ? entryMessage : latestSubjectMessage)
    ?? latestSubjectMessage
    ?? entryMessage
    ?? messages[messages.length - 1]
    ?? messages[0]
  const subjectText = threadSubject(anchorMessage?.subject ?? '') || t('mail:noSubject')
  const normalizedHeaderSubject = normalizeThreadSubject(anchorMessage?.subject ?? '')
  const lastExpandedMessageId = useMemo(() => {
    for (let i = items.length - 1; i >= 0; i -= 1) {
      const candidate = items[i]
      if (candidate.kind === 'message' && expandedIds.has(candidate.message.id)) {
        return candidate.message.id
      }
    }
    return null
  }, [items, expandedIds])

  const lightPreview = bodyDark && activeSummary && activeEmail?.body?.hasHtml
    ? {
        active: effectiveForceLightIds.has(activeSummary.id),
        onToggle: () => {
          if (onToggleForceLight) {
            onToggleForceLight(activeSummary.id)
          } else {
            setLocalLightIds((curr) => {
              const next = new Set(curr)
              if (next.has(activeSummary.id)) next.delete(activeSummary.id)
              else next.add(activeSummary.id)
              return next
            })
          }
        },
      }
    : undefined

  return (
    <div className="flex h-full min-h-0 flex-col bg-background">
      {/* Unified responsive top toolbar — acts on the active card, pinning Single/Thread tabs and Close right. */}
      {!hideToolbar && (
        <ReaderToolbar
          summary={activeSummary}
          backButton={backButton}
          onClose={onClose}
          onFlag={onFlag}
          onRespond={(kind, intent) => {
            if (activeSummary) onRespond(activeSummary.id, kind, intent)
          }}
          editAsNewProminent={activeSummary ? isSentLikeEmail(activeSummary, folders, isOwnSender) : false}
          onDelete={onDelete}
          onRemoveLocal={activeSummary && onRemoveLocal ? () => setConfirmRemoveLocal(activeSummary) : undefined}
          onArchive={activeArchivable ? onArchive : undefined}
          isArchived={activeSummary ? isArchivedOrInArchiveFolder(activeSummary, folders, inServerArchiveView) : false}
          onSnooze={activeSnoozable ? onSnooze : undefined}
          onUnsnooze={activeSummary?.snoozedUntil ? onUnsnooze : undefined}
          onSetAside={activeSetAsideable ? onSetAside : undefined}
          onUnsetAside={activeSummary?.setAside ? onUnsetAside : undefined}
          onWatchReply={activeSummary && onWatchReply && canWatchReplyEmail(activeSummary, folders, isOwnSender) ? onWatchReply : undefined}
          onUnwatchReply={activeSummary?.watchReplyUntil || activeSummary?.watchReplyPending ? onUnwatchReply : undefined}
          weekStartsOn={weekStartsOn}
          moving={moving}
          tags={tags}
          tagBusy={tagBusy}
          onToggleTag={onToggleTag}
          onCreateAndApplyTag={onCreateAndApplyTag}
          onCreateRule={onCreateRule}
          onAiCreateRule={onAiCreateRule}
          translation={translation}
          aiSummary={aiSummary}
          actionItems={actionItems ?? undefined}
          threadControls={threadControls}
          lightPreview={lightPreview}
          onRefetchBody={
            activeBody.onRefetch && activeSummary && !activeSummary.localOnly &&
            (!accounts || canRefetchEmailBody(activeSummary, accounts, folders))
              ? activeBody.onRefetch
              : undefined
          }
          refetchingBody={activeBody.refetching}
          onViewHeaders={activeSummary ? () => {
            if (onInspectHeaders) onInspectHeaders(activeSummary)
            else setLocalHeadersTarget(activeSummary)
          } : undefined}
          onPrint={
            onPrintConversation && expandedMessages.length > 0
              ? () => onPrintConversation(expandedMessages)
              : onPrintMessage && activeSummary
                ? () => onPrintMessage(activeSummary)
                : undefined
          }
          printConversation={expandedMessages.length > 1}
          pinnedRight={(
            <Tabs className="ml-0.5 shrink-0" value="thread" onValueChange={(value) => onModeChange(value as ThreadMode)}>
              <TabsList aria-label={t('mail:threadViewLabel')}>
                <TabsTrigger value="single">{t('mail:threadViewSingle')}</TabsTrigger>
                <TabsTrigger value="thread">{t('mail:threadViewConversation')}</TabsTrigger>
              </TabsList>
            </Tabs>
          )}
          report={report}
        />
      )}

      {/* Single unified scroll container for the thread subject and all message cards. */}
      <div
        ref={scrollRef}
        onScroll={(event) => {
          lastScrollTopRef.current = event.currentTarget.scrollTop
          latestUiStateRef.current.scrollTop = event.currentTarget.scrollTop
        }}
        className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-4 pt-1 pb-6 [overflow-anchor:none]"
      >
        {reminderSummary && (
          <FailureBoundary area="readingPane" onFailure={reportFailureTo(client)} resetKey={reminderSummary.id}>
            <ReaderReminderBanner
              summary={reminderSummary}
              weekStartsOn={weekStartsOn}
              onSnooze={onSnooze}
              onUnsnooze={onUnsnooze}
              onAcknowledgeSnooze={onAcknowledgeSnooze}
              onWatchReply={onWatchReply}
              onUnwatchReply={onUnwatchReply}
              onFollowUp={(msg) => onRespond(msg.id, 'reply')}
            />
          </FailureBoundary>
        )}

        {/* Thread subject block — rendered once, wraps naturally without clipping. */}
        <div className="flex w-full flex-col gap-1 px-1">
          <div className="flex items-baseline gap-2.5">
            <h2 className="min-w-0 flex-1 text-base leading-snug font-semibold break-words select-text">{subjectText}</h2>
            <span className="shrink-0 text-xs text-muted-foreground">{t('mail:threadCount', { count: messages.length })}</span>
          </div>
          {page.possiblyIncomplete && (
            <p className="text-xs text-muted-foreground">{t('mail:threadIncomplete')}</p>
          )}
        </div>

        <div ref={contentRef} role="group" aria-label={t('mail:threadMessages')} className="flex w-full flex-col gap-3">
            {items.map((item) => {
              if (item.kind === 'hidden') {
                return (
                  <HiddenMiddleRow
                    key={`hidden:${item.startIndex}`}
                    count={item.messages.length}
                    onReveal={() => setShowAllMiddle(true)}
                  />
                )
              }
              const { message } = item
              const expanded = expandedIds.has(message.id)
              const mine = Boolean(
                isOwnSender?.(message)
                || (selfAddress !== null && message.from.address.toLowerCase() === selfAddress.toLowerCase()),
              )
              const distinctSubject = message.subject.trim() !== '' && normalizeThreadSubject(message.subject) !== normalizedHeaderSubject
                ? message.subject.trim()
                : null
              if (!expanded) {
                return (
                  <CollapsedRow
                    key={message.id}
                    message={message}
                    mine={mine}
                    distinctSubject={distinctSubject}
                    onExpand={expandCard}
                  />
                )
              }
              const isActive = message.id === activeMessageId
              const isLastExpanded = message.id === lastExpandedMessageId
              return (
                <FailureBoundary
                  key={message.id}
                  area="readingPane"
                  onFailure={report}
                  resetKey={message.id}
                  fallback={(retry) => (
                    <div className="rounded-xl bg-muted/35 p-4">
                      <ErrorNotice
                        message={t('mail:readingPaneFailed')}
                        actionLabel={t('mail:retry')}
                        onAction={retry}
                      />
                    </div>
                  )}
                >
                  <ExpandedCard
                    attachmentDisplay={attachmentDisplay}
                    attachmentPosition={attachmentPosition}
                    message={message}
                    mine={mine}
                    distinctSubject={distinctSubject}
                    isActive={isActive}
                    isLastExpanded={isLastExpanded}
                    showQuickReplyBar={showQuickReplyBar}
                    foldQuotedReplies={foldQuotedReplies}
                    activeBody={isActive ? activeBody : null}
                    identity={identity}
                    providerId={providerId}
                    accounts={accounts}
                    folders={folders}
                    client={client}
                    downloadQueue={downloadQueue}
                    scrollContainerRef={scrollRef}
                    hidden={hidden}
                    forceLight={effectiveForceLightIds.has(message.id)}
                    bodyDark={bodyDark}
                    onToggleForceLight={() => {
                      if (onToggleForceLight) {
                        onToggleForceLight(message.id)
                      } else {
                        setLocalLightIds((curr) => {
                          const next = new Set(curr)
                          if (next.has(message.id)) next.delete(message.id)
                          else next.add(message.id)
                          return next
                        })
                      }
                    }}
                    translation={isActive ? translation : undefined}
                    aiSummary={isActive ? aiSummary : undefined}
                    actionItems={isActive ? (actionItems ?? undefined) : undefined}
                    verification={verification}
                    onAskAi={onAskAi}
                    onAskAiSelection={onAskAiSelection ? (sel) => onAskAiSelection(sel, message) : undefined}
                    onSearchSelection={onSearchSelection}
                    onOpenAiSettings={onOpenAiSettings}
                    addressActions={addressActions}
                    onMailto={onMailto}
                    tags={tags}
                    tagsById={tagsById}
                    tagBusy={tagBusy}
                    onToggleTag={onToggleTag}
                    onOpenTagPicker={tags && onToggleTag && onCreateAndApplyTag ? () => setTagDialogTarget(message) : undefined}
                    onSelectTag={onSelectTag}
                    onCreateRule={onCreateRule}
                    onAiCreateRule={onAiCreateRule}
                    onViewHeaders={() => {
                      if (onInspectHeaders) onInspectHeaders(message)
                      else setLocalHeadersTarget(message)
                    }}
                    onPrint={onPrintMessage ? () => onPrintMessage(message) : undefined}
                    onActivate={() => onActivate(message)}
                    onCollapse={() => collapseCard(message)}
                    onFlag={onFlag}
                    onMarkRead={onMarkRead}
                    autoMarkAsRead={autoMarkAsRead}
                    autoMarkAsReadDelayMs={autoMarkAsReadDelayMs}
                    onRespond={(kind, intent) => onRespond(message.id, kind, intent)}
                    isOwnSender={isOwnSender}
                    onDelete={onDelete}
                    onRequestRemoveLocal={onRemoveLocal ? () => setConfirmRemoveLocal(message) : undefined}
                    onArchive={onArchive}
                    inServerArchiveView={inServerArchiveView}
                    onSnooze={onSnooze}
                    onUnsnooze={onUnsnooze}
                    onSetAside={onSetAside}
                    onUnsetAside={onUnsetAside}
                    onOpenCustomSnooze={onSnooze ? () => setCustomSnoozeTarget(message) : undefined}
                    moving={moving}
                    onActionItemClick={(detected) => handleActionClickFromCard(message, detected)}
                    onHeightDelta={(delta) => handleCardHeightDelta(message.id, delta)}
                    registerElement={(el) => {
                      if (el) cardRefs.current.set(message.id, el)
                      else cardRefs.current.delete(message.id)
                    }}
                  />
                </FailureBoundary>
              )
            })}
        </div>
      </div>

      {/* Single unified action-item dialog & local-copy removal dialog for the whole conversation. */}
      {!onInspectHeaders && (
        <MessageHeadersDialog
          open={localHeadersTarget !== null}
          onOpenChange={(next) => { if (!next) setLocalHeadersTarget(null) }}
          client={client}
          summary={localHeadersTarget ? (page.messages.find((item) => item.id === localHeadersTarget.id) ?? localHeadersTarget) : null}
          bodyReloadVersion={localHeadersTarget?.id === activeMessageId ? activeBody.reloadVersion : 0}
          downloading={localHeadersTarget?.id === activeMessageId ? activeBody.downloading : false}
          onDownload={localHeadersTarget?.id === activeMessageId ? activeBody.onDownload : undefined}
        />
      )}
      {externalActionItems === undefined && activeEmail && actionItems && (
        <FailureBoundary area="actionItems" onFailure={report} resetKey={activeEmail.summary.id}>
          <ActionItemDialog
            client={client}
            emailSummary={activeEmail.summary}
            item={actionItems.editingItem}
            onClose={actionItems.closeDialog}
            onAdded={(itemId, saved) => { void actionItems.markStatus(itemId, 'added', saved) }}
          />
        </FailureBoundary>
      )}
      {confirmRemoveLocal && onRemoveLocal && (
        <RemoveLocalCopyDialog
          open
          onOpenChange={(open) => { if (!open) setConfirmRemoveLocal(null) }}
          onConfirm={() => {
            const target = confirmRemoveLocal
            setConfirmRemoveLocal(null)
            onRemoveLocal(target)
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
          onOpenChange={(open) => { if (!open) setCustomSnoozeTarget(null) }}
          onPick={(date) => onSnooze(customSnoozeTarget, date)}
          onUnsnooze={customSnoozeTarget.snoozedUntil && onUnsnooze ? () => onUnsnooze(customSnoozeTarget) : undefined}
          onSetAside={!customSnoozeTarget.setAside && onSetAside ? () => onSetAside(customSnoozeTarget) : undefined}
          onUnsetAside={customSnoozeTarget.setAside && onUnsetAside ? () => onUnsetAside(customSnoozeTarget) : undefined}
        />
      )}
      {tagDialogTarget && tags && onToggleTag && onCreateAndApplyTag && (
        <TagPickerDialog
          open
          onOpenChange={(open) => { if (!open) setTagDialogTarget(null) }}
          tags={tags}
          targets={[tagDialogTarget]}
          busy={tagBusy}
          onToggleTag={(tagId, attach) => onToggleTag(tagDialogTarget, tagId, attach)}
          onCreateAndApply={(name, color) => onCreateAndApplyTag(tagDialogTarget, name, color)}
        />
      )}
    </div>
  )
}

function HiddenMiddleRow({ count, onReveal }: { count: number; onReveal: () => void }) {
  return (
    <div className="flex justify-center py-0.5">
      <button
        type="button"
        onClick={onReveal}
        className="rounded-full bg-card/90 px-3.5 py-1 text-xs text-muted-foreground shadow-[0_1px_2px_rgb(0_0_0/0.03)] ring-1 ring-border/50 transition-colors hover:bg-card hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50 focus-visible:outline-none dark:bg-card/75 dark:shadow-none dark:ring-white/[0.08] dark:hover:bg-card"
      >
        {t('mail:threadHidden', { count })}
      </button>
    </div>
  )
}

function CollapsedRow({
  message,
  mine,
  distinctSubject,
  onExpand,
}: {
  message: EmailSummary
  mine: boolean
  distinctSubject?: string | null
  onExpand: (message: EmailSummary) => void
}) {
  useTranslation()
  const contactDirectory = useContactDirectory()
  const resolvedSender = mine ? message.from : withContactName(contactDirectory, message.from)
  const name = mine ? t('mail:threadMe') : displayName(resolvedSender)
  const time = formatListTime(message.receivedAt)
  const known = message.bodyState === 'ready' || message.previewState === 'ready'
  const preview = (known ? message.preview : '') || message.subject || t('mail:noSubject')
  return (
    <button
      type="button"
      data-message-id={message.id}
      className="flex w-full items-center gap-3 rounded-xl bg-card/90 px-4 py-2.5 text-left text-sm shadow-[0_1px_2px_rgb(0_0_0/0.03)] ring-1 ring-border/50 transition-colors hover:bg-card hover:ring-border/80 focus-visible:ring-[3px] focus-visible:ring-ring/50 focus-visible:outline-none dark:bg-card/75 dark:shadow-none dark:ring-white/[0.07] dark:hover:bg-card dark:hover:ring-white/[0.14]"
      aria-label={t(message.isRead ? 'mail:threadRowLabel' : 'mail:threadRowLabelUnread', { name, time, preview })}
      onClick={() => onExpand(message)}
    >
      <SenderAvatar sender={resolvedSender} accountId={message.accountId} size="default" />
      <span className={cn('w-28 shrink-0 truncate', !message.isRead && 'font-medium')}>{name}</span>
      <span className="flex min-w-0 flex-1 items-center gap-1.5 text-xs text-muted-foreground">
        {distinctSubject && (
          <span
            data-slot="collapsed-distinct-subject"
            title={distinctSubject}
            className="max-w-[45%] shrink-0 truncate rounded bg-foreground/[0.06] px-1.5 py-0.5 text-[11px] font-medium text-foreground/80 dark:bg-white/[0.08]"
          >
            {distinctSubject}
          </span>
        )}
        <span className="min-w-0 flex-1 truncate">{preview}</span>
      </span>
      {!mine && !message.localOnly && (message.isReplied || message.isForwarded) && (
        <ResponseMarker isReplied={message.isReplied} isForwarded={message.isForwarded} />
      )}
      {message.hasAttachment && <HugeiconsIcon icon={Attachment01Icon} aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />}
      <time
        dateTime={message.receivedAt}
        title={formatFullTime(message.receivedAt)}
        className="shrink-0 text-xs text-muted-foreground"
      >
        {time}
      </time>
      <span aria-hidden className={cn('size-2 shrink-0 rounded-full', !message.isRead && 'bg-blue-500 dark:bg-blue-400')} />
    </button>
  )
}

function ExpandedCard({
  attachmentDisplay,
  attachmentPosition = 'bottom',
  message,
  mine,
  distinctSubject,
  isActive,
  isLastExpanded,
  showQuickReplyBar,
  foldQuotedReplies,
  activeBody,
  identity,
  providerId,
  accounts,
  folders,
  client,
  downloadQueue,
  scrollContainerRef,
  hidden,
  forceLight,
  bodyDark,
  onToggleForceLight,
  translation,
  aiSummary,
  actionItems,
  verification,
  onAskAi,
  onAskAiSelection,
  onSearchSelection,
  onOpenAiSettings,
  onActivate,
  onCollapse,
  onFlag,
  onMarkRead,
  autoMarkAsRead,
  autoMarkAsReadDelayMs,
  onRespond,
  isOwnSender,
  onDelete,
  onRequestRemoveLocal,
  onArchive,
  inServerArchiveView = false,
  onSnooze,
  onUnsnooze,
  onSetAside,
  onUnsetAside,
  onOpenCustomSnooze,
  moving,
  onActionItemClick,
  onHeightDelta,
  registerElement,
  addressActions,
  onMailto,
  tags,
  tagsById,
  tagBusy,
  onToggleTag,
  onOpenTagPicker,
  onSelectTag,
  onCreateRule,
  onAiCreateRule,
  onViewHeaders,
  onPrint,
}: {
  message: EmailSummary
  mine: boolean
  distinctSubject?: string | null
  isActive: boolean
  isLastExpanded: boolean
  showQuickReplyBar: boolean
  foldQuotedReplies: boolean
  activeBody: ActiveCardBody | null
  attachmentDisplay?: AttachmentDisplay
  attachmentPosition?: AttachmentPosition
  identity: string
  providerId: string | null
  accounts?: Account[]
  folders: Folder[]
  client: MailxClient
  downloadQueue: BodyDownloadQueue
  scrollContainerRef: React.RefObject<HTMLDivElement | null>
  hidden: boolean
  forceLight: boolean
  bodyDark: boolean
  onToggleForceLight: () => void
  translation?: EmailTranslation
  aiSummary?: EmailSummaryState
  actionItems?: EmailActionItemsState
  verification?: VerificationCodes
  onAskAi?: () => void
  onAskAiSelection?: (selection: string) => void
  onSearchSelection?: (query: string) => void
  onOpenAiSettings?: () => void
  onActivate: () => void
  onCollapse: () => void
  onFlag: (email: EmailSummary, flag: 'read' | 'starred', wanted: boolean) => void
  onMarkRead: (email: EmailSummary) => void
  autoMarkAsRead: boolean | null
  autoMarkAsReadDelayMs: number
  onRespond: (kind: RespondKind, intent?: OpenIntent) => void
  isOwnSender?: (email: EmailSummary) => boolean
  onDelete?: (email: EmailSummary) => void
  onRequestRemoveLocal?: () => void
  onArchive?: (email: EmailSummary, archive: boolean) => void
  inServerArchiveView?: boolean
  onSnooze?: (email: EmailSummary, until: Date) => void
  onUnsnooze?: (email: EmailSummary) => void
  onSetAside?: (email: EmailSummary) => void
  onUnsetAside?: (email: EmailSummary) => void
  onOpenCustomSnooze?: () => void
  moving?: MoveMenu
  onActionItemClick: (item: DetectedActionItem) => void
  onHeightDelta: (delta: number) => void
  registerElement: (el: HTMLElement | null) => void
  addressActions?: AddressActions
  onMailto?: (mailtoUrl: string, accountId: string) => void
  tags?: MailTag[]
  tagsById?: ReadonlyMap<string, MailTag>
  tagBusy?: boolean
  onToggleTag?: (email: EmailSummary, tagId: string, attach: boolean) => Promise<void>
  onOpenTagPicker?: () => void
  onSelectTag?: (tagId: string) => void
  onCreateRule?: (email: EmailSummary) => void
  onAiCreateRule?: (email: EmailSummary) => void
  onViewHeaders?: () => void
  onPrint?: () => void
}) {
  useTranslation()
  const report = reportFailureTo(client)
  const articleRef = useRef<HTMLElement | null>(null)
  const [imageDetailsSlot, setImageDetailsSlot] = useState<HTMLSpanElement | null>(null)
  const [bodyMounted, setBodyMounted] = useState(() => isActive || typeof IntersectionObserver !== 'function')
  const [inViewport, setInViewport] = useState(() => isActive || typeof IntersectionObserver !== 'function')
  const initialCachedHeight = getCachedBodyHeight(client, bodyHeightCacheKey(message.id, undefined, undefined, foldQuotedReplies))
  const [lastBodyHeight, setLastBodyHeight] = useState<number | null>(initialCachedHeight)
  // Start at cached height or the 140px auto-height slot so the very first jump to
  // measured height compensates scrollTop when this card sits above viewport.
  const lastHeightRef = useRef<number>(initialCachedHeight ?? 140)
  // Only cards that were unread when expanded auto-mark as read; if the user
  // later marks a read card back to unread, never override their choice.
  const autoReadEligibleRef = useRef(!message.isRead)

  if (isActive && !bodyMounted) setBodyMounted(true)

  useEffect(() => {
    const el = articleRef.current
    if (!el || typeof IntersectionObserver !== 'function') return
    const mountObserver = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          setBodyMounted(true)
          mountObserver.disconnect()
        }
      },
      { root: scrollContainerRef.current, rootMargin: '800px 0px' },
    )
    mountObserver.observe(el)

    const viewObserver = new IntersectionObserver(
      (entries) => {
        setInViewport(entries.some((entry) => entry.isIntersecting))
      },
      { root: scrollContainerRef.current, threshold: 0.25 },
    )
    viewObserver.observe(el)
    return () => {
      mountObserver.disconnect()
      viewObserver.disconnect()
    }
  }, [scrollContainerRef])

  const cardBody = useConversationCardBody({
    client,
    message,
    identity,
    queue: downloadQueue,
    enabled: bodyMounted && !isActive,
    priority: inViewport ? 1 : 0,
  })
  const email = (isActive && activeBody?.email?.summary.id === message.id ? activeBody.email : null) ?? cardBody.email
  const detailLoading = isActive ? Boolean(activeBody?.loading) : cardBody.detail.isPending
  const detailError = isActive ? activeBody?.error ?? null : (cardBody.detail.isError ? errorText(cardBody.detail.error) : null)
  const bodyDownloading = isActive ? Boolean(activeBody?.downloading) : cardBody.pending
  const bodyRefetching = isActive ? Boolean(activeBody?.refetching) : cardBody.refetching
  const bodyReloadVersion = isActive ? (activeBody?.reloadVersion ?? cardBody.reloadVersion) : cardBody.reloadVersion
  const onDownload = isActive ? (activeBody?.onDownload ?? cardBody.download) : cardBody.download
  const onRefetch = isActive ? (activeBody?.onRefetch ?? cardBody.refetch) : cardBody.refetch
  const onRetryDetail = isActive ? (activeBody?.onRetryDetail ?? (() => { void cardBody.detail.refetch() })) : (() => { void cardBody.detail.refetch() })
  const summary = email?.summary ?? message
  const localOnly = summary.localOnly === true
  const canRefetch = !localOnly && (!accounts || canRefetchEmailBody(summary, accounts, folders))
  const senderBlocked = isSenderBlockedSafe(summary, addressActions)
  const archivable = !localOnly && Boolean(onArchive) && canArchive(summary, folders, inServerArchiveView)
  const archivedOrInArchive = isArchivedOrInArchiveFolder(summary, folders, inServerArchiveView)
  const snoozable = !localOnly && Boolean(onSnooze) && canSnoozeEmail(summary, folders)
  const setAsideable = !localOnly && Boolean(onSetAside) && canSetAsideEmail(summary, folders)
  const cardLightPreview = useMemo(() => (
    bodyDark && email?.body?.hasHtml
      ? { active: forceLight, onToggle: onToggleForceLight }
      : undefined
  ), [bodyDark, email?.body?.hasHtml, forceLight, onToggleForceLight])
  const cardBodyMenuActions = useMemo<BodyMenuActions>(() => ({
    summary,
    onRespond,
    onFlag,
    onArchive,
    canArchive: archivable,
    isArchived: archivedOrInArchive,
    onSnooze,
    onUnsnooze,
    onOpenCustomSnooze,
    canSnooze: snoozable,
    onSetAside,
    onUnsetAside,
    canSetAside: setAsideable,
    moving,
    tags,
    onToggleTag: onToggleTag ? (target, tagId, attach) => { void onToggleTag(target, tagId, attach) } : undefined,
    onOpenTagPicker,
    onCreateRule,
    onAiCreateRule,
    onDelete,
    onRemoveLocal: onRequestRemoveLocal,
    translation: isActive ? translation : undefined,
    lightPreview: cardLightPreview,
    onRefetchBody: canRefetch ? onRefetch : undefined,
    refetchingBody: bodyRefetching,
    onViewHeaders,
    onPrint,
    onSearchSelection,
    onAskAiSelection,
  }), [
    summary,
    onRespond,
    onFlag,
    onArchive,
    archivable,
    archivedOrInArchive,
    onSnooze,
    onUnsnooze,
    onOpenCustomSnooze,
    snoozable,
    onSetAside,
    onUnsetAside,
    setAsideable,
    moving,
    tags,
    onToggleTag,
    onOpenTagPicker,
    onCreateRule,
    onAiCreateRule,
    onDelete,
    onRequestRemoveLocal,
    isActive,
    translation,
    cardLightPreview,
    canRefetch,
    onRefetch,
    bodyRefetching,
    onViewHeaders,
    onPrint,
    onSearchSelection,
    onAskAiSelection,
  ])

  const latestSummaryRef = useRef(summary)
  const onMarkReadRef = useRef(onMarkRead)
  useLayoutEffect(() => {
    latestSummaryRef.current = summary
    onMarkReadRef.current = onMarkRead
  })
  const hasDetail = Boolean(email)

  // Auto-mark unread expanded cards as read once loaded and visible in viewport.
  useEffect(() => {
    if (summary.isRead) {
      autoReadEligibleRef.current = false
      return
    }
    if (hidden || localOnly || !autoReadEligibleRef.current) return
    if (!hasDetail || detailLoading || autoMarkAsRead === null) return
    if (isActive) {
      // `useMarkOpenedAsRead` owns the decision for the active card; never
      // retroactively mark it read if focus later moves to another card.
      autoReadEligibleRef.current = false
      return
    }
    if (summary.pendingChanges || !inViewport) return
    if (!autoMarkAsRead) {
      autoReadEligibleRef.current = false
      return
    }
    const markNow = () => {
      if (!autoReadEligibleRef.current) return
      autoReadEligibleRef.current = false
      const current = latestSummaryRef.current
      if (!current.isRead) onMarkReadRef.current(current)
    }
    if (typeof IntersectionObserver !== 'function') {
      if (autoMarkAsReadDelayMs <= 0) {
        markNow()
        return
      }
      const timer = setTimeout(markNow, autoMarkAsReadDelayMs)
      return () => clearTimeout(timer)
    }
    const timer = setTimeout(markNow, Math.max(600, autoMarkAsReadDelayMs))
    return () => clearTimeout(timer)
  }, [isActive, hidden, localOnly, summary.id, summary.isRead, summary.pendingChanges, inViewport, hasDetail, detailLoading, autoMarkAsRead, autoMarkAsReadDelayMs])

  const handleHeightChange = useCallback((nextHeight: number) => {
    const prev = lastHeightRef.current
    lastHeightRef.current = nextHeight
    setLastBodyHeight(nextHeight)
    if (nextHeight !== prev) {
      onHeightDelta(nextHeight - prev)
    }
  }, [onHeightDelta])

  const waitingDetail = !bodyMounted || (detailLoading && !email)
  const showDetailSkeleton = useDelayedFlag(waitingDetail, 180)
  const hasCode = !localOnly && Boolean(verification && readyVerificationCode(verification.status(summary.id)))
  const showVerification = !localOnly && Boolean(verification) && (isActive || hasCode)
  const recipientCount = email ? email.to.length + email.cc.length : summary.to.total

  const setRef = (el: HTMLElement | null) => {
    articleRef.current = el
    registerElement(el)
  }

  return (
    <article
      ref={setRef}
      data-message-id={message.id}
      data-active={isActive ? 'true' : undefined}
      onClick={(event) => {
        // Ignore clicks originating from portaled overlays (e.g. the card's More menu)
        // whose React synthetic events still bubble through the component tree.
        if (!event.currentTarget.contains(event.target as Node)) return
        if (!isActive && !(event.target as HTMLElement | null)?.closest('[data-card-collapse], [data-card-header]')) {
          onActivate()
        }
      }}
      onFocus={(event) => {
        if (!event.currentTarget.contains(event.target as Node)) return
        if (!isActive && !(event.target as HTMLElement | null)?.closest('[data-card-collapse], [data-card-more]')) {
          onActivate()
        }
      }}
      style={lastBodyHeight !== null ? { contentVisibility: 'auto', containIntrinsicSize: `auto ${lastBodyHeight + 130}px` } : undefined}
      className={cn(
        'flex flex-col overflow-hidden rounded-xl bg-card transition-shadow',
        isActive
          ? 'shadow-sm ring-1 ring-primary/30 dark:ring-primary/40'
          : 'shadow-[0_1px_3px_rgb(0_0_0/0.04)] ring-1 ring-border/60 hover:ring-border dark:shadow-none dark:ring-white/[0.08] dark:hover:ring-white/[0.15]',
      )}
    >
      <MessageCardHeader
        summary={summary}
        email={email}
        client={client}
        report={report}
        mine={mine}
        timeFormat="full"
        showInlineStar
        showCardTags
        accounts={accounts}
        folders={folders}
        addressActions={addressActions}
        onMailto={onMailto ? (url) => onMailto(url, summary.accountId) : undefined}
        tagsById={tagsById}
        tagBusy={tagBusy}
        onToggleTag={onToggleTag}
        onSelectTag={onSelectTag}
        onActivate={() => { if (!isActive) onActivate() }}
        onHeaderClick={(event) => {
          if (!event.currentTarget.contains(event.target as Node)) return
          if ((event.target as HTMLElement | null)?.closest('button, a, [role="menu"]')) return
          if (window.getSelection()?.toString()) return
          if (!isActive) onActivate()
          else onCollapse()
        }}
        setImageDetailsSlot={setImageDetailsSlot}
        hideAttachmentButton={attachmentPosition === 'top'}
        compactResponse
        bodyReloadVersion={bodyReloadVersion}
        onViewHeaders={onViewHeaders}
        trailingActions={(
          <>
            <IconButton
              data-card-collapse="true"
              label={t('mail:threadCollapseMessage')}
              onClick={(event) => {
                event.stopPropagation()
                onCollapse()
              }}
            >
              <HugeiconsIcon icon={ArrowUp01Icon} className="size-3.5" />
            </IconButton>
            <DropdownMenu>
              <DropdownMenuTrigger
                render={
                  <Button data-card-more="true" variant="ghost" size="icon-sm" aria-label={t('mail:threadMoreActions')} title={t('mail:threadMoreActions')} />
                }
              >
                <HugeiconsIcon icon={MoreHorizontalIcon} />
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end">
                <DropdownMenuItem onClick={(event) => onRespond('reply', openIntent(event))}>
                  <HugeiconsIcon icon={ReplyIcon} />
                  {t('mail:reply')}
                </DropdownMenuItem>
                <DropdownMenuItem onClick={(event) => onRespond('replyAll', openIntent(event))}>
                  <HugeiconsIcon icon={ReplyAllIcon} />
                  {t('mail:replyAll')}
                </DropdownMenuItem>
                <DropdownMenuItem onClick={(event) => onRespond('forward', openIntent(event))}>
                  <HugeiconsIcon icon={MailForwardIcon} />
                  {t('mail:forward')}
                </DropdownMenuItem>
                <DropdownMenuItem onClick={(event) => onRespond('editAsNew', openIntent(event))}>
                  <HugeiconsIcon icon={PencilEdit02Icon} />
                  {t('mail:editAsNew')}
                </DropdownMenuItem>
                {!localOnly && (
                  <>
                    <DropdownMenuSeparator />
                    <DropdownMenuItem onClick={() => onFlag(summary, 'read', !summary.isRead)}>
                      {summary.isRead ? t('mail:markUnread') : t('mail:markRead')}
                    </DropdownMenuItem>
                    <DropdownMenuItem onClick={() => onFlag(summary, 'starred', !summary.isStarred)}>
                      <HugeiconsIcon icon={StarIcon} fill={summary.isStarred ? 'currentColor' : 'none'} />
                      {summary.isStarred ? t('mail:unstar') : t('mail:star')}
                    </DropdownMenuItem>
                    {archivable && (
                      <DropdownMenuItem onClick={() => onArchive?.(summary, !archivedOrInArchive)}>
                        <HugeiconsIcon icon={archivedOrInArchive ? Unarchive03Icon : Archive03Icon} />
                        {archivedOrInArchive ? t('mail:unarchive') : t('mail:archive')}
                      </DropdownMenuItem>
                    )}
                    {canRefetch && (
                      <DropdownMenuItem disabled={bodyRefetching} onClick={onRefetch}>
                        <HugeiconsIcon icon={RefreshIcon} />
                        {t(bodyRefetching ? 'mail:refetchingBody' : 'mail:refetchBody')}
                      </DropdownMenuItem>
                    )}
                  </>
                )}
                {(onPrint || onViewHeaders) && (
                  <>
                    <DropdownMenuSeparator />
                    {onPrint && (
                      <DropdownMenuItem onClick={onPrint}>
                        <HugeiconsIcon icon={PrinterIcon} />
                        {t('mail:printMessage')}
                      </DropdownMenuItem>
                    )}
                    {onViewHeaders && (
                      <DropdownMenuItem onClick={onViewHeaders}>
                        <HugeiconsIcon icon={SourceCodeIcon} />
                        {t('mail:viewHeadersAction')}
                      </DropdownMenuItem>
                    )}
                  </>
                )}
                <DropdownMenuSeparator />
                {localOnly ? (
                  onRequestRemoveLocal && (
                    <DropdownMenuItem variant="destructive" onClick={onRequestRemoveLocal}>
                      <HugeiconsIcon icon={Delete02Icon} />
                      {t('mail:removeLocalCopy')}
                    </DropdownMenuItem>
                  )
                ) : (
                  onDelete && (
                    <DropdownMenuItem variant="destructive" onClick={() => onDelete(summary)}>
                      <HugeiconsIcon icon={Delete02Icon} />
                      {t('mail:delete')}
                    </DropdownMenuItem>
                  )
                )}
                <DropdownMenuItem onClick={onCollapse}>
                  {t('mail:threadCollapseMessage')}
                </DropdownMenuItem>
              </DropdownMenuContent>
            </DropdownMenu>
          </>
        )}
      />

      {/* Distinct sub-subject shown only when this message's base subject differs from the thread heading. */}
      {distinctSubject && (
        <div
          data-slot="card-distinct-subject"
          className="pr-4 pb-1.5 pl-[58px] text-xs font-medium text-foreground/85 select-text break-words"
        >
          {t('mail:threadSubjectChangedLabel', { subject: distinctSubject })}
        </div>
      )}

      {/* Card Body & Add-ons */}
      <div className="flex flex-col gap-2 pb-1 text-sm">
        <BlockedBannerSlot summary={summary} actions={addressActions} report={report} className="mt-0" />
        {detailError && email && <div className="px-4"><ErrorNotice message={detailError} /></div>}
        {attachmentPosition === 'top' && email && email.attachments.some((attachment) => !attachment.isInline) && (
          <AttachmentList mode={attachmentDisplay} position="top" client={client} emailId={summary.id} attachments={email.attachments} />
        )}
        {isActive && aiSummary && (
          <div className="px-4 empty:hidden">
            <FailureBoundary area="summary" onFailure={report} resetKey={summary.id}>
              <SummaryCard summary={aiSummary} client={client} onAsk={onAskAi} onOpenSettings={onOpenAiSettings ?? (() => undefined)} />
            </FailureBoundary>
          </div>
        )}

        <ReaderStatusBand>
          {isActive && actionItems && (
            <FailureBoundary area="actionItems" onFailure={report} resetKey={summary.id}>
              <ActionItemsPromptBanner state={actionItems} embedded />
              <ActionItemsBar state={actionItems} client={client} suppressGlow={aiSummary?.phase === 'working'} embedded onOpenSettings={onOpenAiSettings ?? (() => undefined)} />
            </FailureBoundary>
          )}
          {showVerification && (
            <FailureBoundary area="verificationCode" onFailure={report} resetKey={summary.id}>
              <VerificationCodeBar emailId={summary.id} verification={verification} embedded />
            </FailureBoundary>
          )}
          {isActive && translation?.available && (
            <FailureBoundary area="translation" onFailure={report} resetKey={summary.id}>
              <TranslationBar translation={translation} embedded />
            </FailureBoundary>
          )}
        </ReaderStatusBand>

        <ImageDetailsSlot.Provider value={imageDetailsSlot}>
          {waitingDetail ? (
            showDetailSkeleton ? (
              <div className="flex min-h-[140px] flex-col gap-2 px-4 py-2" role="status" aria-label={t('mail:loadingMail')}>
                <Skeleton className="h-4 w-2/3" />
                <Skeleton className="h-24 w-full" />
              </div>
            ) : <div className="min-h-[140px]" />
          ) : detailError && !email ? (
            <div className="px-4">
              <ErrorNotice
                message={t('mail:openMailFailed')}
                detail={detailError}
                actionLabel={t('mail:retry')}
                onAction={onRetryDetail}
              />
            </div>
          ) : email ? (
            <BodyMenuActionsContext.Provider value={cardBodyMenuActions}>
              <CardBodyContent
                email={email}
                providerId={providerId}
                client={client}
                downloading={bodyDownloading}
                onDownload={onDownload}
                reloadVersion={bodyReloadVersion}
                forceBlockRemoteImages={senderBlocked}
                forceLight={forceLight}
                translation={isActive ? translation : undefined}
                actionItems={isActive ? actionItems : undefined}
                onActionItemClick={onActionItemClick}
                onHeightChange={handleHeightChange}
                onFocus={() => { if (!isActive) onActivate() }}
                onMailto={onMailto ? (url) => onMailto(url, summary.accountId) : undefined}
              />
            </BodyMenuActionsContext.Provider>
          ) : null}
        </ImageDetailsSlot.Provider>
      </div>

      {attachmentPosition !== 'top' && email && email.attachments.some((attachment) => !attachment.isInline) && (
        <AttachmentList mode={attachmentDisplay} position="bottom" client={client} emailId={summary.id} attachments={email.attachments} />
      )}

      {showQuickReplyBar && (
        <CardQuickReplyBar
          variant={isLastExpanded ? 'pills' : 'icons'}
          recipientCount={recipientCount}
          onRespond={onRespond}
          editAsNew={isSentLikeEmail(summary, folders, isOwnSender)}
        />
      )}
    </article>
  )
}

function CardBodyContent({
  email,
  providerId,
  client,
  downloading,
  onDownload,
  reloadVersion = 0,
  forceBlockRemoteImages = false,
  forceLight = false,
  translation,
  actionItems,
  onActionItemClick,
  onHeightChange,
  onFocus,
  onMailto,
}: {
  email: EmailDetail
  providerId: string | null
  client: MailxClient
  downloading: boolean
  onDownload: () => void
  reloadVersion?: number
  forceBlockRemoteImages?: boolean
  forceLight?: boolean
  translation?: EmailTranslation
  actionItems?: EmailActionItemsState
  onActionItemClick: (item: DetectedActionItem) => void
  onHeightChange: (height: number) => void
  onFocus: () => void
  onMailto?: (mailtoUrl: string) => void
}) {
  useTranslation()
  const { body, summary, bodyFailure } = email
  const report = reportFailureTo(client)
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
          message={bodyFailure ? bodyFailureMessage(bodyFailure) : t('mail:bodyFetchFailed')}
          actionLabel={canRetry ? t('mail:retry') : undefined}
          onAction={canRetry ? onDownload : undefined}
        >
          {bodyFailure === 'providerPolicy' && (
            <FailureBoundary area="providerHelp" onFailure={report}>
              <ProviderAuthHelp className="max-w-sm shrink-0 items-center" client={client} providerId={providerId} reason="providerPolicy" />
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
          forceBlockRemoteImages={forceBlockRemoteImages}
          forceLight={forceLight}
          autoHeight
          inConversation
          immediateSkeleton={skeletonHandoffId === summary.id}
          onHeightChange={onHeightChange}
          onFocus={onFocus}
          onMailto={onMailto}
          onDocumentActions={actionItems?.setL1Items}
          onActionItemClick={onActionItemClick}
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
