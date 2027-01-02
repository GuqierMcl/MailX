import { useRef, useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { randomUuid } from '@/lib/uuid'
import type { MailBackupClient } from '@/lib/mail-backup'
import { requestQueue, type RangeRow } from './ranges'

type Entry = { row: RangeRow; requestId: string; result?: 'failed' | 'saved' | 'submitted' | 'same' }
type Review = { entries: Entry[]; automatic: boolean; submitted: boolean }
export function signature(row: RangeRow, automatic: boolean) {
  return JSON.stringify([automatic, row.draft.version, row.selection, row.fromNow])
}

export function useSubmit(api: MailBackupClient, onStarted: (key: string, id: string) => void,
  onApplied: (row: RangeRow, automatic: boolean) => void) {
  const cache = useQueryClient()
  const [review, setReview] = useState<Review>()
  const last = useRef<{ signature: string; requestId: string } | null>(null)
  const mutation = useMutation({
    mutationFn: async ({ entries, automatic }: Review) => {
      const queue = requestQueue(3)
      const results = await Promise.all(entries.map(entry => queue(async (): Promise<Entry> => {
        if (entry.result && entry.result !== 'failed') return entry
        const { row, requestId } = entry
        if (automatic && !row.changed) return { ...entry, result: 'same' }
        try {
          if (automatic) {
            const id = await api.updatePolicy({ requestId, version: row.draft.version, action: 'enable',
              selection: row.selection, fromNow: row.fromNow })
            if (id) onStarted(row.key, id)
          } else {
            const run = await api.start(requestId, row.selection)
            cache.setQueryData(['mail-backup', 'run', run.id], run)
            onStarted(row.key, run.id)
          }
          return { ...entry, result: automatic ? 'saved' : 'submitted' }
        } catch {
          return { ...entry, result: 'failed' }
        }
      })))
      await cache.invalidateQueries({ queryKey: ['mail-backup'] })
      for (const [i, item] of results.entries()) {
        if ((item.result === 'saved' || item.result === 'submitted') && entries[i].result !== item.result) {
          onApplied(item.row, automatic)
        }
      }
      return { entries: results, automatic, submitted: true }
    },
    onSuccess: result => {
      if (result.entries.length > 1) setReview(result)
      else if (result.entries[0].result !== 'failed') last.current = null
    },
  })
  function submit(rows: RangeRow[], automatic: boolean) {
    const entries = rows.map(row => {
      const key = signature(row, automatic)
      if (rows.length === 1 && last.current?.signature === key) return { row, requestId: last.current.requestId }
      const requestId = randomUuid()
      if (rows.length === 1) last.current = { signature: key, requestId }
      return { row, requestId }
    })
    const plan = { entries, automatic, submitted: false }
    if (entries.length > 1) setReview(plan)
    else mutation.mutate(plan)
  }
  return { submit, review, close: () => setReview(undefined), confirm: mutation.mutate, busy: mutation.isPending,
    failed: mutation.isError || (mutation.data?.entries.length === 1 && mutation.data.entries[0].result === 'failed') }
}
