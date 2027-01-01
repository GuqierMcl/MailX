import { Fragment, memo, useCallback, useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { ContextMenu as ContextMenuPrimitive } from '@base-ui/react/context-menu'
import { defaultRangeExtractor, useVirtualizer, type Range, type Virtualizer } from '@tanstack/react-virtual'
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Archive03Icon,
  ArrowDown01Icon,
  ArrowLeft01Icon,
  Cancel01Icon,
  CheckmarkSquare02Icon,
  Delete02Icon,
  FilterHorizontalIcon,
  FilterIcon,
  FlashIcon,
  InboxIcon,
  Layers01Icon,
  LeftToRightListBulletIcon,
  Mail01Icon,
  MailOpen01Icon,
  MoreHorizontalIcon,
  Search01Icon,
  Settings01Icon,
} from '@hugeicons/core-free-icons'
import type { Account, EmailSummary, InboxView, ListDensity, MailboxLabel, MailCategory, MailCategoryDef, MailTag, PreviewLines, ReminderViewFilter, TagIndicatorStyle, WeekStartsOn } from '@/generated/accounts'
import { IconButton } from '@/components/icon-button'
import { Button } from '@/components/ui/button'
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Switch } from '@/components/ui/switch'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { ScrollArea } from '@/components/ui/scroll-area'
import { Skeleton } from '@/components/ui/skeleton'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { useDelayedFlag } from '@/hooks/use-delayed-flag'
import { anchorContextMenuAt } from '@/lib/context-menu-anchor'
import { cn } from '@/lib/utils'
import { dateGroupBoundaries, emailDateGroup, type DateGroup } from './date-groups'
import { effectiveInboxTime } from './snooze-presets'
import { resolveSwipeAction, resolveSwipeVisual, useInboxSwipe, type InboxSwipe, type SwipeVisualCapabilities } from './inbox-swipe'
import { MemoizedEmailCard, type RowClick, type RowHoverController, type RowTimeSpec } from './email-card'
import { categoryIconElement } from './category-utils'
import { InboxViewCards } from './inbox-view-picker'
import { SplitInboxBar, type SplitInboxBarProps } from './split-inbox-bar'
import { useBodyWarmup } from './use-body-warmup'
import type { MailDragItem } from './folder-dnd'
import { parseMailSearchHighlights, type SearchHighlightMap } from './search-highlight'
import type { MailSearchQuery } from './date-search'
import { hasActiveMailSearch, mailSearchSearchesBody } from './search-operators'
import { AccountScopeSubtitle, type AccountScopeControl } from './account-scope-subtitle'
import { EmailContextMenuContent } from './email-context-menu'
import type { EmailMenuCallbacks, MoveMenu, RespondKind } from './email-menu-actions'
import { SelectionHeader, type SelectionActions } from './selection-header'
import { TagDot } from './tag-badge'
import { escapeBelongsToSomethingElse } from './use-close-on-escape'
import { useLocalDate } from './use-local-date'
import { isRowPicked, type ListSelection } from './use-list-selection'
import { isGivenUp, useGaveUpVersion } from './preview-gave-up'
import { usePreviewRequests } from './use-preview-requests'
import { readyVerificationCode, type VerificationCodes, type VerificationTarget } from './use-verification-codes'
import type { OpenIntent } from '@/features/outbox/use-compose'

export type ListFilter = 'all' | 'unread' | 'priority'

export type ListSyncStatus = {
  phase: 'waiting' | 'syncing' | 'idle' | 'failed'
  failure: string | null
  windowCapped: boolean
}

/** Shown in the header while the list holds one sender's mail (the contact view). */
export type ContactHeading = {
  folderGroup?: boolean
  subject?: string | null
  name: string | null
  address: string
  senderName?: string | null
  /** The view this one returns to, e.g. "收件箱". */
  backTitle: string
  onBack: () => void
}

/** Shown in the header while drilled into a Focused Inbox category sub-view. */
export type CategoryHeading = {
  category: MailCategory
  categoryDef?: MailCategoryDef | null
  title: string
  backTitle: string
  unreadCount: number
  countsKnown?: boolean
  onBack: () => void
  onMarkAllRead?: () => void
  onArchiveAll?: () => void
}

/** Header switcher for choosing the Inbox list presentation mode. */
export type InboxViewControl = {
  value: InboxView
  onChange: (value: InboxView) => void
  groupConversations?: {
    checked: boolean
    onChange: (checked: boolean) => void
  }
  autoGroupSenders?: {
    checked: boolean
    onChange: (checked: boolean) => void
  }
  onOpenSettings?: () => void
}

type SearchableDateGroup = Exclude<DateGroup, 'future'>

export type HistoryCoveragePrompt = {
  syncedAfter: string | null
  historyReachedEnd: boolean
  canLoadOlder: boolean
  loadingOlder?: boolean
  loadOlderError?: string | null
  onLoadOlder?: () => void
  onAdjustSyncRange?: () => void
}

type EmailListProps = Pick<
  EmailMenuCallbacks,
  | 'onViewContact'
  | 'onAggregate'
  | 'onRenameAggregation'
  | 'onGroupMode'
  | 'onSubjectAction'
  | 'isAggregated'
  | 'onSetPriority'
  | 'isPriority'
  | 'onBlockSender'
  | 'onUnblockSender'
  | 'isBlocked'
  | 'isOwnSender'
  | 'categories'
  | 'getSenderCategory'
  | 'onSetSenderCategory'
  | 'onCreateCategory'
  | 'onEditCategory'
  | 'onOpenCategory'
  | 'onSwitchCategoryToSplit'
  | 'onMarkCategoryRead'
  | 'onArchiveCategory'
  | 'tags'
  | 'onToggleTag'
  | 'onOpenTagPicker'
  | 'onCreateRule'
  | 'onAiCreateRule'
  | 'canAiCreateRule'
  | 'onPrint'
> & {
  /** Opens a sender/subject group row when clicked; falls back to `onViewContact`. */
  onOpenSenderGroup?: (email: EmailSummary) => void
  categoriesById?: ReadonlyMap<string, MailCategoryDef>
  /** Set when Split Inbox tabs are active below the Inbox header. */
  splitInbox?: SplitInboxBarProps
  swipe?: InboxSwipe
  moving?: MoveMenu
  title: string
  /** The account or active profile owning this view, shown below the title. */
  account?: (Pick<Account, 'displayName' | 'color'> & { emailAddress?: string }) | null
  /** Fallback account name when only the display name is passed (e.g. legacy tests). */
  accountName?: string
  /** Optional inline switcher on the scope subtitle when 2+ eligible accounts exist in scope. */
  accountScopeControl?: AccountScopeControl
  /** Set in the contact view: back button and the contact's name replace the plain title. */
  contact?: ContactHeading
  /** Set in a category sub-view: back button, category title, and batch read/archive actions. */
  categoryHeading?: CategoryHeading
  /** Set on base Inbox views: turns the header title into a Focused / Classic switcher menu. */
  inboxViewControl?: InboxViewControl
  /** Where the list starts scrolling, in px; used to come back to a remembered position. */
  initialScrollTop?: number
  /** Imperative scroll-offset restoration for in-place mailbox switches (Back/Forward). */
  scrollRestore?: { top: number; seq: number } | null
  /** Reports the scroll offset as the user scrolls. */
  onScrollOffset?: (offset: number) => void
  /** A sent-role view (a Sent folder or the unified Sent): rows name the recipients, not the sender. */
  sentView?: boolean
  /** All Unread already filters every tab to unread messages. */
  unreadView?: boolean
  /** Remount only the rows (including their context menu) when the archive scope changes. */
  archiveScope?: string
  archiveSource?: { value: 'local' | 'server'; onChange: (value: 'local' | 'server') => void }
  /** The local Blocked Senders view: offers Unblock and hides the priority filter. */
  blockedView?: boolean
  /** The snoozed / unified reminders view: sorted by due time, showing reminder times instead of date buckets. */
  snoozedView?: boolean
  /** Segmented filter bar for the unified "提醒与跟进" view. */
  reminderFilter?: { value: ReminderViewFilter; onChange: (value: ReminderViewFilter) => void }
  emails: EmailSummary[]
  /** When the list spans several accounts, each row names its owning mailbox (by name, not address) after the sender. */
  accounts: Account[] | null
  loading: boolean
  syncStatus: ListSyncStatus
  /** The open mailbox is a local folder, which never syncs; its empty copy differs. */
  localFolderRole?: 'trash' | 'other'
  emptyProfile?: boolean
  hasMore: boolean
  loadingMore: boolean
  refreshing: boolean
  /** Rows are the previous mailbox's while the new one loads. */
  stale: boolean
  loadMoreError: string | null
  error: string | null
  filter: ListFilter
  search: string
  searchQuery?: MailSearchQuery
  hasDateFilter?: boolean
  hasCategoryFilter?: boolean
  onDateGroup?: (group: SearchableDateGroup) => void
  /** Messages in scope whose body is in the local search index; shown as a hint while searching. */
  indexedBodies?: number
  /** One-click action to expand or narrow the active search scope. */
  searchScopeSwitch?: { label: string; onSwitch: () => void }
  selectedId: string | null
  /** Row vertical spacing and padding, from the appearance settings. */
  listDensity?: ListDensity
  /** Draw subtle hairlines between adjacent message rows, from the appearance settings. */
  listDividers?: boolean
  /** Show the check that marks a message whose complete original is on this device. */
  showOfflineMarker?: boolean
  /** Lines of body preview per row, from the appearance settings. */
  previewLines: PreviewLines
  mailboxLabel?: MailboxLabel
  tagIndicator?: TagIndicatorStyle
  groupByDate?: boolean
  weekStartsOn?: WeekStartsOn
  /** Asks for the previews of the listed rows; the complete wanted set every time. */
  onRequestPreviews?: (emailIds: string[]) => void
  /** The pointer rests on a row whose body still has to be downloaded. */
  onWarmBody?: (emailId: string) => void
  /** The pointer rests on a row: read it into the reader's cache ahead of opening. */
  onPrefetchEmail?: (email: EmailSummary) => void
  verification?: VerificationCodes
  /** Changes a message read or starred flag from the row action rail. */
  onFlag?: (email: EmailSummary, flag: 'read' | 'starred', wanted: boolean) => void
  /** Archives or restores a message when the current row can be changed locally. */
  onArchive?: (email: EmailSummary, archive: boolean) => void
  /** Snoozes an inbox message locally until `until`. */
  onSnooze?: (email: EmailSummary, until: Date) => void
  /** Cancels an active snooze and returns the message to the inbox. */
  onUnsnooze?: (email: EmailSummary) => void
  /** Opens the standalone snooze picker dialog for one message (context menu custom / swipe). */
  onOpenCustomSnooze?: (email: EmailSummary, mode?: 'presets' | 'custom') => void
  /** Whether local snooze is available for this message. */
  canSnooze?: (email: EmailSummary) => boolean
  /** Parks an inbox message locally outside the inbox without a reminder. */
  onSetAside?: (email: EmailSummary) => void
  /** Returns a set-aside message back to the inbox. */
  onUnsetAside?: (email: EmailSummary) => void
  /** Whether local set-aside is available for this message. */
  canSetAside?: (email: EmailSummary) => boolean
  /** Enables or updates Watch-for-Reply on a sent / own-sent message. */
  onWatchReply?: (email: EmailSummary, until: Date) => void
  /** Cancels Watch-for-Reply on a watched message. */
  onUnwatchReply?: (email: EmailSummary) => void
  /** Opens the standalone Watch-for-Reply picker dialog for one message. */
  onOpenCustomWatchReply?: (email: EmailSummary, mode?: 'presets' | 'custom') => void
  /** Whether Watch-for-Reply is available for this message. */
  canWatchReply?: (email: EmailSummary) => boolean
  /** Deletes a server message through the existing undo / confirmation flow. */
  onDelete?: (email: EmailSummary) => void
  /** Requests confirmation before removing a local-only sent copy. */
  onRemoveLocal?: (email: EmailSummary) => void
  /** Whether local archive is available for this message's current folder. */
  canArchive?: (email: EmailSummary) => boolean
  /** Starts a reply, reply-all or forward from the right-click menu (opens the composer window). */
  onRespond?: (email: EmailSummary, kind: RespondKind, intent?: OpenIntent) => void
  onFilterChange: (filter: ListFilter) => void
  onSelect: (email: EmailSummary) => void
  onLoadMore: () => void
  /** Whether rows in this view can be dragged onto sidebar folders to move or archive locally. */
  canDragEmails?: boolean
  /** Multi-select; without it the list has no "Select" entry. */
  selection?: ListSelection
  /** What the selection header does with the picked messages. */
  selectionActions?: SelectionActions
  /** Header action to empty a single Trash or Junk folder. */
  emptyFolderAction?: { label: string; disabled?: boolean; onTrigger: () => void }
  /** Current tag when showing a local tag view (shows colored dot + total count and hides this tag on rows). */
  activeTag?: MailTag | null
  /** Local tags catalog for list row micro-pills and right-click tagging. */
  tags?: MailTag[]
  tagsById?: ReadonlyMap<string, MailTag>
  onToggleTag?: (email: EmailSummary, tagId: string, attach: boolean) => void
  onOpenTagPicker?: (email: EmailSummary) => void
  /** Scrolls this row into view; a new object each time it is asked (keyboard moves). */
  reveal?: RevealRequest | null
  historyCoverage?: HistoryCoveragePrompt
}

