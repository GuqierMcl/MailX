import type { IconSvgElement } from '@hugeicons/react'
import {
  Archive03Icon,
  Delete02Icon,
  FileExportIcon,
  FilterHorizontalIcon,
  FlashIcon,
  FolderDownloadIcon,
  FolderExportIcon,
  InboxIcon,
  Mail01Icon,
  MailOpen01Icon,
  PencilEdit02Icon,
  PrinterIcon,
  SparklesIcon,
  StarIcon,
  Unarchive03Icon,
  UnavailableIcon,
  UserMultiple02Icon,
  UserSearch01Icon,
  ViewIcon,
} from '@hugeicons/core-free-icons'
import type { EmailSummary, MailCategory, MailCategoryDef, MailTag } from '@/generated/accounts'
import { openIntent, type OpenIntent } from '@/features/outbox/use-compose'
import { MailForwardIcon, ReplyAllIcon, ReplyIcon } from './mail-action-icons'

export type RespondKind = 'reply' | 'replyAll' | 'forward' | 'editAsNew'

/** The message actions a list offers; a missing callback hides its items. */
export type EmailMenuCallbacks = {
  onOpen?: (email: EmailSummary) => void
  onRespond?: (email: EmailSummary, kind: RespondKind, intent?: OpenIntent) => void
  onFlag?: (email: EmailSummary, flag: 'read' | 'starred', wanted: boolean) => void
  onArchive?: (email: EmailSummary, archive: boolean) => void
  /** Whether the message is currently archived (locally or in a server Archive folder); defaults to `email.archived`. */
  isArchived?: (email: EmailSummary) => boolean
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
  /** Opens the folder picker for the message. */
  onMove?: (email: EmailSummary) => void
  /** Whether the message can be moved to another folder of its account (server mail, or a local folder it owns, outside Drafts). */
  canMove?: (email: EmailSummary) => boolean
  /** Opens the local folder picker to save a copy of the message. */
  onSaveToLocal?: (email: EmailSummary) => void
  /** Whether a copy can be saved locally (not mail already in the local container). */
  canSaveToLocal?: (email: EmailSummary) => boolean
  /** Saves the message's complete original as `.eml` through the host dialog. */
  onExportLocal?: (email: EmailSummary) => void
  /** Whether the complete original is stored and can be exported. */
  canExportLocal?: (email: EmailSummary) => boolean
  /** Prints the message (or downloads its body first when not yet cached). */
  onPrint?: (email: EmailSummary) => void
  /** Moves a message from Trash back to its account's inbox; offered only in Trash. */
  onMoveToInbox?: (email: EmailSummary) => void
  /** Whether "move back to inbox" applies: the message is in Trash and its account has an inbox. */
  canMoveToInbox?: (email: EmailSummary) => boolean
  onRemoveLocal?: (email: EmailSummary) => void
  /** Whether local archive is available for this message's current folder. */
  canArchive?: (email: EmailSummary) => boolean
  /** Opens the contact view for the message's sender. */
  onViewContact?: (email: EmailSummary) => void
  /** Turns grouping of the sender's mail on or off. */
  onAggregate?: (email: EmailSummary, aggregate: boolean) => void
  /** Edits the local custom display name of an aggregated sender group row. */
  onGroupMode?: (email: EmailSummary, bySubject: boolean) => void
  onSubjectAction?: (email: EmailSummary, action: 'read' | 'archive') => void
  onRenameAggregation?: (email: EmailSummary) => void
  /** Whether the sender's mail is already grouped. */
  isAggregated?: (email: EmailSummary) => boolean
  /** Marks or unmarks the sender as priority. */
  onSetPriority?: (email: EmailSummary, priority: boolean) => void
  /** Whether the sender is marked as priority. */
  isPriority?: (email: EmailSummary) => boolean
  /** Blocks the sender locally. */
  onBlockSender?: (email: EmailSummary) => void
  /** Unblocks the sender locally. */
  onUnblockSender?: (email: EmailSummary) => void
  /** Whether the sender is currently blocked locally. */
  isBlocked?: (email: EmailSummary) => boolean
  /** Whether the sender is one of the user's own addresses. */
  isOwnSender?: (email: EmailSummary) => boolean
  /** Available mail categories for right-click categorization submenu and group rows. */
  categories?: MailCategoryDef[]
  /** Resolves the message/sender's current effective category and manual override. */
  getSenderCategory?: (email: EmailSummary) => { effective: MailCategory; override: MailCategory | null }
  /** Sets or clears a category override for the targeted message(s) (or sender fallback). */
  onSetSenderCategory?: (email: EmailSummary, category: MailCategory | null) => void
  /** Opens the Create Category dialog from the context menu. */
  onCreateCategory?: () => void
  /** Opens the Edit Category dialog for a folded category group row. */
  onEditCategory?: (category: MailCategoryDef) => void
  /** Category group row actions (when right-clicking a folded category row). */
  onOpenCategory?: (category: MailCategory, previewEmail?: EmailSummary) => void
  onSwitchCategoryToSplit?: (category: MailCategory) => void
  onMarkCategoryRead?: (category: MailCategory, unreadCount: number) => void
  onArchiveCategory?: (category: MailCategory) => void
  /** The sender whose contact view is on screen, if any; "view" is not offered for it again. */
  viewingContact?: string | { address: string; senderName?: string | null; subject?: string | null; folderGroup?: boolean } | null
  /** Local tags catalog for right-click tagging submenu. */
  tags?: MailTag[]
  /** Attaches or removes one local tag on the message. */
  onToggleTag?: (email: EmailSummary, tagId: string, attach: boolean) => void
  /** Opens the full searchable tag picker dialog for this message. */
  onOpenTagPicker?: (email: EmailSummary) => void
  /** Opens the incoming mail rule dialog prefilled from this message. */
  onCreateRule?: (email: EmailSummary) => void
  /** Opens the AI assistant to draft an incoming mail rule from this message (or current multi-selection). */
  onAiCreateRule?: (email: EmailSummary) => void
  /** Whether AI rule creation is permitted for this message (e.g. account is not excluded from AI). */
  canAiCreateRule?: (email: EmailSummary) => boolean
}

