import { t } from '@/i18n'
import type { Folder, FolderRole, MailTag } from '@/generated/accounts'

/**
 * What the island shows: the Now page (now-page.md), one account folder, a role across all accounts, starred
 * mail across all accounts, the two local views that hold unfinished mail
 * (sending.md section 7), or the locally archived inbox mail of one account (or
 * of all). `archived` is the local archive, not the server's `archive` folder,
 * which is an ordinary `folder`.
 */
export type Mailbox =
  | { kind: 'now' }
  | { kind: 'unified'; role: FolderRole }
  | { kind: 'folder'; folder: Folder }
  | { kind: 'unread' }
  | { kind: 'starred' }
  | { kind: 'snoozed'; accountId: string | null }
  | { kind: 'archived'; accountId: string | null }
  | { kind: 'blocked' }
  | { kind: 'tag'; tagId: string }
  | { kind: 'drafts' }
  | { kind: 'outbox' }

export const UNIFIED_TITLES: Record<FolderRole, string> = {
  get inbox() { return t('mail:allInboxes') },
  get drafts() { return t('mail:allDrafts') },
  get sent() { return t('mail:allSent') },
  // Never selected: server archive folders are listed per account, and the one
  // archive the user sees across accounts is the local one.
  get archive() { return t('mail:allArchived') },
  get junk() { return t('mail:allJunk') },
  get trash() { return t('mail:allTrash') },
  get other() { return t('mail:allMail') },
}

/**
 * Server drafts and archive folders keep their own names: MailX's 草稿 and 归档
 * are local views, and the sidebar must not show two of either.
 */
const ROLE_LABELS: Record<FolderRole, string | null> = {
  get inbox() { return t('mail:inbox') },
  drafts: null,
  get sent() { return t('mail:sent') },
  archive: null,
  get junk() { return t('mail:junk') },
  get trash() { return t('mail:trash') },
  other: null,
}

/** Inbox, Sent, Junk and Trash get the same label on every server ("Sent Messages", "已发送邮件" → 已发送). */
export function folderLabel(folder: Folder) {
  return ROLE_LABELS[folder.role] ?? folder.name
}

export function mailboxTitle(mailbox: Mailbox, tags?: readonly MailTag[], profileScoped = false) {
  switch (mailbox.kind) {
    case 'now': return t('mail:nowView')
    case 'unified': return (profileScoped ? ROLE_LABELS[mailbox.role] : null) ?? UNIFIED_TITLES[mailbox.role]
    case 'folder': return folderLabel(mailbox.folder)
    case 'unread': return t('mail:allUnread')
    case 'starred': return t('mail:starredView')
    case 'snoozed': return mailbox.accountId ? t('mail:snoozedFolder') : t('mail:allSnoozed')
    case 'archived': return mailbox.accountId || profileScoped ? t('mail:archivedFolder') : t('mail:allArchived')
    case 'blocked': return t('mail:blockedView')
    case 'tag': return tags?.find((tag) => tag.id === mailbox.tagId)?.name ?? t('mail:tagsGroup')
    case 'drafts': return t('mail:drafts')
    case 'outbox': return t('mail:outbox')
  }
}

/** Whether the island shows mail (list and reader) rather than a local view or the Now page. */
export const isMailView = (mailbox: Mailbox) =>
  mailbox.kind === 'unified' || mailbox.kind === 'folder' || mailbox.kind === 'unread' || mailbox.kind === 'starred' || mailbox.kind === 'snoozed' || mailbox.kind === 'archived' || mailbox.kind === 'blocked' || mailbox.kind === 'tag'

/** Total actively snoozed inbox messages across all selectable inboxes (or one account). */
export function totalSnoozedCount(folders: Folder[], accountId: string | null = null): number {
  return folders.reduce((total, folder) => {
    if (!folder.selectable || folder.role !== 'inbox') return total
    if (accountId && folder.accountId !== accountId) return total
    return total + (folder.snoozedCount ?? 0)
  }, 0)
}

/** Junk and trash stay out of Starred, like the MCP's unscoped searches. */
export const STARRED_EXCLUDED_ROLES: FolderRole[] = ['junk', 'trash']
