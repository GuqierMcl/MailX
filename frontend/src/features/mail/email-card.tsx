import type { SwipeActions, SwipeVisual } from './inbox-swipe'
import { previewText } from './preview-text'
import { i18n, t } from '@/i18n'
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { useDraggable } from '@dnd-kit/react'
import { HugeiconsIcon } from '@hugeicons/react'
import { Archive03Icon, ArrowRight01Icon, Attachment01Icon, Cancel01Icon, Clock01Icon, Delete02Icon, FlashIcon, Layers01Icon, MailReply01Icon, StarIcon, Tick02Icon, Unarchive03Icon } from '@hugeicons/core-free-icons'
import type { Account, EmailRecipients, EmailSummary, ListDensity, MailboxLabel, MailCategoryDef, MailTag, PreviewLines, TagIndicatorStyle } from '@/generated/accounts'
import { categoryDisplayName, categoryIconElement } from './category-utils'
import { FailureBoundary } from '@/components/failure-boundary'
import { IconButton } from '@/components/icon-button'
import { cn } from '@/lib/utils'
import { displayName, formatFullTime, formatListTime, formatScheduledTime, recipientsLabel } from './format'
import { formatGroupedListTime, type DateGroup, type DateGroupBoundaries } from './date-groups'
import { useMinuteClock } from '@/features/now/visit'
import { EmailRowTags } from './tag-badge'
import { LocalOnlyMarker } from './local-only-marker'
import { OfflineReadyMarker } from './offline-ready-marker'
import { ResponseMarker } from './response-marker'
import { SenderAvatar } from './sender-avatar'
import { useContactDirectory, withContactName } from '@/features/contacts/contact-directory'
import { AccountAvatar } from '@/features/accounts/account-avatar'
import { AccountBar, AccountTag } from '@/features/accounts/account-mark'
import type { VerificationCodes } from './use-verification-codes'
import { VerificationCodeChip, VerificationCodeChipSpacer } from './verification-code-chip'
import type { HighlightTerm, SearchHighlightMap } from './search-highlight'
import { HighlightText, SnippetText } from './search-highlight-text'
import { MAIL_DRAG_TYPE, type MailDragData, type MailDragItem } from './folder-dnd'
import { rowMembers } from './use-list-selection'

const PREVIEW_CLAMP: Record<Exclude<PreviewLines, 'none'>, string> = {
  one: 'line-clamp-1',
  two: 'line-clamp-2',
  three: 'line-clamp-3',
}

const PREVIEW_HEIGHT: Record<Exclude<PreviewLines, 'none'>, string> = {
  one: 'h-4',
  two: 'h-8',
  three: 'h-12',
}

const BAR_HEIGHT: Record<ListDensity, string> = {
  compact: 'h-[56%]',
  default: 'h-[58%]',
  comfortable: 'h-[60%]',
}

const ROW_DENSITY: Record<ListDensity, {
  row: string
  content: string
  header: string
  avatar: string | undefined
  mailboxBadge: string
  actions: string
  groupArrow: string
}> = {
  compact: {
    row: 'py-1.5',
    content: 'gap-0.5',
    header: 'gap-0.5',
    avatar: 'size-7 [&_[data-slot=avatar-fallback]]:text-xs',
    mailboxBadge: 'size-[16px] text-[8px]',
    actions: 'top-1',
    groupArrow: 'bottom-1.5',
  },
  default: {
    row: 'py-2',
    content: 'gap-1',
    header: 'gap-0.5',
    avatar: undefined,
    mailboxBadge: 'size-[18px] text-[9px]',
    actions: 'top-1.5',
    groupArrow: 'bottom-2',
  },
  comfortable: {
    row: 'py-3',
    content: 'gap-2',
    header: 'gap-1',
    avatar: undefined,
    mailboxBadge: 'size-[18px] text-[9px]',
    actions: 'top-2.5',
    groupArrow: 'bottom-3',
  },
}

const ACTION_FADE_MS = 150
/** Anti-misclick guard: buttons of a freshly shown toolbar ignore the pointer this long so a click aimed at the row still opens it. */
const ACTION_ARM_MS = 200
/** Anti-misclick guard when a row shifts under a stationary pointer (e.g. after deleting or archiving the row above), preventing accidental double-click actions on the next message. */
export const SHIFT_ACTION_ARM_MS = 300
const QUICK_ACTION_CLASS = 'size-6 min-h-[24px] min-w-[24px] bg-transparent transition-colors hover:bg-transparent dark:hover:bg-transparent active:not-aria-[haspopup]:translate-y-0 [&_svg]:size-3.5'

export type RowHoverController = {
  enterFromShift: () => void
  enterFromIdle: () => void
  leaveFromShift: () => void
}

