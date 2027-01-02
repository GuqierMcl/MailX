import { useContext, useEffect } from 'react'
import { useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import { getWebPush, revokeWebPush } from '@/features/web-auth/web-push-api'
import { WebInstanceSecurityContext, WebSessionContext } from '@/features/web-auth/web-instance-security-context'
import { committedSettings } from '@/lib/settings-cache'
import { settingsKeys } from '@/lib/query-client'
import { activePushWorker, browserPushStatus } from './browser-push'

// Post through the workspace listener itself so that a change only invalidates
// other tabs. The writer reads its own result directly.
const channels = new WeakMap<QueryClient, BroadcastChannel>()

function channelFor(instanceId: string) {
  try {
    return new BroadcastChannel('mailx-web-push-' + instanceId)
  } catch {
    return null
  }
}

function confirmedLoss(browser: Awaited<ReturnType<typeof browserPushStatus>>) {
  if (browser.capability === 'denied') return true
  if (!browser.verified) return false
  return (browser.capability === 'granted' || browser.capability === 'default') && browser.hash === null
}

async function readStatus(token: string, signal: AbortSignal) {
  const [status, browser] = await Promise.all([getWebPush(token, signal), browserPushStatus()])
  return { ...status, browser }
}

export function useWebPushStatus({ poll = false } = {}) {
  const cache = useQueryClient()
  const session = useContext(WebSessionContext)
  const security = useContext(WebInstanceSecurityContext)
  const token = session && !security?.confirmationOnly ? security?.csrfToken : null
  const instanceId = session?.instanceId
  const generation = session?.sessionGeneration
  const query = useQuery({
    queryKey: ['web-push', instanceId, generation],
    enabled: !!token, networkMode: 'always', refetchOnReconnect: true,
    queryFn: ({ signal }) => readStatus(token ?? '', signal),
    gcTime: 0, staleTime: 0, retry: false, refetchOnWindowFocus: true,
  })
  const { refetch } = query
  useEffect(() => {
    if (!poll || !token) return
    const key = ['web-push', instanceId, generation]
    const controller = new AbortController()
    const { signal } = controller
    let pending = false
    // A remote edit has no same-browser broadcast. Read passively: starting a
    // normal refetch suspends page notifications until the query settles.
    const timer = window.setInterval(async () => {
      if (pending || document.visibilityState !== 'visible') return
      const before = cache.getQueryState(key)
      if (!before || before.fetchStatus !== 'idle') return
      pending = true
      try {
        const next = await readStatus(token, signal)
        // Never replace a later edit, invalidation or explicit refresh.
        if (!signal.aborted && cache.getQueryState(key) === before) cache.setQueryData(key, next)
      } catch {
        // Recheck uncertain state through the regular conservative error path.
        if (!signal.aborted && cache.getQueryState(key) === before) void refetch({ cancelRefetch: false })
      } finally {
        pending = false
      }
    }, 30_000)
    return () => {
      window.clearInterval(timer)
      controller.abort()
    }
  }, [cache, poll, token, instanceId, generation, refetch])
  async function refresh() {
    if (!session || !token) return
    channels.get(cache)?.postMessage('refresh')
    await query.refetch()
  }
  return { session, token, query, refresh }
}

/** One listener per authenticated workspace, independent of the settings pane. */
export function useWatchWebPush() {
  const status = useWebPushStatus()
  const { token, session } = status
  const instanceId = session?.instanceId
  const generation = session?.sessionGeneration
  const cache = useQueryClient()
  const { data, isError, isFetching, refetch } = status.query
  const expiresAt = data?.current?.expiresAt
  useEffect(() => {
    if (!token || !expiresAt) return
    let timeout: number
    function schedule(deadline: number) {
      const remaining = deadline - Date.now()
      if (remaining <= 0) {
        void refetch({ cancelRefetch: false })
        return
      }
      timeout = window.setTimeout(() => schedule(deadline), Math.min(remaining, 2_147_483_647))
    }
    schedule(expiresAt)
    return () => window.clearTimeout(timeout)
  }, [token, expiresAt, refetch])
  useEffect(() => {
    if (!token || !instanceId || !data?.current || isError || isFetching || !confirmedLoss(data.browser)) return
    const previous = data.current
    const controller = new AbortController()
    const { signal } = controller
    // A failed worker read, a browser without Push API or a concurrent change
    // cannot establish that the previous subscription has been lost.
    const recheck = async () => {
      const [{ current }, browser] = await Promise.all([getWebPush(token, signal), browserPushStatus()])
      if (signal.aborted || !confirmedLoss(browser) || current?.id !== previous.id || current.revision !== previous.revision) return
      await revokeWebPush(token, current)
      channels.get(cache)?.postMessage('refresh')
      if (!signal.aborted) void cache.invalidateQueries({ queryKey: ['web-push', instanceId, generation], exact: true })
    }
    void recheck().catch(() => {})
    return () => controller.abort()
  }, [cache, token, instanceId, generation, data, isError, isFetching])
  useEffect(() => {
    if (!token || !instanceId) return
    const channel = channelFor(instanceId)
    const refresh = () => {
      const filter = { queryKey: ['web-push', instanceId, generation], exact: true }
      void cache.cancelQueries(filter)
      void cache.invalidateQueries(filter)
    }
    // Only committed changes can revoke verification grants and advance the
    // binding revision. The projected settings also include pending edits.
    let preview = committedSettings(cache)?.notifications.showPreview
    const unwatch = cache.getQueryCache().subscribe(event => {
      if (event.type !== 'updated' || event.action.type !== 'success' ||
        event.query.queryKey.length !== settingsKeys.all.length || event.query.queryKey[0] !== settingsKeys.all[0]) return
      const next = committedSettings(cache)?.notifications.showPreview
      if (next === undefined || next === preview) return
      const initial = preview === undefined
      preview = next
      if (initial && next) return
      refresh()
      if (!initial) channel?.postMessage('refresh')
    })
    if (channel) {
      channels.set(cache, channel)
      channel.onmessage = ({ data }) => { if (data === 'refresh') refresh() }
    }
    window.addEventListener('focus', refresh)
    let permission: PermissionStatus | undefined
    let active = true
    void navigator.permissions?.query({ name: 'notifications' }).then(value => {
      if (!active) return
      permission = value
      permission.addEventListener('change', refresh)
    }).catch(() => {})
    // Only update an existing worker. Installing one requires an explicit setup.
    void activePushWorker().then(worker => worker?.update()).catch(() => {})
    return () => {
      active = false
      unwatch()
      channels.delete(cache)
      channel?.close()
      window.removeEventListener('focus', refresh)
      permission?.removeEventListener('change', refresh)
    }
  }, [cache, token, instanceId, generation])
  return status
}
