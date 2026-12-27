import { useContext, useEffect, useRef, useState } from 'react'
import { useIsMutating, useMutation, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import {
  getActiveCsrfToken,
  requestInstanceSettings,
  requestOidcUpdate,
  type McpUpdate,
  type OidcUpdate,
  type InstanceSettings,
  type InstanceUpdate,
} from '@/features/web-auth/auth-api'
import { WebInstanceSecurityContext, WebSessionContext } from '@/features/web-auth/web-instance-security-context'

// Keep management commands outside the mail settings cache. Never put a token in a query key.
function instanceKey(instanceId: string, generation: number) {
  return ['web-instance-settings', instanceId, generation] as const
}

function openChannel(instanceId: string) {
  try {
    return new BroadcastChannel('mailx-instance-settings-' + instanceId)
  } catch {
    return null
  }
}

function refreshSettings(cache: QueryClient, key: ReturnType<typeof instanceKey>, revision?: number) {
  const current = cache.getQueryData<InstanceSettings>(key)
  if (current && revision !== undefined && current.revision >= revision) return
  // Let invalidateQueries restart a refresh and keep its callers waiting
  // for the new result. Only an initial fetch needs explicit cancellation.
  if (!current) void cache.cancelQueries({ queryKey: key, exact: true })
  void cache.invalidateQueries({ queryKey: key, exact: true })
}

/** One listener per authenticated client, including the initial startup screen. */
export function useInstanceSettingsSync(startup?: InstanceSettings['startup'] | null) {
  const session = useContext(WebSessionContext)
  const instanceId = session?.instanceId
  const generation = session?.sessionGeneration
  const cache = useQueryClient()
  const previousStartup = useRef(startup)
  useEffect(() => {
    const previous = previousStartup.current
    previousStartup.current = startup
    if (!instanceId || generation === undefined || previous === undefined || !startup) return
    if (startup.state !== previous?.state || startup.revision !== previous.revision) {
      refreshSettings(cache, instanceKey(instanceId, generation))
    }
  }, [cache, instanceId, generation, startup])

  useEffect(() => {
    if (!instanceId || generation === undefined) return
    const key = instanceKey(instanceId, generation)
    const channel = openChannel(instanceId)
    if (channel) {
      channel.onmessage = ({ data }) => {
        if (Number.isSafeInteger(data)) refreshSettings(cache, key, data)
        // Cancelling an OIDC candidate leaves the settings revision unchanged.
        if (data === 'oidc-cancelled' && cache.getQueryData<InstanceSettings>(key)?.pendingOidc) refreshSettings(cache, key)
      }
      return () => channel.close()
    }
    const onFocus = () => refreshSettings(cache, key)
    window.addEventListener('focus', onFocus)
    return () => window.removeEventListener('focus', onFocus)
  }, [cache, instanceId, generation])
}

export function useInstanceSettings() {
  const session = useContext(WebSessionContext)
  const token = useContext(WebInstanceSecurityContext)?.csrfToken
  return useQuery({
    queryKey: instanceKey(session?.instanceId ?? '', session?.sessionGeneration ?? 0),
    enabled: Boolean(session && token),
    queryFn: ({ signal }) => requestInstanceSettings(token ?? '', undefined, signal),
    gcTime: 0,
    staleTime: 0,
    refetchOnWindowFocus: true,
    retry: false,
  })
}

export function usePendingCountdown(remainingMs: number, onExpire: () => void) {
  const [deadline] = useState(() => performance.now() + remainingMs)
  const [now, setNow] = useState(() => performance.now())
  const remaining = Math.max(0, Math.ceil((deadline - now) / 1000))
  const countdown = Math.floor(remaining / 60) + ':' + String(remaining % 60).padStart(2, '0')
  const expired = remaining === 0
  useEffect(() => {
    if (expired) return
    const timer = window.setInterval(() => setNow(performance.now()), 1000)
    return () => window.clearInterval(timer)
  }, [expired])

  const refreshed = useRef(false)
  useEffect(() => {
    // A failed refresh may leave an expired snapshot in the cache.
    if (!expired || refreshed.current) return
    refreshed.current = true
    onExpire()
  }, [expired, onExpire])
  return { expired, countdown }
}

export function useSaveInstanceSettings() {
  const session = useContext(WebSessionContext)
  const token = useContext(WebInstanceSecurityContext)?.csrfToken
  const cache = useQueryClient()
  // The startup overlay and an already mounted dialog can share one client.
  const mutationKey = ['web-instance-settings', session?.instanceId]
  const saving = useIsMutating({ mutationKey }) > 0
  const [savingDirect, setSavingDirect] = useState<'oidc' | 'mcp' | null>(null)

  function publish(saved: InstanceSettings, cancelled = false) {
    if (!session || token !== getActiveCsrfToken()) return
    const key = instanceKey(session.instanceId, session.sessionGeneration)
    // Another tab may already be reading a newer revision. When the reply and
    // a refresh overlap, resolve the order with one fresh server snapshot.
    const state = cache.getQueryState(key)
    if (state?.fetchStatus === 'fetching' || state?.status === 'error') {
      void cache.invalidateQueries({ queryKey: key, exact: true })
    } else {
      cache.setQueryData<InstanceSettings>(key, (current) =>
        current && current.revision <= saved.revision ? saved : current)
    }
    const channel = openChannel(session.instanceId)
    try {
      channel?.postMessage(cancelled ? 'oidc-cancelled' : saved.revision)
    } catch {
      // Visibility and subsequent visits also refresh the snapshot.
    } finally {
      channel?.close()
    }
  }

  const save = useMutation({
    mutationKey,
    mutationFn: (input: InstanceUpdate) => requestInstanceSettings(token ?? '', input),
    onSuccess: saved => publish(saved),
  })

  // Send credentials directly. Only publish the server's redacted snapshot.
  async function saveMcp(input: McpUpdate['input']) {
    setSavingDirect('mcp')
    try {
      const saved = await requestInstanceSettings(token ?? '', { command: 'instance_update_mcp', input })
      publish(saved)
      return saved
    } finally {
      setSavingDirect(null)
    }
  }

  async function saveOidc(update: OidcUpdate, signal: AbortSignal) {
    setSavingDirect('oidc')
    try {
      const saved = await requestOidcUpdate(token ?? '', update, signal)
      if (saved) {
        const cancelled = update.command === 'instance_cancel_oidc'
        publish(saved, cancelled)
        if (!cancelled) session?.notifyOtherTabs()
      }
      return saved
    } finally {
      setSavingDirect(null)
    }
  }

  return { save, saveOidc, saveMcp, savingMcp: savingDirect === 'mcp', saving: saving || save.isPending || savingDirect !== null }
}
