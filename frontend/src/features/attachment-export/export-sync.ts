import { useEffect } from 'react'
import { type Query, type QueryClient, type QueryKey, useQueryClient } from '@tanstack/react-query'
import { subscribeWebExports, subscribeWebInitialOpen } from '@/lib/http-client'
import type { MailxClient } from '@/lib/mailx-client'
import { useExportKey } from './api'

// Restarting an infinite query can drop the page being appended. An invalidation
// during the first GET can also be consumed by the stale reply. Queue one read
// behind either flight, scoped to this exact query and session.
const trailing = new WeakMap<Query, Promise<void>>()
function refresh(cache: QueryClient, query: Query): Promise<void> {
  const exact = { queryKey: query.queryKey, exact: true }
  const inFlight = query.promise
  if (query.state.fetchStatus !== 'fetching' || !inFlight) {
    return cache.invalidateQueries(exact, { cancelRefetch: false })
  }
  const pending = trailing.get(query)
  if (pending) return pending
  const follow = () => {
    trailing.delete(query)
    if (cache.getQueryCache().get(query.queryHash) === query) return refresh(cache, query)
  }
  const next = inFlight.then(follow, follow)
  trailing.set(query, next)
  return next
}
export async function refreshExports(cache: QueryClient, queryKey: QueryKey) {
  const reads = cache.getQueryCache().findAll({ queryKey }).filter(query =>
    ['settings', 'jobs', 'files', 'folders', 'favorites'].includes(String(query.queryKey[3])))
  await Promise.all(reads.map(query => refresh(cache, query)))
}

export function useExportSync(client: MailxClient, mode: 'stream' | 'startup' | 'off' = 'stream') {
  const cache = useQueryClient()
  const [, instance, generation] = useExportKey()
  useEffect(() => {
    if (mode === 'off' || !instance) return
    const key = ['attachment-exports', instance, generation]
    const refreshAll = () => { void refreshExports(cache, key) }
    if (mode === 'startup') {
      // A paused workspace has no stream. Don't start one before startup is ready.
      const poll = setInterval(() => {
        if (document.visibilityState !== 'hidden') {
          void refreshExports(cache, [...key, 'settings'])
          void refreshExports(cache, [...key, 'jobs'])
        }
      }, 5000)
      return () => clearInterval(poll)
    }
    let filesTimer: ReturnType<typeof setTimeout> | undefined
    let jobsTimer: ReturnType<typeof setTimeout> | undefined
    const initial = subscribeWebInitialOpen(client, refreshAll)
    const stop = subscribeWebExports(client, event => {
      if (event?.settings) {
        void refreshExports(cache, [...key, 'settings'])
        void refreshExports(cache, [...key, 'favorites'])
      }
      if (event?.files && !filesTimer) filesTimer = setTimeout(() => {
        filesTimer = undefined
        void refreshExports(cache, [...key, 'files'])
      }, 1000)
      if (!jobsTimer) jobsTimer = setTimeout(() => {
        jobsTimer = undefined
        void refreshExports(cache, [...key, 'jobs'])
      }, 250)
    })
    const resync = client.onResync(refreshAll)
    return () => { initial?.(); stop?.(); resync(); clearTimeout(jobsTimer); clearTimeout(filesTimer) }
  }, [client, cache, instance, generation, mode])
}
