import { useEffect, useMemo } from 'react'
import { skipToken, useQuery, useQueryClient } from '@tanstack/react-query'
import { useExportKey } from './api'

type Writes = { pending: number[]; changed: number[] }

// A request can outlive its dialog and the page that opened it. Share only
// location IDs within this login, never a proof, request or retry callback.
export function useFileWrites(onChanged?: (ids: number[]) => void) {
  const cache = useQueryClient()
  const [area, instance, generation] = useExportKey()
  const key = useMemo(() => [area, instance, generation, 'file-writes'], [area, instance, generation])
  const { data } = useQuery<Writes>({ queryKey: key, queryFn: skipToken, gcTime: Infinity })
  useEffect(() => {
    if (!onChanged) return
    // Deliver every receipt before re-enabling actions, even when React
    // batches several completions into one render.
    const queries = cache.getQueryCache()
    const writes = queries.find<Writes>({ queryKey: key, exact: true })
    return queries.subscribe(event => {
      if (event.type !== 'updated' || event.query !== writes || event.action.type !== 'success') return
      const changed = writes.state.data?.changed
      if (changed?.length) onChanged(changed)
    })
  }, [cache, key, onChanged])
  function begin(ids: number[]) {
    const pending = cache.getQueryData<Writes>(key)?.pending ?? []
    if (ids.some(id => pending.includes(id))) return
    cache.setQueryData<Writes>(key, { pending: [...pending, ...ids], changed: [] })
    return (changed: number[] = []) => cache.setQueryData<Writes>(key, old => old && ({
      pending: old.pending.filter(id => !ids.includes(id)), changed,
    }))
  }
  return { pending: data?.pending ?? [], begin }
}