type EmailCardProps = {
  email: EmailSummary
  swipes?: SwipeActions
  leftSwipe?: SwipeVisual
  rightSwipe?: SwipeVisual
  sentView: boolean
  account: Account | null
  selected: boolean
  listDensity?: ListDensity
  previewLines: PreviewLines
  /** Show the check that marks a message whose complete original is on this device. */
  showOfflineMarker?: boolean
  /** How a multi-account view names the owning mailbox on each row. */
  mailboxLabel?: MailboxLabel
  /** How user mail tags appear on message rows. */
  tagIndicator?: TagIndicatorStyle
  index: number
  /** Zero-based position among emails, excluding date headings. */
  position?: number
  count: number
  timeLabel?: string
  /** What the row's timestamp shows; the label itself subscribes to the minute clock, so a new minute re-renders only the labels, never the list. */
  time?: RowTimeSpec
  dateGroupLabel?: string
  /** Resolved UI locale from the parent list, ensuring memoized cards update on language changes. */
  locale?: string
  /** Local midnight timestamp (changes once per day) so inline scheduled badges refresh across midnight. */
  todayStartMs?: number
  /** Vertical virtualizer offset in px; avoids allocating inline `style` objects in the list loop. */
  offsetY?: number
  style?: React.CSSProperties
  ref: React.Ref<HTMLDivElement>
  onFlag?: (email: EmailSummary, flag: 'read' | 'starred', wanted: boolean) => void
  onArchive?: (email: EmailSummary, archive: boolean) => void
  onUnsnooze?: (email: EmailSummary) => void
  snoozedView?: boolean
  onDelete?: (email: EmailSummary) => void
  onRemoveLocal?: (email: EmailSummary) => void
  canArchive?: (email: EmailSummary) => boolean
  /** Pre-evaluated archive eligibility for this row (avoids unstable `canArchive` closures in memoized lists). */
  canArchiveRow?: boolean
  verification?: VerificationCodes
  /** Per-row verification snapshot key so `MemoizedEmailCard` skips re-renders when another row's code resolves. */
  verificationToken?: string
  /** True once background preview fetching gave up on this row so `MemoizedEmailCard` drops the loading label. */
  previewGivenUp?: boolean
  /** Whether this list supports multi-select via clicking the sender avatar. */
  canSelect?: boolean
  /** The list is picking messages: rows toggle instead of opening, and quick actions step aside. */
  selectionMode?: boolean
  /** Whether this row is among the picked ones (selection mode only). */
  picked?: boolean
  /** The list's right-click menu is open for this row: keep the row lit while it is. */
  menuOpen?: boolean
  /** Shared ref indicating the parent list viewport is actively scrolling (suppresses synthetic pointer hover). */
  isScrollingRef?: React.RefObject<boolean>
  /** Registers this row's hover controller with the list for shift-under-pointer handoff. */
  registerHover?: (emailId: string, controller: RowHoverController | null) => void
  /** Tells the list this row is now hovered by the pointer at viewport coordinates. */
  onPointerHoverStart?: (emailId: string, point: { x: number; y: number }) => void
  /** Tells the list the pointer left this row. */
  onPointerHoverEnd?: (emailId: string) => void
  /** Local tags lookup for fixed-height row micro-pills. */
  tagsById?: ReadonlyMap<string, MailTag>
  /** Mail categories lookup for dynamic folded CategoryGroup icon/name/color rendering. */
  categoriesById?: ReadonlyMap<string, MailCategoryDef>
  /** When viewing a single tag view, hide that tag's own micro-pill on rows. */
  activeTagId?: string | null
  /** Pre-parsed search terms to highlight in-place on sender/recipient, subject, and preview. */
  highlightTerms?: readonly HighlightTerm[]
  highlightMap?: SearchHighlightMap
  /** Optional explicit drag payload (direct callers/tests); virtualized lists pass `canDrag` + `selectedDragItems`. */
  dragData?: MailDragData | null
  canDrag?: boolean
  selectedDragItems?: MailDragItem[]
  /** Stable click handler receiving `(email, intent)` for memoized lists. */
  onRowSelect?: (email: EmailSummary, intent: RowClick) => void
  /** A click on the row; Cmd/Ctrl asks to toggle it, Shift to pick the range up to it. */
  onSelect?: (intent: RowClick) => void
}

export type RowClick = { toggle: boolean; range: boolean }

