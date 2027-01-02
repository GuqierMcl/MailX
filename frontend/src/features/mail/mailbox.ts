import { t } from '@/i18n'
import type { Folder, FolderRole, MailTag } from '@/generated/accounts'

/**
 * What the island shows: the Now page (now-page.md), one account folder, a role across all accounts,
 * cross-account views (`unread`, `starred`, `snoozed`, `archived`, `blocked`, `drafts`, `outbox`) that
 * can each narrow to a single `accountId`, or a local tag view. The archive opens locally unless the
 * user explicitly picks the server source for accounts with a recognized server `archive` folder
 * (IMAP or Exchange primary archive).
 */
export type Mailbox =
  | { kind: 'now' }
  | { kind: 'contacts' }
  | { kind: 'unified'; role: FolderRole }
  | { kind: 'folder'; folder: Folder }
  | { kind: 'unread'; accountId?: string | null }
  | { kind: 'starred'; accountId?: string | null }
  | { kind: 'snoozed'; accountId: string | null }
  | { kind: 'setAside'; accountId: string | null }
  | { kind: 'archived'; accountId: string | null; source?: 'server' }
  | { kind: 'blocked'; accountId?: string | null }
  | { kind: 'tag'; tagId: string }
  | { kind: 'drafts'; accountId?: string | null }
  | { kind: 'outbox'; accountId?: string | null }

/** Returns the single account scoped by `mailbox`, or `null` for aggregated/unscoped views. */
export function mailboxAccountId(mailbox: Mailbox): string | null {
  switch (mailbox.kind) {
    case 'folder':
      return mailbox.folder.accountId
    case 'unread':
    case 'starred':
    case 'snoozed':
    case 'setAside':
    case 'archived':
    case 'blocked':
    case 'drafts':
    case 'outbox':
      return mailbox.accountId ?? null
    default:
      return null
  }
}

export const UNIFIED_TITLES: Record<FolderRole, string> = {
  get inbox() { return t('mail:allInboxes') },
  get drafts() { return t('mail:allDrafts') },
  get sent() { return t('mail:allSent') },
  get archive() { return t('mail:allArchived') },
  get junk() { return t('mail:allJunk') },
  get trash() { return t('mail:allTrash') },
  get other() { return t('mail:allMail') },
}

/**
 * Every system role needs a label: server names follow the provider's language,
 * not the interface's. Only ordinary folders keep the server's name.
 */
const ROLE_LABELS: Record<Exclude<FolderRole, 'other'>, string> & { other: null } = {
  get inbox() { return t('mail:inbox') },
  get drafts() { return t('mail:drafts') },
  get sent() { return t('mail:sent') },
  get archive() { return t('mail:archive') },
  get junk() { return t('mail:junk') },
  get trash() { return t('mail:trash') },
  other: null,
}

/** The one place that names a folder: system folders get the same label on every server ("Sent Messages", "已发送邮件" → 已发送). */
export function folderLabel(folder: Pick<Folder, 'role' | 'name'>) {
  return ROLE_LABELS[folder.role] ?? folder.name
}

export function mailboxTitle(mailbox: Mailbox, tags?: readonly MailTag[]) {
  switch (mailbox.kind) {
    case 'now': return t('mail:nowView')
    case 'contacts': return t('mail:contactsView')
    case 'unified': return ROLE_LABELS[mailbox.role] ?? UNIFIED_TITLES[mailbox.role]
    case 'folder': return folderLabel(mailbox.folder)
    case 'unread': return t('mail:allUnread')
    case 'starred': return t('mail:starredView')
    case 'snoozed': return t('mail:snoozedFolder')
    case 'setAside': return t('mail:setAsideFolder')
    case 'archived': return t('mail:archivedFolder')
    case 'blocked': return t('mail:blockedView')
    case 'tag': return tags?.find((tag) => tag.id === mailbox.tagId)?.name ?? t('mail:tagsGroup')
    case 'drafts': return t('mail:drafts')
    case 'outbox': return t('mail:outbox')
  }
}

/** Whether the island shows mail (list and reader) rather than a local view or the Now page. */
export const isMailView = (mailbox: Mailbox) =>
  mailbox.kind === 'unified' || mailbox.kind === 'folder' || mailbox.kind === 'unread' || mailbox.kind === 'starred' || mailbox.kind === 'snoozed' || mailbox.kind === 'setAside' || mailbox.kind === 'archived' || mailbox.kind === 'blocked' || mailbox.kind === 'tag'

/** Total actively snoozed inbox messages across all selectable inboxes (or one account). */
export function totalSnoozedCount(folders: Folder[], accountId: string | null = null): number {
  return folders.reduce((total, folder) => {
    if (!folder.selectable || folder.role !== 'inbox') return total
    if (accountId && folder.accountId !== accountId) return total
    return total + (folder.snoozedCount ?? 0)
  }, 0)
}

/** Total locally set-aside inbox messages across all selectable inboxes (or one account). */
export function totalSetAsideCount(folders: Folder[], accountId: string | null = null): number {
  return folders.reduce((total, folder) => {
    if (!folder.selectable || folder.role !== 'inbox') return total
    if (accountId && folder.accountId !== accountId) return total
    return total + (folder.setAsideCount ?? 0)
  }, 0)
}

/** Total unread locally set-aside inbox messages across all selectable inboxes (or one account). */
export function totalSetAsideUnreadCount(folders: Folder[], accountId: string | null = null): number {
  return folders.reduce((total, folder) => {
    if (!folder.selectable || folder.role !== 'inbox') return total
    if (accountId && folder.accountId !== accountId) return total
    return total + (folder.setAsideUnreadCount ?? 0)
  }, 0)
}

/** Junk and trash stay out of Starred, like the MCP's unscoped searches. */
export const STARRED_EXCLUDED_ROLES: FolderRole[] = ['junk', 'trash']
