import type { QueryClient } from '@tanstack/react-query'

// An event can arrive after a list has been read but before its response is
// delivered. Joining that request alone would lose the final cleanup event.
export async function refreshBackup(cache: QueryClient, key?: string) {
  const queryKey = key ? ['mail-backup', key] : ['mail-backup']
  const pending = cache.getQueryCache().findAll({ queryKey, type: 'active', fetchStatus: 'fetching',
    predicate: query => query.queryKey[1] === 'library' || query.queryKey[1] === 'removed' })
  await cache.invalidateQueries({ queryKey }, { cancelRefetch: false })
  if (pending.length) {
    await cache.refetchQueries({ type: 'active', predicate: query => pending.includes(query) }, { cancelRefetch: false })
  }
}
