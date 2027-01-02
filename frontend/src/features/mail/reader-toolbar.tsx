import { useLayoutEffect, useMemo, useRef, useState, type ReactNode, type Ref } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon, type IconSvgElement } from '@hugeicons/react'
import {
  Archive03Icon,
  ArrowLeft01Icon,
  Bookmark02Icon,
  Calendar03Icon,
  Cancel01Icon,
  Clock01Icon,
  Delete02Icon,
  FileExportIcon,
  FilterHorizontalIcon,
  FolderDownloadIcon,
  FolderExportIcon,
  InboxIcon,
  LanguagesIcon,
  Mail01Icon,
  MailOpen01Icon,
  Moon02Icon,
  MoreHorizontalIcon,
  PencilEdit02Icon,
  PrinterIcon,
  RefreshIcon,
  SortByDown02Icon,
  SortByUp02Icon,
  SourceCodeIcon,
  SparklesIcon,
  StarIcon,
  StarOffIcon,
  Sun02Icon,
  Tag01Icon,
  Unarchive03Icon,
  UnfoldLessIcon,
  UnfoldMoreIcon,
  UserMultiple02Icon,
} from '@hugeicons/core-free-icons'
import { MailForwardIcon, ReplyAllIcon, ReplyIcon } from './mail-action-icons'
import type { EmailSummary, MailTag, ThreadOrder, UiArea, WeekStartsOn } from '@/generated/accounts'
import { Button } from '@/components/ui/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { IconButton } from '@/components/icon-button'
import { FailureBoundary } from '@/components/failure-boundary'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { AiMark } from '@/features/ai/ai-mark'
import { t } from '@/i18n'
import { displayName, formatScheduledTime } from './format'
import { openIntent, type OpenIntent } from '@/features/outbox/use-compose'
import { ReadStatusButton } from './read-status-button'
import { MoveButtons } from './move-buttons'
import type { MoveMenu, RespondKind } from './email-menu-actions'
import { TranslationToolbarGroup } from './translation/translation-toolbar'
import type { EmailTranslation } from './translation/use-email-translation'
import { SummaryToolbarButton } from './summary/summary-panel'
import type { EmailSummaryState } from './summary/use-email-summary'
import type { EmailActionItemsState } from './action-items/use-email-action-items'
import { SnoozePickerDialog, SnoozePopover } from './snooze-picker'
import { WatchReplyPickerDialog, WatchReplyPopover } from '@/features/composer/watch-reply-menu'
import { buildWatchReplyPresets, type WatchReplyPresetId } from '@/features/composer/watch-reply-presets'
import { MailReply01Icon } from '@hugeicons/core-free-icons'
import { buildSnoozePresets, snoozePresetLabelKey } from './snooze-presets'
import { TagPickerDialog, TagPickerPopover } from './tag-picker'
import {
  GROUP_GAP_PX,
  ICON_SLOT_PX,
  OVERFLOW_BUTTON_PX,
  TRANSLATION_SLOT_PX,
  labelledSlotPx,
  pickLabelMode,
  type TierWidths,
  type ToolbarLabelMode,
} from './reader-toolbar-metrics'

export type ReaderToolbarThreadControls = {
  canExpandAll: boolean
  allExpanded: boolean
  onToggleExpandAll: () => void
  threadOrder?: ThreadOrder
  onThreadOrderChange?: (order: ThreadOrder) => void
}

export type ReaderToolbarProps = {
  summary: EmailSummary | null
  backButton?: Ref<HTMLButtonElement>
  onClose: () => void
  onFlag: (email: EmailSummary, flag: 'read' | 'starred', wanted: boolean) => void
  onRespond: (kind: RespondKind, intent?: OpenIntent) => void
  /** Sent-like mail offers "Edit as New" as a toolbar button; other mail keeps it in the more menu. */
  editAsNewProminent?: boolean
  onDelete?: (email: EmailSummary) => void
  onRemoveLocal?: () => void
  onArchive?: (email: EmailSummary, archive: boolean) => void
  onSnooze?: (email: EmailSummary, until: Date) => void
  onUnsnooze?: (email: EmailSummary) => void
  onSetAside?: (email: EmailSummary) => void
  onUnsetAside?: (email: EmailSummary) => void
  onWatchReply?: (email: EmailSummary, until: Date) => void
  onUnwatchReply?: (email: EmailSummary) => void
  weekStartsOn?: WeekStartsOn
  moving?: MoveMenu
  tags?: MailTag[]
  tagBusy?: boolean
  onToggleTag?: (email: EmailSummary, tagId: string, attach: boolean) => Promise<void>
  onCreateAndApplyTag?: (email: EmailSummary, name: string, color: string) => Promise<void>
  onCreateRule?: (email: EmailSummary) => void
  onAiCreateRule?: (email: EmailSummary) => void
  translation?: EmailTranslation
  aiSummary?: EmailSummaryState
  actionItems?: EmailActionItemsState
  threadControls?: ReaderToolbarThreadControls
  /** Optional dark-mode original-light toggle for HTML email bodies. */
  lightPreview?: {
    active: boolean
    onToggle: () => void
  }
  /** Re-fetches the remote message body from the server (IMAP / EWS only). */
  onRefetchBody?: () => void
  refetchingBody?: boolean
  /** Opens the offline RFC 5322 headers & delivery-source inspector dialog. */
  onViewHeaders?: () => void
  /** Prints the current email or expanded conversation messages. */
  onPrint?: () => void
  /** Uses the conversation-level label ("Print conversation…") when printing multiple messages. */
  printConversation?: boolean
  /** Pinned right-hand slot rendered immediately before the Close button (e.g., Single / Thread Tabs). */
  pinnedRight?: ReactNode
  /** Conversation-level triage overrides for Zone 2 (Archive / Move / Delete). */
  conversationTriage?: {
    active: boolean
    archived?: boolean
    allLocalOnly?: boolean
  }
  /** Override for single-message archived state (e.g. server Archive folder); defaults to `summary?.archived`. */
  isArchived?: boolean
  /** Optional toggle for the reader's Context Inspector side panel (#379). */
  contextInspector?: {
    open: boolean
    onToggle: () => void
  }
  report: (area: UiArea) => void
}

