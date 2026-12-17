import type { EmailSummary, Folder } from '@/generated/accounts'

/**
 * Whether a message reads as one the user sent (a sent-folder message, a local
 * sent copy, or mail from one of the account's own addresses). Sent-like mail
 * offers "Edit as New" prominently; any other message still offers it in the
 * context menus and the toolbar's more menu.
 */
export function isSentLikeEmail(
  email: Pick<EmailSummary, 'id' | 'accountId' | 'folderId' | 'localOnly' | 'from'>,
  folders: readonly Folder[] | undefined,
  isOwnSender?: (email: EmailSummary) => boolean,
): boolean {
  if (email.localOnly || email.id.startsWith('local-sent:')) return true
  if (folders?.some((folder) => folder.id === email.folderId && folder.accountId === email.accountId && folder.role === 'sent')) {
    return true
  }
  return isOwnSender?.(email as EmailSummary) ?? false
}
