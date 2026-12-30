import { useCallback, useContext, useSyncExternalStore } from 'react'
import type { TFunction } from 'i18next'
import { authErrorKey } from '@/features/web-auth/auth-errors'
import { useIsMutating, useQuery, useQueryClient } from '@tanstack/react-query'
import { WebSessionContext } from '@/features/web-auth/web-instance-security-context'
import { authRequest, getActiveCsrfToken, WebAuthApiError } from '@/features/web-auth/auth-api'

export function exportErrorMessage(t: TFunction<'settings'>, error: unknown) {
  const cause = error instanceof WebAuthApiError && error.code === 'attachment_export' ? error.field : null
  return cause ? t('exports.' + cause, { defaultValue: t('exports.storage') }) : t(authErrorKey(error, 'security'))
}

export type Folder = { id: string; path: string }
export type Config = { enabled: boolean; revision: number; independent: boolean; folder: Folder | null }
export type Snapshot = { settings: Config; mounted: boolean; problem: string | null }

function record(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
}
export function isFolder(value: unknown): value is Folder {
  return record(value) && typeof value.id === 'string' && !!value.id && typeof value.path === 'string' && !!value.path
}

// A malformed response must never turn an export action on or enter the cache.
export function settingsSnapshot(data: unknown): Snapshot {
  if (record(data) && typeof data.mounted === 'boolean' && (data.problem === null || typeof data.problem === 'string') && record(data.settings)) {
    const { revision, enabled, independent, folder } = data.settings
    if (typeof enabled === 'boolean' && typeof independent === 'boolean' &&
      typeof revision === 'number' && Number.isSafeInteger(revision) && revision >= 0 && (folder === null || isFolder(folder))) {
      return { mounted: data.mounted, problem: data.problem, settings: { revision, enabled, independent, folder } }
    }
  }
  throw new WebAuthApiError('transport', 'Invalid export settings')
}

export async function request<T>(path: string, body?: unknown, method = body === undefined ? 'GET' : 'POST', signal?: AbortSignal): Promise<T> {
  const token = getActiveCsrfToken()
  if (!token) throw new WebAuthApiError('csrf_invalid', 'Session changed')
  const data = await authRequest<T>('/api/v1/attachment-exports/' + path, {
    cache: 'no-store', redirect: 'error', method, signal, body: JSON.stringify(body),
  })
  if (getActiveCsrfToken() !== token) throw new WebAuthApiError('csrf_invalid', 'Session changed')
  return data
}

// Validate before caching a page or reporting an operation as completed.
export async function checkedRequest<T>(path: string, { signal, body }: { signal?: AbortSignal; body?: unknown }, valid: (data: T) => boolean): Promise<T> {
  const data = await request<T>(path, body, undefined, signal)
  if (data == null || !valid(data)) throw new WebAuthApiError('transport', 'Invalid export response')
  return data
}

export function useExportKey() {
  const session = useContext(WebSessionContext)
  return ['attachment-exports', session?.instanceId, session?.sessionGeneration] as const
}

// Search follows the existing session query without mounting another observer
// or starting a request on desktop, in mock mode or before login.
export function useExportSearch(enabled: boolean) {
  const cache = useQueryClient()
  const [scope, instance, generation] = useExportKey()
  const subscribe = useCallback((notify: () => void) => {
    if (!enabled || !instance) return () => {}
    return cache.getQueryCache().subscribe(({ query }) => {
      const [area, host, session, resource] = query.queryKey
      if (area === scope && host === instance && session === generation && resource === 'settings') notify()
    })
  }, [cache, enabled, scope, instance, generation])
  return useSyncExternalStore(subscribe, () => enabled && !!instance &&
    cache.getQueryData<Snapshot | null>([scope, instance, generation, 'settings']) != null)
}

export function useCreatingFolder() {
  return useIsMutating({ mutationKey: [...useExportKey(), 'create-folder'] }) > 0
}

export function useExportSettings() {
  const key = useExportKey()
  return useQuery({
    queryKey: [...key, 'settings'], enabled: Boolean(key[1]), retry: false, gcTime: 0,
    refetchOnWindowFocus: 'always', staleTime: 30_000,
    queryFn: async ({ signal }) => {
      const data = await request<unknown>('settings', undefined, 'GET', signal)
      if (record(data) && data.supported === false) return null
      return settingsSnapshot(data)
    },
  })
}

type Counts = { active: number; attention: number; latest: string | null }

export function isCount(n: number) { return Number.isSafeInteger(n) && n >= 0 }

export function useJobSummary(enabled: boolean) {
  return useQuery({
    queryKey: [...useExportKey(), 'jobs', 'summary'], enabled, retry: false, gcTime: 0,
    queryFn: ({ signal }) => checkedRequest<Counts>('jobs/summary', { signal }, data =>
      isCount(data.active) && isCount(data.attention) && (data.latest === null || typeof data.latest === 'string')),
    refetchInterval: query => query.state.data?.active || query.state.error ? 5000 : false,
  })
}