const RESPOND_ACTIONS = [
  ['reply', 'mail:reply', ReplyIcon],
  ['replyAll', 'mail:replyAll', ReplyAllIcon],
  ['forward', 'mail:forward', MailForwardIcon],
] as const satisfies readonly (readonly ['reply' | 'replyAll' | 'forward', string, IconSvgElement])[]

const WATCH_REPLY_PRESET_LABEL_KEY = {
  in1Day: 'composer:watchReply.in1Day',
  in2Days: 'composer:watchReply.in2Days',
  in3Days: 'composer:watchReply.in3Days',
  in1Week: 'composer:watchReply.in1Week',
} as const satisfies Record<WatchReplyPresetId, string>

/**
 * Computes the lowest visible priority tier (`1` = show all tiers inline,
 * `2` = collapse tier 1, `3` = collapse tiers 1-2, `4` = collapse tiers 1-3,
 * `5` = collapse everything into `···`) for a given available width.
 * When `availableWidth <= 0` (e.g. jsdom / before layout), returns `1` so all
 * controls render inline.
 */
function computeMinVisibleTier(
  availableWidth: number,
  tierWidths: Record<1 | 2 | 3 | 4, number>,
  alwaysShowOverflow = false,
): 1 | 2 | 3 | 4 | 5 {
  if (availableWidth <= 0) return 1
  const budget = Math.max(0, availableWidth - OVERFLOW_BUTTON_PX)
  const totalAll = tierWidths[4] + tierWidths[3] + tierWidths[2] + tierWidths[1]
  if (totalAll <= (alwaysShowOverflow ? budget : availableWidth)) return 1
  if (tierWidths[4] + tierWidths[3] + tierWidths[2] <= budget) return 2
  if (tierWidths[4] + tierWidths[3] <= budget) return 3
  if (tierWidths[4] <= budget) return 4
  return 5
}

/**
 * Shared responsive top toolbar for single-email and conversation readers.
 * Pinned controls (`← Back` on the left, `Single / Thread` tabs and `✕ Close`
 * on the right) never get clipped; when space tightens, lower-priority actions
 * progressively fold into a `···` menu in priority order.
 */
function ToolbarDivider() {
  return (
    <span
      aria-hidden="true"
      data-slot="toolbar-divider"
      className="mx-1 h-3.5 w-px shrink-0 bg-foreground/15 [&:has(+[data-slot=toolbar-zone]:empty)]:hidden"
    />
  )
}

function CollapsedSummaryMenuItem({ aiSummary }: { aiSummary: EmailSummaryState }) {
  return (
    <DropdownMenuItem
      onClick={() => {
        if (aiSummary.shown) aiSummary.toggleCollapsed()
        else aiSummary.generate(aiSummary.preferredStyle, aiSummary.preferredLanguage)
      }}
    >
      <AiMark className="size-4" />
      <span>{t('mail:summaryButton')}</span>
    </DropdownMenuItem>
  )
}

function CollapsedTranslationMenuItem({ translation }: { translation: EmailTranslation }) {
  return (
    <DropdownMenuItem
      onClick={() => {
        if (translation.configured || translation.status?.translation) translation.toggle()
        else translation.openSettings()
      }}
    >
      <HugeiconsIcon icon={LanguagesIcon} />
      <span>
        {translation.translationVisible
          ? t('mail:translationShowOriginal')
          : t('mail:translateButton')}
      </span>
    </DropdownMenuItem>
  )
}

