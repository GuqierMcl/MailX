import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type Ref } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Archive02Icon,
  ArchiveRestoreIcon,
  ArrowUp01Icon,
  Attachment01Icon,
  Clock01Icon,
  Delete02Icon,
  Forward01Icon,
  MailReply01Icon,
  MailReplyAll01Icon,
  MoreHorizontalIcon,
  StarIcon,
} from '@hugeicons/core-free-icons'
import type { MoveMenu } from './email-menu-actions'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type {
  BodyFailureCode,
  ConversationPage,
  DetectedActionItem,
  EmailDetail,
  EmailSummary,
  Folder,
  MailAddress,
  MailTag,
  AttachmentDisplay,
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
import type { MailxClient } from '@/lib/mailx-client'
import { reportFailureTo } from '@/lib/report-failure'
import { cn } from '@/lib/utils'
import { ActionItemDialog } from './action-items/action-item-dialog'
import { ActionItemsBar, ActionItemsPromptBanner } from './action-items/action-items-bar'
import { useEmailActionItems, type EmailActionItemsState } from './action-items/use-email-action-items'
import { AttachmentList } from './attachment-list'
import { BodyDocument, BodySkeleton } from './body-document'
import { ReaderTagChips } from './tag-badge'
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
import { AddressBoundary, AddressChip, AddressListRow, type AddressActions } from './address-popover'
import { UnsubscribeButton } from './unsubscribe-button'
import { BlockedBannerSlot, PriorityMarkerSlot } from './blocked-sender-banner'
import { isSenderBlockedSafe } from './use-sender-rules'
import { ReceivedAs } from './received-as'
import { displayName, distinctReplyTo, formatFullTime, formatListTime, formatScheduledTime, threadSubject } from './format'
import { ImageDetailsSlot } from './image-status'
import { LocalOnlyMarker } from './local-only-marker'
import { ReaderToolbar } from './reader-toolbar'
import { SnoozePopover } from './snooze-picker'
import { SenderAvatar } from './sender-avatar'
import { SummaryCard } from './summary/summary-panel'
import type { EmailSummaryState } from './summary/use-email-summary'
import { TranslationBar } from './translation/translation-bar'
import type { EmailTranslation } from './translation/use-email-translation'
import { canArchive } from './use-archive-email'
import { useCloseOnEscape } from './use-close-on-escape'
import { useConversationCardBody } from './use-email-body'
import { readyVerificationCode, type VerificationCodes } from './use-verification-codes'
import { VerificationCodeBar } from './verification-code-bar'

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

/** Reading this close to the top with newest-on-top means new mail may move the view. */
const NEW_MAIL_TOP_OFFSET = 120

/**
 * Minimal switcher header shown above the single-message reader when a
 * threaded email is currently being viewed in "single" mode.
 */
export function SingleModeThreadBar({
  count,
  mode,
  onModeChange,
  children,
}: {
  count: number
  mode: ThreadMode
  onModeChange: (mode: ThreadMode) => void
  children: ReactNode
}) {
  useTranslation()
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 items-center gap-3 px-4 pb-2">
        <span className="shrink-0 text-xs text-muted-foreground">{t('mail:threadCount', { count })}</span>
        <Tabs className="ml-auto shrink-0" value={mode} onValueChange={(value) => onModeChange(value as ThreadMode)}>
          <TabsList aria-label={t('mail:threadViewLabel')}>
            <TabsTrigger value="single">{t('mail:threadViewSingle')}</TabsTrigger>
            <TabsTrigger value="thread">{t('mail:threadViewConversation')}</TabsTrigger>
          </TabsList>
        </Tabs>
      </div>
      <div className="flex min-h-0 flex-1 flex-col">{children}</div>
    </div>
  )
}

export type ActiveCardBody = {
  email: EmailDetail | null
  loading: boolean
  error: string | null
  downloading: boolean
  onDownload: () => void
  onRetryDetail: () => void
}

