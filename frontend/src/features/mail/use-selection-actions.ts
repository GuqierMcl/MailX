import { useRef, useState } from 'react'
import type { EmailListQuery, Folder, MailTag, SelectedEmail } from '@/generated/accounts'
import { toast } from '@/components/ui/toast'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { MailxClient } from '@/lib/mailx-client'
import type { SelectionActions } from './selection-header'
import { isArchivedOrInArchiveFolder, isInboxEmail } from './use-archive-email'
import type { BatchResult, BatchSettle } from './use-delete-email'
import type { ListSelection } from './use-list-selection'

type Options = {
  client: MailxClient
  selection: ListSelection
  /** The query the list shows; "select all" asks the host for the same messages. */
  listQuery: EmailListQuery
  folders: Folder[]
  /** The local archived view, where archiving turns into "move back to inbox". */
  archivedView: boolean
  /** The server archived view, where archiving turns into "move back to inbox". */
  serverArchiveView?: boolean
  archiveFolderView?: boolean
  /** The snoozed view, where snoozing turns into "cancel snooze". */
  snoozedView?: boolean
  /** The local Set aside view, where batch "Return to Inbox" is offered alongside Archive. */
  setAsideView?: boolean
  /** The local Blocked Senders view: offers batch Unblock Senders and hides inapplicable Archive/Snooze. */
  blockedView?: boolean
  /** Shows the Restore to Inbox button in Trash / Junk views (else only shown when picked items can restore). */
  showRestoreToInbox?: boolean
  /** Current tag when inside a specific local tag view, for one-click batch removal. */
  activeTag?: Pick<MailTag, 'id' | 'name'> | null
  deleteMany: (items: SelectedEmail[], settle: BatchSettle) => void
  /** Opens the folder picker for the picked messages; absent where moving is not offered. */
  moveMany?: (items: SelectedEmail[], settle: BatchSettle) => void
  /** Whether these picked messages can move together. */
  canMoveMany?: (items: SelectedEmail[]) => boolean
  /** Moves the picked Trash/Junk messages back to their account's inbox; absent where not offered. */
  restoreMany?: (items: SelectedEmail[], settle: BatchSettle) => void
  /** Whether at least one picked message can go back to its account's inbox; see `canRestoreToInbox`. */
  canRestoreMany?: (items: SelectedEmail[]) => boolean
  /** Unblocks the distinct senders of the picked messages in the Blocked view. */
  unblockMany?: (items: SelectedEmail[], settle: BatchSettle) => Promise<void>
  /** Whether at least one picked message carries a sender address that can be unblocked. */
  canUnblockMany?: (items: SelectedEmail[]) => boolean
  /** Opens the local folder picker for the picked messages; absent where saving is not offered. */
  saveMany?: (items: SelectedEmail[]) => void
  /** Whether at least one picked message can be copied locally. */
  canSaveMany?: (items: SelectedEmail[]) => boolean
  archiveMany: (items: SelectedEmail[], archive: boolean, applicable: (item: SelectedEmail) => boolean, settle: BatchSettle) => Promise<void>
  snoozeMany?: (items: SelectedEmail[], until: Date, applicable: (item: SelectedEmail) => boolean, settle: BatchSettle) => Promise<void>
  unsnoozeMany?: (items: SelectedEmail[], applicable: (item: SelectedEmail) => boolean, settle: BatchSettle) => Promise<void>
  setAsideMany?: (items: SelectedEmail[], applicable: (item: SelectedEmail) => boolean, settle: BatchSettle) => Promise<void>
  unsetAsideMany?: (items: SelectedEmail[], applicable: (item: SelectedEmail) => boolean, settle: BatchSettle) => Promise<void>
  weekStartsOn?: import('@/generated/accounts').WeekStartsOn
  flagMany: (items: SelectedEmail[], flag: 'read' | 'starred', wanted: boolean, settle: BatchSettle) => Promise<void>
  tags?: MailTag[]
  tagBusy?: boolean
  tagMany?: (items: SelectedEmail[], tagId: string, attach: boolean) => Promise<void>
  createAndTagMany?: (items: SelectedEmail[], name: string, color: string) => Promise<void>
}

