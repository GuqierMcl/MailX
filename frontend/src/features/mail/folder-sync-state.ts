import type { Account, AccountSyncState, Folder } from '@/generated/accounts'
import type { ListSyncStatus } from './email-list'
import { errorText } from '@/i18n/errors'
import { visibleFolderFailure, visibleSyncFailure } from '@/features/accounts/sync-quiet'

/** The snapshot query and event delivery may complete in either order. */
export function acceptsSyncState(account: Pick<Account, 'mailboxSourceId'>, previous: AccountSyncState | undefined, next: AccountSyncState) {
  if (next.mailboxSourceId !== account.mailboxSourceId) return false
  if (!previous || previous.mailboxSourceId !== next.mailboxSourceId) return true
  return next.generation > previous.generation ||
    (next.generation === previous.generation && next.sequence > previous.sequence)
}

/**
 * Folds a sync event onto the snapshot this window holds. A delta event
 * (`mailx://sync-delta`) carries only the folder(s) that changed, so folders
 * are merged by id instead of replacing the list; whole-snapshot events simply
 * overwrite every folder they mention and keep the rest. A different mailbox
 * source or worker generation starts from the new state as-is.
 */
export function mergeSyncState(previous: AccountSyncState | undefined, next: AccountSyncState): AccountSyncState {
  if (!previous || previous.mailboxSourceId !== next.mailboxSourceId || previous.generation !== next.generation) {
    return next
  }
  const incoming = new Map(next.folders.map((folder) => [folder.folderId, folder]))
  const folders = previous.folders.map((folder) => incoming.get(folder.folderId) ?? folder)
  for (const folder of next.folders) {
    if (!previous.folders.some((known) => known.folderId === folder.folderId)) folders.push(folder)
  }
  return { ...next, folders }
}

export function folderSyncStatus(folders: Folder[], states: Record<string, AccountSyncState>, windowCapped: boolean): ListSyncStatus {
  if (folders.length === 0) {
    const accounts = Object.values(states)
    const failure = accounts.map((state) => visibleSyncFailure(state)).find(Boolean)
    const phase = failure ? 'failed' : accounts.some((state) => state.phase === 'syncing') ? 'syncing'
      : accounts.length > 0 && accounts.every((state) => state.phase === 'idle') ? 'idle' : 'waiting'
    return { phase, failure: failure ? errorText(failure) : null, windowCapped }
  }
  // Local folders have no server and never queue a sync round.
  if (folders.every((folder) => folder.origin === 'local')) {
    return { phase: 'idle', failure: null, windowCapped }
  }
  // Only a failure worth showing replaces the rows; a young retryable one reads
  // as "still syncing", because the list is usually still usable.
  const scoped = folders.map((folder) => {
    const account = states[folder.accountId]
    const state = account?.folders.find((item) => item.folderId === folder.id)
    // Account authentication/route failures also explain folders that could not start.
    if (account?.phase === 'failed' && state?.phase !== 'failed' && state?.phase !== 'idle') {
      return visibleSyncFailure(account)
        ? { phase: 'failed' as const, failure: account.failure }
        : { phase: 'syncing' as const, failure: null }
    }
    if (!state) return { phase: 'waiting' as const, failure: null }
    const failure = visibleFolderFailure(state)
    return failure ? { phase: 'failed' as const, failure }
      : { phase: state.phase === 'failed' ? 'syncing' as const : state.phase, failure: null }
  })
  const failed = scoped.find((state) => state.phase === 'failed')
  const phase = failed ? 'failed' : scoped.some((state) => state.phase === 'syncing') ? 'syncing'
    : scoped.length === 0 || scoped.some((state) => state.phase === 'waiting') ? 'waiting' : 'idle'
  return { phase, failure: failed?.failure ? errorText(failed.failure) : null, windowCapped }
}