/** A message row with its state slot and quick actions kept outside the main link. */
export function EmailCard({ email, swipes, leftSwipe, rightSwipe, sentView, account, selected: opened, listDensity = 'default', previewLines, showOfflineMarker = true, mailboxLabel = 'name', tagIndicator = 'dotAndName', index, position = index, count, timeLabel, time, dateGroupLabel, locale, todayStartMs, offsetY, style, ref, onFlag, onArchive, onUnsnooze, snoozedView = false, onDelete, onRemoveLocal, canArchive, canArchiveRow, verification, canSelect = false, selectionMode = false, picked = false, menuOpen = false, isScrollingRef, registerHover, onPointerHoverStart, onPointerHoverEnd, tagsById, categoriesById, activeTagId = null, highlightTerms, highlightMap, dragData, canDrag = false, selectedDragItems, onRowSelect, onSelect }: EmailCardProps) {
  const effectiveLocale = locale ?? i18n.resolvedLanguage ?? i18n.language ?? 'zh-CN'
  const contactDirectory = useContactDirectory()
  const density = ROW_DENSITY[listDensity]
  // While picking messages the opened-message highlight and the quick actions step aside.
  // A group row stands for a whole sender or category: it opens a list, never a message, so it has
  // no opened state, no quick actions and nothing to pick.
  const group = email.senderGroup
  const groupDisplayName = group
    ? (group.customName?.trim() || (group.senderName ? null : contactDirectory.nameFor(group.address)) || group.displayName?.trim() || displayName(email.from))
    : null
  const categoryGroup = email.categoryGroup ?? null
  const isGroup = Boolean(group || categoryGroup)
  const threadGroup = !isGroup ? (email.threadGroup ?? null) : null
  const resolvedFrom = withContactName(contactDirectory, email.from)
  // In a sent view the row is about who the mail went to. The avatar follows
  // the same person, so it never shows the account owner on every row.
  // In a non-sent collapsed conversation row, show the newest external counterpart's avatar.
  const counterpart = sentView
    ? withContactName(contactDirectory, email.to.addresses[0] ?? email.from)
    : group && groupDisplayName
      ? { name: groupDisplayName === group.address ? null : groupDisplayName, address: group.address }
      : threadGroup?.counterpart
        ? withContactName(contactDirectory, threadGroup.counterpart)
        : resolvedFrom
  const bundleUnread = categoryGroup ? categoryGroup.unread : group ? group.unread : 0
  const bundleTotal = categoryGroup ? categoryGroup.total : group ? group.total : 0
  const bundleCountText = isGroup
    ? (bundleUnread > 0 && bundleUnread < bundleTotal
      ? t('mail:bundleCountSplit', { unread: bundleUnread, total: bundleTotal })
      : bundleUnread > 0
        ? t('mail:senderGroupUnread', { count: bundleUnread })
        : t('mail:senderGroupCount', { count: bundleTotal }))
    : null
  const pickedThreadParticipants = threadGroup && !sentView
    ? (threadGroup.participants.length > 3
      ? [threadGroup.participants[0]!, ...threadGroup.participants.slice(-2)]
      : threadGroup.participants)
    : null
  const shownThreadParticipants = pickedThreadParticipants
    ? pickedThreadParticipants.map((participant, idx) => {
        const resolved = participant.isSelf
          ? null
          : withContactName(contactDirectory, { name: participant.name, address: participant.address })
        return {
          key: `${idx}:${participant.isSelf ? 'self' : participant.address.toLowerCase()}`,
          label: participant.isSelf ? t('mail:threadMe') : displayName(resolved!),
          hasUnread: participant.hasUnread,
        }
      })
    : null
  const hasMoreThreadParticipants = Boolean(
    threadGroup && shownThreadParticipants && threadGroup.participantCount > shownThreadParticipants.length,
  )
  const hasServerMember = threadGroup && threadGroup.members.length > 0
    ? threadGroup.members.some((member) => !member.localOnly)
    : !email.localOnly
  const rowLocalOnly = !hasServerMember && email.localOnly
  const avatarSelectable = canSelect && !isGroup
  const selected = opened && !selectionMode && !isGroup
  const canChangeFlags = !selectionMode && !isGroup && Boolean(onFlag) && hasServerMember
  const canChangeArchive = !selectionMode && !isGroup && !snoozedView && Boolean(
    hasServerMember && (canArchiveRow !== undefined ? canArchiveRow : (onArchive && canArchive?.(email))),
  )
  const canQuickUnsnooze = !selectionMode && !isGroup && snoozedView && Boolean(
    onUnsnooze
    && hasServerMember
    && (threadGroup && threadGroup.members.length > 0
      ? threadGroup.members.some((member) => Boolean(member.snoozed))
      : Boolean(email.snoozedUntil)),
  )
  const canDelete = !selectionMode && !isGroup && Boolean(onDelete) && hasServerMember
  const canRemoveLocal = !selectionMode && !isGroup && Boolean(onRemoveLocal) && rowLocalOnly
  const canShowCodeChip = !selectionMode && !isGroup && !email.localOnly && Boolean(verification)
  const hasOfflineMarker = showOfflineMarker && !isGroup && email.offlineState === 'offlineReady'
  const hasActions = canChangeFlags || canChangeArchive || canQuickUnsnooze || canDelete || canRemoveLocal
  const [actionsMounted, setActionsMounted] = useState(false)
  const [actionsVisible, setActionsVisible] = useState(false)
  const [actionsArmed, setActionsArmed] = useState(false)
  const [hoverOrigin, setHoverOrigin] = useState<'enter' | 'shift'>('enter')
  const wantsActionsVisible = useRef(false)
  const actionsMountedRef = useRef(false)
  const pointerHovered = useRef(false)
  const pointerDown = useRef(false)
  const keyboardFocus = useRef(false)
  const rowRef = useRef<HTMLDivElement | null>(null)
  const hideTimer = useRef<number | null>(null)
  const armTimer = useRef<number | null>(null)
  const draggedAt = useRef(0)
  const fromSelectionDrag = Boolean(selectionMode && picked)
  const effectiveDragData = useMemo<MailDragData | null>(() => {
    if (dragData !== undefined) return dragData
    if (!canDrag || isGroup) return null
    if (fromSelectionDrag) {
      if (!selectedDragItems || selectedDragItems.length === 0) return null
      return {
        kind: 'mail-item',
        email,
        items: selectedDragItems,
        label: selectedDragItems.length > 1
          ? t('mail:dragEmailsCount', { count: selectedDragItems.length })
          : (email.subject || t('mail:noSubject')),
        fromSelection: true,
      }
    }
    const dragItems = rowMembers(email).filter((member) => !member.localOnly)
    if (dragItems.length === 0) return null
    return {
      kind: 'mail-item',
      email,
      items: dragItems,
      label: dragItems.length > 1
        ? t('mail:dragEmailsCount', { count: dragItems.length })
        : (email.subject || t('mail:noSubject')),
      fromSelection: false,
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `effectiveLocale` refreshes localized drag labels
  }, [dragData, canDrag, isGroup, fromSelectionDrag, selectedDragItems, email, effectiveLocale])
  const scheduledNow = useMemo(
    () => (todayStartMs !== undefined ? new Date(todayStartMs) : undefined),
    [todayStartMs],
  )
  // A dnd-kit draggable is only registered while the row may actually be dragged:
  // the pointer is over it (or it is picked in selection mode). Mounting a screenful
  // of rows after a jump no longer pays for one draggable per row.
  const [dragArmed, setDragArmed] = useState(false)
  const [isDragging, setIsDragging] = useState(false)
  const armDrag = useCallback(() => { setDragArmed(true) }, [])
  useEffect(() => {
    if (fromSelectionDrag && selectedDragItems && selectedDragItems.length > 0) setDragArmed(true)
  }, [fromSelectionDrag, selectedDragItems])
  const setRowNode = useCallback((node: HTMLDivElement | null) => {
    rowRef.current = node
    if (typeof ref === 'function') ref(node)
    else if (ref) ref.current = node
  }, [ref])
  const rowStyle = useMemo<React.CSSProperties | undefined>(() => {
    if (offsetY === undefined) return style
    return style ? { ...style, transform: `translateY(${offsetY}px)` } : { transform: `translateY(${offsetY}px)` }
  }, [offsetY, style])
  const effectiveLeftSwipe = leftSwipe ?? swipes?.left
  const effectiveRightSwipe = rightSwipe ?? swipes?.right
  const triggerSelect = (intent: RowClick) => {
    if (onRowSelect) onRowSelect(email, intent)
    else onSelect?.(intent)
  }
  const clearHideTimer = () => {
    if (hideTimer.current !== null) {
      window.clearTimeout(hideTimer.current)
      hideTimer.current = null
    }
  }
  const clearArmTimer = () => {
    if (armTimer.current !== null) {
      window.clearTimeout(armTimer.current)
      armTimer.current = null
    }
  }
  const armAfter = (delayMs: number) => {
    clearArmTimer()
    setActionsArmed(false)
    armTimer.current = window.setTimeout(() => {
      armTimer.current = null
      setActionsArmed(true)
    }, delayMs)
  }
  const showActions = (origin: 'enter' | 'shift' = 'enter') => {
    if (!hasActions) return
    wantsActionsVisible.current = true
    clearHideTimer()
    if (actionsMountedRef.current) {
      setActionsVisible(true)
      // A row that just shifted under a stationary pointer must re-arm even if its
      // previous fade-out had not finished yet, so a fast double click stays safe.
      if (origin === 'shift') {
        setHoverOrigin('shift')
        armAfter(SHIFT_ACTION_ARM_MS)
      }
    } else {
      actionsMountedRef.current = true
      setHoverOrigin(origin)
      setActionsVisible(false)
      setActionsMounted(true)
      armAfter(origin === 'shift' ? SHIFT_ACTION_ARM_MS : ACTION_ARM_MS)
    }
  }
  const hideActions = () => {
    wantsActionsVisible.current = false
    setActionsVisible(false)
    clearHideTimer()
    if (!actionsMountedRef.current) return
    hideTimer.current = window.setTimeout(() => {
      clearArmTimer()
      actionsMountedRef.current = false
      setActionsArmed(false)
      setActionsMounted(false)
      hideTimer.current = null
    }, ACTION_FADE_MS)
  }
  const latestHover = useRef({ showActions, hideActions })
  useLayoutEffect(() => {
    latestHover.current = { showActions, hideActions }
  })
  useLayoutEffect(() => {
    if (!registerHover) return
    const controller: RowHoverController = {
      enterFromShift: () => {
        pointerHovered.current = true
        latestHover.current.showActions('shift')
      },
      enterFromIdle: () => {
        pointerHovered.current = true
        latestHover.current.showActions('enter')
      },
      leaveFromShift: () => {
        pointerHovered.current = false
        pointerDown.current = false
        if (!keyboardFocus.current || !rowRef.current?.contains(document.activeElement)) {
          latestHover.current.hideActions()
        }
      },
    }
    registerHover(email.id, controller)
    return () => { registerHover(email.id, null) }
  }, [email.id, registerHover])
  useLayoutEffect(() => {
    if (!isDragging) return
    pointerDown.current = false
    latestHover.current.hideActions()
    draggedAt.current = Date.now()
    return () => {
      draggedAt.current = Date.now()
    }
  }, [isDragging])
  useEffect(() => {
    if (!actionsMounted) return
    // Paint the transparent controls once before fading them in.
    let revealFrame = window.requestAnimationFrame(() => {
      revealFrame = window.requestAnimationFrame(() => {
        if (wantsActionsVisible.current) setActionsVisible(true)
      })
    })
    return () => window.cancelAnimationFrame(revealFrame)
  }, [actionsMounted])
  useEffect(() => () => {
    clearHideTimer()
    clearArmTimer()
  }, [])
  const actionVisibility = cn(
    'transition-opacity duration-150 ease-out motion-reduce:transition-none',
    actionsVisible ? 'opacity-100' : 'opacity-0',
  )
  const starButton = (
    <IconButton
      data-row-action
      label={email.isStarred ? t('mail:unstar') : t('mail:star')}
      aria-pressed={email.isStarred}
      className={cn(QUICK_ACTION_CLASS, email.isStarred && 'text-amber-500 hover:text-amber-500')}
      onClick={() => onFlag?.(email, 'starred', !email.isStarred)}
    >
      <HugeiconsIcon icon={StarIcon} fill={email.isStarred ? 'currentColor' : 'none'} />
    </IconButton>
  )
  const readButton = (
    <IconButton
      data-row-action
      label={email.isRead ? t('mail:markUnread') : t('mail:markRead')}
      className={cn(QUICK_ACTION_CLASS, 'text-foreground/50 hover:text-foreground/70')}
      onClick={() => onFlag?.(email, 'read', !email.isRead)}
    >
      {/* The reader's state ring: empty when read, with the blue dot when unread. */}
      <span aria-hidden className="flex size-3 items-center justify-center rounded-full border border-current">
        {!email.isRead && <span className="size-1.5 rounded-full bg-blue-500 dark:bg-blue-400" />}
      </span>
    </IconButton>
  )
  const archiveButton = (
    <IconButton
      data-row-action
      label={email.archived ? t('mail:unarchive') : t('mail:archive')}
      className={QUICK_ACTION_CLASS}
      onClick={() => onArchive?.(email, !email.archived)}
    >
      <HugeiconsIcon icon={email.archived ? Unarchive03Icon : Archive03Icon} />
    </IconButton>
  )
  const unsnoozeButton = (
    <IconButton
      data-row-action
      label={t('mail:unsnooze')}
      className={QUICK_ACTION_CLASS}
      onClick={() => onUnsnooze?.(email)}
    >
      <HugeiconsIcon icon={Cancel01Icon} />
    </IconButton>
  )
  // A starred message keeps a small star beside its subject, whatever the preview setting.
  const starMarker = email.isStarred && !isGroup && (
    <HugeiconsIcon icon={StarIcon} aria-label={t('mail:starred')} fill="currentColor" className="size-3.5 shrink-0 text-amber-500" />
  )
  const priorityMarker = email.isPriority && !email.isBlocked && !isGroup && (
    <HugeiconsIcon icon={FlashIcon} aria-label={t('mail:prioritySender')} className="size-3.5 shrink-0 text-amber-600/80 dark:text-amber-400/80" />
  )
  // In a view spanning accounts the owning mailbox is named after the sender,
  // shown as a leading vertical color bar, or marked by a badge on the avatar.
  const mailboxNameMode = account && (!isGroup || group?.subject) && mailboxLabel === 'name'
  const mailboxBar = account && (!isGroup || group?.subject) && mailboxLabel === 'bar'
  const mailboxBadge = account && (!isGroup || group?.subject) && mailboxLabel === 'icon'
  const mailboxName = `${account?.displayName ?? ''} <${account?.emailAddress ?? ''}>`
  const categoryDef = categoryGroup ? categoriesById?.get(categoryGroup.category) : undefined
  const categoryTitle = categoryGroup
    ? categoryDisplayName(categoryGroup.category, categoriesById)
    : null
  const categorySendersLine = categoryGroup && categoryGroup.senders.length > 0
    ? categoryGroup.senders.join(t('mail:categorySenderSeparator'))
    : null
  const categoryPreviewLine = categoryGroup
    ? [email.subject || t('mail:noSubject'), previewText(email)].filter(Boolean).join(' — ')
    : null
  const rawDateTime = snoozedView && email.snoozedUntil ? email.snoozedUntil : email.receivedAt
  const fullTimeTitle = useMemo(() => formatFullTime(rawDateTime, effectiveLocale), [rawDateTime, effectiveLocale])
  const hideTime = hasActions && actionsVisible
  return (
    <div
      ref={setRowNode}
      role="listitem"
      aria-setsize={count}
      aria-posinset={position + 1}
      aria-current={selected ? 'true' : undefined}
      data-index={index}
      data-swipe-id={effectiveLeftSwipe || effectiveRightSwipe ? email.id : undefined}
      data-swipe-left={effectiveLeftSwipe?.label}
      data-swipe-right={effectiveRightSwipe?.label}
      style={rowStyle}
      onMouseEnter={(event) => {
        const scrolling = Boolean(isScrollingRef?.current)
        onPointerHoverStart?.(email.id, { x: event.clientX, y: event.clientY })
        if (effectiveDragData) armDrag()
        if (scrolling) return
        pointerHovered.current = true
        showActions('enter')
      }}
      onMouseMove={(event) => {
        if (isScrollingRef?.current) {
          onPointerHoverStart?.(email.id, { x: event.clientX, y: event.clientY })
          return
        }
        if (!pointerHovered.current) {
          pointerHovered.current = true
          onPointerHoverStart?.(email.id, { x: event.clientX, y: event.clientY })
          showActions('enter')
        }
      }}
      onMouseLeave={(event) => {
        pointerHovered.current = false
        pointerDown.current = false
        onPointerHoverEnd?.(email.id)
        if (!keyboardFocus.current || !event.currentTarget.contains(document.activeElement)) hideActions()
      }}
      onPointerDownCapture={() => {
        pointerDown.current = true
        keyboardFocus.current = false
      }}
      onPointerUpCapture={() => { pointerDown.current = false }}
      onPointerCancelCapture={() => { pointerDown.current = false }}
      onFocusCapture={() => {
        // A pointer click leaves DOM focus behind, but only keyboard focus
        // should keep quick actions open once the pointer leaves the row.
        keyboardFocus.current = !pointerDown.current
        showActions('enter')
      }}
      onKeyDownCapture={() => {
        keyboardFocus.current = true
        showActions('enter')
      }}
      onBlur={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
          keyboardFocus.current = false
          pointerDown.current = false
          if (!pointerHovered.current) hideActions()
        }
      }}
      onMouseDown={(event) => {
        // Shift+click picks a range; it must not also select the text in between.
        if (event.shiftKey) event.preventDefault()
      }}
      onClickCapture={(event) => {
        // Swallow stray clicks fired immediately after a drag ends or is Escape-canceled.
        if (isDragging || Date.now() - draggedAt.current < 250) {
          event.preventDefault()
          event.stopPropagation()
        }
      }}
      onClick={(event) => {
        if ((event.target as HTMLElement).closest('[data-row-action]')) return
        triggerSelect({ toggle: event.metaKey || event.ctrlKey, range: event.shiftKey })
      }}
      data-picked={selectionMode && !isGroup && picked ? '' : undefined}
      data-dragging={isDragging ? '' : undefined}
      data-menu-open={menuOpen ? '' : undefined}
      data-sender-group={group ? '' : undefined}
      data-category-group={categoryGroup ? categoryGroup.category : undefined}
      data-thread-group={threadGroup ? '' : undefined}
      data-density={listDensity}
      className={cn(
        'mail-row group/row absolute inset-x-3 cursor-pointer rounded-lg text-left text-sm transition-colors focus-within:bg-foreground/5',
        selectionMode && !isGroup
          ? 'mail-pick has-focus-visible:outline-2 has-focus-visible:outline-ring has-focus-visible:-outline-offset-1'
          : 'hover:bg-foreground/5',
        menuOpen && 'bg-foreground/5',
        selected && 'mail-selected',
        isDragging && 'opacity-55',
      )}
    >
      {dragArmed && effectiveDragData && (
        <RowDragArm
          id={`mail-drag:${email.id}`}
          data={effectiveDragData}
          nodeRef={rowRef}
          onDraggingChange={setIsDragging}
        />
      )}
      {effectiveLeftSwipe && (
        <button type="button" inert data-row-action data-swipe-hint="left" data-destructive={effectiveLeftSwipe.destructive || undefined}
          className="mail-swipe-hint absolute inset-0 items-center">
          <span className="flex w-[88px] flex-col items-center gap-0.5 text-xs font-medium">
            <HugeiconsIcon icon={effectiveLeftSwipe.icon} className="size-4" />{t(effectiveLeftSwipe.label)}
          </span>
        </button>
      )}
      {effectiveRightSwipe && (
        <button type="button" inert data-row-action data-swipe-hint="right" data-destructive={effectiveRightSwipe.destructive || undefined}
          className="mail-swipe-hint absolute inset-0 items-center">
          <span className="flex w-[88px] flex-col items-center gap-0.5 text-xs font-medium">
            <HugeiconsIcon icon={effectiveRightSwipe.icon} className="size-4" />{t(effectiveRightSwipe.label)}
          </span>
        </button>
      )}
      <div className={cn('mail-row-surface relative flex items-center gap-1 rounded-[inherit] pr-3', mailboxBar && account.color ? 'pl-1.5' : 'pl-1', density.row)}>
        {mailboxBar && account.color && (
          <AccountBar
            data-slot="mailbox-bar"
            color={account.color}
            title={mailboxName}
            className={cn(
              'pointer-events-none absolute top-1/2 w-[3px] -translate-y-1/2',
              BAR_HEIGHT[listDensity],
              selectionMode ? 'left-1' : 'left-0.5',
            )}
          />
        )}
        <span className="group/avatar-slot relative order-2 mr-2 shrink-0">
          {avatarSelectable && !selectionMode ? (
            <button
              type="button"
              tabIndex={-1}
              data-row-action
              data-slot="email-avatar-select"
              aria-label={t('mail:selectMessage')}
              onMouseDown={(event) => {
                // Keep pointer clicks from leaving sticky DOM focus on a tabIndex=-1 button,
                // and prevent Shift+click from selecting list text.
                event.preventDefault()
              }}
              onClick={(event) => {
                event.stopPropagation()
                triggerSelect({ toggle: true, range: event.shiftKey })
              }}
              className="mail-avatar-select group/avatar-pick relative block cursor-pointer rounded-full outline-none"
            >
              <SenderAvatar sender={counterpart} accountId={email.accountId} className={density.avatar} />
              <span
                aria-hidden
                data-slot="email-avatar-check"
                className="mail-avatar-check mail-avatar-check-idle pointer-events-none absolute inset-0 flex scale-90 items-center justify-center rounded-full opacity-0 group-hover/avatar-pick:scale-100 group-hover/avatar-pick:opacity-100"
              >
                <HugeiconsIcon icon={Tick02Icon} strokeWidth={2.75} className="size-4" />
              </span>
            </button>
          ) : avatarSelectable ? (
            // In selection mode, the main row button already carries the single `checkbox`
            // role and row click handler; keep the avatar visual-only so screen readers do
            // not encounter two duplicate toggle controls per row.
            <span
              data-slot="email-avatar-select"
              title={picked ? t('mail:deselectMessage') : t('mail:selectMessage')}
              className="mail-avatar-select group/avatar-pick relative block cursor-pointer rounded-full"
            >
              <SenderAvatar sender={counterpart} accountId={email.accountId} className={density.avatar} />
              <span
                aria-hidden
                data-slot="email-avatar-check"
                className={cn(
                  'mail-avatar-check pointer-events-none absolute inset-0 flex items-center justify-center rounded-full',
                  picked
                    ? 'mail-avatar-check-picked scale-100 opacity-100'
                    : 'mail-avatar-check-idle scale-90 opacity-0 group-hover/avatar-pick:scale-100 group-hover/avatar-pick:opacity-100',
                )}
              >
                <HugeiconsIcon icon={Tick02Icon} strokeWidth={2.75} className="size-4" />
              </span>
            </span>
          ) : categoryGroup ? (
            <span
              aria-hidden
              data-slot="category-group-icon"
              style={categoryDef ? { backgroundColor: `${categoryDef.color}1e`, color: categoryDef.color } : undefined}
              className={cn(
                'flex items-center justify-center rounded-full',
                listDensity === 'compact' ? 'size-7' : 'size-8',
                !categoryDef && (categoryGroup.category === 'notifications'
                  ? 'bg-blue-500/12 text-blue-600 dark:bg-blue-400/15 dark:text-blue-400'
                  : 'bg-emerald-500/12 text-emerald-700 dark:bg-emerald-400/15 dark:text-emerald-400'),
              )}
            >
              <HugeiconsIcon
                icon={categoryIconElement(categoryDef?.icon ?? (categoryGroup.category === 'notifications' ? 'notification' : categoryGroup.category === 'newsletters' ? 'news' : 'folder'))}
                className="size-4"
              />
            </span>
          ) : (
            <span className="relative block">
              {group && (
                <span
                  aria-hidden
                  data-slot="bundle-avatar-stack"
                  className={cn(
                    'pointer-events-none absolute -top-0.5 -right-1 rounded-full bg-foreground/[0.08] ring-2 ring-(--row-backing) dark:bg-white/[0.12]',
                    listDensity === 'compact' ? 'size-7' : 'size-8',
                  )}
                />
              )}
              <SenderAvatar sender={counterpart} accountId={email.accountId} className={cn(group && 'relative', density.avatar)} />
            </span>
          )}
          {mailboxBadge && account && (
            <span
              role="img"
              data-slot="email-mailbox-badge"
              aria-label={t('mail:mailboxLabel', { name: mailboxName })}
              title={mailboxName}
              className={cn(
                'row-backing pointer-events-none absolute -right-1 -bottom-1 inline-flex items-center justify-center rounded-full p-px transition-opacity duration-150 motion-reduce:transition-none',
                selectionMode && picked ? 'opacity-0' : avatarSelectable && 'group-hover/avatar-slot:opacity-0',
              )}
            >
              <AccountAvatar accountId={account.id} displayName={account.displayName} color={account.color} providerId={account.providerId} useProviderIcon={account.useProviderIcon} icon={account.icon} className={density.mailboxBadge} />
            </span>
          )}
        </span>
        <div className={cn('order-3 relative flex min-w-0 flex-1 flex-col items-start', density.content)}>
          <button
            type="button"
            data-email-id={isGroup ? undefined : email.id}
            role={selectionMode && !isGroup ? 'checkbox' : undefined}
            aria-checked={selectionMode && !isGroup ? picked : undefined}
            aria-description={dateGroupLabel}
            aria-label={categoryGroup
              ? t(categoryGroup.unread > 0 ? 'mail:categoryGroupLabelUnread' : 'mail:categoryGroupLabel', {
                  name: categoryTitle,
                  total: categoryGroup.total,
                  unread: categoryGroup.unread,
                })
              : group
                ? t(group.unread > 0 ? 'mail:senderGroupLabelUnread' : 'mail:senderGroupLabel', { name: [groupDisplayName ?? displayName(email.from), group.subject].filter(Boolean).join(' · '), total: group.total, unread: group.unread })
                : undefined}
            className={cn('flex w-full min-w-0 flex-col text-left outline-none', density.header)}
          >
            {(mailboxBar || mailboxBadge) && <span className="sr-only">{t('mail:mailboxLabel', { name: mailboxName })}</span>}
            <div className={cn('flex items-center gap-2', (!mailboxNameMode || rowLocalOnly || email.archived) ? 'pr-16' : 'pr-1')}>
              {/* Sender first; in cross-account name mode, sender + mailbox flow as one
                  stream that fades smoothly under the right-hand timestamp (matching .row-actions). */}
              <span className={cn('flex min-w-0 flex-1 items-center gap-1.5', mailboxNameMode && 'overflow-hidden whitespace-nowrap')}>
                <span className={cn(
                  isGroup
                    ? (bundleUnread > 0 ? 'font-medium' : 'font-normal')
                    : 'font-normal',
                  mailboxNameMode ? 'shrink-0' : 'min-w-0 shrink truncate',
                )}>
                  {categoryTitle
                    ? categoryTitle
                    : sentView
                      ? <HighlightedRecipients to={email.to} terms={highlightMap ? highlightMap.recipient : highlightTerms} />
                      : shownThreadParticipants && shownThreadParticipants.length > 0
                        ? (
                          <span data-slot="thread-participants">
                            {shownThreadParticipants.map((participant, idx) => (
                              <span key={participant.key}>
                                {idx > 0 && <span className="text-muted-foreground">{t('mail:threadParticipantSeparator')}</span>}
                                {hasMoreThreadParticipants && shownThreadParticipants.length > 1 && idx === 1 && (
                                  <span className="text-muted-foreground">…{t('mail:threadParticipantSeparator')}</span>
                                )}
                                <span className={cn(participant.hasUnread && 'font-medium text-foreground')}>
                                  {participant.label}
                                </span>
                              </span>
                            ))}
                            {hasMoreThreadParticipants && shownThreadParticipants.length <= 1 && (
                              <span className="text-muted-foreground">{t('mail:threadParticipantSeparator')}…</span>
                            )}
                          </span>
                        )
                        : <HighlightText text={groupDisplayName ?? displayName(resolvedFrom)} terms={highlightMap ? highlightMap.sender : highlightTerms} />}
                </span>
                {isGroup && bundleCountText && (
                  <span
                    data-slot="bundle-count-pill"
                    className={cn(
                      'inline-flex shrink-0 items-center gap-1 rounded-full px-1.5 py-px text-[11px] leading-4 tabular-nums',
                      bundleUnread > 0
                        ? 'bg-blue-500/12 font-medium text-blue-600 dark:bg-blue-400/15 dark:text-blue-400'
                        : 'bg-foreground/[0.06] text-muted-foreground dark:bg-white/[0.08]',
                    )}
                  >
                    <HugeiconsIcon icon={Layers01Icon} aria-hidden="true" className="size-3 shrink-0" />
                    <span>{bundleCountText}</span>
                  </span>
                )}
                {threadGroup && (
                  <span
                    data-slot="thread-count-badge"
                    aria-label={t('mail:threadGroupBadgeLabel', { count: threadGroup.total })}
                    className={cn(
                      'inline-flex shrink-0 items-center justify-center rounded-[5px] px-1.5 py-px text-[11px] leading-4 tabular-nums',
                      threadGroup.unread > 0
                        ? 'bg-blue-500/12 font-medium text-blue-600 dark:bg-blue-400/15 dark:text-blue-400'
                        : 'bg-foreground/[0.06] text-muted-foreground dark:bg-white/[0.08]',
                    )}
                  >
                    {threadGroup.total}
                  </span>
                )}
                {mailboxNameMode && (
                  <AccountTag
                    name={account.displayName}
                    color={account.color}
                    title={mailboxName}
                    variant="inline"
                    className="shrink-0"
                  />
                )}
              </span>
              {rowLocalOnly && !isGroup && <LocalOnlyMarker className="shrink-0" />}
              {email.archived && !isGroup && <span className="shrink-0 text-xs text-muted-foreground">{t('mail:archivedMarker')}</span>}
              {email.snoozePending && !isGroup && (
                <span
                  data-slot="snooze-awakened-badge"
                  className="inline-flex shrink-0 items-center gap-1 rounded-sm bg-amber-500/12 px-1.5 py-0.5 text-[0.6875rem] font-medium text-amber-700 dark:text-amber-400"
                >
                  <HugeiconsIcon icon={Clock01Icon} className="size-3" aria-hidden="true" />
                  <span>{t('mail:snoozeAwakenedBadge')}</span>
                </span>
              )}
              {email.watchReplyPending && !isGroup && (
                <span
                  data-slot="watch-reply-due-badge"
                  className="inline-flex shrink-0 items-center gap-1 rounded-sm bg-amber-500/12 px-1.5 py-0.5 text-[0.6875rem] font-medium text-amber-700 dark:text-amber-400"
                >
                  <HugeiconsIcon icon={MailReply01Icon} className="size-3" aria-hidden="true" />
                  <span>{t('mail:watchReplyDueBadge')}</span>
                </span>
              )}
              {email.snoozedUntil && !snoozedView && !isGroup && (
                <span className="inline-flex shrink-0 items-center gap-1 text-xs text-primary tabular-nums">
                  <HugeiconsIcon icon={Clock01Icon} className="size-3" aria-hidden="true" />
                  <span>{formatScheduledTime(new Date(email.snoozedUntil), scheduledNow)}</span>
                </span>
              )}
              {email.watchReplyUntil && !email.watchReplyPending && !isGroup && (
                <span
                  data-slot="watch-reply-active-badge"
                  className="inline-flex shrink-0 items-center gap-1 text-xs text-amber-700/85 dark:text-amber-400/85 tabular-nums"
                >
                  <HugeiconsIcon icon={MailReply01Icon} className="size-3" aria-hidden="true" />
                  <span>{formatScheduledTime(new Date(email.watchReplyUntil), scheduledNow)}</span>
                </span>
              )}
            </div>
            {/* The blue dot is the only visual read-state marker in the row. */}
            <div data-slot="email-subject-row" className="flex min-w-0 items-center gap-1.5 text-xs text-foreground/75">
              {!isGroup && !rowLocalOnly && ((!(sentView && threadGroup) && email.isReplied) || email.isForwarded) && (
                <ResponseMarker isReplied={!(sentView && threadGroup) && email.isReplied} isForwarded={email.isForwarded} />
              )}
              {priorityMarker}
              {starMarker}
              {!isGroup && <EmailRowTags tagIds={email.tagIds} tagsById={tagsById} activeTagId={activeTagId} style={tagIndicator} />}
              <span className="min-w-0 truncate">
                {categoryGroup
                  ? categorySendersLine
                    ? previewLines === 'none'
                      ? `${categorySendersLine} · ${email.subject || t('mail:noSubject')}`
                      : categorySendersLine
                    : (email.subject || t('mail:noSubject'))
                  : email.subject
                    ? <HighlightText text={email.subject} terms={highlightMap ? highlightMap.subject : highlightTerms} />
                    : t('mail:noSubject')}
              </span>
              {!categoryGroup && email.hasAttachment && (
                <HugeiconsIcon icon={Attachment01Icon} aria-label={t('mail:hasAttachment')} className="size-3.5 shrink-0 text-muted-foreground" />
              )}
              {previewLines === 'none' && canShowCodeChip && verification && (
                <FailureBoundary area="verificationCode" resetKey={email.id}>
                  <VerificationCodeChipSpacer emailId={email.id} verification={verification} />
                </FailureBoundary>
              )}
              {hasOfflineMarker && (
                <OfflineReadyMarker className="ml-auto shrink-0 peer-data-[slot=email-verification-chip-spacer]:ml-0" />
              )}
            </div>
          </button>
          {previewLines === 'none' && canShowCodeChip && verification && (
            <FailureBoundary area="verificationCode" onFailure={verification.reportFailure} resetKey={email.id}>
              <VerificationCodeChip
                emailId={email.id}
                isRead={email.isRead}
                selected={selected}
                armDelayMs={ACTION_ARM_MS}
                verification={verification}
                className={cn('absolute bottom-0', hasOfflineMarker ? 'right-5' : 'right-0')}
              />
            </FailureBoundary>
          )}
          {/* The slot is always reserved, even without a preview, so every row has one height. */}
          {previewLines !== 'none' && (
            <p
              data-slot="email-preview-row"
              className={cn(PREVIEW_CLAMP[previewLines], PREVIEW_HEIGHT[previewLines], 'w-full overflow-hidden text-xs text-muted-foreground')}
            >
              {canShowCodeChip && verification && (
                <FailureBoundary area="verificationCode" onFailure={verification.reportFailure} resetKey={email.id}>
                  <VerificationCodeChip
                    emailId={email.id}
                    isRead={email.isRead}
                    selected={selected}
                    armDelayMs={ACTION_ARM_MS}
                    verification={verification}
                    className="mr-1.5 align-top"
                  />
                </FailureBoundary>
              )}
              {categoryGroup
                ? categoryPreviewLine
                : email.matchSnippet && email.matchSnippet.length > 0
                  ? <SnippetText segments={email.matchSnippet} previewLines={previewLines} />
                  : (email.bodyState === 'ready' || email.previewState === 'ready')
                    ? <HighlightText text={email.preview} terms={highlightMap ? highlightMap.body : highlightTerms} previewLines={previewLines} />
                    : previewText(email)}
            </p>
          )}
        </div>
        {/* A fixed narrow strip, the same on every row so the dots line up. */}
        <div data-slot="email-state" className="order-1 flex w-3 shrink-0 items-center justify-center">
          {(categoryGroup ? categoryGroup.unread > 0 : group ? group.unread > 0 : !email.isRead) && (
            <span role="img" aria-label={t('mail:unread')} className="pointer-events-none size-2 rounded-full bg-blue-500 dark:bg-blue-400" />
          )}
        </div>
        {/* Out-of-flow flex children ignore `order` in Blink (CSS Flexbox §4.1), so
            an explicit `z-10` keeps the timestamp and quick actions painted and hit-tested
            above the `order-3 relative` content column on Windows WebView2 as well as macOS. */}
        <div data-slot="email-top-right" className={cn('absolute right-3 z-10 flex h-6 items-center justify-end', density.actions)}>
          <time
            dateTime={rawDateTime}
            title={fullTimeTitle}
            aria-hidden={hideTime || undefined}
            className={cn(
              'row-backing row-time pointer-events-none relative flex h-full shrink-0 items-center gap-1 pl-1.5 text-xs tabular-nums transition-opacity duration-150 ease-out motion-reduce:transition-none',
              hideTime ? 'opacity-0' : 'opacity-100',
              snoozedView && email.snoozedUntil ? 'text-primary' : selected ? 'text-foreground' : 'text-muted-foreground',
            )}
          >
            {snoozedView && email.snoozedUntil && <HugeiconsIcon icon={Clock01Icon} className="size-3" aria-hidden="true" />}
            {timeLabel ?? (time ? <RowTimeLabel spec={time} /> : formatListTime(email.receivedAt))}
            {isGroup && (
              <HugeiconsIcon
                icon={ArrowRight01Icon}
                data-slot="bundle-chevron"
                aria-hidden="true"
                className="size-3.5 shrink-0 text-muted-foreground/80"
              />
            )}
          </time>
          {hasActions && actionsMounted && (
            <div
              data-slot="email-quick-actions"
              data-row-action={hoverOrigin === 'shift' && !actionsArmed ? '' : undefined}
              data-armed={actionsArmed ? '' : undefined}
              onClickCapture={(event) => {
                if (!actionsArmed && hoverOrigin === 'shift' && event.detail > 0) {
                  event.preventDefault()
                  event.stopPropagation()
                }
              }}
              className={cn(
                'row-backing row-actions absolute right-0 flex h-6 items-center',
                // Until armed, an ordinary hover lets clicks fall through to the row; a row
                // that shifted under a stationary pointer absorbs toolbar clicks instead so
                // a double click neither acts on nor opens the next message.
                !actionsArmed && (hoverOrigin === 'shift' ? '[&>*]:pointer-events-none' : 'pointer-events-none'),
                actionVisibility,
              )}
            >
              {canChangeFlags && starButton}
              {canChangeFlags && readButton}
              {canChangeArchive && archiveButton}
              {canQuickUnsnooze && unsnoozeButton}
              {canDelete && (
                <IconButton
                  data-row-action
                  label={t('mail:delete')}
                  className={cn(QUICK_ACTION_CLASS, 'ml-2 text-destructive hover:text-destructive')}
                  onClick={() => onDelete?.(email)}
                >
                  <HugeiconsIcon icon={Delete02Icon} />
                </IconButton>
              )}
              {canRemoveLocal && (
                <IconButton
                  data-row-action
                  label={t('mail:removeLocalCopy')}
                  className={cn(QUICK_ACTION_CLASS, 'ml-2 text-destructive hover:text-destructive')}
                  onClick={() => onRemoveLocal?.(email)}
                >
                  <HugeiconsIcon icon={Delete02Icon} />
                </IconButton>
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  )
}

/** Highlights only the actual recipient name inside the localized sent-row label (never "致：" / "To:" / "无收件人"). */
function HighlightedRecipients({ to, terms }: { to: EmailRecipients; terms?: readonly HighlightTerm[] }) {
  const contactDirectory = useContactDirectory()
  const first = to.addresses[0]
  const effectiveTo: EmailRecipients = first
    ? { ...to, addresses: [withContactName(contactDirectory, first), ...to.addresses.slice(1)] }
    : to
  if (!first || !terms || terms.length === 0) return <>{recipientsLabel(effectiveTo)}</>
  const name = displayName(effectiveTo.addresses[0])
  const sentinel = '\0'
  const template = to.total > 1
    ? t('mail:toRecipientsMany', { name: sentinel, count: to.total })
    : t('mail:toRecipient', { name: sentinel })
  const splitAt = template.indexOf(sentinel)
  if (splitAt < 0) return <>{recipientsLabel(effectiveTo)}</>
  const prefix = template.slice(0, splitAt)
  const suffix = template.slice(splitAt + sentinel.length)
  return (
    <>
      {prefix}
      <HighlightText text={name} terms={terms} />
      {suffix}
    </>
  )
}

/**
 * Shallow-compares every prop via `Object.is` except `verification` when the parent
 * supplies a per-row `verificationToken`: that way a verification code resolving for
 * one email only re-renders that row, while still updating if the verification addon
 * remounts (`copy` / `reportFailure` identity changes) or any future prop is added.
 */
/** How one row's timestamp is derived; the "now" part is read inside `RowTimeLabel`. */
export type RowTimeSpec =
  | { kind: 'scheduled'; at: number }
  | { kind: 'grouped'; at: number; group: DateGroup; boundaries: DateGroupBoundaries; locale: string }
  | { kind: 'list'; at: number }

/**
 * The only subscriber to the minute clock inside a row. Only this span is
 * re-rendered when the minute turns, and its memoized EmailCard stays put.
 */
function RowTimeLabel({ spec }: { spec: RowTimeSpec }) {
  const now = new Date(useMinuteClock())
  if (spec.kind === 'scheduled') return <>{formatScheduledTime(new Date(spec.at), now)}</>
  if (spec.kind === 'grouped') return <>{formatGroupedListTime(new Date(spec.at).toISOString(), spec.group, spec.boundaries, spec.locale, now)}</>
  return <>{formatListTime(new Date(spec.at).toISOString(), now)}</>
}

function areEmailCardPropsEqual(prev: EmailCardProps, next: EmailCardProps): boolean {
  const prevKeys = Object.keys(prev) as Array<keyof EmailCardProps>
  const nextKeys = Object.keys(next) as Array<keyof EmailCardProps>
  if (prevKeys.length !== nextKeys.length) return false
  const useVerificationToken = prev.verificationToken !== undefined || next.verificationToken !== undefined
  for (const key of prevKeys) {
    if (!(key in next)) return false
    if (key === 'verification' && useVerificationToken) {
      if (
        Boolean(prev.verification) !== Boolean(next.verification)
        || prev.verification?.copy !== next.verification?.copy
        || prev.verification?.reportFailure !== next.verification?.reportFailure
      ) {
        return false
      }
      continue
    }
    if (!Object.is(prev[key], next[key])) return false
  }
  return true
}

/**
 * The dnd-kit registration for one row. Mounted only while the row is armed for
 * dragging (pointer over it or picked), so idle rows carry no draggable instance
 * or deep-signal subscription at all.
 */
function RowDragArm({ id, data, nodeRef, onDraggingChange }: {
  id: string
  data: MailDragData
  nodeRef: React.RefObject<HTMLDivElement | null>
  onDraggingChange: (dragging: boolean) => void
}) {
  const { ref, isDragging } = useDraggable<MailDragData>({ id, type: MAIL_DRAG_TYPE, data })
  useLayoutEffect(() => {
    ref(nodeRef.current)
    return () => { ref(null) }
  }, [ref, nodeRef])
  useEffect(() => {
    onDraggingChange(isDragging)
  }, [isDragging, onDraggingChange])
  return null
}

/** Memoized row used by `VirtualRows` so scrolling skips re-rendering unchanged cards. */
export const MemoizedEmailCard = memo(EmailCard, areEmailCardPropsEqual)