/** A request to bring a row into view; `seq` repeats a request for the same row. */
export type RevealRequest = { id: string; seq: number }

const HEADER_FOLD_CATEGORY_ACTIONS_WIDTH = 440
const HEADER_FOLD_SELECT_WIDTH = 340
const HEADER_COMPACT_VIEW_PILL_WIDTH = 310

function EmailListImpl(props: EmailListProps) {
  useTranslation()
  const { title, account, accountName, accountScopeControl, contact, categoryHeading, inboxViewControl, activeTag, filter, onFilterChange, selection, selectionActions, emptyFolderAction, sentView = false, blockedView = false, emails } = props
  const headerRef = useRef<HTMLDivElement>(null)
  const [headerWidth, setHeaderWidth] = useState(0)

  useEffect(() => {
    const node = headerRef.current
    if (!node) return
    const update = () => setHeaderWidth(node.clientWidth)
    update()
    if (typeof ResizeObserver === 'undefined') return
    const observer = new ResizeObserver((entries) => {
      const width = entries[0]?.contentRect.width ?? node.clientWidth
      setHeaderWidth(Math.floor(width))
    })
    observer.observe(node)
    return () => observer.disconnect()
  }, [])

  const selecting = Boolean(selection?.active && selectionActions)
  const showPriorityFilter = !sentView && !blockedView && !props.snoozedView && !categoryHeading && !activeTag
  const canFilterUnread = !props.unreadView
  const canFilterPriority = showPriorityFilter
  const showFilterControl = !props.reminderFilter && (canFilterUnread || canFilterPriority)
  const activeFilter: ListFilter = (!canFilterUnread && filter === 'unread') || (!canFilterPriority && filter === 'priority')
    ? 'all'
    : filter
  const hasCategoryActions = Boolean(categoryHeading && !contact && (categoryHeading.onMarkAllRead || categoryHeading.onArchiveAll))
  const hasEmptyFolderAction = Boolean(emptyFolderAction && !contact && !categoryHeading)
  const canEnterSelection = Boolean(selection && selectionActions)
  // `headerWidth === 0` (jsdom / before layout): keep all buttons inline.
  const filterExtraWidth = activeFilter !== 'all' ? 60 : 0
  const categoryExtraWidth = categoryHeading ? 64 : 0
  const foldCategoryActions = hasCategoryActions && headerWidth > 0 && headerWidth < HEADER_FOLD_CATEGORY_ACTIONS_WIDTH + filterExtraWidth
  const foldEmptyFolder = hasEmptyFolderAction && headerWidth > 0 && headerWidth < HEADER_FOLD_CATEGORY_ACTIONS_WIDTH + filterExtraWidth
  const foldSelect = canEnterSelection && headerWidth > 0 && headerWidth < HEADER_FOLD_SELECT_WIDTH + filterExtraWidth
  const compactViewBadge = headerWidth > 0 && headerWidth < HEADER_COMPACT_VIEW_PILL_WIDTH + filterExtraWidth + categoryExtraWidth
  const hasHeaderOverflow = foldCategoryActions || foldEmptyFolder || foldSelect
  const markAllReadDisabled = Boolean(categoryHeading && categoryHeading.countsKnown !== false && categoryHeading.unreadCount === 0)
  const hasSelectableEmails = emails.some((email) => !email.senderGroup && !email.categoryGroup)
  useSelectionKeys(headerRef, selection, selectionActions, hasSelectableEmails)
  return (
    <div className="flex h-full min-h-0 flex-col gap-0">
      <div ref={headerRef} className="flex h-12 shrink-0 items-center gap-2 px-3">
        {selecting && selection && selectionActions ? (
          <>
            <h1 className="sr-only">{title}</h1>
            <SelectionHeader selection={selection} actions={selectionActions} />
          </>
        ) : (
          <>
            {contact ? (
              <ContactTitle contact={contact} />
            ) : categoryHeading ? (
              <CategoryTitle
                heading={categoryHeading}
                account={account}
                accountName={accountName}
                accountScopeControl={accountScopeControl}
                inboxViewControl={inboxViewControl}
                compactViewBadge={compactViewBadge}
              />
            ) : (
              <div className="flex min-w-0 flex-1 flex-col justify-center gap-0.5">
                {activeTag ? (
                  <div className="flex min-w-0 items-center gap-2">
                    <TagDot color={activeTag.color} className="size-2.5" />
                    <h1 className="min-w-0 truncate text-base leading-tight font-semibold" title={`${activeTag.name} · ${t('mail:tagTotalCount', { count: activeTag.totalCount })}`}>{activeTag.name}</h1>
                    <span className="shrink-0 text-xs font-normal text-muted-foreground tabular-nums">{activeTag.totalCount}</span>
                  </div>
                ) : inboxViewControl ? (
                  <div className="flex min-w-0 items-center gap-1.5">
                    <h1 className="min-w-0 truncate text-base leading-tight font-semibold" title={title}>{title}</h1>
                    <InboxViewPopover control={inboxViewControl} compact={compactViewBadge} />
                  </div>
                ) : (
                  <h1 className="min-w-0 truncate text-base leading-tight font-semibold" title={title}>{title}</h1>
                )}
                <AccountScopeSubtitle
                  account={account}
                  accountName={accountName}
                  scopeControl={accountScopeControl}
                />
              </div>
            )}
            <div className="ml-auto flex shrink-0 items-center gap-1">
              {!foldCategoryActions && hasCategoryActions && categoryHeading && (
                <>
                  {categoryHeading.onMarkAllRead && (
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      className="px-2 text-xs"
                      disabled={markAllReadDisabled}
                      onClick={categoryHeading.onMarkAllRead}
                    >
                      <HugeiconsIcon icon={MailOpen01Icon} className="size-3.5" aria-hidden />
                      <span>{t('mail:markAllReadShort')}</span>
                    </Button>
                  )}
                  {categoryHeading.onArchiveAll && (
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      className="px-2 text-xs"
                      disabled={emails.length === 0}
                      onClick={categoryHeading.onArchiveAll}
                    >
                      <HugeiconsIcon icon={Archive03Icon} className="size-3.5" aria-hidden />
                      <span>{t('mail:archiveAllShort')}</span>
                    </Button>
                  )}
                </>
              )}
              {!foldEmptyFolder && hasEmptyFolderAction && emptyFolderAction && (
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  className="px-2 text-xs text-destructive hover:text-destructive"
                  disabled={emptyFolderAction.disabled}
                  onClick={emptyFolderAction.onTrigger}
                >
                  <HugeiconsIcon icon={Delete02Icon} className="size-3.5" aria-hidden />
                  <span>{emptyFolderAction.label}</span>
                </Button>
              )}
              {!foldSelect && selection && selectionActions && (
                <Button variant="ghost" size="sm" onClick={selection.enter}>{t('mail:select')}</Button>
              )}
              {hasHeaderOverflow && (
                <DropdownMenu>
                  <Tooltip>
                    <TooltipTrigger
                      render={(
                        <DropdownMenuTrigger
                          render={<Button type="button" variant="ghost" size="icon" aria-label={t('mail:moreActions')} />}
                        />
                      )}
                    >
                      <HugeiconsIcon icon={MoreHorizontalIcon} />
                    </TooltipTrigger>
                    <TooltipContent>{t('mail:moreActions')}</TooltipContent>
                  </Tooltip>
                  <DropdownMenuContent align="end" className="w-44">
                    {foldCategoryActions && categoryHeading && (
                      <>
                        {categoryHeading.onMarkAllRead && (
                          <DropdownMenuItem
                            disabled={markAllReadDisabled}
                            onClick={categoryHeading.onMarkAllRead}
                          >
                            <HugeiconsIcon icon={MailOpen01Icon} />
                            <span>{t('mail:markAllReadShort')}</span>
                          </DropdownMenuItem>
                        )}
                        {categoryHeading.onArchiveAll && (
                          <DropdownMenuItem
                            disabled={emails.length === 0}
                            onClick={categoryHeading.onArchiveAll}
                          >
                            <HugeiconsIcon icon={Archive03Icon} />
                            <span>{t('mail:archiveAllShort')}</span>
                          </DropdownMenuItem>
                        )}
                      </>
                    )}
                    {foldEmptyFolder && emptyFolderAction && (
                      <DropdownMenuItem
                        variant="destructive"
                        disabled={emptyFolderAction.disabled}
                        onClick={emptyFolderAction.onTrigger}
                      >
                        <HugeiconsIcon icon={Delete02Icon} />
                        <span>{emptyFolderAction.label}</span>
                      </DropdownMenuItem>
                    )}
                    {(foldCategoryActions || foldEmptyFolder) && foldSelect && <DropdownMenuSeparator />}
                    {foldSelect && selection && selectionActions && (
                      <DropdownMenuItem onClick={selection.enter}>
                        <HugeiconsIcon icon={CheckmarkSquare02Icon} />
                        <span>{t('mail:select')}</span>
                      </DropdownMenuItem>
                    )}
                  </DropdownMenuContent>
                </DropdownMenu>
              )}
              {showFilterControl && (
                <ListFilterControl
                  filter={activeFilter}
                  canFilterUnread={canFilterUnread}
                  canFilterPriority={canFilterPriority}
                  onChange={onFilterChange}
                />
              )}
            </div>
          </>
        )}
      </div>
      {!selecting && props.splitInbox && (
        <SplitInboxBar {...props.splitInbox} />
      )}
      {!selecting && props.reminderFilter && (
        <Tabs
          className="shrink-0 px-3 pb-2"
          value={props.reminderFilter.value}
          onValueChange={(value) => props.reminderFilter?.onChange(value as ReminderViewFilter)}
        >
          <TabsList aria-label={t('mail:reminderFilterLabel')}>
            <TabsTrigger value="all">{t('mail:reminderFilterAll')}</TabsTrigger>
            <TabsTrigger value="due">{t('mail:reminderFilterDue')}</TabsTrigger>
            <TabsTrigger value="snoozed">{t('mail:reminderFilterSnoozed')}</TabsTrigger>
            <TabsTrigger value="watching">{t('mail:reminderFilterWatching')}</TabsTrigger>
          </TabsList>
        </Tabs>
      )}
      {!selecting && props.archiveSource && (
        <Tabs
          className="shrink-0 px-3 pb-2"
          value={props.archiveSource.value}
          onValueChange={(value) => props.archiveSource?.onChange(value === 'server' ? 'server' : 'local')}
        >
          <TabsList aria-label={t('mail:archiveSource')}>
            <TabsTrigger value="local">{t('mail:archiveLocal')}</TabsTrigger>
            <TabsTrigger value="server">{t('mail:archiveServer')}</TabsTrigger>
          </TabsList>
        </Tabs>
      )}
      {selecting && selection?.truncated && (
        <p className="-mt-1 shrink-0 px-4 pb-1 text-xs text-muted-foreground">{t('mail:selectionLimit')}</p>
      )}
      <EmailRows key={props.archiveScope} {...props} filter={props.unreadView && filter === 'all' ? 'unread' : filter} selection={selectionActions ? selection : undefined} />
    </div>
  )
}

