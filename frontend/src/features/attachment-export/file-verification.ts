import { useCallback, useEffect, useRef, useState } from 'react'
import { checkedRequest } from './api'
import { useFileWrites } from './file-writes'

export type Entry = {
  id: number; folder: string; path: string; name: string; kind: string; size: number
  recovery?: 'staged' | 'original' | 'missing' | 'blocked'
  checked: boolean; shared: boolean | null; problem: string | null; account: string; created: number
}

type Progress = { page: string; results: Map<number, Entry>; reading: Set<number> }

// Refreshing metadata must not repeatedly cancel the two slowest files.
// Finish this pass, then check the latest snapshot once, new locations first.
function verifier(page: string, update: (progress: Progress) => void) {
  const controller = new AbortController()
  const { signal } = controller
  const results = new Map<number, Entry>()
  const reading = new Set<number>()
  const outdated = new Set<number>()
  let visible = new Set<number>()
  let pending: Entry[] | undefined
  let busy = false
  function report() {
    if (!signal.aborted) update({ page, results: new Map(results), reading: new Set(reading) })
  }
  async function read(queue: Entry[]) {
    while (!signal.aborted) {
      const item = queue.shift()
      if (!item) return
      if (!visible.has(item.id)) continue
      reading.add(item.id)
      report()
      let result: Entry
      try {
        const check = await checkedRequest<Entry>('files/verify', { signal, body: { id: item.id } }, data =>
          data.checked === true && data.id === item.id && data.folder === item.folder && data.name === item.name &&
          typeof data.shared === 'boolean' && (data.problem === null || typeof data.problem === 'string') &&
          (data.recovery === undefined || ['original', 'staged', 'missing', 'blocked'].includes(data.recovery)))
        result = { ...item, checked: true, shared: check.shared, problem: check.problem, recovery: check.recovery }
      } catch {
        result = { ...item, checked: true, problem: 'checkFailed' }
      }
      reading.delete(item.id)
      if (!outdated.delete(item.id) && visible.has(item.id)) results.set(item.id, result)
      report()
    }
  }
  async function refresh(records: Entry[]) {
    pending = [...records]
    visible = new Set(pending.map(item => item.id))
    for (const id of results.keys()) if (!visible.has(id)) results.delete(id)
    if (busy) return
    busy = true
    while (pending && !signal.aborted) {
      const queue = pending.sort((a, b) => Number(results.has(a.id)) - Number(results.has(b.id)))
      pending = undefined
      await Promise.all([read(queue), read(queue)])
    }
    busy = false
  }
  // Restore keeps the same ID and name. Drop its old actions immediately,
  // including any response already in flight when the write completed.
  function forget(ids: number[]) {
    for (const id of ids) {
      results.delete(id)
      if (reading.has(id)) outdated.add(id)
    }
    report()
  }
  return { refresh, forget, stop: () => controller.abort() }
}

export function useVerification(records: Entry[] | undefined, page: string | undefined, version: number) {
  const [progress, update] = useState<Progress>()
  const current = useRef<ReturnType<typeof verifier> | null>(null)
  if (progress && progress.page !== page) update(undefined)
  useEffect(() => {
    if (!page) return
    const worker = verifier(page, update)
    current.current = worker
    return () => { worker.stop(); current.current = null }
  }, [page])
  useEffect(() => {
    if (records) void current.current?.refresh(records)
  }, [page, records, version])
  const forget = useCallback((ids: number[]) => current.current?.forget(ids), [])
  const { pending } = useFileWrites(forget)
  const rows = records?.map(item => {
    if (pending.includes(item.id)) return item
    const result = progress?.results.get(item.id)
    return result && item.name === result.name && item.folder === result.folder ? result : item
  }) ?? []
  return { rows, reading: progress?.reading, completed: rows.filter(item => item.checked).length, pending }
}