export type ConversationViewProps = {
  page: ConversationPage
  entryId: string
  activeMessageId: string
  activeBody: ActiveCardBody
  identity: string
  selfAddress: string | null
  providerId: string | null
  folders: Folder[]
  client: MailxClient
  downloadQueue: BodyDownloadQueue
  attachmentDisplay?: AttachmentDisplay
  /** Which end of the conversation shows the newest message. */
  threadOrder: ThreadOrder
  onThreadOrderChange?: (order: ThreadOrder) => void
  hidden?: boolean
  backButton?: Ref<HTMLButtonElement>
  savedState?: SavedThreadUiState
  onSaveState?: (state: SavedThreadUiState) => void
  onModeChange: (mode: ThreadMode) => void
  onActivate: (message: EmailSummary) => void
  onClose: () => void
  onFlag: (email: EmailSummary, flag: 'read' | 'starred', wanted: boolean) => void
  onMarkRead: (email: EmailSummary) => void
  autoMarkAsRead?: boolean | null
  onRespond: (emailId: string, kind: 'reply' | 'replyAll' | 'forward', intent?: OpenIntent) => void
  onDelete?: (email: EmailSummary) => void
  onRemoveLocal?: (email: EmailSummary) => void
  onArchive?: (email: EmailSummary, archive: boolean) => void
  onSnooze?: (email: EmailSummary, until: Date) => void
  onUnsnooze?: (email: EmailSummary) => void
  weekStartsOn?: WeekStartsOn
  /** Moves the active message to another folder; see `useMoveEmail`. */
  moving?: MoveMenu
  onRequestPreviews: (ids: string[]) => void
  translation?: EmailTranslation
  aiSummary?: EmailSummaryState
  verification?: VerificationCodes
  onAskAi?: () => void
  onOpenAiSettings?: () => void
  addressActions?: AddressActions
  onMailto?: (mailtoUrl: string, accountId: string) => void
  tags?: MailTag[]
  tagsById?: ReadonlyMap<string, MailTag>
  tagBusy?: boolean
  onToggleTag?: (email: EmailSummary, tagId: string, attach: boolean) => Promise<void>
  onCreateAndApplyTag?: (email: EmailSummary, name: string, color: string) => Promise<void>
  onSelectTag?: (tagId: string) => void
}

