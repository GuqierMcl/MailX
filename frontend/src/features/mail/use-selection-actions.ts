import { useRef, useState } from 'react'
import type { EmailListQuery, Folder, MailTag, SelectedEmail } from '@/generated/accounts'
import { toast } from '@/components/ui/toast'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { MailxClient } from '@/lib/mailx-client'
import type { SelectionActions } from './selection-header'
import { canArchive } from './use-archive-email'
import type { BatchResult, BatchSettle } from './use-delete-email'
import { SELECTION_LIMIT, toSelected, type ListSelection } from './use-list-selection'

// Filtering to unread before grouping could expose the only unread member
// of a collapsed subject. Pick only single rows of the original scoped list.
async function selectUnreadRows(client: MailxClient, query: EmailListQuery) {
  if (!query.groupSubjects) return client.selectEmails({ ...query, unread: true, keepIds: [], limit: null, cursor: null })
  const items: SelectedEmail[] = []
  let cursor: string | null = null
  do {
    const page = await client.listEmails({ ...query, limit: 200, cursor })
    for (const row of page.items) {
      if (row.senderGroup || row.categoryGroup || row.isRead) continue
      if (items.length === SELECTION_LIMIT) return { items, truncated: true }
      items.push(toSelected(row))
    }
    cursor = page.nextCursor
  } while (cursor)
  return { items, truncated: false }
}

type Options = {
  client: MailxClient
  selection: ListSelection
  /** The query the list shows; "select all" asks the host for the same messages. */
  listQuery: EmailListQuery
  folders: Folder[]
  /** The local archived view, where archiving turns into "move back to inbox". */
  archivedView: boolean
  /** The snoozed view, where snoozing turns into "cancel snooze". */
  snoozedView?: boolean
  deleteMany: (items: SelectedEmail[], settle: BatchSettle) => void
  /** Opens the folder picker for the picked messages; absent where moving is not offered. */
  moveMany?: (items: SelectedEmail[], settle: BatchSettle) => void
  /** Whether these picked messages can move together. */
  canMoveMany?: (items: SelectedEmail[]) => boolean
  /** Moves the picked Trash messages back to their account's inbox; absent where not offered. */
  restoreMany?: (items: SelectedEmail[], settle: BatchSettle) => void
  /** Whether all picked messages can go back to their account's inbox. */
  canRestoreMany?: (items: SelectedEmail[]) => boolean
  /** Opens the local folder picker for the picked messages; absent where saving is not offered. */
  saveMany?: (items: SelectedEmail[]) => void
  /** Whether at least one picked message can be copied locally. */
  canSaveMany?: (items: SelectedEmail[]) => boolean
  archiveMany: (items: SelectedEmail[], archive: boolean, applicable: (item: SelectedEmail) => boolean, settle: BatchSettle) => Promise<void>
  snoozeMany?: (items: SelectedEmail[], until: Date, applicable: (item: SelectedEmail) => boolean, settle: BatchSettle) => Promise<void>
  unsnoozeMany?: (items: SelectedEmail[], applicable: (item: SelectedEmail) => boolean, settle: BatchSettle) => Promise<void>
  weekStartsOn?: import('@/generated/accounts').WeekStartsOn
  flagMany: (items: SelectedEmail[], flag: 'read' | 'starred', wanted: boolean, settle: BatchSettle) => Promise<void>
  tags?: MailTag[]
  tagBusy?: boolean
  tagMany?: (items: SelectedEmail[], tagId: string, attach: boolean) => Promise<void>
  createAndTagMany?: (items: SelectedEmail[], name: string, color: string) => Promise<void>
}

/**
 * Connects the selection header to the batch variants of the delete, archive,
 * snooze and flag hooks. After an action the finished messages leave the
 * selection and the ones that could not be changed stay picked; the mode stays on.
 */
export function useSelectionActions({ client, selection, listQuery, folders, archivedView, snoozedView = false, deleteMany, moveMany, canMoveMany, restoreMany, canRestoreMany, saveMany, canSaveMany, archiveMany, snoozeMany, unsnoozeMany, weekStartsOn, flagMany, tags, tagBusy, tagMany, createAndTagMany }: Options): SelectionActions {
  const [busy, setBusy] = useState(false)
  const selectingRef = useRef(false)
  const canArchiveItem = (item: SelectedEmail) => archivedView
    ? item.archived && !item.localOnly
    : !item.archived && canArchive(item, folders)
  const canSnoozeItem = (item: SelectedEmail) => snoozedView
    ? Boolean(item.snoozed) && !item.localOnly
    : canArchive(item, folders)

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
    archiveMode: archivedView ? 'unarchive' : 'archive',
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
        .selectUnread(() => selectUnreadRows(client, listQuery))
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
    onArchive: () => run((settle) => void archiveMany(selection.items, !archivedView, canArchiveItem, settle), leaveDone),
    snoozeMode: snoozedView ? 'unsnooze' : 'snooze',
    canSnoozeItem,
    onSnooze: snoozeMany ? (until) => run((settle) => void snoozeMany(selection.items, until, canSnoozeItem, settle), leaveDone) : undefined,
    onUnsnooze: unsnoozeMany ? () => run((settle) => void unsnoozeMany(selection.items, canSnoozeItem, settle), leaveDone) : undefined,
    weekStartsOn,
    onDelete: () => run((settle) => deleteMany(selection.items, settle), leaveDone),
    onMove: moveMany ? () => run((settle) => moveMany(selection.items, settle), leaveDone) : undefined,
    canMovePicked: Boolean(canMoveMany?.(selection.items)),
    onRestoreToInbox: restoreMany ? () => run((settle) => restoreMany(selection.items, settle), leaveDone) : undefined,
    canRestorePicked: Boolean(canRestoreMany?.(selection.items)),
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
    deletable: changeable.length,
  }
}