function InboxViewPopover({
  control,
  compact = false,
}: {
  control: InboxViewControl
  compact?: boolean
}) {
  const [open, setOpen] = useState(false)
  const icon = control.value === 'split'
    ? FilterHorizontalIcon
    : control.value === 'simple'
      ? LeftToRightListBulletIcon
      : Layers01Icon
  const shortLabel = control.value === 'split'
    ? t('mail:inboxViewShortSplit')
    : control.value === 'simple'
      ? t('mail:inboxViewShortSimple')
      : t('mail:inboxViewShortFocused')
  const fullLabel = control.value === 'split'
    ? t('mail:splitInboxTitle')
    : control.value === 'simple'
      ? t('mail:classicInboxTitle')
      : t('mail:focusedInboxTitle')
  const activeExtras: string[] = []
  if (control.groupConversations?.checked) activeExtras.push(t('mail:inboxGroupConversations'))
  if (control.autoGroupSenders?.checked) activeExtras.push(t('mail:inboxAutoGroupSenders'))
  const tooltip = activeExtras.length > 0 ? `${fullLabel} · ${activeExtras.join(' · ')}` : fullLabel

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger
        data-slot="inbox-mode-trigger"
        aria-label={t('mail:inboxViewModeMenu')}
        aria-description={tooltip}
        title={tooltip}
        className="inline-flex h-6 shrink-0 cursor-pointer items-center gap-1 rounded-full bg-muted/65 px-2 text-xs font-medium text-muted-foreground transition-colors hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
      >
        <HugeiconsIcon icon={icon} className="size-3 shrink-0" aria-hidden />
        {!compact && <span>{shortLabel}</span>}
        <HugeiconsIcon icon={ArrowDown01Icon} className="size-3 shrink-0 opacity-75" aria-hidden />
      </PopoverTrigger>
      <PopoverContent align="start" sideOffset={8} className="w-[412px] max-w-[calc(100vw-1.5rem)] gap-3.5 rounded-2xl p-4 shadow-lg">
        <div className="flex items-center justify-between gap-2">
          <span className="text-[13px] font-semibold text-foreground">
            {t('mail:chooseInboxView')}
          </span>
          {control.onOpenSettings && (
            <IconButton
              label={t('mail:openInboxViewSettings')}
              className="size-6 rounded-md text-muted-foreground hover:text-foreground"
              onClick={() => {
                setOpen(false)
                control.onOpenSettings?.()
              }}
            >
              <HugeiconsIcon icon={Settings01Icon} className="size-3.5" aria-hidden />
            </IconButton>
          )}
        </div>
        <InboxViewCards
          value={control.value}
          ariaLabel={t('mail:chooseInboxView')}
          onChange={(next) => {
            control.onChange(next)
            setOpen(false)
          }}
        />
        {(control.groupConversations || control.autoGroupSenders) && (
          <div className="flex flex-col gap-2">
            <span className="px-0.5 text-[11px] font-medium text-muted-foreground">
              {t('mail:inboxGroupingSectionTitle')}
            </span>
            {control.groupConversations && (
              <div className="flex items-center justify-between gap-3 rounded-xl bg-muted/45 px-3 py-2.5">
                <label htmlFor="inbox-group-conversations" className="flex min-w-0 cursor-pointer flex-col gap-0.5">
                  <span className="text-xs font-medium text-foreground">
                    {t('mail:inboxGroupConversations')}
                  </span>
                  <span className="text-[11px] leading-snug text-muted-foreground">
                    {t('mail:inboxGroupConversationsHint')}
                  </span>
                </label>
                <Switch
                  id="inbox-group-conversations"
                  checked={control.groupConversations.checked}
                  onCheckedChange={control.groupConversations.onChange}
                />
              </div>
            )}
            {control.autoGroupSenders && (
              <div className="flex items-center justify-between gap-3 rounded-xl bg-muted/45 px-3 py-2.5">
                <label htmlFor="inbox-auto-group-senders" className="flex min-w-0 cursor-pointer flex-col gap-0.5">
                  <span className="text-xs font-medium text-foreground">
                    {t('mail:inboxAutoGroupSenders')}
                  </span>
                  <span className="text-[11px] leading-snug text-muted-foreground">
                    {t('mail:inboxAutoGroupSendersHint')}
                  </span>
                </label>
                <Switch
                  id="inbox-auto-group-senders"
                  checked={control.autoGroupSenders.checked}
                  onCheckedChange={control.autoGroupSenders.onChange}
                />
              </div>
            )}
          </div>
        )}
      </PopoverContent>
    </Popover>
  )
}

function ListFilterControl({
  filter,
  canFilterUnread,
  canFilterPriority,
  onChange,
}: {
  filter: ListFilter
  canFilterUnread: boolean
  canFilterPriority: boolean
  onChange: (next: ListFilter) => void
}) {
  const triggerRef = useRef<HTMLButtonElement>(null)
  const active = filter !== 'all'
  const activeLabel = filter === 'unread' ? t('mail:unread') : t('mail:priorityFilter')
  const triggerAriaLabel = filter === 'unread'
    ? t('mail:activeFilterUnread')
    : filter === 'priority'
      ? t('mail:activeFilterPriority')
      : t('mail:filterMail')

  return (
    <div
      data-slot={active ? 'list-filter-pill' : 'list-filter-control'}
      className={cn(
        'inline-flex h-7 shrink-0 items-center',
        active && 'rounded-full bg-primary/12 text-xs font-medium text-primary',
      )}
    >
      <DropdownMenu>
        <Tooltip>
          <TooltipTrigger
            render={(
              <DropdownMenuTrigger
                render={(
                  <button
                    ref={triggerRef}
                    type="button"
                    data-slot="list-filter-trigger"
                    aria-label={triggerAriaLabel}
                    className={cn(
                      'inline-flex h-full cursor-pointer items-center justify-center transition-colors focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none',
                      active
                        ? 'gap-1 rounded-l-full pr-1 pl-2 hover:bg-primary/10'
                        : 'w-7 rounded-md text-muted-foreground hover:bg-muted hover:text-foreground',
                    )}
                  />
                )}
              />
            )}
          >
            {active ? (
              <>
                {filter === 'priority' ? (
                  <HugeiconsIcon icon={FlashIcon} className="size-3 shrink-0" aria-hidden />
                ) : (
                  <span className="size-1.5 shrink-0 rounded-full bg-primary" aria-hidden />
                )}
                <span>{activeLabel}</span>
              </>
            ) : (
              <HugeiconsIcon icon={FilterIcon} className="size-3.5" aria-hidden />
            )}
          </TooltipTrigger>
          <TooltipContent>{triggerAriaLabel}</TooltipContent>
        </Tooltip>
        <DropdownMenuContent align="end" className="w-44">
          {canFilterUnread && (
            <DropdownMenuCheckboxItem
              closeOnClick
              checked={filter === 'unread'}
              onCheckedChange={(checked) => onChange(checked ? 'unread' : 'all')}
            >
              <HugeiconsIcon icon={Mail01Icon} />
              <span>{t('mail:filterUnreadOnly')}</span>
            </DropdownMenuCheckboxItem>
          )}
          {canFilterPriority && (
            <DropdownMenuCheckboxItem
              closeOnClick
              checked={filter === 'priority'}
              onCheckedChange={(checked) => onChange(checked ? 'priority' : 'all')}
            >
              <HugeiconsIcon icon={FlashIcon} />
              <span>{t('mail:filterPriorityOnly')}</span>
            </DropdownMenuCheckboxItem>
          )}
        </DropdownMenuContent>
      </DropdownMenu>
      {active && (
        <button
          type="button"
          aria-label={t('mail:clearFilter')}
          title={t('mail:clearFilter')}
          onClick={() => {
            onChange('all')
            triggerRef.current?.focus()
          }}
          className="inline-flex h-full cursor-pointer items-center rounded-r-full pr-1.5 pl-0.5 transition-colors hover:bg-primary/15 focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
        >
          <HugeiconsIcon icon={Cancel01Icon} className="size-3" aria-hidden />
        </button>
      )}
    </div>
  )
}

/** Back button, then the category icon + title (+ optional view switcher & single-account tag). */
function CategoryTitle({
  heading,
  account,
  accountName,
  accountScopeControl,
  inboxViewControl,
  compactViewBadge = false,
}: {
  heading: CategoryHeading
  account?: (Pick<Account, 'displayName' | 'color'> & { emailAddress?: string }) | null
  accountName?: string
  accountScopeControl?: AccountScopeControl
  inboxViewControl?: InboxViewControl
  compactViewBadge?: boolean
}) {
  const icon = categoryIconElement(
    heading.categoryDef?.icon
      ?? (heading.category === 'notifications' ? 'notification' : heading.category === 'newsletters' ? 'news' : 'user'),
  )
  const color = heading.categoryDef?.color
  return (
    <div className="flex min-w-0 flex-1 items-center gap-1.5">
      <IconButton
        className="-ml-1.5 shrink-0"
        label={t('mail:backTo', { title: heading.backTitle })}
        onClick={heading.onBack}
      >
        <HugeiconsIcon icon={ArrowLeft01Icon} />
      </IconButton>
      <div className="flex min-w-0 flex-1 flex-col justify-center gap-0.5">
        <div className="flex min-w-0 items-center gap-1.5">
          <HugeiconsIcon
            icon={icon}
            aria-hidden
            style={color ? { color } : undefined}
            className={cn(
              'size-4 shrink-0',
              !color && (heading.category === 'notifications'
                ? 'text-blue-600 dark:text-blue-400'
                : 'text-emerald-700 dark:text-emerald-400'),
            )}
          />
          <h1 className="min-w-0 truncate text-base leading-tight font-semibold" title={heading.title}>{heading.title}</h1>
          {inboxViewControl && (
            <InboxViewPopover control={inboxViewControl} compact={compactViewBadge} />
          )}
        </div>
        <AccountScopeSubtitle
          account={account}
          accountName={accountName}
          scopeControl={accountScopeControl}
        />
      </div>
    </div>
  )
}

/** Back button, then the contact's name with the address muted under it. */
function ContactTitle({ contact }: { contact: ContactHeading }) {
  const rawName = contact.name?.trim() || null
  const name = rawName && rawName.toLowerCase() !== contact.address.trim().toLowerCase() ? rawName : null
  return (
    <div className="flex min-w-0 flex-1 items-center gap-1.5">
      <IconButton
        className="-ml-1.5 shrink-0"
        label={t('mail:backTo', { title: contact.backTitle })}
        onClick={contact.onBack}
      >
        <HugeiconsIcon icon={ArrowLeft01Icon} />
      </IconButton>
      <div className="flex min-w-0 flex-col leading-tight">
        <h1 className="truncate text-base font-semibold select-text" title={contact.subject ?? name ?? contact.address}>{contact.subject ?? name ?? contact.address}</h1>
        {(name || contact.subject) && <p className="truncate text-xs text-muted-foreground select-text" title={contact.address}>{contact.subject && name ? name : contact.address}</p>}
      </div>
    </div>
  )
}