/**
 * Connects the selection header to the batch variants of the delete, archive,
 * snooze, restore, unblock, tag and flag hooks. After an action the finished
 * messages leave the selection and the ones that could not be changed stay
 * picked; the mode stays on.
 */
export function useSelectionActions({
  client,
  selection,
  listQuery,
  folders,
  archivedView,
  serverArchiveView = false,
  archiveFolderView = false,
  snoozedView = false,
  setAsideView = false,
  blockedView = false,
  showRestoreToInbox = false,
  activeTag = null,
  deleteMany,
  moveMany,
  canMoveMany,
  restoreMany,
  canRestoreMany,
  unblockMany,
  canUnblockMany,
  saveMany,
  canSaveMany,
  archiveMany,
  snoozeMany,
  unsnoozeMany,
  setAsideMany,
  unsetAsideMany,
  weekStartsOn,
  flagMany,
  tags,
  tagBusy,
  tagMany,
  createAndTagMany,
}: Options): SelectionActions {
  const [busy, setBusy] = useState(false)
  const selectingRef = useRef(false)
  const inArchiveView = archivedView || serverArchiveView || archiveFolderView
  const canArchiveItem = (item: SelectedEmail) => blockedView
    ? false
    : inArchiveView
      ? !item.localOnly && isArchivedOrInArchiveFolder(item, folders, serverArchiveView)
      : !isArchivedOrInArchiveFolder(item, folders, false) && isInboxEmail(item, folders)
  const canSnoozeItem = (item: SelectedEmail) => blockedView
    ? false
    : snoozedView
      ? Boolean(item.snoozed) && !item.localOnly
      : isInboxEmail(item, folders)
  const canSetAsideItem = (item: SelectedEmail) => blockedView
    ? false
    : setAsideView
      ? Boolean(item.setAside) && !item.localOnly
      : !item.setAside && isInboxEmail(item, folders)

  /** Starts an action unless one is running; `leave` says what drops out of the selection afterwards. */
  const run = (action: (settle: BatchSettle) => void, leave: (result: BatchResult) => void) => {
    if (busy || selection.items.length === 0) return
    setBusy(true)
    action((result) => {
      leave(result)
      setBusy(false)
    })
  }
  // Deleted and archived messages leave the view, so they leave the selection.
  const leaveDone = (result: BatchResult) => selection.drop(result.done)

  return {
    busy,
    archiveMode: inArchiveView ? 'unarchive' : 'archive',
    canArchiveItem,
    onSelectAll: () => {
      if (selectingRef.current || busy) return
      selectingRef.current = true
      void selection
        .selectAll(() => client.selectEmails({ ...listQuery, limit: null, cursor: null }))
        .catch((error: unknown) => {
          toast.error(t('mail:selectAllFailed'), { description: errorText(error) })
        })
        .finally(() => {
          selectingRef.current = false
        })
    },
    onSelectUnread: listQuery.unread === true ? undefined : () => {
      if (selectingRef.current || busy) return
      selectingRef.current = true
      void selection
        .selectUnread(() => client.selectEmails({ ...listQuery, unread: true, ...(listQuery.groupSenders ? { selectUnreadOnly: true } : {}), keepIds: [], limit: null, cursor: null }))
        .then((selectedCount) => {
          if (selectedCount === 0) toast.info(t('mail:noUnreadToSelect'))
        })
        .catch((error: unknown) => {
          toast.error(t('mail:selectUnreadFailed'), { description: errorText(error) })
        })
        .finally(() => {
          selectingRef.current = false
        })
    },
    onFlag: (flag, wanted) => run(
      (settle) => void flagMany(selection.items, flag, wanted, settle),
      // The rows stay listed; only after a partial failure does the selection
      // narrow to the messages that still need another try.
      (result) => { if (result.failed.length > 0) selection.keep(result.failed) },
    ),
    onArchive: () => run((settle) => void archiveMany(selection.items, !inArchiveView, canArchiveItem, settle), leaveDone),
    snoozeMode: snoozedView ? 'unsnooze' : 'snooze',
    canSnoozeItem,
    onSnooze: !blockedView && snoozeMany ? (until) => run((settle) => void snoozeMany(selection.items, until, canSnoozeItem, settle), leaveDone) : undefined,
    onUnsnooze: !blockedView && unsnoozeMany ? () => run((settle) => void unsnoozeMany(selection.items, canSnoozeItem, settle), leaveDone) : undefined,
    setAsideView,
    canSetAsideItem,
    onSetAside: !blockedView && !setAsideView && setAsideMany ? () => run((settle) => void setAsideMany(selection.items, canSetAsideItem, settle), leaveDone) : undefined,
    onUnsetAside: !blockedView && setAsideView && unsetAsideMany ? () => run((settle) => void unsetAsideMany(selection.items, canSetAsideItem, settle), leaveDone) : undefined,
    weekStartsOn,
    onDelete: () => run((settle) => deleteMany(selection.items, settle), leaveDone),
    onMove: moveMany ? () => run((settle) => moveMany(selection.items, settle), leaveDone) : undefined,
    canMovePicked: Boolean(canMoveMany?.(selection.items)),
    showRestoreToInbox,
    onRestoreToInbox: restoreMany ? () => run((settle) => restoreMany(selection.items, settle), leaveDone) : undefined,
    canRestorePicked: Boolean(canRestoreMany?.(selection.items)),
    blockedView,
    onUnblockSenders: blockedView && unblockMany ? () => run((settle) => void unblockMany(selection.items, settle), leaveDone) : undefined,
    canUnblockPicked: Boolean(blockedView && canUnblockMany?.(selection.items)),
    activeTag,
    onRemoveActiveTag: activeTag && tagMany
      ? () => {
          if (busy || tagBusy || selection.items.length === 0) return
          run(
            (settle) => {
              void tagMany(selection.items, activeTag.id, false)
                .then(() => settle({ done: [], failed: [] }))
                .catch(() => settle({ done: [], failed: [] }))
            },
            () => undefined,
          )
        }
      : undefined,
    onSaveToLocal: saveMany ? () => saveMany(selection.items) : undefined,
    canSavePicked: Boolean(canSaveMany?.(selection.items)),
    tags,
    tagBusy,
    onBatchToggleTag: tagMany
      ? async (tagId, attach) => {
          if (busy || selection.items.length === 0) return
          await tagMany(selection.items, tagId, attach)
        }
      : undefined,
    onBatchCreateAndApplyTag: createAndTagMany
      ? async (name, color) => {
          if (busy || selection.items.length === 0) return
          await createAndTagMany(selection.items, name, color)
        }
      : undefined,
  }
}

/**
 * What the selection header (and its keyboard shortcuts) can do right now with
 * the picked messages. Mixed selections go the way that changes something: any
 * unread → mark read. With nothing picked the flags rest on "mark as read" and
 * "add star".
 */
export function selectionAvailability(selection: Pick<ListSelection, 'items' | 'count'>, actions: Pick<SelectionActions, 'busy' | 'canArchiveItem' | 'canSnoozeItem'>) {
  const { items, count } = selection
  const none = count === 0 || actions.busy
  const changeable = items.filter((item) => !item.localOnly)
  const archivable = items.filter(actions.canArchiveItem).length
  const snoozable = actions.canSnoozeItem ? items.filter(actions.canSnoozeItem).length : 0
  return {
    none,
    changeable: changeable.length,
    anyUnread: changeable.length === 0 || changeable.some((item) => !item.isRead),
    anyUnstarred: changeable.length === 0 || changeable.some((item) => !item.isStarred),
    archivable,
    archiveBlocked: count > 0 && archivable === 0,
    snoozable,
    snoozeBlocked: count > 0 && snoozable === 0,
    deletable: count,
  }
}