export function ConversationView({
  page,
  entryId,
  activeMessageId,
  activeBody,
  identity,
  selfAddress,
  providerId,
  folders,
  client,
  downloadQueue,
  attachmentDisplay,
  threadOrder,
  onThreadOrderChange,
  hidden = false,
  backButton,
  savedState,
  onSaveState,
  onModeChange,
  onActivate,
  onClose,
  onFlag,
  onMarkRead,
  autoMarkAsRead = true,
  onRespond,
  onDelete,
  onRemoveLocal,
  onArchive,
  onSnooze,
  onUnsnooze,
  weekStartsOn,
  moving,
  onRequestPreviews,
  translation,
  aiSummary,
  verification,
  onAskAi,
  onOpenAiSettings,
  addressActions,
  onMailto,
  tags,
  tagsById,
  tagBusy,
  onToggleTag,
  onCreateAndApplyTag,
  onSelectTag,
}: ConversationViewProps) {
  useTranslation()
  useCloseOnEscape(!hidden, onClose)
  const report = reportFailureTo(client)
  const { messages } = page
  const displayed = useMemo(() => displayOrder(messages, threadOrder), [messages, threadOrder])
  const activeEmail = activeBody.email
  const actionItems = useEmailActionItems(client, activeEmail, aiSummary?.phase === 'working')
  const [confirmRemoveLocal, setConfirmRemoveLocal] = useState<EmailSummary | null>(null)
  const [expandedOrder, setExpandedOrder] = useState<string[]>(() => {
    if (savedState?.expandedIds.length) {
      const valid = savedState.expandedIds.filter((id) => messages.some((m) => m.id === id))
      if (valid.length > 0) return valid
    }
    return initialExpandedIds(messages, entryId)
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

  // Open the conversation where the user will read it: the first unread message,
  // otherwise the message they opened, otherwise the newest one — for every thread
  // length. Short threads used to stay at the oldest message with the latest content
  // below the fold. Bodies arrive as skeletons and grow later, so the target stays
  // pinned until the user scrolls by themselves.
  useEffect(() => {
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
    const target = initialScrollTarget(messages, expandedIds, entryId)
    if (!target) return
    pinnedTargetRef.current = target
    scrollCardToTop(target)
  }, [entryId, expandedIds, messages, savedState, scrollCardToTop, threadOrder])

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
    () => buildVisibleItems(displayed, expandedIds, showAllMiddle),
    [displayed, expandedIds, showAllMiddle],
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
  const toggleExpandAll = () => {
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
  }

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
    actionItems.openItem(item)
  }, [actionItems, activeMessageId, onActivate])

  const activeSummary = (activeEmail?.summary.id === activeMessageId ? activeEmail.summary : null)
    ?? messages.find((m) => m.id === activeMessageId)
    ?? messages[messages.length - 1]
    ?? null
  const expandedPendingKey = !hidden
    ? expandedOrder
      .filter((id) => messages.some((m) => m.id === id && m.snoozePending))
      .join(',')
    : ''
  useEffect(() => {
    if (!expandedPendingKey) return
    void client.acknowledgeSnooze(expandedPendingKey.split(',')).catch(() => undefined)
  }, [client, expandedPendingKey])
  const activeLocalOnly = activeSummary?.localOnly === true
  const activeArchivable = Boolean(activeSummary && !activeLocalOnly && onArchive && canArchive(activeSummary, folders))
  const activeSnoozable = Boolean(activeSummary && !activeLocalOnly && onSnooze && canArchive(activeSummary, folders))
  const subjectText = threadSubject(messages[0]?.subject ?? '') || t('mail:noSubject')

  return (
    <div className="flex h-full min-h-0 flex-col bg-mail-list dark:bg-background">
      {/* Unified responsive top toolbar — acts on the active card, pinning Single/Thread tabs and Close right. */}
      <ReaderToolbar
        summary={activeSummary}
        backButton={backButton}
        onClose={onClose}
        onFlag={onFlag}
        onRespond={(kind, intent) => {
          if (activeSummary) onRespond(activeSummary.id, kind, intent)
        }}
        onDelete={onDelete}
        onRemoveLocal={activeSummary && onRemoveLocal ? () => setConfirmRemoveLocal(activeSummary) : undefined}
        onArchive={activeArchivable ? onArchive : undefined}
        onSnooze={activeSnoozable ? onSnooze : undefined}
        onUnsnooze={activeSummary?.snoozedUntil ? onUnsnooze : undefined}
        weekStartsOn={weekStartsOn}
        moving={moving}
        tags={tags}
        tagBusy={tagBusy}
        onToggleTag={onToggleTag}
        onCreateAndApplyTag={onCreateAndApplyTag}
        translation={translation}
        aiSummary={aiSummary}
        actionItems={actionItems}
        threadControls={{
          canExpandAll: messages.length >= 3,
          allExpanded,
          onToggleExpandAll: toggleExpandAll,
          threadOrder,
          onThreadOrderChange,
        }}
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

      {activeSummary?.snoozedUntil && (
        <div className="mx-4 mt-1 flex flex-wrap items-center justify-between gap-2 rounded-lg bg-muted/60 px-3 py-2 text-xs text-muted-foreground">
          <span className="flex items-center gap-1.5 text-foreground">
            <HugeiconsIcon icon={Clock01Icon} className="size-3.5 text-primary" aria-hidden="true" />
            <span>{t('mail:snoozedBanner', { time: formatScheduledTime(new Date(activeSummary.snoozedUntil)) })}</span>
          </span>
          <div className="flex items-center gap-1">
            {activeSnoozable && onSnooze && (
              <SnoozePopover
                currentUntil={activeSummary.snoozedUntil}
                weekStartsOn={weekStartsOn}
                onPick={(date) => onSnooze(activeSummary, date)}
                onUnsnooze={onUnsnooze ? () => onUnsnooze(activeSummary) : undefined}
                trigger={(
                  <Button type="button" variant="ghost" size="xs">
                    {t('mail:snoozeChange')}
                  </Button>
                )}
              />
            )}
            {onUnsnooze && (
              <Button type="button" variant="ghost" size="xs" onClick={() => onUnsnooze(activeSummary)}>
                {t('mail:unsnooze')}
              </Button>
            )}
          </div>
        </div>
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
        {/* Thread subject block — rendered once, wraps naturally without clipping. */}
        <div className="flex flex-col gap-1 px-1">
          <div className="flex items-baseline gap-2.5">
            <h2 className="min-w-0 flex-1 text-base leading-snug font-semibold break-words">{subjectText}</h2>
            <span className="shrink-0 text-xs text-muted-foreground">{t('mail:threadCount', { count: messages.length })}</span>
          </div>
          {page.possiblyIncomplete && (
            <p className="text-xs text-muted-foreground">{t('mail:threadIncomplete')}</p>
          )}
        </div>

        <div ref={contentRef} role="group" aria-label={t('mail:threadMessages')} className="flex flex-col gap-3">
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
            const mine = selfAddress !== null && message.from.address.toLowerCase() === selfAddress.toLowerCase()
            if (!expanded) {
              return (
                <CollapsedRow
                  key={message.id}
                  message={message}
                  mine={mine}
                  onExpand={expandCard}
                />
              )
            }
            const isActive = message.id === activeMessageId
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
                  message={message}
                  mine={mine}
                  isActive={isActive}
                  activeBody={isActive ? activeBody : null}
                  identity={identity}
                  providerId={providerId}
                  folders={folders}
                  client={client}
                  downloadQueue={downloadQueue}
                  scrollContainerRef={scrollRef}
                  hidden={hidden}
                  translation={isActive ? translation : undefined}
                  aiSummary={isActive ? aiSummary : undefined}
                  actionItems={isActive ? actionItems : undefined}
                  verification={verification}
                  onAskAi={onAskAi}
                  onOpenAiSettings={onOpenAiSettings}
                  addressActions={addressActions}
                  onMailto={onMailto}
                  tagsById={tagsById}
                  tagBusy={tagBusy}
                  onToggleTag={onToggleTag}
                  onSelectTag={onSelectTag}
                  onActivate={() => onActivate(message)}
                  onCollapse={() => collapseCard(message)}
                  onFlag={onFlag}
                  onMarkRead={onMarkRead}
                  autoMarkAsRead={autoMarkAsRead}
                  onRespond={(kind, intent) => onRespond(message.id, kind, intent)}
                  onDelete={onDelete}
                  onRequestRemoveLocal={onRemoveLocal ? () => setConfirmRemoveLocal(message) : undefined}
                  onArchive={onArchive}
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
      {activeEmail && (
        <FailureBoundary area="actionItems" onFailure={report} resetKey={activeEmail.summary.id}>
          <ActionItemDialog
            client={client}
            emailSummary={activeEmail.summary}
            item={actionItems.editingItem}
            onClose={actionItems.closeDialog}
            onAdded={(itemId) => { void actionItems.markStatus(itemId, 'added') }}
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
  onExpand,
}: {
  message: EmailSummary
  mine: boolean
  onExpand: (message: EmailSummary) => void
}) {
  useTranslation()
  const name = mine ? t('mail:threadMe') : displayName(message.from)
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
      <SenderAvatar sender={message.from} accountId={message.accountId} size="default" />
      <span className={cn('w-28 shrink-0 truncate', !message.isRead && 'font-medium')}>{name}</span>
      <span className="min-w-0 flex-1 truncate text-xs text-muted-foreground">{preview}</span>
      {message.hasAttachment && <HugeiconsIcon icon={Attachment01Icon} aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />}
      <time dateTime={message.receivedAt} className="shrink-0 text-xs text-muted-foreground">{time}</time>
      <span aria-hidden className={cn('size-2 shrink-0 rounded-full', !message.isRead && 'bg-blue-500 dark:bg-blue-400')} />
    </button>
  )
}

function compactRecipientSummary(to: MailAddress[], cc: MailAddress[]): { text: string; expandable: boolean } | null {
  const all = [...to, ...cc]
  if (all.length === 0) return null
  const first = all[0].name?.trim() || all[0].address
  if (all.length === 1) return { text: first, expandable: false }
  return {
    text: `${first} ${t('mail:threadRecipientsMore', { count: all.length - 1 })}`,
    expandable: true,
  }
}

function ExpandedCard({
  attachmentDisplay,
  message,
  mine,
  isActive,
  activeBody,
  identity,
  providerId,
  folders,
  client,
  downloadQueue,
  scrollContainerRef,
  hidden,
  translation,
  aiSummary,
  actionItems,
  verification,
  onAskAi,
  onOpenAiSettings,
  onActivate,
  onCollapse,
  onFlag,
  onMarkRead,
  autoMarkAsRead,
  onRespond,
  onDelete,
  onRequestRemoveLocal,
  onArchive,
  onActionItemClick,
  onHeightDelta,
  registerElement,
  addressActions,
  onMailto,
  tagsById,
  tagBusy,
  onToggleTag,
  onSelectTag,
}: {
  message: EmailSummary
  mine: boolean
  isActive: boolean
  activeBody: ActiveCardBody | null
  attachmentDisplay?: AttachmentDisplay
  identity: string
  providerId: string | null
  folders: Folder[]
  client: MailxClient
  downloadQueue: BodyDownloadQueue
  scrollContainerRef: React.RefObject<HTMLDivElement | null>
  hidden: boolean
  translation?: EmailTranslation
  aiSummary?: EmailSummaryState
  actionItems?: EmailActionItemsState
  verification?: VerificationCodes
  onAskAi?: () => void
  onOpenAiSettings?: () => void
  onActivate: () => void
  onCollapse: () => void
  onFlag: (email: EmailSummary, flag: 'read' | 'starred', wanted: boolean) => void
  onMarkRead: (email: EmailSummary) => void
  autoMarkAsRead: boolean | null
  onRespond: (kind: 'reply' | 'replyAll' | 'forward', intent?: OpenIntent) => void
  onDelete?: (email: EmailSummary) => void
  onRequestRemoveLocal?: () => void
  onArchive?: (email: EmailSummary, archive: boolean) => void
  onActionItemClick: (item: DetectedActionItem) => void
  onHeightDelta: (delta: number) => void
  registerElement: (el: HTMLElement | null) => void
  addressActions?: AddressActions
  onMailto?: (mailtoUrl: string, accountId: string) => void
  tagsById?: ReadonlyMap<string, MailTag>
  tagBusy?: boolean
  onToggleTag?: (email: EmailSummary, tagId: string, attach: boolean) => Promise<void>
  onSelectTag?: (tagId: string) => void
}) {
  useTranslation()
  const report = reportFailureTo(client)
  const articleRef = useRef<HTMLElement | null>(null)
  const [imageDetailsSlot, setImageDetailsSlot] = useState<HTMLSpanElement | null>(null)
  const [recipientsOpen, setRecipientsOpen] = useState(false)
  const [bodyMounted, setBodyMounted] = useState(() => isActive || typeof IntersectionObserver !== 'function')
  const [inViewport, setInViewport] = useState(() => isActive || typeof IntersectionObserver !== 'function')
  const [lastBodyHeight, setLastBodyHeight] = useState<number | null>(null)
  // Start at the 120px auto-height skeleton height so the very first jump to
  // measured height also compensates scrollTop when this card sits above viewport.
  const lastHeightRef = useRef<number>(120)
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
  const onDownload = isActive ? (activeBody?.onDownload ?? cardBody.download) : cardBody.download
  const onRetryDetail = isActive ? (activeBody?.onRetryDetail ?? (() => { void cardBody.detail.refetch() })) : (() => { void cardBody.detail.refetch() })
  const summary = email?.summary ?? message
  const localOnly = summary.localOnly === true
  const senderBlocked = isSenderBlockedSafe(summary, addressActions)
  const archivable = !localOnly && Boolean(onArchive) && canArchive(summary, folders)

  // Auto-mark unread expanded cards as read once loaded and visible in viewport.
  useEffect(() => {
    if (summary.isRead) {
      autoReadEligibleRef.current = false
      return
    }
    if (hidden || localOnly || !autoReadEligibleRef.current) return
    if (!email || detailLoading || autoMarkAsRead === null) return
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
    if (typeof IntersectionObserver !== 'function') {
      autoReadEligibleRef.current = false
      onMarkRead(summary)
      return
    }
    const timer = setTimeout(() => {
      if (!autoReadEligibleRef.current) return
      autoReadEligibleRef.current = false
      onMarkRead(summary)
    }, 600)
    return () => clearTimeout(timer)
  }, [isActive, hidden, localOnly, summary, inViewport, email, detailLoading, autoMarkAsRead, onMarkRead])

  const handleHeightChange = useCallback((nextHeight: number) => {
    const prev = lastHeightRef.current
    lastHeightRef.current = nextHeight
    setLastBodyHeight(nextHeight)
    if (nextHeight !== prev) {
      onHeightDelta(nextHeight - prev)
    }
  }, [onHeightDelta])

  const recipients = email ? compactRecipientSummary(email.to, email.cc) : null
  const hasCode = !localOnly && Boolean(verification && readyVerificationCode(verification.status(summary.id)))
  const showVerification = !localOnly && Boolean(verification) && (isActive || hasCode)
  const senderLabel = mine ? t('mail:threadMe') : displayName(summary.from)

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
          : 'shadow-[0_1px_2px_rgb(0_0_0/0.04)] ring-1 ring-border/60 hover:ring-border dark:shadow-none dark:ring-white/[0.08] dark:hover:ring-white/[0.15]',
      )}
    >
      {/* Spark-style compact card header: Sender + inline To summary on left; short time + collapse/more on right. */}
      <div
        data-card-header="true"
        className="flex items-center gap-3 px-4 pt-3 pb-2"
        onClick={(event) => {
          if (!event.currentTarget.contains(event.target as Node)) return
          if ((event.target as HTMLElement | null)?.closest('button, a, [role="menu"]')) return
          if (window.getSelection()?.toString()) return
          if (!isActive) onActivate()
          else onCollapse()
        }}
      >
        <div className="flex min-w-0 flex-1 items-center gap-2.5 overflow-hidden">
          <SenderAvatar sender={summary.from} accountId={summary.accountId} size="default" />
          <div className="flex min-w-0 flex-1 items-baseline gap-2 overflow-hidden">
            <div className="flex max-w-[45%] min-w-0 shrink-0 items-baseline text-sm font-medium">
              <AddressBoundary
                client={client}
                address={summary.from}
                label={senderLabel}
                resetKey={summary.id}
                className="truncate"
              >
                <AddressChip
                  client={client}
                  accountId={summary.accountId}
                  address={summary.from}
                  label={senderLabel}
                  variant="sender"
                  actions={addressActions}
                  onOpen={() => { if (!isActive) onActivate() }}
                />
              </AddressBoundary>
            </div>
            {!mine && <PriorityMarkerSlot summary={summary} actions={addressActions} report={report} className="self-center" />}
            {!mine && !localOnly && (
              <FailureBoundary area="readingPane" onFailure={report} resetKey={summary.id}>
                <UnsubscribeButton
                  client={client}
                  accountId={summary.accountId}
                  unsubscribe={email?.unsubscribe}
                  localOnly={localOnly}
                  isOwnSender={Boolean(addressActions?.isOwnAddress?.(summary.from.address.trim().toLowerCase()))}
                  onMailto={onMailto}
                  className="self-center"
                />
              </FailureBoundary>
            )}
            {localOnly && <LocalOnlyMarker />}
            {recipients && (
              <button
                type="button"
                aria-expanded={recipientsOpen}
                aria-label={recipientsOpen ? t('mail:threadHideRecipients') : t('mail:threadShowRecipients')}
                onClick={(event) => {
                  event.stopPropagation()
                  if (!isActive) onActivate()
                  setRecipientsOpen((value) => !value)
                }}
                className="group/recipients min-w-0 truncate text-xs text-muted-foreground transition-colors focus-visible:underline focus-visible:outline-none"
              >
                {t('mail:toLabel')}
                <span className="text-blue-600 decoration-blue-600/70 underline-offset-3 group-hover/recipients:underline dark:text-blue-400 dark:decoration-blue-400/70">
                  {recipients.text}
                </span>
              </button>
            )}
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-0.5">
          {summary.isStarred && !localOnly && (
            <HugeiconsIcon icon={StarIcon} fill="currentColor" aria-hidden className="mr-1 size-3.5 shrink-0 text-amber-500" />
          )}
          <span ref={setImageDetailsSlot} className="shrink-0 empty:hidden" />
          <time
            dateTime={summary.receivedAt}
            title={formatFullTime(summary.receivedAt)}
            className="px-1.5 text-xs whitespace-nowrap text-muted-foreground"
          >
            {formatListTime(summary.receivedAt)}
          </time>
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
              <DropdownMenuItem onClick={() => onRespond('reply')}>
                <HugeiconsIcon icon={MailReply01Icon} />
                {t('mail:reply')}
              </DropdownMenuItem>
              <DropdownMenuItem onClick={() => onRespond('replyAll')}>
                <HugeiconsIcon icon={MailReplyAll01Icon} />
                {t('mail:replyAll')}
              </DropdownMenuItem>
              <DropdownMenuItem onClick={() => onRespond('forward')}>
                <HugeiconsIcon icon={Forward01Icon} />
                {t('mail:forward')}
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
                    <DropdownMenuItem onClick={() => onArchive?.(summary, !summary.archived)}>
                      <HugeiconsIcon icon={summary.archived ? ArchiveRestoreIcon : Archive02Icon} />
                      {summary.archived ? t('mail:unarchive') : t('mail:archive')}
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
        </div>
      </div>

      {/* Card tag chips (0 height when untagged) */}
      <div className="px-4 pb-1 pl-[52px] empty:hidden">
        <FailureBoundary area="readingPane" onFailure={report} resetKey={summary.id}>
          <ReaderTagChips
            tagIds={summary.tagIds}
            tagsById={tagsById}
            busy={tagBusy}
            onSelectTag={onSelectTag}
            onRemoveTag={onToggleTag ? (tagId) => { void onToggleTag(summary, tagId, false) } : undefined}
          />
        </FailureBoundary>
      </div>

      {/* Expandable full sender + recipient details (To / Cc / Reply-To) */}
      {recipientsOpen && email && (
        <div className="flex flex-col gap-0.5 px-4 pb-2 pl-[52px] text-xs text-muted-foreground">
          <div className="flex min-w-0 items-baseline">
            <AddressBoundary
              client={client}
              address={summary.from}
              resetKey={summary.id}
              className="max-w-full truncate"
            >
              <AddressChip
                client={client}
                accountId={summary.accountId}
                address={summary.from}
                variant="sender"
                actions={addressActions}
                onOpen={() => { if (!isActive) onActivate() }}
              />
            </AddressBoundary>
          </div>
          <AddressListRow
            label={t('mail:toLabel')}
            addresses={email.to}
            client={client}
            accountId={summary.accountId}
            actions={addressActions}
            onOpen={() => { if (!isActive) onActivate() }}
            resetKey={summary.id}
          />
          <AddressListRow
            label={t('mail:ccLabel')}
            addresses={email.cc}
            client={client}
            accountId={summary.accountId}
            actions={addressActions}
            onOpen={() => { if (!isActive) onActivate() }}
            resetKey={summary.id}
          />
          <AddressListRow
            label={t('mail:replyToLabel')}
            addresses={distinctReplyTo(summary.from, email.replyTo)}
            client={client}
            accountId={summary.accountId}
            actions={addressActions}
            onOpen={() => { if (!isActive) onActivate() }}
            resetKey={summary.id}
          />
          <ReceivedAs email={email} client={client} />
        </div>
      )}

      {/* Card Body & Add-ons */}
      <div className="flex flex-col gap-2 pb-1 text-sm">
        <BlockedBannerSlot summary={summary} actions={addressActions} report={report} className="mt-0" />
        {isActive && aiSummary && (
          <div className="px-4 empty:hidden">
            <FailureBoundary area="summary" onFailure={report} resetKey={summary.id}>
              <SummaryCard summary={aiSummary} client={client} onAsk={onAskAi} onOpenSettings={onOpenAiSettings ?? (() => undefined)} />
            </FailureBoundary>
          </div>
        )}
        {isActive && actionItems && (
          <div className="flex flex-col gap-2 px-4 empty:hidden">
            <FailureBoundary area="actionItems" onFailure={report} resetKey={summary.id}>
              <ActionItemsPromptBanner state={actionItems} />
              <ActionItemsBar state={actionItems} client={client} suppressGlow={aiSummary?.phase === 'working'} onOpenSettings={onOpenAiSettings ?? (() => undefined)} />
            </FailureBoundary>
          </div>
        )}
        {showVerification && (
          <div className="px-4 empty:hidden">
            <FailureBoundary area="verificationCode" onFailure={report} resetKey={summary.id}>
              <VerificationCodeBar emailId={summary.id} verification={verification} />
            </FailureBoundary>
          </div>
        )}

        <ImageDetailsSlot.Provider value={imageDetailsSlot}>
          {!bodyMounted || (detailLoading && !email) ? (
            <div className="flex flex-col gap-2 px-4 py-2" role="status" aria-label={t('mail:loadingMail')}>
              <Skeleton className="h-4 w-2/3" />
              <Skeleton className="h-24 w-full" />
            </div>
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
            <CardBodyContent
              email={email}
              providerId={providerId}
              client={client}
              downloading={bodyDownloading}
              onDownload={onDownload}
              forceBlockRemoteImages={senderBlocked}
              translation={isActive ? translation : undefined}
              actionItems={isActive ? actionItems : undefined}
              onActionItemClick={onActionItemClick}
              onHeightChange={handleHeightChange}
              onFocus={() => { if (!isActive) onActivate() }}
              onMailto={onMailto ? (url) => onMailto(url, summary.accountId) : undefined}
            />
          ) : null}
        </ImageDetailsSlot.Provider>
      </div>

      {email && email.attachments.some((attachment) => !attachment.isInline) && (
        <div className="px-2 pb-1">
          <AttachmentList mode={attachmentDisplay} client={client} emailId={summary.id} attachments={email.attachments} />
        </div>
      )}

      {/* Spark-style quiet quick-reply actions at bottom-right of each expanded card. */}
      <div className="flex items-center justify-end gap-0.5 px-3 pt-0.5 pb-2.5 text-muted-foreground">
        <IconButton label={t('mail:reply')} onClick={(event) => onRespond('reply', openIntent(event))}>
          <HugeiconsIcon icon={MailReply01Icon} />
        </IconButton>
        <IconButton label={t('mail:replyAll')} onClick={(event) => onRespond('replyAll', openIntent(event))}>
          <HugeiconsIcon icon={MailReplyAll01Icon} />
        </IconButton>
        <IconButton label={t('mail:forward')} onClick={(event) => onRespond('forward', openIntent(event))}>
          <HugeiconsIcon icon={Forward01Icon} />
        </IconButton>
      </div>
    </article>
  )
}

