import { useEffect, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Archive02Icon,
  ArchiveRestoreIcon,
  Calendar03Icon,
  Cancel01Icon,
  Clock01Icon,
  Delete02Icon,
  Folder01Icon,
  FolderExportIcon,
  InboxIcon,
  Mail01Icon,
  MailOpen01Icon,
  MoreHorizontalIcon,
  StarIcon,
  StarOffIcon,
  Tag01Icon,
} from '@hugeicons/core-free-icons'
import type { MailTag, SelectedEmail, WeekStartsOn } from '@/generated/accounts'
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
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { t } from '@/i18n'
import { cn } from '@/lib/utils'
import { formatScheduledTime } from './format'
import { SnoozePickerDialog, SnoozePopover } from './snooze-picker'
import { buildSnoozePresets, snoozePresetLabelKey } from './snooze-presets'
import { TagPickerDialog, TagPickerPopover } from './tag-picker'
import type { ListSelection } from './use-list-selection'
import { selectionAvailability } from './use-selection-actions'

/** What the selection header can do with the picked messages; see `useSelectionActions`. */
export type SelectionActions = {
  onSelectAll: () => void
  onSelectUnread?: () => void
  onFlag: (flag: 'read' | 'starred', wanted: boolean) => void
  /** Archive in inbox scopes, "move back to inbox" in the archived view. */
  archiveMode: 'archive' | 'unarchive'
  /** Whether a picked message can take the archive action (inbox mail, not a local copy). */
  canArchiveItem: (item: SelectedEmail) => boolean
  onArchive: () => void
  /** Snooze in inbox scopes, "cancel snooze" in the snoozed view. */
  snoozeMode?: 'snooze' | 'unsnooze'
  canSnoozeItem?: (item: SelectedEmail) => boolean
  onSnooze?: (until: Date) => void
  onUnsnooze?: () => void
  weekStartsOn?: WeekStartsOn
  onDelete: () => void
  /** Opens the folder picker for the picked messages; `undefined` where moving is not offered. */
  onMove?: () => void
  /** Whether the picked messages can move together (one account, server mail); see `canMove`. */
  canMovePicked: boolean
  /** Moves the picked Trash messages back to their account's inbox; `undefined` where not offered. */
  onRestoreToInbox?: () => void
  /** Whether every picked message can go back to its account's inbox; see `canRestoreToInbox`. */
  canRestorePicked: boolean
  /** Opens the local folder picker for the picked messages; `undefined` where saving is not offered. */
  onSaveToLocal?: () => void
  /** Whether at least one picked message can be copied to a local folder. */
  canSavePicked: boolean
  /** Local mail tags catalog for batch tagging picked messages. */
  tags?: MailTag[]
  tagBusy?: boolean
  onBatchToggleTag?: (tagId: string, attach: boolean) => Promise<void>
  onBatchCreateAndApplyTag?: (name: string, color: string) => Promise<void>
  /** An action is running; the buttons wait for it. */
  busy: boolean
}

const SELECTION_COMPACT_WIDTH = 430
const SELECTION_TIGHT_WIDTH = 360

/**
 * The list header while picking messages. It takes the place of the title and
 * the filter tabs in the same row: select all / deselect all and the count on
 * the left, the actions and "Done" on the right. When the header narrows,
 * lower-priority batch actions fold into `···` so "Done" never clips.
 */
