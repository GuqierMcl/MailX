import { useEffect, useRef } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { toast } from '@/components/ui/toast'
import { getActiveCsrfToken, WebAuthApiError } from '@/features/web-auth/auth-api'
import { useExportKey } from './api'
import { refreshExports } from './export-sync'

type Kind = 'changeDefault' | 'move' | 'remove' | 'restoreFile' | 'cleanup'
type Summary = { jobId?: string; failures?: { label: string; reason: string }[] }
type Notice = Summary & { id: number; kind: Kind; state: 'ongoing' | 'completed' | 'unknownOutcome' | 'operationFailed'; reason?: string }
let sequence = 0

export function knownOperationError(cause: unknown): cause is WebAuthApiError {
  return cause instanceof WebAuthApiError && !['transport', 'request_failed'].includes(cause.code)
}

// Only the display summary survives the dialog. In particular, no request,
// password, TOTP, raw error, or retry callback is stored in the cache.
export function useOperation() {
  const current = useRef<Notice | undefined>(undefined)
  const cache = useQueryClient()
  const key = useExportKey()
  const { t } = useTranslation('settings')
  const notices = [...key, 'notices']
  function save(notice: Notice) {
    cache.setQueryData<Notice[]>(notices, old => [...(old ?? []).filter(n => n.id !== notice.id), notice])
  }
  const [, instance, generation] = key
  useEffect(() => () => {
    const notice = current.current
    current.current = undefined
    if (notice) {
      cache.setQueryData<Notice[]>(['attachment-exports', instance, generation, 'notices'], old => [...(old ?? []), notice])
    }
  }, [cache, instance, generation])
  return async function track<T>(kind: Kind, action: () => Promise<T>, summary?: (result: T) => Summary): Promise<T> {
    const token = getActiveCsrfToken()
    const notice: Notice = { id: ++sequence, kind, state: 'ongoing' }
    current.current = notice
    try {
      const result = await action()
      const details = summary?.(result)
      if (current.current !== notice && token === getActiveCsrfToken()) {
        const state = details?.failures?.length ? 'operationFailed' : 'completed'
        save({ ...notice, state, ...details })
        toast.info(t(`exports.${kind}`) + ' · ' + t(`exports.${state}`))
      }
      return result
    } catch (cause) {
      if (token === getActiveCsrfToken()) {
        const known = knownOperationError(cause)
        if (!known || current.current !== notice) {
          const state = known ? 'operationFailed' : 'unknownOutcome'
          const reason = known && cause.code === 'attachment_export' ? cause.field ?? undefined : undefined
          save({ ...notice, state, reason })
          toast.error(t(`exports.${kind}`) + ' · ' + t(`exports.${state}`))
        }
        if (!known) void refreshExports(cache, key)
      }
      throw cause
    } finally {
      if (current.current === notice) current.current = undefined
    }
  }
}

export function useNotices() {
  const key = useExportKey()
  const cache = useQueryClient()
  const queryKey = [...key, 'notices']
  const { data } = useQuery<Notice[]>({ queryKey, queryFn: () => cache.getQueryData<Notice[]>(queryKey) ?? [], enabled: false, initialData: [], gcTime: Infinity })
  return { notices: data,
    dismiss: (id: number) => cache.setQueryData<Notice[]>(queryKey, old => old?.filter(item => item.id !== id)),
    refresh: () => refreshExports(cache, key) }
}