function CardBodyContent({
  email,
  providerId,
  client,
  downloading,
  onDownload,
  forceBlockRemoteImages = false,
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
  forceBlockRemoteImages?: boolean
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
  if (downloading || (canRetry && !body && (summary.bodyState === 'missing' || summary.bodyState === 'fetching'))) {
    return <div className="px-4"><BodySkeleton /></div>
  }
  if (!body) {
    const canRetry = summary.offlineState !== 'bodyUnavailable'
    return (
      <div className="px-4">
        <ErrorNotice
          message={bodyFailure ? BODY_FAILURE[bodyFailure] : t('mail:bodyFetchFailed')}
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
          forceBlockRemoteImages={forceBlockRemoteImages}
          autoHeight
          onHeightChange={onHeightChange}
          onFocus={onFocus}
          onMailto={onMailto}
          onDocumentActions={actionItems?.setL1Items}
          onActionItemClick={onActionItemClick}
          banner={translation?.available ? (
            <FailureBoundary area="translation" onFailure={report} resetKey={summary.id}>
              <TranslationBar translation={translation} />
            </FailureBoundary>
          ) : undefined}
          translated={translation?.available && translation.status?.translation ? {
            target: translation.status.targetLanguage,
            version: translation.generation,
            showing: translation.translationVisible,
            onFailed: translation.failBody,
          } : null}
        />
      ) : (
        <div className="px-4 py-1 whitespace-pre-wrap break-words">{body.text || t('mail:bodyEmpty')}</div>
      )}
    </div>
  )
}
