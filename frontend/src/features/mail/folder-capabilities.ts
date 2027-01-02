import type { Account } from '@/generated/accounts'
import { isGraphAccount } from '@/features/accounts/account-status'

/** Whether an account has server-synced folders (for offline special-folder role overrides). */
export function hasRemoteServerFolders(account: Account | undefined): boolean {
  return Boolean(account && ('imap' in account || 'ews' in account || isGraphAccount(account)))
}

/** Whether an account supports creating, renaming, and deleting remote server folders. */
export function canManageRemoteFolders(account: Account | undefined): boolean {
  if (!hasRemoteServerFolders(account)) return false
  if (account?.authentication.kind === 'oauth2' && account.authentication.configuration.canWrite === false) {
    return false
  }
  return true
}

/** Whether an account connects to Gmail IMAP where deleting a folder removes only its label. */
export function isGmailAccount(account: Account | undefined): boolean {
  if (!account || !('imap' in account)) return false
  const host = account.imap.host.trim().toLowerCase()
  return host === 'imap.gmail.com' || host === 'imap.googlemail.com'
}