/** The move and save actions of a message, shared by the menu and the reader toolbars; see `useMoveEmail`. */
export type MoveMenu = Pick<EmailMenuCallbacks, 'onMove' | 'canMove' | 'onMoveToInbox' | 'canMoveToInbox' | 'onSaveToLocal' | 'canSaveToLocal' | 'onExportLocal' | 'canExportLocal'>

export type EmailMenuAction = {
  kind: 'groupMode' | 'subjectRead' | 'subjectArchive' | 'open' | RespondKind | 'viewContact' | 'aggregate' | 'unaggregate' | 'renameAggregation' | 'priority' | 'unpriority' | 'createRule' | 'aiCreateRule' | 'blockSender' | 'unblockSender' | 'read' | 'unread' | 'star' | 'unstar' | 'archive' | 'unarchive' | 'unsetAside' | 'moveToInbox' | 'move' | 'saveToLocal' | 'exportLocal' | 'print' | 'delete' | 'removeLocal'
  label:
    | 'mail:subjectGroupRead' | 'mail:subjectGroupArchive' | 'mail:switchToSenderGrouping' | 'mail:switchToSubjectGrouping'
    | 'mail:openMessage' | 'mail:reply' | 'mail:replyAll' | 'mail:forward' | 'mail:editAsNew'
    | 'mail:markRead' | 'mail:markUnread' | 'mail:star' | 'mail:unstar'
    | 'mail:archive' | 'mail:unarchive' | 'mail:unsetAside' | 'mail:moveToInbox' | 'mail:moveTo' | 'mail:saveToLocal' | 'mail:exportEml' | 'mail:printMessage' | 'mail:delete' | 'mail:removeLocalCopy'
    | 'mail:viewContactMail' | 'mail:aggregateContact' | 'mail:unaggregateContact' | 'mail:renameAggregatedContact'
    | 'mail:markPriority' | 'mail:unmarkPriority' | 'mail:createMailRule' | 'mail:aiCreateMailRule' | 'mail:blockSender' | 'mail:unblockSender'
  icon: IconSvgElement
  destructive?: boolean
  /** Gets the click, so a Shift-click on a respond item can flip where it opens. */
  run: (event?: { shiftKey?: boolean; detail?: number }) => void
}

/**
 * The menu for one message, as groups of actions. Rules match the row's quick
 * actions: a local-only sent copy has no server message, so it offers no read,
 * star, archive, delete or contact items, only removal from this device. Empty groups are dropped.
 */