export function SelectionHeader({ selection, actions }: { selection: ListSelection; actions: SelectionActions }) {
  useTranslation()
  const barRef = useRef<HTMLDivElement>(null)
  const [barWidth, setBarWidth] = useState(0)
  const [customSnoozeOpen, setCustomSnoozeOpen] = useState(false)
  const [tagDialogOpen, setTagDialogOpen] = useState(false)
  const [menuOpenedAt, setMenuOpenedAt] = useState(() => new Date())

  useEffect(() => {
    const node = barRef.current
    if (!node) return
    const update = () => setBarWidth(node.clientWidth)
    update()
    if (typeof ResizeObserver === 'undefined') return
    const observer = new ResizeObserver((entries) => {
      const width = entries[0]?.contentRect.width ?? node.clientWidth
      setBarWidth(Math.floor(width))
    })
    observer.observe(node)
    return () => observer.disconnect()
  }, [])

  const { count } = selection
  const { none, changeable, anyUnread, anyUnstarred, archiveBlocked, snoozeBlocked, deletable } = selectionAvailability(selection, actions)
  const archiving = actions.archiveMode === 'archive'
  const archiveLabel = archiving ? t('mail:archive') : t('mail:unarchive')
  const unsnoozing = actions.snoozeMode === 'unsnooze'
  const hasSnooze = Boolean(unsnoozing ? actions.onUnsnooze : actions.onSnooze)
  const hasTags = Boolean(actions.tags && actions.onBatchToggleTag && actions.onBatchCreateAndApplyTag)
  const snoozePresets = useMemo(() => buildSnoozePresets(menuOpenedAt), [menuOpenedAt])

  // `barWidth === 0` (jsdom / before layout): keep all buttons inline.
  const foldSecondary = barWidth > 0 && barWidth < SELECTION_COMPACT_WIDTH
  const foldTight = barWidth > 0 && barWidth < SELECTION_TIGHT_WIDTH
  const hasOverflow = foldSecondary || foldTight

  return (
    <div ref={barRef} role="toolbar" aria-label={t('mail:selectionActions')} className="flex min-w-0 flex-1 items-center gap-1">
      <Button variant="ghost" size="sm" className="-ml-2 shrink-0" disabled={actions.busy} onClick={selection.allSelected ? selection.deselectAll : actions.onSelectAll}>
        {selection.allSelected ? t('mail:deselectAll') : t('mail:selectAll')}
      </Button>
      {actions.onSelectUnread && !foldTight && (
        <Button
          variant="ghost"
          size="sm"
          aria-pressed={selection.unreadSelected}
          className={cn('shrink-0 px-2', selection.unreadSelected && 'bg-accent text-accent-foreground')}
          disabled={actions.busy}
          onClick={selection.unreadSelected ? selection.deselectAll : actions.onSelectUnread}
        >
          {t('mail:selectUnread')}
        </Button>
      )}
      <span aria-live="polite" className="min-w-0 truncate text-sm text-muted-foreground">
        {count === 0 ? t('mail:selectMessages') : t('mail:selectedCount', { count })}
      </span>
      <div className="ml-auto flex shrink-0 items-center gap-0.5">
        <IconButton
          label={anyUnread ? t('mail:markRead') : t('mail:markUnread')}
          disabled={none || changeable === 0}
          className={!none && changeable > 0 && anyUnread ? 'text-blue-600 hover:text-blue-600 dark:text-blue-400 dark:hover:text-blue-400' : undefined}
          onClick={() => actions.onFlag('read', anyUnread)}
        >
          <HugeiconsIcon icon={anyUnread ? MailOpen01Icon : Mail01Icon} />
        </IconButton>
        {!foldSecondary && (
          <IconButton
            label={anyUnstarred ? t('mail:star') : t('mail:unstar')}
            disabled={none || changeable === 0}
            onClick={() => actions.onFlag('starred', anyUnstarred)}
          >
            <HugeiconsIcon icon={anyUnstarred ? StarIcon : StarOffIcon} />
          </IconButton>
        )}
        {!foldTight && (
          <IconButton
            label={archiveLabel}
            tip={archiveBlocked ? (archiving ? t('mail:archiveInboxOnly') : t('mail:unarchiveArchivedOnly')) : undefined}
            disabled={none || archiveBlocked}
            onClick={actions.onArchive}
          >
            <HugeiconsIcon icon={archiving ? Archive02Icon : ArchiveRestoreIcon} />
          </IconButton>
        )}
        {!foldSecondary && hasSnooze && (unsnoozing ? (
          <IconButton
            label={t('mail:unsnooze')}
            disabled={none || snoozeBlocked}
            onClick={() => actions.onUnsnooze?.()}
          >
            <HugeiconsIcon icon={Clock01Icon} />
          </IconButton>
        ) : (
          <SnoozePopover
            disabled={none || snoozeBlocked}
            tip={snoozeBlocked ? t('mail:snoozeInboxOnly') : undefined}
            weekStartsOn={actions.weekStartsOn}
            onPick={(date) => actions.onSnooze?.(date)}
          />
        ))}
        {actions.onRestoreToInbox && (
          <IconButton
            label={t('mail:moveToInbox')}
            disabled={none || !actions.canRestorePicked}
            onClick={actions.onRestoreToInbox}
          >
            <HugeiconsIcon icon={InboxIcon} />
          </IconButton>
        )}
        {!foldSecondary && actions.onMove && (
          <IconButton
            label={t('mail:moveTo')}
            tip={count > 0 && !actions.canMovePicked ? t('mail:moveOneAccountOnly') : undefined}
            disabled={none || !actions.canMovePicked}
            onClick={actions.onMove}
          >
            <HugeiconsIcon icon={FolderExportIcon} />
          </IconButton>
        )}
        {!foldSecondary && hasTags && actions.tags && actions.onBatchToggleTag && actions.onBatchCreateAndApplyTag && (
          <TagPickerPopover
            disabled={none}
            tags={actions.tags}
            targets={selection.items}
            busy={actions.busy || actions.tagBusy}
            onToggleTag={actions.onBatchToggleTag}
            onCreateAndApply={actions.onBatchCreateAndApplyTag}
          />
        )}
        {!foldSecondary && actions.onSaveToLocal && (
          <IconButton
            label={t('mail:saveToLocal')}
            disabled={none || !actions.canSavePicked}
            onClick={actions.onSaveToLocal}
          >
            <HugeiconsIcon icon={Folder01Icon} />
          </IconButton>
        )}
        <IconButton
          label={t('mail:delete')}
          tip={count > 0 && deletable === 0 ? t('mail:deleteLocalOnlyBatch') : undefined}
          disabled={none || deletable === 0}
          className="text-destructive hover:text-destructive"
          onClick={actions.onDelete}
        >
          <HugeiconsIcon icon={Delete02Icon} />
        </IconButton>
        {hasOverflow && (
          <DropdownMenu onOpenChange={(next) => { if (next) setMenuOpenedAt(new Date()) }}>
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
            <DropdownMenuContent align="end" className="w-52">
              {foldTight && actions.onSelectUnread && (
                <>
                  <DropdownMenuGroup>
                    <DropdownMenuItem
                      disabled={actions.busy}
                      onClick={selection.unreadSelected ? selection.deselectAll : actions.onSelectUnread}
                    >
                      <HugeiconsIcon icon={Mail01Icon} />
                      <span>{t('mail:selectUnread')}</span>
                    </DropdownMenuItem>
                  </DropdownMenuGroup>
                  <DropdownMenuSeparator />
                </>
              )}
              {(foldSecondary || foldTight) && (
                <DropdownMenuGroup>
                  {foldSecondary && (
                    <DropdownMenuItem
                      disabled={none || changeable === 0}
                      onClick={() => actions.onFlag('starred', anyUnstarred)}
                    >
                      <HugeiconsIcon icon={anyUnstarred ? StarIcon : StarOffIcon} />
                      <span>{anyUnstarred ? t('mail:star') : t('mail:unstar')}</span>
                    </DropdownMenuItem>
                  )}
                  {foldTight && (
                    <DropdownMenuItem disabled={none || archiveBlocked} onClick={actions.onArchive}>
                      <HugeiconsIcon icon={archiving ? Archive02Icon : ArchiveRestoreIcon} />
                      <span>{archiveLabel}</span>
                    </DropdownMenuItem>
                  )}
                  {foldSecondary && hasTags && (
                    <DropdownMenuItem disabled={none} onClick={() => setTagDialogOpen(true)}>
                      <HugeiconsIcon icon={Tag01Icon} />
                      <span>{t('mail:tagsAction')}</span>
                    </DropdownMenuItem>
                  )}
                  {foldSecondary && actions.onMove && (
                    <DropdownMenuItem disabled={none || !actions.canMovePicked} onClick={actions.onMove}>
                      <HugeiconsIcon icon={FolderExportIcon} />
                      <span>{t('mail:moveTo')}</span>
                    </DropdownMenuItem>
                  )}
                  {foldSecondary && actions.onSaveToLocal && (
                    <DropdownMenuItem disabled={none || !actions.canSavePicked} onClick={actions.onSaveToLocal}>
                      <HugeiconsIcon icon={Folder01Icon} />
                      <span>{t('mail:saveToLocal')}</span>
                    </DropdownMenuItem>
                  )}
                  {foldSecondary && hasSnooze && !unsnoozing && (none || snoozeBlocked ? (
                    <DropdownMenuItem disabled>
                      <HugeiconsIcon icon={Clock01Icon} />
                      <span>{t('mail:snooze')}</span>
                    </DropdownMenuItem>
                  ) : (
                    <DropdownMenuSub>
                      <DropdownMenuSubTrigger>
                        <HugeiconsIcon icon={Clock01Icon} />
                        <span>{t('mail:snooze')}</span>
                      </DropdownMenuSubTrigger>
                      <DropdownMenuSubContent className="w-52">
                        {snoozePresets.map((preset) => (
                          <DropdownMenuItem
                            key={preset.id}
                            onClick={() => actions.onSnooze?.(preset.date)}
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
                      </DropdownMenuSubContent>
                    </DropdownMenuSub>
                  ))}
                  {foldSecondary && hasSnooze && unsnoozing && (
                    <DropdownMenuItem disabled={none || snoozeBlocked} onClick={() => actions.onUnsnooze?.()}>
                      <HugeiconsIcon icon={Cancel01Icon} />
                      <span>{t('mail:unsnooze')}</span>
                    </DropdownMenuItem>
                  )}
                </DropdownMenuGroup>
              )}
            </DropdownMenuContent>
          </DropdownMenu>
        )}
        <Button variant="ghost" size="sm" className="ml-1 shrink-0" onClick={selection.exit}>{t('mail:doneSelecting')}</Button>
      </div>
      {actions.onSnooze && (
        <SnoozePickerDialog
          open={customSnoozeOpen}
          initialMode="custom"
          weekStartsOn={actions.weekStartsOn}
          count={count}
          onOpenChange={setCustomSnoozeOpen}
          onPick={(date) => actions.onSnooze?.(date)}
        />
      )}
      {hasTags && actions.tags && actions.onBatchToggleTag && actions.onBatchCreateAndApplyTag && (
        <TagPickerDialog
          open={tagDialogOpen}
          onOpenChange={setTagDialogOpen}
          tags={actions.tags}
          targets={selection.items}
          busy={actions.busy || actions.tagBusy}
          onToggleTag={actions.onBatchToggleTag}
          onCreateAndApply={actions.onBatchCreateAndApplyTag}
        />
      )}
    </div>
  )
}