export function ReaderToolbar({
  summary,
  backButton,
  onClose,
  onFlag,
  onRespond,
  editAsNewProminent = false,
  onDelete,
  onRemoveLocal,
  onArchive,
  onSnooze,
  onUnsnooze,
  onSetAside,
  onUnsetAside,
  onWatchReply,
  onUnwatchReply,
  weekStartsOn = 'monday',
  moving,
  tags,
  tagBusy = false,
  onToggleTag,
  onCreateAndApplyTag,
  onCreateRule,
  onAiCreateRule,
  translation,
  aiSummary,
  actionItems,
  threadControls,
  lightPreview,
  onRefetchBody,
  refetchingBody = false,
  onViewHeaders,
  onPrint,
  printConversation = false,
  pinnedRight,
  conversationTriage,
  isArchived,
  contextInspector,
  report,
}: ReaderToolbarProps) {
  const { i18n } = useTranslation()
  const language = i18n.language
  const actionsAreaRef = useRef<HTMLDivElement>(null)
  const [availableWidth, setAvailableWidth] = useState(0)
  const [customSnoozeOpen, setCustomSnoozeOpen] = useState(false)
  const [customWatchReplyOpen, setCustomWatchReplyOpen] = useState(false)
  const [tagDialogOpen, setTagDialogOpen] = useState(false)
  const [menuOpenedAt, setMenuOpenedAt] = useState(() => new Date())

  const localOnly = summary?.localOnly === true
  const triageConversation = Boolean(conversationTriage?.active)
  const triageLocalOnly = conversationTriage ? Boolean(conversationTriage.allLocalOnly) : localOnly
  const triageArchived = conversationTriage ? Boolean(conversationTriage.archived) : Boolean(isArchived ?? summary?.archived)
  const archiveLabel = t(
    triageConversation
      ? (triageArchived ? 'mail:unarchiveConversation' : 'mail:archiveConversation')
      : (triageArchived ? 'mail:unarchive' : 'mail:archive'),
  )
  const deleteLabel = t(triageConversation ? 'mail:deleteConversation' : 'mail:delete')
  const moveToLabel = t(triageConversation ? 'mail:moveConversationTo' : 'mail:moveTo')
  const allowMoveSlot = Boolean(summary && !triageLocalOnly)
  const canUnsetAside = Boolean(summary && !localOnly && summary.setAside && onUnsetAside)
  const canMoveToInbox = Boolean(allowMoveSlot && summary && moving?.onMoveToInbox && moving.canMoveToInbox?.(summary))
  const canMove = Boolean(allowMoveSlot && summary && moving?.onMove)
  const canSave = Boolean(allowMoveSlot && summary && moving?.onSaveToLocal && (moving.canSaveToLocal?.(summary) ?? true))
  const canExport = Boolean(summary && !localOnly && moving?.onExportLocal && moving.canExportLocal?.(summary))
  const hasTagging = Boolean(tags && onToggleTag && onCreateAndApplyTag)
  const hasAiSummary = Boolean(aiSummary?.available && summary)
  const hasTranslation = Boolean(translation?.available && !localOnly && summary)
  const hasLightPreview = Boolean(lightPreview && summary)
  const hasExpandAll = Boolean(threadControls?.canExpandAll)
  const hasThreadOrder = Boolean(threadControls?.onThreadOrderChange)
  const showSnoozeControl = !localOnly
  const snoozeEnabled = Boolean(summary && onSnooze && !localOnly)
  const watchReplyEnabled = Boolean(summary && onWatchReply && !snoozeEnabled)
  const watchReplyActive = Boolean(summary?.watchReplyUntil || summary?.watchReplyPending)
  const showFollowUpSlot = watchReplyEnabled || showSnoozeControl

  useLayoutEffect(() => {
    const node = actionsAreaRef.current
    if (!node) return
    const update = () => setAvailableWidth(node.clientWidth)
    update()
    if (typeof ResizeObserver === 'undefined') return
    const observer = new ResizeObserver((entries) => {
      const width = entries[0]?.contentRect.width ?? node.clientWidth
      setAvailableWidth(Math.floor(width))
    })
    observer.observe(node)
    return () => observer.disconnect()
  }, [])

  const layoutWidths = useMemo(() => {
    // Names follow the active language, so re-measure whenever it changes.
    const label = i18n.getFixedT(language, 'mail')
    const text = {
      reply: label('reply'),
      replyAll: label('replyAll'),
      forward: label('forward'),
      editAsNew: label('editAsNew'),
    }
    const build = (mode: ToolbarLabelMode): TierWidths => {
      const slot = (value: string, labelled: boolean) => (labelled ? labelledSlotPx(value) : ICON_SLOT_PX)
      const respondLabels = mode === 'respond'
      // Tier 4 (highest priority — last to collapse): Reply + Archive/Delete (or Reply + RemoveLocal)
      const t4 = slot(text.reply, respondLabels)
        + (triageLocalOnly
          ? (onRemoveLocal ? GROUP_GAP_PX + ICON_SLOT_PX : 0)
          : GROUP_GAP_PX + ICON_SLOT_PX + ICON_SLOT_PX)
      // Tier 3: ReplyAll + Forward (+ Edit as New for sent mail) + Return to Inbox (when set aside) + Move / MoveToInbox
      let t3 = slot(text.replyAll, respondLabels) + slot(text.forward, respondLabels)
      if (editAsNewProminent) t3 += slot(text.editAsNew, respondLabels)
      if (canUnsetAside) t3 += ICON_SLOT_PX
      if (canMoveToInbox) t3 += ICON_SLOT_PX
      if (canMove) t3 += ICON_SLOT_PX
      // Tier 2 (Zone 3 — Status & Follow-up): Read/Unread + Star + Tags + Snooze/Watch-for-Reply
      const read = localOnly ? 0 : ICON_SLOT_PX
      const star = localOnly ? 0 : ICON_SLOT_PX
      const tag = hasTagging ? ICON_SLOT_PX : 0
      const followUp = showFollowUpSlot ? ICON_SLOT_PX : 0
      const zone3 = read + star + tag + followUp
      const t2 = zone3 > 0 ? GROUP_GAP_PX + zone3 : 0
      // Tier 1 (Zone 4 — Reading & View Helpers, first to collapse): AI Summary, Translation, Light preview, ExpandAll, ThreadOrder
      const zone4 = (hasAiSummary ? ICON_SLOT_PX : 0)
        + (hasTranslation ? TRANSLATION_SLOT_PX : 0)
        + (hasLightPreview ? ICON_SLOT_PX : 0)
        + (hasExpandAll ? ICON_SLOT_PX : 0)
        + (hasThreadOrder ? ICON_SLOT_PX : 0)
      const t1 = zone4 > 0 ? GROUP_GAP_PX + zone4 : 0
      return { 1: t1, 2: t2, 3: t3, 4: t4 }
    }
    return { none: build('none'), respond: build('respond') }
  }, [i18n, language, localOnly, triageLocalOnly, onRemoveLocal, canUnsetAside, canMoveToInbox, canMove, hasTagging, showFollowUpSlot, hasAiSummary, hasTranslation, hasLightPreview, hasExpandAll, hasThreadOrder, editAsNewProminent])

  const hasLocalFileActions = Boolean(summary && (canSave || canExport))
  const hasPrint = Boolean(onPrint && summary)
  const hasRefetchBody = Boolean(onRefetchBody && summary && !localOnly)
  const hasViewHeaders = Boolean(onViewHeaders && summary)
  const hasEditAsNew = Boolean(summary && onRespond)
  const hasCreateRule = Boolean(onCreateRule && summary && !localOnly && summary.from.address.trim() !== '')
  const hasAiCreateRule = Boolean(onAiCreateRule && summary && !localOnly && summary.from.address.trim() !== '')
  const alwaysShowMoreMenu = hasLocalFileActions || hasPrint || hasRefetchBody || hasViewHeaders || hasCreateRule || hasAiCreateRule || (hasEditAsNew && !editAsNewProminent)
  const minTier = computeMinVisibleTier(availableWidth, layoutWidths.none, alwaysShowMoreMenu)
  const labelMode: ToolbarLabelMode = minTier === 1 ? pickLabelMode(availableWidth, layoutWidths, alwaysShowMoreMenu) : 'none'
  const showRespondLabels = labelMode === 'respond'
  const showT4 = minTier <= 4
  const showT3 = minTier <= 3
  const showT2 = minTier <= 2
  const showT1 = minTier <= 1

  const hasTier1 = hasAiSummary || hasTranslation || hasLightPreview || hasExpandAll || hasThreadOrder
  const hasTier2 = !localOnly || hasTagging || watchReplyEnabled
  const hasCollapsedTier1 = !showT1 && hasTier1
  const hasCollapsedTier2 = !showT2 && hasTier2
  const hasCollapsedTier3 = !showT3
  const hasCollapsedTier4 = !showT4
  const hasOverflow = hasCollapsedTier1 || hasCollapsedTier2 || hasCollapsedTier3 || hasCollapsedTier4
  const showEditAsNewInline = hasEditAsNew && editAsNewProminent && showT3
  const hasEditAsNewInMenu = hasEditAsNew && !showEditAsNewInline
  const hasMoreMenu = hasOverflow || hasLocalFileActions || hasPrint || hasRefetchBody || hasViewHeaders || hasEditAsNewInMenu || hasCreateRule || hasAiCreateRule

  const showZone1 = showT4
  const showZone2 = showT4 && (!triageLocalOnly || Boolean(onRemoveLocal))
  const showZone3 = showT2 && hasTier2
  const showZone4 = showT1 && hasTier1

  const snoozePresets = useMemo(() => buildSnoozePresets(menuOpenedAt), [menuOpenedAt])
  const watchReplyPresets = useMemo(() => buildWatchReplyPresets(menuOpenedAt), [menuOpenedAt])

  return (
    <div
      className="flex h-12 shrink-0 items-center gap-1 px-3"
      role="toolbar"
      aria-label={t('mail:messageActions')}
    >
      {backButton && (
        <Button
          ref={backButton}
          variant="ghost"
          size="icon"
          className="shrink-0"
          aria-label={t('mail:backToMessageList')}
          title={t('mail:backToMessageList')}
          onClick={onClose}
        >
          <HugeiconsIcon icon={ArrowLeft01Icon} />
        </Button>
      )}

      <div ref={actionsAreaRef} className="flex min-w-0 flex-1 items-center gap-1 overflow-hidden">
        {/* Zone 1 · Respond group (leftmost anchor, wide-mode text labels) */}
        {showZone1 && (
          <div data-slot="toolbar-zone" className="flex shrink-0 items-center gap-1 empty:hidden">
            {RESPOND_ACTIONS.map(([kind, key, icon]) => {
              const visible = kind === 'reply' ? showT4 : showT3
              if (!visible) return null
              return (
                <IconButton
                  key={kind}
                  label={t(key)}
                  showLabel={showRespondLabels}
                  disabled={!summary}
                  onClick={(event) => onRespond(kind, openIntent(event))}
                >
                  <HugeiconsIcon icon={icon} />
                </IconButton>
              )
            })}
            {showEditAsNewInline && (
              <IconButton
                label={t('mail:editAsNew')}
                showLabel={showRespondLabels}
                disabled={!summary}
                onClick={(event) => onRespond('editAsNew', openIntent(event))}
              >
                <HugeiconsIcon icon={PencilEdit02Icon} />
              </IconButton>
            )}
          </div>
        )}

        {showZone1 && showZone2 && <ToolbarDivider />}

        {/* Zone 2 · Immediate Triage group */}
        {showZone2 && (
          <div data-slot="toolbar-zone" className="flex shrink-0 items-center gap-1 empty:hidden">
            {triageLocalOnly ? (
              onRemoveLocal && (
                <IconButton label={t('mail:removeLocalCopy')} onClick={onRemoveLocal}>
                  <HugeiconsIcon icon={Delete02Icon} />
                </IconButton>
              )
            ) : (
              <>
                <IconButton
                  label={archiveLabel}
                  tip={summary && !onArchive ? t('mail:archiveInboxOnly') : undefined}
                  disabled={!summary || !onArchive}
                  onClick={() => summary && onArchive?.(summary, !triageArchived)}
                >
                  <HugeiconsIcon icon={triageArchived ? Unarchive03Icon : Archive03Icon} />
                </IconButton>
                {showT3 && canUnsetAside && summary && (
                  <IconButton
                    label={t('mail:unsetAside')}
                    tip={`${t('mail:unsetAside')} · P`}
                    onClick={() => onUnsetAside?.(summary)}
                  >
                    <HugeiconsIcon icon={InboxIcon} />
                  </IconButton>
                )}
                {showT3 && <MoveButtons summary={summary} moving={moving} isConversation={triageConversation} allowLocalSummary={!triageLocalOnly} />}
                <IconButton
                  label={deleteLabel}
                  disabled={!summary || !onDelete}
                  onClick={() => summary && onDelete?.(summary)}
                >
                  <HugeiconsIcon icon={Delete02Icon} />
                </IconButton>
              </>
            )}
          </div>
        )}

        {(showZone1 || showZone2) && showZone3 && <ToolbarDivider />}

        {/* Zone 3 · Status & Follow-up group (Tier 2) */}
        {showZone3 && (
          <div data-slot="toolbar-zone" className="flex shrink-0 items-center gap-1 empty:hidden">
            {!localOnly && (
              <>
                <ReadStatusButton
                  disabled={!summary}
                  isRead={summary?.isRead ?? true}
                  onClick={() => summary && onFlag(summary, 'read', !summary.isRead)}
                />
                <IconButton
                  disabled={!summary}
                  label={summary?.isStarred ? t('mail:unstar') : t('mail:star')}
                  aria-pressed={summary?.isStarred ?? false}
                  onClick={() => summary && onFlag(summary, 'starred', !summary.isStarred)}
                  className={summary?.isStarred ? 'text-amber-500 hover:text-amber-500' : undefined}
                >
                  <HugeiconsIcon icon={StarIcon} fill={summary?.isStarred ? 'currentColor' : 'none'} />
                </IconButton>
              </>
            )}
            {hasTagging && tags && onToggleTag && onCreateAndApplyTag && (
              <TagPickerPopover
                disabled={!summary}
                tags={tags}
                targets={summary ? [summary] : []}
                busy={tagBusy}
                onToggleTag={async (tagId, attach) => {
                  if (summary) await onToggleTag(summary, tagId, attach)
                }}
                onCreateAndApply={async (name, color) => {
                  if (summary) await onCreateAndApplyTag(summary, name, color)
                }}
              />
            )}
            {watchReplyEnabled && summary ? (
              <WatchReplyPopover
                currentUntil={summary.watchReplyUntil ?? null}
                weekStartsOn={weekStartsOn}
                onPick={(date) => onWatchReply?.(summary, date)}
                onClear={watchReplyActive && onUnwatchReply ? () => onUnwatchReply(summary) : undefined}
              >
                <IconButton
                  label={watchReplyActive ? t('mail:watchReplyChange') : t('mail:watchReplyAction')}
                  className={watchReplyActive ? 'text-amber-600 dark:text-amber-400' : undefined}
                >
                  <HugeiconsIcon icon={MailReply01Icon} />
                </IconButton>
              </WatchReplyPopover>
            ) : showSnoozeControl ? (
              <SnoozePopover
                disabled={!snoozeEnabled}
                tip={summary && !onSnooze ? t('mail:snoozeInboxOnly') : undefined}
                currentUntil={summary?.snoozedUntil ?? null}
                isSetAside={Boolean(summary?.setAside)}
                weekStartsOn={weekStartsOn}
                onPick={(date) => summary && onSnooze?.(summary, date)}
                onUnsnooze={summary?.snoozedUntil && onUnsnooze ? () => onUnsnooze(summary) : undefined}
                onSetAside={!summary?.setAside && summary && onSetAside ? () => onSetAside(summary) : undefined}
                onUnsetAside={summary?.setAside && summary && onUnsetAside ? () => onUnsetAside(summary) : undefined}
              />
            ) : null}
          </div>
        )}

        {(showZone1 || showZone2 || showZone3) && showZone4 && <ToolbarDivider />}

        {/* Zone 4 · Reading & View Helpers group (Tier 1) */}
        {showZone4 && (
          <div data-slot="toolbar-zone" className="flex shrink-0 items-center gap-1 empty:hidden">
            {hasAiSummary && summary && aiSummary && (
              <FailureBoundary area="summary" onFailure={report} resetKey={summary.id}>
                <SummaryToolbarButton summary={aiSummary} actionItems={actionItems} senderName={displayName(summary.from)} />
              </FailureBoundary>
            )}
            {hasTranslation && translation && (
              <FailureBoundary area="translation" onFailure={report} resetKey={summary?.id}>
                <TranslationToolbarGroup translation={translation} />
              </FailureBoundary>
            )}
            {hasLightPreview && lightPreview && (
              <IconButton
                label={lightPreview.active ? t('mail:restoreDarkMode') : t('mail:viewInLightMode')}
                aria-pressed={lightPreview.active}
                onClick={lightPreview.onToggle}
                className={lightPreview.active ? 'text-amber-500 hover:text-amber-500' : undefined}
              >
                <HugeiconsIcon icon={lightPreview.active ? Moon02Icon : Sun02Icon} />
              </IconButton>
            )}
            {hasExpandAll && threadControls && (
              <IconButton
                label={threadControls.allExpanded ? t('mail:threadCollapseAll') : t('mail:threadExpandAll')}
                onClick={threadControls.onToggleExpandAll}
              >
                <HugeiconsIcon icon={threadControls.allExpanded ? UnfoldLessIcon : UnfoldMoreIcon} />
              </IconButton>
            )}
            {hasThreadOrder && threadControls?.onThreadOrderChange && threadControls.threadOrder && (
              <IconButton
                label={t('mail:threadOrderToggle', {
                  current: t(threadControls.threadOrder === 'newestFirst' ? 'mail:threadOrderNewestFirst' : 'mail:threadOrderOldestFirst'),
                  next: t(threadControls.threadOrder === 'newestFirst' ? 'mail:threadOrderOldestFirst' : 'mail:threadOrderNewestFirst'),
                })}
                onClick={() =>
                  threadControls.onThreadOrderChange?.(
                    threadControls.threadOrder === 'newestFirst' ? 'oldestFirst' : 'newestFirst',
                  )
                }
              >
                <HugeiconsIcon icon={threadControls.threadOrder === 'newestFirst' ? SortByUp02Icon : SortByDown02Icon} />
              </IconButton>
            )}
          </div>
        )}

        {/* Responsive overflow & low-frequency actions `···` menu */}
        {hasMoreMenu && (
          <DropdownMenu onOpenChange={(next) => { if (next) setMenuOpenedAt(new Date()) }}>
            <Tooltip>
              <TooltipTrigger
                render={(
                  <DropdownMenuTrigger
                    render={(
                      <Button
                        type="button"
                        variant="ghost"
                        size="icon"
                        className="shrink-0"
                        aria-label={t('mail:moreActions')}
                      />
                    )}
                  />
                )}
              >
                <HugeiconsIcon icon={MoreHorizontalIcon} />
              </TooltipTrigger>
              <TooltipContent>{t('mail:moreActions')}</TooltipContent>
            </Tooltip>
            <DropdownMenuContent align="end" className="w-56">
              {hasCollapsedTier4 && (
                <>
                  <DropdownMenuGroup>
                    <DropdownMenuItem disabled={!summary} onClick={(event) => onRespond('reply', openIntent(event))}>
                      <HugeiconsIcon icon={ReplyIcon} />
                      <span>{t('mail:reply')}</span>
                    </DropdownMenuItem>
                    {triageLocalOnly ? (
                      onRemoveLocal && (
                        <DropdownMenuItem variant="destructive" onClick={onRemoveLocal}>
                          <HugeiconsIcon icon={Delete02Icon} />
                          <span>{t('mail:removeLocalCopy')}</span>
                        </DropdownMenuItem>
                      )
                    ) : (
                      <>
                        <DropdownMenuItem
                          disabled={!summary || !onArchive}
                          onClick={() => summary && onArchive?.(summary, !triageArchived)}
                        >
                          <HugeiconsIcon icon={triageArchived ? Unarchive03Icon : Archive03Icon} />
                          <span>{archiveLabel}</span>
                        </DropdownMenuItem>
                        <DropdownMenuItem
                          variant="destructive"
                          disabled={!summary || !onDelete}
                          onClick={() => summary && onDelete?.(summary)}
                        >
                          <HugeiconsIcon icon={Delete02Icon} />
                          <span>{deleteLabel}</span>
                        </DropdownMenuItem>
                      </>
                    )}
                  </DropdownMenuGroup>
                  {(hasCollapsedTier3 || hasCollapsedTier2 || hasCollapsedTier1) && <DropdownMenuSeparator />}
                </>
              )}

              {hasCollapsedTier3 && (
                <>
                  <DropdownMenuGroup>
                    <DropdownMenuItem disabled={!summary} onClick={(event) => onRespond('replyAll', openIntent(event))}>
                      <HugeiconsIcon icon={ReplyAllIcon} />
                      <span>{t('mail:replyAll')}</span>
                    </DropdownMenuItem>
                    <DropdownMenuItem disabled={!summary} onClick={(event) => onRespond('forward', openIntent(event))}>
                      <HugeiconsIcon icon={MailForwardIcon} />
                      <span>{t('mail:forward')}</span>
                    </DropdownMenuItem>
                    {canUnsetAside && summary && (
                      <DropdownMenuItem onClick={() => onUnsetAside?.(summary)}>
                        <HugeiconsIcon icon={InboxIcon} />
                        <span>{t('mail:unsetAside')}</span>
                      </DropdownMenuItem>
                    )}
                    {canMoveToInbox && summary && (
                      <DropdownMenuItem onClick={() => moving?.onMoveToInbox?.(summary)}>
                        <HugeiconsIcon icon={InboxIcon} />
                        <span>{t('mail:moveToInbox')}</span>
                      </DropdownMenuItem>
                    )}
                    {canMove && summary && (
                      <DropdownMenuItem
                        disabled={!moving?.canMove?.(summary)}
                        onClick={() => moving?.onMove?.(summary)}
                      >
                        <HugeiconsIcon icon={FolderExportIcon} />
                        <span>{moveToLabel}</span>
                      </DropdownMenuItem>
                    )}
                  </DropdownMenuGroup>
                  {(hasCollapsedTier2 || hasCollapsedTier1) && <DropdownMenuSeparator />}
                </>
              )}

              {hasCollapsedTier2 && (
                <>
                  <DropdownMenuGroup>
                    {!localOnly && (
                      <>
                        <DropdownMenuItem
                          disabled={!summary}
                          onClick={() => summary && onFlag(summary, 'read', !summary.isRead)}
                        >
                          <HugeiconsIcon icon={summary?.isRead ? Mail01Icon : MailOpen01Icon} />
                          <span>{summary?.isRead ? t('mail:markUnread') : t('mail:markRead')}</span>
                        </DropdownMenuItem>
                        <DropdownMenuItem
                          disabled={!summary}
                          onClick={() => summary && onFlag(summary, 'starred', !summary.isStarred)}
                        >
                          <HugeiconsIcon icon={summary?.isStarred ? StarOffIcon : StarIcon} />
                          <span>{summary?.isStarred ? t('mail:unstar') : t('mail:star')}</span>
                        </DropdownMenuItem>
                      </>
                    )}
                    {hasTagging && (
                      <DropdownMenuItem
                        disabled={!summary}
                        onClick={() => setTagDialogOpen(true)}
                      >
                        <HugeiconsIcon icon={Tag01Icon} />
                        <span>{t('mail:tagsAction')}</span>
                      </DropdownMenuItem>
                    )}
                    {watchReplyEnabled && summary ? (
                      <DropdownMenuSub>
                        <DropdownMenuSubTrigger>
                          <HugeiconsIcon icon={MailReply01Icon} />
                          <span>{watchReplyActive ? t('mail:watchReplyChange') : t('mail:watchReplyAction')}</span>
                        </DropdownMenuSubTrigger>
                        <DropdownMenuSubContent className="w-56">
                          {watchReplyPresets.map((preset) => (
                            <DropdownMenuItem
                              key={preset.id}
                              onClick={() => onWatchReply?.(summary, preset.date)}
                              className="justify-between"
                            >
                              <span>{t(WATCH_REPLY_PRESET_LABEL_KEY[preset.id])}</span>
                              <span className="text-xs text-muted-foreground tabular-nums">
                                {formatScheduledTime(preset.date, menuOpenedAt)}
                              </span>
                            </DropdownMenuItem>
                          ))}
                          <DropdownMenuItem onClick={() => setCustomWatchReplyOpen(true)}>
                            <HugeiconsIcon icon={Calendar03Icon} />
                            <span>{t('composer:watchReply.custom')}</span>
                          </DropdownMenuItem>
                          {watchReplyActive && onUnwatchReply && (
                            <>
                              <DropdownMenuSeparator />
                              <DropdownMenuItem variant="destructive" onClick={() => onUnwatchReply(summary)}>
                                <HugeiconsIcon icon={Cancel01Icon} />
                                <span>{t('mail:watchReplyClear')}</span>
                              </DropdownMenuItem>
                            </>
                          )}
                        </DropdownMenuSubContent>
                      </DropdownMenuSub>
                    ) : showSnoozeControl && (
                      snoozeEnabled && summary ? (
                        <DropdownMenuSub>
                          <DropdownMenuSubTrigger>
                            <HugeiconsIcon icon={Clock01Icon} />
                            <span>{summary.snoozedUntil ? t('mail:snoozeChange') : t('mail:snooze')}</span>
                          </DropdownMenuSubTrigger>
                          <DropdownMenuSubContent className="w-56">
                            {snoozePresets.map((preset) => (
                              <DropdownMenuItem
                                key={preset.id}
                                onClick={() => onSnooze?.(summary, preset.date)}
                                className="justify-between"
                              >
                                <span>{t(snoozePresetLabelKey(preset.id))}</span>
                                <span className="text-xs text-muted-foreground tabular-nums">
                                  {formatScheduledTime(preset.date, menuOpenedAt)}
                                </span>
                              </DropdownMenuItem>
                            ))}
                            <DropdownMenuItem onClick={() => setCustomSnoozeOpen(true)}>
                              <HugeiconsIcon icon={Calendar03Icon} />
                              <span>{t('mail:snoozeCustom')}</span>
                            </DropdownMenuItem>
                            {!summary.setAside && onSetAside && (
                              <>
                                <DropdownMenuSeparator />
                                <DropdownMenuItem
                                  onClick={() => onSetAside(summary)}
                                  className="justify-between"
                                >
                                  <span className="flex items-center gap-2">
                                    <HugeiconsIcon icon={Bookmark02Icon} />
                                    <span>{t('mail:setAside')}</span>
                                  </span>
                                  <span className="text-xs text-muted-foreground">
                                    {t('mail:setAsideNoReminder')}
                                  </span>
                                </DropdownMenuItem>
                              </>
                            )}
                            {summary.setAside && onUnsetAside && (
                              <>
                                <DropdownMenuSeparator />
                                <DropdownMenuItem onClick={() => onUnsetAside(summary)}>
                                  <HugeiconsIcon icon={InboxIcon} />
                                  <span>{t('mail:unsetAside')}</span>
                                </DropdownMenuItem>
                              </>
                            )}
                            {summary.snoozedUntil && onUnsnooze && (
                              <>
                                <DropdownMenuSeparator />
                                <DropdownMenuItem variant="destructive" onClick={() => onUnsnooze(summary)}>
                                  <HugeiconsIcon icon={Cancel01Icon} />
                                  <span>{t('mail:unsnooze')}</span>
                                </DropdownMenuItem>
                              </>
                            )}
                          </DropdownMenuSubContent>
                        </DropdownMenuSub>
                      ) : (
                        <DropdownMenuItem disabled>
                          <HugeiconsIcon icon={Clock01Icon} />
                          <span>{t('mail:snooze')}</span>
                        </DropdownMenuItem>
                      )
                    )}
                  </DropdownMenuGroup>
                  {hasCollapsedTier1 && <DropdownMenuSeparator />}
                </>
              )}

              {hasCollapsedTier1 && (
                <DropdownMenuGroup>
                  {hasAiSummary && summary && aiSummary && (
                    <FailureBoundary area="summary" onFailure={report} resetKey={summary.id}>
                      <CollapsedSummaryMenuItem aiSummary={aiSummary} />
                    </FailureBoundary>
                  )}
                  {hasTranslation && translation && (
                    <FailureBoundary area="translation" onFailure={report} resetKey={summary?.id}>
                      <CollapsedTranslationMenuItem translation={translation} />
                    </FailureBoundary>
                  )}
                  {hasLightPreview && lightPreview && (
                    <DropdownMenuItem onClick={lightPreview.onToggle}>
                      <HugeiconsIcon icon={lightPreview.active ? Moon02Icon : Sun02Icon} />
                      <span>{lightPreview.active ? t('mail:restoreDarkMode') : t('mail:viewInLightMode')}</span>
                    </DropdownMenuItem>
                  )}
                  {hasExpandAll && threadControls && (
                    <DropdownMenuItem onClick={threadControls.onToggleExpandAll}>
                      <HugeiconsIcon icon={threadControls.allExpanded ? UnfoldLessIcon : UnfoldMoreIcon} />
                      <span>{threadControls.allExpanded ? t('mail:threadCollapseAll') : t('mail:threadExpandAll')}</span>
                    </DropdownMenuItem>
                  )}
                  {hasThreadOrder && threadControls?.onThreadOrderChange && threadControls.threadOrder && (
                    <DropdownMenuItem
                      onClick={() =>
                        threadControls.onThreadOrderChange?.(
                          threadControls.threadOrder === 'newestFirst' ? 'oldestFirst' : 'newestFirst',
                        )
                      }
                    >
                      <HugeiconsIcon icon={threadControls.threadOrder === 'newestFirst' ? SortByUp02Icon : SortByDown02Icon} />
                      <span>
                        {t(threadControls.threadOrder === 'newestFirst' ? 'mail:threadOrderOldestFirst' : 'mail:threadOrderNewestFirst')}
                      </span>
                    </DropdownMenuItem>
                  )}
                </DropdownMenuGroup>
              )}

              {(hasLocalFileActions || hasPrint) && summary && (
                <>
                  {hasOverflow && <DropdownMenuSeparator />}
                  <DropdownMenuGroup>
                    {canSave && (
                      <DropdownMenuItem onClick={() => moving?.onSaveToLocal?.(summary)}>
                        <HugeiconsIcon icon={FolderDownloadIcon} />
                        <span>{t('mail:saveToLocal')}</span>
                      </DropdownMenuItem>
                    )}
                    {canExport && (
                      <DropdownMenuItem onClick={() => moving?.onExportLocal?.(summary)}>
                        <HugeiconsIcon icon={FileExportIcon} />
                        <span>{t('mail:exportEml')}</span>
                      </DropdownMenuItem>
                    )}
                    {hasPrint && onPrint && (
                      <DropdownMenuItem onClick={onPrint}>
                        <HugeiconsIcon icon={PrinterIcon} />
                        <span>{t(printConversation ? 'mail:printConversation' : 'mail:printMessage')}</span>
                      </DropdownMenuItem>
                    )}
                  </DropdownMenuGroup>
                </>
              )}

              {(hasRefetchBody || hasViewHeaders) && (
                <>
                  {(hasOverflow || hasLocalFileActions || hasPrint) && <DropdownMenuSeparator />}
                  <DropdownMenuGroup>
                    {hasRefetchBody && onRefetchBody && (
                      <DropdownMenuItem disabled={refetchingBody} onClick={onRefetchBody}>
                        <HugeiconsIcon icon={RefreshIcon} />
                        <span>{t(refetchingBody ? 'mail:refetchingBody' : 'mail:refetchBody')}</span>
                      </DropdownMenuItem>
                    )}
                    {hasViewHeaders && onViewHeaders && (
                      <DropdownMenuItem onClick={onViewHeaders}>
                        <HugeiconsIcon icon={SourceCodeIcon} />
                        <span>{t('mail:viewHeadersAction')}</span>
                      </DropdownMenuItem>
                    )}
                  </DropdownMenuGroup>
                </>
              )}

              {hasEditAsNewInMenu && (
                <>
                  {(hasOverflow || hasLocalFileActions || hasPrint || hasRefetchBody || hasViewHeaders) && <DropdownMenuSeparator />}
                  <DropdownMenuGroup>
                    <DropdownMenuItem disabled={!summary} onClick={(event) => onRespond('editAsNew', openIntent(event))}>
                      <HugeiconsIcon icon={PencilEdit02Icon} />
                      <span>{t('mail:editAsNew')}</span>
                    </DropdownMenuItem>
                  </DropdownMenuGroup>
                </>
              )}

              {(hasCreateRule || hasAiCreateRule) && summary && (
                <>
                  {(hasOverflow || hasLocalFileActions || hasPrint || hasRefetchBody || hasViewHeaders || hasEditAsNewInMenu) && <DropdownMenuSeparator />}
                  <DropdownMenuGroup>
                    {hasCreateRule && onCreateRule && (
                      <DropdownMenuItem onClick={() => onCreateRule(summary)}>
                        <HugeiconsIcon icon={FilterHorizontalIcon} />
                        <span>{t('mail:createMailRule')}</span>
                      </DropdownMenuItem>
                    )}
                    {hasAiCreateRule && onAiCreateRule && (
                      <DropdownMenuItem onClick={() => onAiCreateRule(summary)}>
                        <HugeiconsIcon icon={SparklesIcon} />
                        <span>{t('mail:aiCreateMailRule')}</span>
                      </DropdownMenuItem>
                    )}
                  </DropdownMenuGroup>
                </>
              )}
            </DropdownMenuContent>
          </DropdownMenu>
        )}
      </div>

      {/* Pinned right controls — NEVER pushed off-screen */}
      <div className="flex shrink-0 items-center gap-1">
        {pinnedRight}
        {contextInspector && (
          <IconButton
            label={t('mail:contextInspectorToggle')}
            tip={`${t('mail:contextInspectorToggle')} · I`}
            aria-pressed={contextInspector.open}
            className={contextInspector.open ? 'bg-accent text-accent-foreground' : undefined}
            onClick={contextInspector.onToggle}
          >
            <HugeiconsIcon icon={UserMultiple02Icon} />
          </IconButton>
        )}
        {!backButton && (
          <IconButton label={t('mail:closeMessage')} tip={t('mail:closeMessageShortcut')} onClick={onClose}>
            <HugeiconsIcon icon={Cancel01Icon} />
          </IconButton>
        )}
      </div>

      {summary && onSnooze && (
        <SnoozePickerDialog
          open={customSnoozeOpen}
          initialMode="custom"
          currentUntil={summary.snoozedUntil ?? null}
          isSetAside={Boolean(summary.setAside)}
          weekStartsOn={weekStartsOn}
          onOpenChange={setCustomSnoozeOpen}
          onPick={(date) => onSnooze(summary, date)}
          onUnsnooze={summary.snoozedUntil && onUnsnooze ? () => onUnsnooze(summary) : undefined}
          onSetAside={!summary.setAside && onSetAside ? () => onSetAside(summary) : undefined}
          onUnsetAside={summary.setAside && onUnsetAside ? () => onUnsetAside(summary) : undefined}
        />
      )}
      {summary && onWatchReply && (
        <WatchReplyPickerDialog
          open={customWatchReplyOpen}
          initialMode="custom"
          currentUntil={summary.watchReplyUntil ?? null}
          weekStartsOn={weekStartsOn}
          onOpenChange={setCustomWatchReplyOpen}
          onPick={(date) => onWatchReply(summary, date)}
          onClear={watchReplyActive && onUnwatchReply ? () => onUnwatchReply(summary) : undefined}
        />
      )}
      {summary && hasTagging && tags && onToggleTag && onCreateAndApplyTag && (
        <TagPickerDialog
          open={tagDialogOpen}
          onOpenChange={setTagDialogOpen}
          tags={tags}
          targets={[summary]}
          busy={tagBusy}
          onToggleTag={(tagId, attach) => onToggleTag(summary, tagId, attach)}
          onCreateAndApply={(name, color) => onCreateAndApplyTag(summary, name, color)}
        />
      )}
    </div>
  )
}
