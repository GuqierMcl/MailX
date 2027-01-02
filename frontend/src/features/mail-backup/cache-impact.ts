import { useQuery } from '@tanstack/react-query'
import type { Account } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'

export function mirror(account: Account) {
  return account.authentication.kind !== 'local' && !('pop3' in account)
}

export function useReadingCacheAvailable(client: MailxClient, enabled = true) {
  // Accounts can be added or removed while the settings dialog is closed.
  const accounts = useQuery({
    queryKey: ['mail-backup', 'accounts'], queryFn: () => client.listAccounts(),
    enabled: enabled && !!client.backups, staleTime: 0, select: rows => rows.some(mirror),
  })
  return !client.backups || accounts.data === true
}

export async function clearImpact(client: MailxClient) {
  const [snapshot, accounts, sync, summary] = await Promise.all([
    client.getSettings(), client.listAccounts(), client.e2eeSyncStatus(), client.getOfflineStorage(),
  ])
  return {
    window: snapshot.settings.mail.offlineWindow ?? 'off',
    accounts: accounts.filter(a => mirror(a) && a.offlineWindow && a.offlineWindow !== 'off').map(a => a.emailAddress),
    sync: sync.phase !== 'unconfigured' && sync.categories.offlineCache,
    messages: summary.totalMessages,
  }
}