/** Esc leaves selection mode; Cmd/Ctrl+A selects everything in scope, outside text fields and the reader. */
function useSelectionKeys(
  containerRef: React.RefObject<HTMLElement | null>,
  selection: ListSelection | undefined,
  actions: SelectionActions | undefined,
  hasSelectableEmails: boolean,
) {
  const active = Boolean(selection?.active)
  const exit = selection?.exit
  const selectAll = actions?.onSelectAll
  const enabled = Boolean(exit && selectAll)
  const handleKeyDown = useEffectEvent((event: KeyboardEvent) => {
    if (!exit || !selectAll) return
    const inEditableOrAssistant = (el: Element | null) =>
      Boolean(el?.closest('input, textarea, select, [contenteditable=""], [contenteditable="true"], [data-slot="assistant-island"]'))
    const inReader = (node: Node | null) => {
      const el = node instanceof Element ? node : node?.parentElement ?? null
      return Boolean(el?.closest('[data-slot="workbench-reader"]'))
    }
    if (event.defaultPrevented || event.isComposing) return
    if (containerRef.current?.closest('[inert]')) return
    if (event.key === 'Escape') {
      if (!active || escapeBelongsToSomethingElse(event)) return
      event.preventDefault()
      exit()
      return
    }
    if (event.key.toLowerCase() !== 'a' || !(event.metaKey || event.ctrlKey) || event.altKey || event.shiftKey) {
      return
    }
    const target = event.target instanceof Element ? event.target : null
    const focused = document.activeElement
    if (inEditableOrAssistant(target) || inEditableOrAssistant(focused)) return
    if (document.querySelector('[role="dialog"][data-open], [data-slot="popover-content"][data-open], [role="listbox"], [role="alertdialog"][data-open]')) {
      return
    }
    const openMenus = Array.from(document.querySelectorAll('[role="menu"]'))
    if (openMenus.some((menu) => !menu.hasAttribute('data-email-context-menu') && !menu.closest('[data-email-context-menu]'))) {
      return
    }
    if (!active) {
      const domSelection = window.getSelection()
      const hasReaderSelection = Boolean(domSelection && !domSelection.isCollapsed && inReader(domSelection.anchorNode))
      if (inReader(target) || inReader(focused) || hasReaderSelection) return
    }
    event.preventDefault()
    if (active || hasSelectableEmails) selectAll()
  })
  useLayoutEffect(() => {
    if (!enabled) return
    const onKeyDown = (event: KeyboardEvent) => handleKeyDown(event)
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [enabled])
}

function EmailRows({ archiveSource, swipe, moving, contact, activeTag, categories, categoriesById, tags, tagsById, onToggleTag, onOpenTagPicker, onCreateRule, onAiCreateRule, canAiCreateRule, onPrint, initialScrollTop, scrollRestore, onScrollOffset, onOpenSenderGroup, onViewContact, onAggregate, onRenameAggregation, onGroupMode, onSubjectAction, isAggregated, onSetPriority, isPriority, onBlockSender, onUnblockSender, isBlocked, isOwnSender, getSenderCategory, onSetSenderCategory, onCreateCategory, onEditCategory, onOpenCategory, onSwitchCategoryToSplit, onMarkCategoryRead, onArchiveCategory, sentView = false, blockedView = false, snoozedView = false, reminderFilter, emails, accounts, loading, syncStatus, localFolderRole, emptyProfile, error, filter, search, searchQuery, hasDateFilter, hasCategoryFilter, onDateGroup, indexedBodies = 0, searchScopeSwitch, selectedId, listDensity = 'default', listDividers = false, showOfflineMarker = true, previewLines, mailboxLabel, tagIndicator, groupByDate = true, weekStartsOn = 'monday', onRequestPreviews, onWarmBody, onPrefetchEmail, verification, onFlag, onArchive, onSnooze, onUnsnooze, onOpenCustomSnooze, canSnooze, onSetAside, onUnsetAside, canSetAside, onWatchReply, onUnwatchReply, onOpenCustomWatchReply, canWatchReply, onDelete, onRemoveLocal, canArchive, onRespond, onSelect, hasMore, loadingMore, refreshing, stale, loadMoreError, onLoadMore, canDragEmails = false, selection, reveal, historyCoverage }: EmailListProps) {
  useTranslation()
  const highlightMap = useMemo(() => parseMailSearchHighlights(searchQuery ?? search), [searchQuery, search])
  const metrics = DENSITY_METRICS[listDensity]
  const pending = loading && emails.length === 0
  const showSkeleton = useDelayedFlag(pending)
  if (pending || showSkeleton) {
    // Nothing for the first moments: local data usually arrives before a
    // placeholder would be worth showing, and a flash is worse than a blink of blank.
    return showSkeleton ? (
      <div className={cn('flex animate-in flex-col px-3 pt-3 duration-150 fade-in-0', metrics.skeletonGap)} role="status" aria-label={t('mail:loadingMail')}>
        {Array.from({ length: 6 }, (_, index) => (
          <Skeleton key={index} className={cn('w-full', metrics.skeletonHeight)} />
        ))}
      </div>
    ) : <div className="min-h-0 flex-1" />
  }
  if (error) {
    return (
      <Empty>
        <EmptyHeader>
          <EmptyTitle>{t('mail:loadMailFailed')}</EmptyTitle>
          <EmptyDescription>{error}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    )
  }
  const syncTitle = {
    waiting: t('mail:waitingForSync'),
    syncing: t('mail:syncingMail'),
    failed: t('mail:mailSyncFailed'),
    idle: t('mail:noMailYet'),
  }[syncStatus.phase]
  const syncDescription = archiveSource?.value === 'server' && syncStatus.phase === 'idle'
    ? t('mail:serverArchiveEmpty')
    : syncStatus.phase === 'failed'
      ? syncStatus.failure ?? t('mail:syncWillRetry')
      : syncStatus.phase === 'waiting'
        ? t('mail:folderSyncQueued')
        : t('mail:headersWillAppear')
  const searching = Boolean(search || hasDateFilter || hasCategoryFilter || hasActiveMailSearch(searchQuery))
  const showBodyHint = searchQuery ? mailSearchSearchesBody(searchQuery) : Boolean(search)
  const filtered = searching || filter === 'unread' || filter === 'priority' || Boolean(reminderFilter && reminderFilter.value !== 'all')
  // A local folder has no server to wait for; say what can actually be done there.
  const localEmpty = localFolderRole === 'trash'
    ? { title: t('mail:localTrashEmpty'), description: t('mail:localTrashEmptyHint') }
    : localFolderRole === 'other'
      ? { title: t('mail:localFolderNoMail'), description: t('mail:localFolderNoMailHint') }
      : null
  if (emails.length === 0 && emptyProfile) {
    return (
      <Empty>
        <EmptyHeader><EmptyTitle>{t('profiles:emptyProfile')}</EmptyTitle></EmptyHeader>
      </Empty>
    )
  }
  if (emails.length === 0 && !filtered) {
    return (
      <Empty>
        <EmptyHeader>
          <EmptyMedia variant="icon">
            <HugeiconsIcon icon={InboxIcon} />
          </EmptyMedia>
          <EmptyTitle>{blockedView ? t('mail:noBlockedMail') : localEmpty?.title ?? syncTitle}</EmptyTitle>
          <EmptyDescription>{blockedView ? t('mail:noBlockedMailHint') : localEmpty?.description ?? syncDescription}</EmptyDescription>
          {!blockedView && !localEmpty && syncStatus.windowCapped && <EmptyDescription>{t('mail:syncCoverageLimited')}</EmptyDescription>}
        </EmptyHeader>
      </Empty>
    )
  }
  if (emails.length === 0) {
    return (
      <Empty>
        <EmptyHeader>
          <EmptyMedia variant="icon">
            <HugeiconsIcon icon={searching ? Search01Icon : InboxIcon} />
          </EmptyMedia>
          <EmptyTitle>{searching ? t('mail:noMatchingMail') : reminderFilter && reminderFilter.value !== 'all' ? t('mail:noMatchingReminders') : filter === 'unread' ? t('mail:noUnreadMail') : filter === 'priority' ? t('mail:noPriorityMail') : t('mail:noMailYet')}</EmptyTitle>
          <EmptyDescription>{searching ? t('mail:tryAnotherSearch') : reminderFilter && reminderFilter.value !== 'all' ? t('mail:noMatchingRemindersHint') : filter === 'priority' ? t('mail:noPriorityMailHint') : t('mail:newMailWillAppear')}</EmptyDescription>
          {!localEmpty && syncStatus.phase !== 'idle' && <EmptyDescription>{syncTitle} {syncDescription}</EmptyDescription>}
          {!localEmpty && syncStatus.windowCapped && <EmptyDescription>{t('mail:syncCoverageLimited')}</EmptyDescription>}
        </EmptyHeader>
        {searching && searchScopeSwitch && (
          <Button variant="outline" size="sm" onClick={searchScopeSwitch.onSwitch}>
            {searchScopeSwitch.label}
          </Button>
        )}
        {hasDateFilter && historyCoverage && <HistoryCoveragePrompt {...historyCoverage} dateSearch />}
      </Empty>
    )
  }
  return (
    <VirtualRows
      sentView={sentView} snoozedView={snoozedView} emails={emails} accounts={accounts} stale={stale} selectedId={selectedId} listDensity={listDensity} listDividers={listDividers} showOfflineMarker={showOfflineMarker} previewLines={previewLines} mailboxLabel={mailboxLabel} tagIndicator={tagIndicator} onRequestPreviews={onRequestPreviews} onWarmBody={onWarmBody} onPrefetchEmail={onPrefetchEmail}
      groupByDate={snoozedView ? false : groupByDate} weekStartsOn={weekStartsOn}
      onFlag={onFlag} onArchive={onArchive} onSnooze={onSnooze} onUnsnooze={onUnsnooze} onOpenCustomSnooze={onOpenCustomSnooze} canSnooze={canSnooze} onSetAside={onSetAside} onUnsetAside={onUnsetAside} canSetAside={canSetAside} onWatchReply={onWatchReply} onUnwatchReply={onUnwatchReply} onOpenCustomWatchReply={onOpenCustomWatchReply} canWatchReply={canWatchReply} onDelete={onDelete} onRemoveLocal={onRemoveLocal} canArchive={canArchive} onRespond={onRespond}
      swipe={swipe} moving={moving}
      hasMore={hasMore} loadingMore={loadingMore} refreshing={refreshing} loadMoreError={loadMoreError}
      windowCapped={syncStatus.windowCapped} searchHint={showBodyHint ? t('mail:searchedBodies', { count: indexedBodies }) : null} searchScopeSwitch={searchScopeSwitch} highlightMap={highlightMap} onSelect={onSelect} onLoadMore={onLoadMore}
      selection={selection}
      canDragEmails={canDragEmails}
      verification={verification}
      viewingContact={contact ? { address: contact.address, senderName: contact.senderName ?? null, subject: contact.subject, folderGroup: contact.folderGroup } : null} onOpenSenderGroup={onOpenSenderGroup} onViewContact={onViewContact} onAggregate={onAggregate} onRenameAggregation={onRenameAggregation} onGroupMode={onGroupMode} onSubjectAction={onSubjectAction} isAggregated={isAggregated}
      onSetPriority={onSetPriority} isPriority={isPriority} onBlockSender={onBlockSender} onUnblockSender={onUnblockSender} isBlocked={isBlocked} isOwnSender={isOwnSender}
      categories={categories} categoriesById={categoriesById} getSenderCategory={getSenderCategory} onSetSenderCategory={onSetSenderCategory} onCreateCategory={onCreateCategory} onEditCategory={onEditCategory} onOpenCategory={onOpenCategory} onSwitchCategoryToSplit={onSwitchCategoryToSplit} onMarkCategoryRead={onMarkCategoryRead} onArchiveCategory={onArchiveCategory}
      activeTagId={activeTag?.id ?? null} tags={tags} tagsById={tagsById} onToggleTag={onToggleTag} onOpenTagPicker={onOpenTagPicker} onCreateRule={onCreateRule} onAiCreateRule={onAiCreateRule} canAiCreateRule={canAiCreateRule} onPrint={onPrint}
      initialScrollTop={initialScrollTop} scrollRestore={scrollRestore} onScrollOffset={onScrollOffset} reveal={reveal}
      historyCoverage={historyCoverage}
      hasDateFilter={hasDateFilter} onDateGroup={onDateGroup}
    />
  )
}

// Every row has the same height for a given density + preview setting (sender and
// subject are single-line, the preview slot is reserved), so the virtualizer can be told
// exactly: row vertical padding + sender text-sm (1.25rem) + header gap + subject
// text-xs (1rem); with a preview, preview gap + one 1rem per line.
const PREVIEW_ROWS: Record<PreviewLines, number> = { none: 0, one: 1, two: 2, three: 3 }
const DENSITY_METRICS: Record<ListDensity, {
  baseRem: number
  previewGapRem: number
  rowGap: number
  skeletonGap: string
  skeletonHeight: string
}> = {
  compact: { baseRem: 3.125, previewGapRem: 0.125, rowGap: 2, skeletonGap: 'gap-0.5', skeletonHeight: 'h-16' },
  default: { baseRem: 3.375, previewGapRem: 0.25, rowGap: 4, skeletonGap: 'gap-1', skeletonHeight: 'h-[74px]' },
  comfortable: { baseRem: 4, previewGapRem: 0.5, rowGap: 8, skeletonGap: 'gap-2', skeletonHeight: 'h-20' },
}
const DATE_HEADING_REM = 1.25 // h-5
const LIST_PADDING = 12
const OVERSCAN = 8
/** Ask for the next page once the last visible row is this close to the end. */
const LOAD_MORE_THRESHOLD = 10
/** Quiet time after the last scroll event before pointer hover resumes. */
const SCROLL_IDLE_MS = 120
/** Quiet time after a full-viewport jump before the overscan widens back in steps. */
const JUMP_RAMP_DELAY_MS = 90
/** Trailing debounce for verification-code requests while actively scrolling. */
const CODE_REQUEST_SCROLL_DEBOUNCE_MS = 150
const EMPTY_DRAG_ITEMS: MailDragItem[] = []

function readRootFontSizePx() {
  if (typeof document === 'undefined') return 16
  return parseFloat(getComputedStyle(document.documentElement).fontSize) || 16
}

/**
 * Returns a referentially stable callback that always invokes the latest closure.
 * Safe to pass as props to memoized children (unlike React's `useEffectEvent`,
 * which is restricted to Effects).
 */
function useStableCallback<Args extends unknown[], R>(fn: (...args: Args) => R): (...args: Args) => R {
  const ref = useRef(fn)
  useLayoutEffect(() => { ref.current = fn })
  return useCallback((...args: Args) => ref.current(...args), [])
}

function getRowVerificationToken(
  verification: VerificationCodes | undefined,
  emailId: string,
  enabled: boolean,
): string {
  if (!enabled || !verification) return ''
  try {
    const code = readyVerificationCode(verification.status(emailId))
    if (!code) return ''
    const busy = verification.busy(emailId) ? '1' : '0'
    const copied = verification.copied(emailId, code.recognitionId) ? '1' : '0'
    return `${code.code}\0${code.recognitionId}\0${busy}\0${copied}`
  } catch {
    return 'error'
  }
}

const DATE_GROUP_LABELS = {
  today: 'mail:dateGroupToday',
  yesterday: 'mail:dateGroupYesterday',
  thisWeek: 'mail:dateGroupThisWeek',
  lastWeek: 'mail:dateGroupLastWeek',
  earlier: 'mail:dateGroupEarlier',
  future: 'mail:dateGroupFuture',
} as const satisfies Record<DateGroup, string>

type ListRow = { heading: DateGroup; key: string }
  | { email: EmailSummary; position: number; group: DateGroup | null; startsGroup: boolean; key: string; time: RowTimeSpec }

function useDateBoundaries(weekStartsOn: WeekStartsOn) {
  const now = useLocalDate()
  return useMemo(() => dateGroupBoundaries(now, weekStartsOn), [now, weekStartsOn])
}

type VirtualRowsProps = {
  sentView: boolean
  snoozedView: boolean
  emails: EmailSummary[]
  accounts: Account[] | null
  stale: boolean
  selectedId: string | null
  listDensity: ListDensity
  listDividers: boolean
  showOfflineMarker: boolean
  previewLines: PreviewLines
  mailboxLabel?: MailboxLabel
  tagIndicator?: TagIndicatorStyle
  groupByDate: boolean
  weekStartsOn: WeekStartsOn
  onRequestPreviews?: (emailIds: string[]) => void
  onWarmBody?: (emailId: string) => void
  onPrefetchEmail?: (email: EmailSummary) => void
  verification?: VerificationCodes
  onFlag?: (email: EmailSummary, flag: 'read' | 'starred', wanted: boolean) => void
  onArchive?: (email: EmailSummary, archive: boolean) => void
  onSnooze?: (email: EmailSummary, until: Date) => void
  onUnsnooze?: (email: EmailSummary) => void
  onOpenCustomSnooze?: (email: EmailSummary, mode?: 'presets' | 'custom') => void
  canSnooze?: (email: EmailSummary) => boolean
  onSetAside?: (email: EmailSummary) => void
  onUnsetAside?: (email: EmailSummary) => void
  canSetAside?: (email: EmailSummary) => boolean
  onWatchReply?: (email: EmailSummary, until: Date) => void
  onUnwatchReply?: (email: EmailSummary) => void
  onOpenCustomWatchReply?: (email: EmailSummary, mode?: 'presets' | 'custom') => void
  canWatchReply?: (email: EmailSummary) => boolean
  onDelete?: (email: EmailSummary) => void
  onRemoveLocal?: (email: EmailSummary) => void
  canArchive?: (email: EmailSummary) => boolean
  onRespond?: (email: EmailSummary, kind: RespondKind, intent?: OpenIntent) => void
  hasMore: boolean
  loadingMore: boolean
  refreshing: boolean
  loadMoreError: string | null
  windowCapped: boolean
  /** What a search covered, muted at the top of the results; null when not searching. */
  searchHint: string | null
  /** One-click action to expand or narrow the active search scope. */
  searchScopeSwitch?: { label: string; onSwitch: () => void }
  /** Pre-parsed search terms highlighted in-place on visible email cards. */
  highlightMap?: SearchHighlightMap
  onSelect: (email: EmailSummary) => void
  onLoadMore: () => void
  /** Whether rows can be dragged onto sidebar folders. */
  canDragEmails: boolean
  /** Present while picking messages. */
  selection?: ListSelection
  viewingContact: EmailMenuCallbacks['viewingContact']
  initialScrollTop?: number
  scrollRestore?: { top: number; seq: number } | null
  onScrollOffset?: (offset: number) => void
  reveal?: RevealRequest | null
  historyCoverage?: HistoryCoveragePrompt
  hasDateFilter?: boolean
  onDateGroup?: (group: SearchableDateGroup) => void
  swipe?: InboxSwipe
  moving?: MoveMenu
} & Pick<
  EmailMenuCallbacks,
  | 'onViewContact'
  | 'onAggregate'
  | 'onRenameAggregation'
  | 'onGroupMode'
  | 'onSubjectAction'
  | 'isAggregated'
  | 'onSetPriority'
  | 'isPriority'
  | 'onBlockSender'
  | 'onUnblockSender'
  | 'isBlocked'
  | 'isOwnSender'
  | 'categories'
  | 'getSenderCategory'
  | 'onSetSenderCategory'
  | 'onCreateCategory'
  | 'onEditCategory'
  | 'onOpenCategory'
  | 'onSwitchCategoryToSplit'
  | 'onMarkCategoryRead'
  | 'onArchiveCategory'
  | 'tags'
  | 'onToggleTag'
  | 'onOpenTagPicker'
  | 'onCreateRule'
  | 'onAiCreateRule'
  | 'canAiCreateRule'
  | 'onPrint'
> & {
  onOpenSenderGroup?: (email: EmailSummary) => void
  activeTagId?: string | null
  categoriesById?: ReadonlyMap<string, MailCategoryDef>
  tagsById?: ReadonlyMap<string, MailTag>
}

function VirtualRows({ swipe, moving, sentView, snoozedView, emails, accounts, stale, selectedId, listDensity, listDividers, showOfflineMarker, previewLines, mailboxLabel, tagIndicator, groupByDate, weekStartsOn, onRequestPreviews, onWarmBody, onPrefetchEmail, verification, onFlag, onArchive, onSnooze, onUnsnooze, onOpenCustomSnooze, canSnooze, onSetAside, onUnsetAside, canSetAside, onWatchReply, onUnwatchReply, onOpenCustomWatchReply, canWatchReply, onDelete, onRemoveLocal, canArchive, onRespond, hasMore, loadingMore, refreshing, loadMoreError, windowCapped, searchHint, searchScopeSwitch, highlightMap, onSelect, onLoadMore, canDragEmails, selection, viewingContact, onOpenSenderGroup, onViewContact, onAggregate, onRenameAggregation, onGroupMode, onSubjectAction, isAggregated, onSetPriority, isPriority, onBlockSender, onUnblockSender, isBlocked, isOwnSender, categories, categoriesById, getSenderCategory, onSetSenderCategory, onCreateCategory, onEditCategory, onOpenCategory, onSwitchCategoryToSplit, onMarkCategoryRead, onArchiveCategory, activeTagId = null, tags, tagsById, onToggleTag, onOpenTagPicker, onCreateRule, onAiCreateRule, canAiCreateRule, onPrint, initialScrollTop, scrollRestore, onScrollOffset, reveal, historyCoverage, hasDateFilter, onDateGroup }: VirtualRowsProps) {
  const { i18n } = useTranslation()
  const locale = i18n.resolvedLanguage ?? i18n.language ?? 'zh-CN'
  const dates = useDateBoundaries(weekStartsOn)
  const boundaries = groupByDate ? dates : null
  const { rows, indexes: rowIndexes } = useMemo(() => {
    const rows: ListRow[] = []
    const indexes = new Map<string, number>()
    let previousGroup: DateGroup | null = null
    for (const [position, email] of emails.entries()) {
      const groupTime = effectiveInboxTime(email.receivedAt, email.snoozeAwakenedAt ?? email.watchReplyOverdueAt)
      const group = boundaries ? emailDateGroup(groupTime, boundaries) : null
      const startsGroup = group !== null && group !== previousGroup
      if (startsGroup) rows.push({ heading: group, key: `date:${group}:${email.id}` })
      indexes.set(email.id, rows.length)
      // "Now" is read inside the row's own label (`RowTimeLabel`), so the minute
      // clock does not re-render this list — only the spans whose text changed.
      const snoozeAt = snoozedView ? (email.snoozedUntil ?? email.watchReplyUntil) : null
      const time: RowTimeSpec = snoozeAt
        ? { kind: 'scheduled', at: Date.parse(snoozeAt) }
        : group && boundaries
          ? { kind: 'grouped', at: Date.parse(groupTime), group, boundaries, locale }
          : { kind: 'list', at: Date.parse(email.receivedAt) }
      rows.push({ email, position, group, startsGroup, key: email.id, time })
      previousGroup = group
    }
    return { rows, indexes }
  }, [emails, boundaries, snoozedView, locale])
  const accountsById = useMemo(
    () => (accounts ? new Map(accounts.map((account) => [account.id, account])) : null),
    [accounts],
  )
  const viewportRef = useRef<HTMLDivElement>(null)
  const listRef = useRef<HTMLDivElement>(null)
  const searchHintRef = useRef<HTMLDivElement>(null)
  const searchHintHeightRef = useRef(0)
  const hoveredRowRef = useRef<string | null>(null)
  const pointerRef = useRef<{ x: number; y: number } | null>(null)
  const isScrollingRef = useRef(false)
  const scrollIdleTimerRef = useRef<number | null>(null)
  const pendingCodeRequestRef = useRef<{
    key: string
    targets: VerificationTarget[]
    requestCodes: (targets: VerificationTarget[]) => void
  } | null>(null)
  const lastRequestedCodeKeyRef = useRef('')
  const codeDebounceTimerRef = useRef<number | null>(null)
  const hoverControllers = useRef<Map<string, RowHoverController>>(new Map())
  const dateLayout = groupByDate ? `${weekStartsOn}:${dates.today}` : ''
  const scrollAnchor = useRef<{ layout: string; id: string; index: number; position: number } | null>(null)
  const [focusedId, setFocusedId] = useState<string | null>(null)
  const [rootFontSizePx, setRootFontSizePx] = useState(readRootFontSizePx)
  const registerHover = useCallback((emailId: string, controller: RowHoverController | null) => {
    if (controller) hoverControllers.current.set(emailId, controller)
    else hoverControllers.current.delete(emailId)
  }, [])
  const bodyWarmup = useBodyWarmup(onWarmBody, onPrefetchEmail)
  const latestRows = useRef({ rows, rowIndexes })
  useLayoutEffect(() => { latestRows.current = { rows, rowIndexes } })
  const onPointerHoverStart = useCallback((emailId: string, point: { x: number; y: number }) => {
    pointerRef.current = point
    if (isScrollingRef.current) return
    const previous = hoveredRowRef.current
    if (previous && previous !== emailId) hoverControllers.current.get(previous)?.leaveFromShift()
    hoveredRowRef.current = emailId
    const index = latestRows.current.rowIndexes.get(emailId)
    const row = index === undefined ? undefined : latestRows.current.rows[index]
    bodyWarmup.hover(row && 'email' in row ? row.email : undefined)
  }, [bodyWarmup])
  const onPointerHoverEnd = useCallback((emailId: string) => {
    if (hoveredRowRef.current === emailId) {
      hoveredRowRef.current = null
      bodyWarmup.leave()
    }
  }, [bodyWarmup])
  // One right-click menu serves the whole list. The snapshot outlives the open
  // state so the closing animation keeps its content.
  const [menu, setMenu] = useState<{ email: EmailSummary; open: boolean; openedAt: Date } | null>(null)
  // Where focus was when the menu opened; it goes back there when the menu closes.
  const menuReturnFocus = useRef<HTMLElement | null>(null)
  // Old rows of the previous mailbox, and selection mode (whose header holds the
  // batch actions), offer no per-message menu.
  const selectionActive = Boolean(selection?.active)
  const menuDisabled = stale || selectionActive
  // Hiding the controlled popup alone would reopen it when the list is enabled again.
  if (menuDisabled && menu?.open) setMenu({ ...menu, open: false })
  const menuOpenId = !menuDisabled && menu?.open ? menu.email.id : null
  const latestGuards = useRef({ stale, selectionActive, menuOpenId, dateLayout })
  useLayoutEffect(() => { latestGuards.current = { stale, selectionActive, menuOpenId, dateLayout } })
  const swipeEnabled = Boolean(swipe && (swipe.swipeLeft !== 'none' || swipe.swipeRight !== 'none') && !menuDisabled && !menuOpenId)
  const swipeAction = (email: EmailSummary, side: 'left' | 'right') => swipe && swipeEnabled
    ? resolveSwipeAction(email, side === 'left' ? swipe.swipeLeft : swipe.swipeRight,
      {
        onFlag,
        onArchive,
        canArchive,
        onSnooze: onOpenCustomSnooze ? (target) => onOpenCustomSnooze(target, 'presets') : undefined,
        onUnsnooze,
        canSnooze,
        onSetAside,
        onUnsetAside,
        canSetAside,
        onDelete,
      }, swipe.onReaderAction)
    : undefined
  useInboxSwipe(viewportRef, swipeEnabled, (id, side) => {
    const index = rowIndexes.get(id)
    const row = index === undefined ? undefined : rows[index]
    return row && 'email' in row ? swipeAction(row.email, side) : undefined
  })
  const [overscanBudget, setOverscanBudget] = useState(OVERSCAN)
  // The selected, the focused and the menu's row stay mounted however far they
  // scroll away, so the open message keeps its highlight, keyboard focus is never
  // dropped and the menu never loses its row.
  const pinned = useMemo(() => {
    const indexes: number[] = []
    // While a jump commit is degraded (overscan budget 0) the selected row is
    // left unmounted as well: it comes back with the same highlight when
    // scrolled into view, and the jump mounts one card less. Keyboard focus and
    // an open menu keep their rows mounted regardless.
    const ids = overscanBudget === 0 ? [focusedId, menuOpenId] : [selectedId, focusedId, menuOpenId]
    for (const id of ids) {
      const index = id === null ? undefined : rowIndexes.get(id)
      if (index !== undefined) indexes.push(index)
    }
    return indexes
  }, [rowIndexes, selectedId, focusedId, menuOpenId, overscanBudget])
  const rangeExtractor = useCallback(
    (range: Range) => [...new Set([...defaultRangeExtractor(range), ...pinned])].sort((a, b) => a - b),
    [pinned],
  )
  const metrics = DENSITY_METRICS[listDensity]
  const emailRem = metrics.baseRem + (previewLines === 'none' ? 0 : metrics.previewGapRem + PREVIEW_ROWS[previewLines])
  const emailPx = Math.round(emailRem * rootFontSizePx)
  const dateHeadingPx = Math.round(DATE_HEADING_REM * rootFontSizePx)
  const getScrollElement = useCallback(() => viewportRef.current, [])
  const getItemKey = useCallback((index: number) => rows[index]!.key, [rows])
  const estimateSize = useCallback(
    (index: number) => ('heading' in rows[index]! ? dateHeadingPx : emailPx),
    [rows, dateHeadingPx, emailPx],
  )
  const measureRowElement = useCallback(
    (
      element: HTMLDivElement,
      entry: ResizeObserverEntry | undefined,
      instance: Virtualizer<HTMLDivElement, HTMLDivElement>,
    ) => {
      const index = Number(element.dataset.index)
      const fallback = () => {
        const row = rows[index]
        return row && 'heading' in row ? dateHeadingPx : emailPx
      }
      if (entry?.borderBoxSize?.[0]) {
        return Math.round(entry.borderBoxSize[0].blockSize) || fallback()
      }
      if (!entry) {
        const key = rows[index]?.key
        const cached = key !== undefined ? instance.itemSizeCache.get(key) : undefined
        if (typeof cached === 'number' && cached > 0) return cached
      }
      return Math.round(element.getBoundingClientRect().height) || fallback()
    },
    [rows, dateHeadingPx, emailPx],
  )
  // A jump larger than the viewport (PageDown, scrollbar drag, reveal, a swapped list)
  // replaces every rendered row at once. Mounting the visible rows plus the full
  // overscan in one commit costs more than a frame, so a jump commit renders only the
  // visible rows and the overscan widens back in steps over the next animation frames.
  // This listener is registered before the virtualizer mounts its own scroll observer,
  // so the reduced budget is part of the jump commit itself.
  useLayoutEffect(() => {
    const viewport = viewportRef.current
    if (!viewport) return
    let lastTop = viewport.scrollTop
    let frame = 0
    let idleTimer: ReturnType<typeof setTimeout> | undefined
    let step = 0
    const rampSteps = [2, 4, OVERSCAN] as const
    const stopRamp = () => {
      if (frame !== 0) {
        cancelAnimationFrame(frame)
        frame = 0
      }
      if (idleTimer !== undefined) {
        clearTimeout(idleTimer)
        idleTimer = undefined
      }
    }
    const ramp = () => {
      frame = 0
      const next = rampSteps[step]
      step += 1
      if (next === undefined) return
      setOverscanBudget(next)
      if (step < rampSteps.length) frame = requestAnimationFrame(ramp)
    }
    const onScroll = () => {
      const top = viewport.scrollTop
      const delta = Math.abs(top - lastTop)
      lastTop = top
      if (delta <= viewport.clientHeight) return
      stopRamp()
      step = 0
      setOverscanBudget(0)
      // Widen the overscan again once the jump burst stops, so a continuous
      // scrollbar drag keeps every commit at the visible-row budget.
      idleTimer = setTimeout(() => {
        idleTimer = undefined
        frame = requestAnimationFrame(ramp)
      }, JUMP_RAMP_DELAY_MS)
    }
    viewport.addEventListener('scroll', onScroll, { passive: true })
    return () => {
      viewport.removeEventListener('scroll', onScroll)
      stopRamp()
    }
  }, [])
  // The React Compiler cannot memoize the virtualizer, which is fine: nothing here relies on it.
  // eslint-disable-next-line react-hooks/incompatible-library
  const virtualizer = useVirtualizer<HTMLDivElement, HTMLDivElement>({
    count: rows.length,
    getScrollElement,
    getItemKey,
    estimateSize,
    // Round ResizeObserver and fallback measurements consistently and reuse cached sizes on remount.
    measureElement: measureRowElement,
    gap: metrics.rowGap,
    paddingStart: LIST_PADDING,
    paddingEnd: LIST_PADDING,
    overscan: overscanBudget,
    rangeExtractor,
    // Coming back to a list: start where the user left it.
    initialOffset: initialScrollTop,
  })

  const hasSearchBanner = Boolean(searchHint || searchScopeSwitch)
  useLayoutEffect(() => {
    const node = searchHintRef.current
    if (!hasSearchBanner || !node) {
      searchHintHeightRef.current = 0
      return
    }
    searchHintHeightRef.current = node.offsetHeight
    if (typeof ResizeObserver === 'undefined') return
    const observer = new ResizeObserver((entries) => {
      const height = entries[0]?.borderBoxSize?.[0]?.blockSize ?? node.offsetHeight
      searchHintHeightRef.current = Math.round(height)
    })
    observer.observe(node)
    return () => observer.disconnect()
  }, [hasSearchBanner])

  const updateScrollAnchor = useCallback((offset: number) => {
    const currentRows = latestRows.current.rows
    const localOffset = offset - searchHintHeightRef.current
    const first = virtualizer.getVirtualItemForOffset(Math.max(0, localOffset))
    let index = first ? first.index + Number(first.end <= localOffset) : 0
    if (currentRows[index] && 'heading' in currentRows[index]) index++
    const row = currentRows[index]
    scrollAnchor.current = row && 'email' in row
      ? { layout: latestGuards.current.dateLayout, id: row.email.id, index, position: row.position }
      : null
  }, [virtualizer])

  // Keep the same visible message at the same offset when dates are regrouped.
  useLayoutEffect(() => {
    const viewport = viewportRef.current
    if (!viewport) return
    const previous = scrollAnchor.current
    let offset = viewport.scrollTop
    if (previous && previous.layout !== dateLayout && offset > 0) {
      const index = rowIndexes.get(previous.id)
      const row = index === undefined ? undefined : rows[index]
      if (index !== undefined && row && 'email' in row) {
        const mailDelta = row.position - previous.position
        const headingDelta = index - previous.index - mailDelta
        offset += mailDelta * (emailPx + metrics.rowGap) + headingDelta * (dateHeadingPx + metrics.rowGap)
        virtualizer.scrollToOffset(offset)
      }
    }
    updateScrollAnchor(offset)
  }, [dateLayout, rows, rowIndexes, emailPx, dateHeadingPx, metrics.rowGap, virtualizer, updateScrollAnchor])

  const appliedScrollSeq = useRef<number | null>(null)
  useLayoutEffect(() => {
    if (!scrollRestore || stale) return
    if (appliedScrollSeq.current === scrollRestore.seq) return
    appliedScrollSeq.current = scrollRestore.seq
    virtualizer.scrollToOffset(scrollRestore.top)
  }, [scrollRestore, stale, virtualizer])

  // A keyboard move brings its row into view, scrolling only as far as needed.
  // Only a new request scrolls; the list refreshing under it does not.
  const latestIndexes = useRef(rowIndexes)
  useEffect(() => {
    latestIndexes.current = rowIndexes
  }, [rowIndexes])
  useEffect(() => {
    if (!reveal) return
    const index = latestIndexes.current.get(reveal.id)
    if (index !== undefined) virtualizer.scrollToIndex(index, { align: 'auto' })
  }, [reveal, virtualizer])

  // When a hovered row leaves or moves in the list (delete, archive, mark read in Unread,
  // sync), hand hover to whichever email row shifted under the stationary pointer.
  useLayoutEffect(() => {
    if (isScrollingRef.current) return
    const previous = hoveredRowRef.current
    if (!previous) return
    if (stale || selectionActive || menuOpenId !== null) {
      hoverControllers.current.get(previous)?.leaveFromShift()
      hoveredRowRef.current = null
      return
    }
    const point = pointerRef.current
    const list = listRef.current
    if (!point || !list) return
    const next = emailAtPoint(list, point, rows)
    if (next === undefined) {
      if (!rowIndexes.has(previous)) hoveredRowRef.current = null
      return
    }
    if (next === previous) return
    hoverControllers.current.get(previous)?.leaveFromShift()
    hoveredRowRef.current = next
    if (next !== null) hoverControllers.current.get(next)?.enterFromShift()
  }, [rows, rowIndexes, stale, selectionActive, menuOpenId])

  const flushPendingCodeRequest = useCallback(() => {
    if (codeDebounceTimerRef.current !== null) {
      window.clearTimeout(codeDebounceTimerRef.current)
      codeDebounceTimerRef.current = null
    }
    const pending = pendingCodeRequestRef.current
    if (!pending) return
    pendingCodeRequestRef.current = null
    if (pending.key === lastRequestedCodeKeyRef.current) return
    lastRequestedCodeKeyRef.current = pending.key
    pending.requestCodes(pending.targets)
  }, [])

  // Report the scroll offset, suppress synthetic hover churn while scrolling,
  // and wake the row resting under the pointer once scrolling goes idle.
  const reportScrollOffset = useEffectEvent((offset: number) => {
    onScrollOffset?.(offset)
  })
  useLayoutEffect(() => {
    const viewport = viewportRef.current
    if (!viewport) return
    const listNode = listRef.current
    const onScroll = () => {
      const top = viewport.scrollTop
      reportScrollOffset(top)
      updateScrollAnchor(top)
      if (!isScrollingRef.current) {
        isScrollingRef.current = true
        listRef.current?.setAttribute('data-list-scrolling', '')
      }
      bodyWarmup.leave()
      const hovered = hoveredRowRef.current
      if (hovered) {
        // `leaveFromShift` preserves quick actions on a row holding keyboard focus.
        // Clearing `hoveredRowRef` ensures scroll-idle wake restores pointer hover on
        // mouse-clicked rows and re-syncs `pointerHovered` on keyboard-focused rows.
        hoverControllers.current.get(hovered)?.leaveFromShift()
        hoveredRowRef.current = null
      }
      if (scrollIdleTimerRef.current !== null) window.clearTimeout(scrollIdleTimerRef.current)
      scrollIdleTimerRef.current = window.setTimeout(() => {
        scrollIdleTimerRef.current = null
        isScrollingRef.current = false
        listRef.current?.removeAttribute('data-list-scrolling')
        flushPendingCodeRequest()
        const { stale: isStale, selectionActive: isSelecting, menuOpenId: openMenu } = latestGuards.current
        const point = pointerRef.current
        const list = listRef.current
        if (!point || !list || isStale || isSelecting || openMenu !== null) return
        if (list.querySelector('[data-dragging]')) return
        const hitId = emailAtPoint(list, point, latestRows.current.rows)
        if (!hitId || hitId === hoveredRowRef.current) return
        if (hoveredRowRef.current) hoverControllers.current.get(hoveredRowRef.current)?.leaveFromShift()
        hoveredRowRef.current = hitId
        hoverControllers.current.get(hitId)?.enterFromIdle()
        const hitIndex = latestRows.current.rowIndexes.get(hitId)
        const hitRow = hitIndex === undefined ? undefined : latestRows.current.rows[hitIndex]
        bodyWarmup.hover(hitRow && 'email' in hitRow ? hitRow.email : undefined)
      }, SCROLL_IDLE_MS)
    }
    viewport.addEventListener('scroll', onScroll, { passive: true })
    return () => {
      viewport.removeEventListener('scroll', onScroll)
      if (scrollIdleTimerRef.current !== null) {
        window.clearTimeout(scrollIdleTimerRef.current)
        scrollIdleTimerRef.current = null
      }
      isScrollingRef.current = false
      listNode?.removeAttribute('data-list-scrolling')
    }
  }, [bodyWarmup, flushPendingCodeRequest, updateScrollAnchor])

  // Row heights follow density, preview setting and root font size (rem), so a change
  // to any of them drops the cached sizes.
  useEffect(() => {
    virtualizer.measure()
  }, [virtualizer, listDensity, previewLines, rootFontSizePx])
  useEffect(() => {
    let fontSize = getComputedStyle(document.documentElement).fontSize
    const observer = new MutationObserver(() => {
      const next = getComputedStyle(document.documentElement).fontSize
      if (next !== fontSize) {
        fontSize = next
        setRootFontSizePx(parseFloat(next) || 16)
      }
    })
    observer.observe(document.documentElement, { attributes: true, attributeFilter: ['style'] })
    return () => observer.disconnect()
  }, [])

  // Load the next page before the user reaches the end. A failed load is retried
  // only by the button, never automatically.
  const lastVisible = virtualizer.range?.endIndex ?? -1
  const lastVisibleRow = rows[lastVisible]
  const previousVisibleRow = rows[lastVisible - 1]
  const lastVisibleEmail = lastVisibleRow && 'email' in lastVisibleRow ? lastVisibleRow.position
    : previousVisibleRow && 'email' in previousVisibleRow ? previousVisibleRow.position : -1
  useEffect(() => {
    if (hasMore && !loadingMore && !refreshing && !loadMoreError && lastVisibleEmail >= emails.length - LOAD_MORE_THRESHOLD) onLoadMore()
  }, [hasMore, loadingMore, refreshing, loadMoreError, lastVisibleEmail, emails.length, onLoadMore])

  // Previews are fetched for the rows that are rendered (visible plus overscan).
  const virtualItems = virtualizer.getVirtualItems()
  const rendered = virtualItems.flatMap((item) => {
    const row = rows[item.index]
    return 'email' in row ? [row.email] : []
  })
  usePreviewRequests(onRequestPreviews, rendered, previewLines)
  useGaveUpVersion()
  // Unlike mounted overscan/pinned rows, only the actual viewport requests new
  // code recognition. A sender group is never treated as its representative mail.
  const rangeStart = virtualizer.range?.startIndex ?? 0
  const rangeEnd = virtualizer.range?.endIndex ?? -1
  const { codeTargets, codeTargetsKey } = useMemo(() => {
    if (stale || selectionActive || rangeEnd < rangeStart || rows.length === 0) {
      return { codeTargets: [] as VerificationTarget[], codeTargetsKey: '' }
    }
    const targets: VerificationTarget[] = []
    let key = ''
    const upper = Math.min(rangeEnd, rows.length - 1)
    for (let i = Math.max(0, rangeStart); i <= upper; i += 1) {
      const row = rows[i]
      if (!row || !('email' in row)) continue
      const email = row.email
      if (email.senderGroup || email.categoryGroup || email.localOnly) continue
      targets.push({ emailId: email.id, bodyState: email.bodyState })
      key += `${email.id}:${email.bodyState},`
    }
    return { codeTargets: targets, codeTargetsKey: key }
  }, [stale, selectionActive, rangeStart, rangeEnd, rows])
  const requestCodes = verification?.requestVisible
  useEffect(() => {
    if (!requestCodes) {
      pendingCodeRequestRef.current = null
      if (codeDebounceTimerRef.current !== null) {
        window.clearTimeout(codeDebounceTimerRef.current)
        codeDebounceTimerRef.current = null
      }
      return
    }
    if (!isScrollingRef.current && !virtualizer.isScrolling) {
      pendingCodeRequestRef.current = null
      if (codeDebounceTimerRef.current !== null) {
        window.clearTimeout(codeDebounceTimerRef.current)
        codeDebounceTimerRef.current = null
      }
      if (codeTargetsKey === lastRequestedCodeKeyRef.current) return
      lastRequestedCodeKeyRef.current = codeTargetsKey
      requestCodes(codeTargets)
      return
    }
    pendingCodeRequestRef.current = { key: codeTargetsKey, targets: codeTargets, requestCodes }
    if (codeDebounceTimerRef.current !== null) window.clearTimeout(codeDebounceTimerRef.current)
    codeDebounceTimerRef.current = window.setTimeout(() => {
      flushPendingCodeRequest()
    }, CODE_REQUEST_SCROLL_DEBOUNCE_MS)
    return () => {
      if (codeDebounceTimerRef.current !== null) {
        window.clearTimeout(codeDebounceTimerRef.current)
        codeDebounceTimerRef.current = null
      }
    }
  }, [requestCodes, codeTargets, codeTargetsKey, flushPendingCodeRequest, virtualizer])
  useEffect(() => () => {
    pendingCodeRequestRef.current = null
    lastRequestedCodeKeyRef.current = ''
    if (codeDebounceTimerRef.current !== null) {
      window.clearTimeout(codeDebounceTimerRef.current)
      codeDebounceTimerRef.current = null
    }
    requestCodes?.([])
  }, [requestCodes])

  // Outside selection mode a plain click opens; Cmd/Ctrl or Shift starts picking
  // with only that row. Inside, a click toggles and Shift picks the range.
  const handleRowSelect = useStableCallback((email: EmailSummary, intent: RowClick) => {
    if (email.categoryGroup) {
      if (!selection?.active && email.categoryGroup.category !== 'personal') {
        onOpenCategory?.(email.categoryGroup.category, email)
      }
      return
    }
    // A group row opens the sender's list (and in split view auto-opens its newest
    // message in the reader); it never takes part in multi-select picking.
    if (email.senderGroup) {
      if (!selection?.active) (onOpenSenderGroup ?? onViewContact)?.(email)
      return
    }
    if (!selection) onSelect(email)
    else if (!selection.active) {
      if (intent.toggle || intent.range) selection.start(email)
      else onSelect(email)
    } else if (intent.range) selection.extend(email, emails)
    else selection.toggle(email)
  })
  const handleRowFlag = useStableCallback((email: EmailSummary, flag: 'read' | 'starred', wanted: boolean) => {
    onFlag?.(email, flag, wanted)
  })
  const handleRowArchive = useStableCallback((email: EmailSummary, archive: boolean) => {
    onArchive?.(email, archive)
  })
  const handleRowUnsnooze = useStableCallback((email: EmailSummary) => {
    onUnsnooze?.(email)
  })
  const handleRowDelete = useStableCallback((email: EmailSummary) => {
    onDelete?.(email)
  })
  const handleRowRemoveLocal = useStableCallback((email: EmailSummary) => {
    onRemoveLocal?.(email)
  })
  const selectedItems = selection?.items
  const selectedDragItems = useMemo(
    () => (selectionActive && selectedItems ? selectedItems.filter((pickedItem) => !pickedItem.localOnly) : EMPTY_DRAG_ITEMS),
    [selectionActive, selectedItems],
  )
  const canDragRows = canDragEmails && !stale
  const stableOnFlag = onFlag ? handleRowFlag : undefined
  const stableOnArchive = onArchive ? handleRowArchive : undefined
  const stableOnUnsnooze = onUnsnooze ? handleRowUnsnooze : undefined
  const stableOnDelete = onDelete ? handleRowDelete : undefined
  const stableOnRemoveLocal = onRemoveLocal ? handleRowRemoveLocal : undefined
  const swipeNeedsSnooze = Boolean(swipe && (swipe.swipeLeft === 'snooze' || swipe.swipeRight === 'snooze' || swipe.swipeLeft === 'setAside' || swipe.swipeRight === 'setAside'))
  const swipeNeedsSetAside = Boolean(swipe && (swipe.swipeLeft === 'setAside' || swipe.swipeRight === 'setAside'))

  const isRowHighlighted = (target: Extract<ListRow, { email: EmailSummary }>) => {
    const { email } = target
    if (email.id === menuOpenId) return true
    const grouped = Boolean(email.senderGroup || email.categoryGroup)
    if (selection?.active) return !grouped && isRowPicked(selection.isSelected, email)
    return !grouped && email.id === selectedId
  }

  return (
    <ScrollArea
      viewportRef={viewportRef}
      className="min-h-0 flex-1 [&_[data-slot=scroll-area-viewport]]:!overflow-x-hidden [&_[data-slot=scroll-area-viewport]]:overscroll-x-contain [&_[data-slot=scroll-area-viewport]>div]:!block"
    >
      {(searchHint || searchScopeSwitch) && (
        <div ref={searchHintRef} className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1 px-4 pt-3 text-xs text-muted-foreground">
          {searchHint && <p>{windowCapped ? `${searchHint} ${t('mail:syncCoverageLimited')}` : searchHint}</p>}
          {searchScopeSwitch && (
            <button
              type="button"
              className={cn('shrink-0 font-medium text-primary hover:underline', !searchHint && 'ml-auto')}
              onClick={searchScopeSwitch.onSwitch}
            >
              {searchScopeSwitch.label}
            </button>
          )}
        </div>
      )}
      <ContextMenuPrimitive.Root
        disabled={menuDisabled}
        open={menuOpenId !== null}
        onOpenChange={(open) => setMenu((current) => current && {
          ...current,
          open,
          openedAt: open ? new Date() : current.openedAt,
        })}
      >
        <ContextMenuPrimitive.Trigger
          ref={listRef}
          role="list"
          aria-label={t('mail:messageList')}
          aria-busy={stale || undefined}
          style={{ height: virtualizer.getTotalSize() }}
          className={cn(
            'relative px-3 transition-opacity duration-150',
            stale && 'pointer-events-none opacity-50',
          )}
          onMouseMove={(event) => {
            pointerRef.current = { x: event.clientX, y: event.clientY }
          }}
          onMouseDownCapture={(event) => {
            pointerRef.current = { x: event.clientX, y: event.clientY }
          }}
          onMouseLeave={() => {
            pointerRef.current = null
            const previous = hoveredRowRef.current
            hoveredRowRef.current = null
            if (previous) hoverControllers.current.get(previous)?.leaveFromShift()
          }}
          onFocus={(event) => {
            const element = (event.target as HTMLElement).closest<HTMLElement>('[data-index]')
            const row = element ? rows[Number(element.dataset.index)] : undefined
            setFocusedId(row && 'email' in row ? row.email.id : null)
          }}
          onBlur={(event) => {
            if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setFocusedId(null)
          }}
          onContextMenu={(event) => {
            // The native page menu stays blocked by the global guard; this only
            // decides whether the message menu opens, and for which row.
            const row = (event.target as HTMLElement).closest<HTMLElement>('[data-index]')
            const item = row ? rows[Number(row.dataset.index)] : undefined
            if (menuDisabled || !row || !item || 'heading' in item) {
              event.preventBaseUIHandler()
              return
            }
            if (anchorContextMenuAt(event, row)) return
            const active = document.activeElement
            menuReturnFocus.current = active instanceof HTMLElement && active !== document.body ? active : null
            setMenu({ email: item.email, open: false, openedAt: new Date() })
          }}
        >
          {virtualItems.map((item) => {
            const row = rows[item.index]
            const offsetY = Math.round(item.start)
            if ('heading' in row) {
              const group = row.heading
              const label = t(DATE_GROUP_LABELS[group])
              return (
                <div key={item.key} data-index={item.index} ref={virtualizer.measureElement}
                  role="presentation" data-slot="email-date-heading" style={{ transform: `translateY(${offsetY}px)` }}
                  className="absolute inset-x-7 flex h-5 items-end text-xs font-medium text-muted-foreground">
                  {onDateGroup && !selectionActive && group !== 'future' ? (
                    <button type="button" tabIndex={-1} className="cursor-pointer hover:text-foreground"
                      onMouseDown={(event) => event.preventDefault()}
                      onClick={() => onDateGroup(group)}>{label}</button>
                  ) : <span aria-hidden>{label}</span>}
                </div>
              )
            }
            const { email, position, group, startsGroup, time: rowTime } = row
            const nextRow = rows[item.index + 1]
            const showDivider = listDividers && Boolean(nextRow && 'email' in nextRow)
            const dividerHidden = showDivider && nextRow && 'email' in nextRow
              ? isRowHighlighted(row) || isRowHighlighted(nextRow)
              : false
            const canArchiveRow = Boolean(onArchive && canArchive?.(email))
            let leftSwipe = undefined
            let rightSwipe = undefined
            if (swipe && swipeEnabled) {
              const canSnoozeRow = swipeNeedsSnooze
                ? (canSnooze?.(email) ?? canArchive?.(email) ?? false)
                : false
              const canSetAsideRow = swipeNeedsSetAside
                ? (canSetAside?.(email) ?? canSnoozeRow)
                : false
              const swipeCaps: SwipeVisualCapabilities = {
                hasFlag: Boolean(onFlag),
                hasArchive: Boolean(onArchive),
                canArchive: canArchiveRow,
                hasSnooze: Boolean(onOpenCustomSnooze),
                hasUnsnooze: Boolean(onUnsnooze),
                canSnooze: canSnoozeRow,
                hasSetAside: Boolean(onSetAside),
                hasUnsetAside: Boolean(onUnsetAside),
                canSetAside: canSetAsideRow,
                hasDelete: Boolean(onDelete),
              }
              leftSwipe = resolveSwipeVisual(email, swipe.swipeLeft, swipeCaps)
              rightSwipe = resolveSwipeVisual(email, swipe.swipeRight, swipeCaps)
            }
            const isGroupRow = Boolean(email.senderGroup || email.categoryGroup)
            const canCheckCode = !selectionActive && !isGroupRow && !email.localOnly
            const verificationToken = getRowVerificationToken(verification, email.id, canCheckCode)
            const previewGivenUp = email.previewState === 'missing' && email.bodyState !== 'ready' && isGivenUp(email.id)
            const rowPicked = selection ? isRowPicked(selection.isSelected, email) : false
            return (
              <Fragment key={item.key}>
                <MemoizedEmailCard
                  ref={virtualizer.measureElement}
                  index={item.index}
                  position={position}
                  count={emails.length}
                  offsetY={offsetY}
                  locale={locale}
                  todayStartMs={dates.today}
                  email={email}
                  canDrag={canDragRows}
                  selectedDragItems={selectionActive && rowPicked ? selectedDragItems : undefined}
                  time={rowTime}
                  dateGroupLabel={startsGroup && group ? t(DATE_GROUP_LABELS[group]) : undefined}
                  sentView={sentView}
                  snoozedView={snoozedView}
                  account={accountsById?.get(email.accountId) ?? null}
                  selected={!isGroupRow && email.id === selectedId}
                  listDensity={listDensity}
                  previewLines={previewLines}
                  mailboxLabel={mailboxLabel}
                  tagIndicator={tagIndicator}
                  showOfflineMarker={showOfflineMarker}
                  onFlag={stableOnFlag}
                  onArchive={stableOnArchive}
                  onUnsnooze={stableOnUnsnooze}
                  onDelete={stableOnDelete}
                  onRemoveLocal={stableOnRemoveLocal}
                  canArchiveRow={canArchiveRow}
                  verification={verification}
                  verificationToken={verificationToken}
                  previewGivenUp={previewGivenUp}
                  canSelect={Boolean(selection) && !stale}
                  selectionMode={selectionActive}
                  picked={rowPicked}
                  leftSwipe={leftSwipe}
                  rightSwipe={rightSwipe}
                  menuOpen={email.id === menuOpenId}
                  isScrollingRef={isScrollingRef}
                  registerHover={registerHover}
                  onPointerHoverStart={onPointerHoverStart}
                  onPointerHoverEnd={onPointerHoverEnd}
                  categoriesById={categoriesById}
                  tagsById={tagsById}
                  activeTagId={activeTagId}
                  highlightMap={highlightMap}
                  onRowSelect={handleRowSelect}
                />
                {showDivider && (
                  <div
                    aria-hidden="true"
                    data-slot="mail-list-divider"
                    data-hidden={dividerHidden ? '' : undefined}
                    style={{ transform: `translateY(${Math.round(item.end) + Math.floor(metrics.rowGap / 2)}px)` }}
                    className="mail-list-divider pointer-events-none absolute inset-x-5 h-px"
                  />
                )}
              </Fragment>
            )
          })}
        </ContextMenuPrimitive.Trigger>
        {menu && (
          <EmailContextMenuContent
            email={menu.email}
            openedAt={menu.openedAt}
            // A group row is no single message: only its contact or category items are offered.
            onOpen={menu.email.senderGroup || menu.email.categoryGroup ? undefined : onSelect}
            onRespond={menu.email.senderGroup || menu.email.categoryGroup ? undefined : onRespond}
            onFlag={menu.email.senderGroup || menu.email.categoryGroup ? undefined : onFlag}
            onArchive={menu.email.senderGroup || menu.email.categoryGroup ? undefined : onArchive}
            onSnooze={menu.email.senderGroup || menu.email.categoryGroup ? undefined : onSnooze}
            onUnsnooze={menu.email.senderGroup || menu.email.categoryGroup ? undefined : onUnsnooze}
            onOpenCustomSnooze={menu.email.senderGroup || menu.email.categoryGroup ? undefined : onOpenCustomSnooze}
            canSnooze={canSnooze}
            onSetAside={menu.email.senderGroup || menu.email.categoryGroup ? undefined : onSetAside}
            onUnsetAside={menu.email.senderGroup || menu.email.categoryGroup ? undefined : onUnsetAside}
            canSetAside={canSetAside}
            onWatchReply={menu.email.senderGroup || menu.email.categoryGroup ? undefined : onWatchReply}
            onUnwatchReply={menu.email.senderGroup || menu.email.categoryGroup ? undefined : onUnwatchReply}
            onOpenCustomWatchReply={menu.email.senderGroup || menu.email.categoryGroup ? undefined : onOpenCustomWatchReply}
            canWatchReply={canWatchReply}
            onDelete={menu.email.senderGroup || menu.email.categoryGroup ? undefined : onDelete}
            onRemoveLocal={menu.email.senderGroup || menu.email.categoryGroup ? undefined : onRemoveLocal}
            canArchive={canArchive}
            {...(menu.email.senderGroup || menu.email.categoryGroup ? {} : moving)}
            // Rows of a Sent view show recipients, not senders: no contact items there.
            onViewContact={sentView || menu.email.categoryGroup ? undefined : onViewContact}
            onAggregate={sentView || menu.email.categoryGroup ? undefined : onAggregate}
            onGroupMode={onGroupMode}
            onSubjectAction={onSubjectAction}
            onRenameAggregation={sentView || menu.email.categoryGroup ? undefined : onRenameAggregation}
            isAggregated={menu.email.senderGroup ? () => true : isAggregated}
            onSetPriority={sentView || menu.email.categoryGroup ? undefined : onSetPriority}
            isPriority={isPriority}
            onBlockSender={sentView || menu.email.categoryGroup ? undefined : onBlockSender}
            onUnblockSender={sentView || menu.email.categoryGroup ? undefined : onUnblockSender}
            isBlocked={isBlocked}
            isOwnSender={isOwnSender}
            categories={categories}
            getSenderCategory={sentView || menu.email.categoryGroup ? undefined : getSenderCategory}
            onSetSenderCategory={sentView || menu.email.categoryGroup ? undefined : onSetSenderCategory}
            onCreateCategory={sentView || menu.email.categoryGroup ? undefined : onCreateCategory}
            onEditCategory={onEditCategory}
            onOpenCategory={onOpenCategory}
            onSwitchCategoryToSplit={onSwitchCategoryToSplit}
            onMarkCategoryRead={onMarkCategoryRead}
            onArchiveCategory={onArchiveCategory}
            tags={menu.email.senderGroup || menu.email.categoryGroup ? undefined : tags}
            onToggleTag={menu.email.senderGroup || menu.email.categoryGroup ? undefined : onToggleTag}
            onOpenTagPicker={menu.email.senderGroup || menu.email.categoryGroup ? undefined : onOpenTagPicker}
            onCreateRule={sentView || menu.email.senderGroup || menu.email.categoryGroup ? undefined : onCreateRule}
            onAiCreateRule={sentView || menu.email.senderGroup || menu.email.categoryGroup ? undefined : onAiCreateRule}
            canAiCreateRule={canAiCreateRule}
            onPrint={menu.email.senderGroup || menu.email.categoryGroup ? undefined : onPrint}
            viewingContact={viewingContact}
            finalFocus={() => {
              // Back to where focus was (the row, after Shift+F10 or the menu key);
              // never into the list just because the mouse was used.
              const target = menuReturnFocus.current
              menuReturnFocus.current = null
              return target?.isConnected ? target : false
            }}
          />
        )}
      </ContextMenuPrimitive.Root>
      {hasMore && (
        <div className="flex flex-col items-center gap-2 px-3 pb-3">
          {loadMoreError && <p role="alert" className="text-sm text-destructive">{loadMoreError}</p>}
          <Button variant="outline" disabled={loadingMore || refreshing} onClick={onLoadMore}>
            {loadingMore ? t('mail:loadingEllipsis') : t('mail:loadMore')}
          </Button>
        </div>
      )}
      {!hasMore && historyCoverage && <HistoryCoveragePrompt {...historyCoverage} dateSearch={hasDateFilter} />}
      {windowCapped && !searchHint && (
        <p className="px-3 pb-3 text-center text-xs text-muted-foreground">{t('mail:syncCoverageLimited')}</p>
      )}
    </ScrollArea>
  )
}

function emailAtPoint(list: HTMLElement, point: { x: number; y: number }, rows: ListRow[]): string | null | undefined {
  if (typeof document.elementFromPoint !== 'function') return undefined
  const hit = document.elementFromPoint(point.x, point.y)
  if (!hit || !list.contains(hit)) return null
  const item = hit.closest<HTMLElement>('[data-index]')
  const row = item ? rows[Number(item.dataset.index)] : undefined
  return row && 'email' in row ? row.email.id : null
}

function HistoryCoveragePrompt({ dateSearch, ...historyCoverage }: HistoryCoveragePrompt & { dateSearch?: boolean }) {
  if (historyCoverage.historyReachedEnd || !historyCoverage.syncedAfter) return null
  return (
    <div className="flex flex-col items-center gap-1 px-3 pb-3 text-center text-xs text-muted-foreground">
      <div className="flex flex-wrap items-center justify-center gap-x-2 gap-y-1">
        <span>{t(dateSearch ? 'mail:dateSearchSyncCoverage' : 'mail:syncRangeSyncedAfter', { date: historyCoverage.syncedAfter })}</span>
        {historyCoverage.canLoadOlder && historyCoverage.onLoadOlder && (
          <Button
            type="button"
            variant="link"
            size="xs"
            className="h-auto p-0 text-xs"
            disabled={historyCoverage.loadingOlder}
            onClick={historyCoverage.onLoadOlder}
          >
            {historyCoverage.loadingOlder ? t('mail:loadingOlder') : t('mail:loadOlder')}
          </Button>
        )}
        {historyCoverage.onAdjustSyncRange && (
          <Button
            type="button"
            variant="link"
            size="xs"
            className="h-auto p-0 text-xs"
            onClick={historyCoverage.onAdjustSyncRange}
          >
            {t('mail:adjustSyncRange')}
          </Button>
        )}
      </div>
      {historyCoverage.loadOlderError && (
        <p role="alert" className="text-destructive">
          {historyCoverage.loadOlderError}
        </p>
      )}
    </div>
  )
}

/** Memoized so a Workbench re-render caused by unrelated state does not redraw this component. */
export const EmailList = memo(EmailListImpl)