export function emailMenuActions(email: EmailSummary, available: EmailMenuCallbacks): EmailMenuAction[][] {
  const { onOpen, onRespond, onFlag, onArchive, onUnsetAside, onDelete, onMove, canMove, onMoveToInbox, canMoveToInbox, onSaveToLocal, canSaveToLocal, onExportLocal, canExportLocal, onPrint, onRemoveLocal, canArchive, isArchived, onViewContact, onAggregate, onRenameAggregation, isAggregated, onSetPriority, isPriority, onCreateRule, onAiCreateRule, canAiCreateRule, onBlockSender, onUnblockSender, isBlocked, isOwnSender, viewingContact } = available
  const localOnly = email.localOnly
  const hasServerMember = email.threadGroup && email.threadGroup.members.length > 0
    ? email.threadGroup.members.some((member) => !member.localOnly)
    : !localOnly
  const rowLocalOnly = !hasServerMember
  const open: EmailMenuAction[] = onOpen ? [{ kind: 'open', label: 'mail:openMessage', icon: ViewIcon, run: () => onOpen(email) }] : []
  const respond: EmailMenuAction[] = onRespond
    ? ([
        ['reply', 'mail:reply', ReplyIcon],
        ['replyAll', 'mail:replyAll', ReplyAllIcon],
        ['forward', 'mail:forward', MailForwardIcon],
        ['editAsNew', 'mail:editAsNew', PencilEdit02Icon],
      ] as const).map(([kind, label, icon]) => ({ kind, label, icon, run: (event) => onRespond(email, kind, openIntent(event)) }))
    : []
  // Rows of a local-only copy or without a sender address have no contact to speak of.
  const sender = email.from.address.trim().toLowerCase()
  const hasContact = !localOnly && sender !== ''
  const contact: EmailMenuAction[] = []
  const viewingAddr = typeof viewingContact === 'string'
    ? viewingContact.trim().toLowerCase()
    : viewingContact?.address.trim().toLowerCase() ?? null
  const viewingSenderName = typeof viewingContact === 'object' && viewingContact !== null
    ? (viewingContact.senderName?.replace(/^[ \t\n\r]+|[ \t\n\r]+$/g, '').replace(/[A-Z]/g, (ch) => ch.toLowerCase()) || null)
    : null
  const emailSenderName = email.from.name?.replace(/^[ \t\n\r]+|[ \t\n\r]+$/g, '').replace(/[A-Z]/g, (ch) => ch.toLowerCase()) || null
  const sameViewedContact = viewingAddr !== null
    && sender === viewingAddr
    && (viewingSenderName === null || viewingSenderName === emailSenderName)
  const narrowedViewedContact = typeof viewingContact === 'object' && viewingContact !== null
    && Boolean(viewingContact.subject || viewingContact.folderGroup)
  if (hasContact && onViewContact && (!sameViewedContact || narrowedViewedContact)) {
    contact.push({ kind: 'viewContact', label: 'mail:viewContactMail', icon: UserSearch01Icon, run: () => onViewContact(email) })
  }
  if (hasContact && email.senderGroup && onRenameAggregation) {
    contact.push({ kind: 'renameAggregation', label: 'mail:renameAggregatedContact', icon: PencilEdit02Icon, run: () => onRenameAggregation(email) })
  }
  const subject = email.senderGroup?.subject || (sameViewedContact && typeof viewingContact === 'object' && viewingContact?.subject)
  if (subject && available.onSubjectAction) {
    contact.push({ kind: 'subjectRead', label: 'mail:subjectGroupRead', icon: MailOpen01Icon, run: () => available.onSubjectAction?.(email, 'read') })
    if (hasServerMember && (canArchive?.(email) ?? true)) {
      contact.push({ kind: 'subjectArchive', label: 'mail:subjectGroupArchive', icon: Archive03Icon, run: () => available.onSubjectAction?.(email, 'archive') })
    }
  }
  if (hasContact && available.onGroupMode && (email.senderGroup || (sameViewedContact && isAggregated?.(email)))) {
    contact.push({ kind: 'groupMode', label: subject ? 'mail:switchToSenderGrouping' : 'mail:switchToSubjectGrouping', icon: UserMultiple02Icon, run: () => available.onGroupMode?.(email, !subject) })
  }
  if (hasContact && onAggregate) {
    contact.push(isAggregated?.(email)
      ? { kind: 'unaggregate', label: 'mail:unaggregateContact', icon: UserMultiple02Icon, run: () => onAggregate(email, false) }
      : { kind: 'aggregate', label: 'mail:aggregateContact', icon: UserMultiple02Icon, run: () => onAggregate(email, true) })
  }
  const senderBlocked = isBlocked?.(email) ?? Boolean(email.isBlocked)
  const senderPriority = !senderBlocked && (isPriority?.(email) ?? Boolean(email.isPriority))
  if (hasContact && onSetPriority) {
    contact.push(senderPriority
      ? { kind: 'unpriority', label: 'mail:unmarkPriority', icon: FlashIcon, run: () => onSetPriority(email, false) }
      : { kind: 'priority', label: 'mail:markPriority', icon: FlashIcon, run: () => onSetPriority(email, true) })
  }
  if (hasContact && onCreateRule) {
    contact.push({ kind: 'createRule', label: 'mail:createMailRule', icon: FilterHorizontalIcon, run: () => onCreateRule(email) })
  }
  if (hasContact && onAiCreateRule && (canAiCreateRule?.(email) ?? true)) {
    contact.push({ kind: 'aiCreateRule', label: 'mail:aiCreateMailRule', icon: SparklesIcon, run: () => onAiCreateRule(email) })
  }
  if (hasContact && senderBlocked && onUnblockSender) {
    contact.push({ kind: 'unblockSender', label: 'mail:unblockSender', icon: UnavailableIcon, run: () => onUnblockSender(email) })
  } else if (hasContact && !senderBlocked && !isOwnSender?.(email) && onBlockSender) {
    contact.push({ kind: 'blockSender', label: 'mail:blockSender', icon: UnavailableIcon, destructive: true, run: () => onBlockSender(email) })
  }
  const flags: EmailMenuAction[] = onFlag && hasServerMember
    ? [
        email.isRead
          ? { kind: 'unread', label: 'mail:markUnread', icon: Mail01Icon, run: () => onFlag(email, 'read', false) }
          : { kind: 'read', label: 'mail:markRead', icon: MailOpen01Icon, run: () => onFlag(email, 'read', true) },
        email.isStarred
          ? { kind: 'unstar', label: 'mail:unstar', icon: StarIcon, run: () => onFlag(email, 'starred', false) }
          : { kind: 'star', label: 'mail:star', icon: StarIcon, run: () => onFlag(email, 'starred', true) },
      ]
    : []
  const archive: EmailMenuAction[] = onArchive && hasServerMember && canArchive?.(email)
    ? [(isArchived ? isArchived(email) : email.archived)
        ? { kind: 'unarchive', label: 'mail:unarchive', icon: Unarchive03Icon, run: () => onArchive(email, false) }
        : { kind: 'archive', label: 'mail:archive', icon: Archive03Icon, run: () => onArchive(email, true) }]
    : []
  const rowSetAside = email.threadGroup && email.threadGroup.members.length > 0
    ? email.threadGroup.members.some((member) => Boolean(member.setAside))
    : Boolean(email.setAside)
  if (onUnsetAside && hasServerMember && rowSetAside) {
    archive.push({ kind: 'unsetAside', label: 'mail:unsetAside', icon: InboxIcon, run: () => onUnsetAside(email) })
  }
  if (onMoveToInbox && hasServerMember && canMoveToInbox?.(email)) {
    archive.push({ kind: 'moveToInbox', label: 'mail:moveToInbox', icon: InboxIcon, run: () => onMoveToInbox(email) })
  }
  if (onMove && hasServerMember && canMove?.(email)) {
    archive.push({ kind: 'move', label: 'mail:moveTo', icon: FolderExportIcon, run: () => onMove(email) })
  }
  if (onSaveToLocal && (canSaveToLocal?.(email) ?? true)) {
    archive.push({ kind: 'saveToLocal', label: 'mail:saveToLocal', icon: FolderDownloadIcon, run: () => onSaveToLocal(email) })
  }
  if (onExportLocal && canExportLocal?.(email)) {
    archive.push({ kind: 'exportLocal', label: 'mail:exportEml', icon: FileExportIcon, run: () => onExportLocal(email) })
  }
  if (onPrint) {
    archive.push({ kind: 'print', label: 'mail:printMessage', icon: PrinterIcon, run: () => onPrint(email) })
  }
  const remove: EmailMenuAction[] = rowLocalOnly
    ? onRemoveLocal ? [{ kind: 'removeLocal', label: 'mail:removeLocalCopy', icon: Delete02Icon, destructive: true, run: () => onRemoveLocal(email) }] : []
    : onDelete ? [{ kind: 'delete', label: 'mail:delete', icon: Delete02Icon, destructive: true, run: () => onDelete(email) }] : []
  return [open, respond, contact, flags, archive, remove].filter((group) => group.length > 0)
}
