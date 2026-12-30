import { refreshExports } from './export-sync'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { toast } from '@/components/ui/toast'
import { isCount, request, useExportKey } from './api'

export type Job = {
  id: string; created: number; total: number; done: number; failed: number; cancelled: number
  waiting: number; running: number; cancelling: number; shelved: number; fallback: number; migration: boolean; hidden: boolean
  name: string; path: string; attachments: number; folders: number; error: string | null
  unverified: number; cancellable: number; pending: boolean
}
export type Item = {
  id: number; name: string; path: string; status: string; kind: string | null; error: string | null
  oldPath: string | null; oldName: string | null; location: number | null; folder: string
  originalName: string; canShelve: boolean; base: string; attachment: string; cancellable: boolean; unverified: boolean
}
export type Account = { id: string; name: string; local: boolean }
export type TaskPage = { items: Job[]; attention: number; next: string | null; accounts: Account[] }
export type Detail = { job: Job; items: Item[]; hasMore: boolean }
type Outcome = { changed: number; skipped: number }
type Change = { action: 'shelve' | 'unshelve'; id: string; itemIds: number[] }
  | { action: 'retry' | 'cancel'; id: string; itemIds?: number[] }
  | { action: 'retry' | 'cancel' | 'hide' | 'restore'; ids: string[] }

function validJob(job: Job) {
  return typeof job?.id === 'string' && !!job.id && typeof job.name === 'string' && typeof job.path === 'string' &&
    [job.created, job.total, job.done, job.failed, job.cancelled, job.waiting, job.running, job.cancelling, job.shelved,
      job.cancellable, job.unverified, job.fallback, job.attachments, job.folders].every(isCount) && job.total > 0 &&
    [job.migration, job.hidden, job.pending].every(value => typeof value === 'boolean')
}
export function validAccounts(accounts: Account[]) {
  return Array.isArray(accounts) && accounts.every(a => typeof a?.id === 'string' && typeof a.name === 'string' && typeof a.local === 'boolean')
}
export function validTaskPage(data: TaskPage) {
  return validAccounts(data.accounts) && isCount(data.attention) && (data.next === null || typeof data.next === 'string') &&
    Array.isArray(data.items) && data.items.every(validJob)
}
export function validDetail(data: Detail, id: string) {
  return validJob(data.job) && data.job.id === id && typeof data.hasMore === 'boolean' && Array.isArray(data.items) &&
    data.items.every(item => isCount(item?.id) && item.id > 0 && typeof item.path === 'string' && typeof item.name === 'string' &&
      typeof item.attachment === 'string' && typeof item.originalName === 'string' && typeof item.status === 'string' &&
      (item.oldPath === null || typeof item.oldPath === 'string') && (item.oldName === null || typeof item.oldName === 'string') &&
      (item.location === null || (isCount(item.location) && item.location > 0)))
}

export function ended(job: Job) { return job.done + job.failed + job.cancelled + job.shelved }
export function active(job: Job) { return ended(job) < job.total }
export function state(job: Job) {
  if (job.cancelling) return 'cancelling'
  if (active(job)) return job.running ? 'running' : job.waiting ? 'waiting' : 'queued'
  if (job.shelved === job.total) return 'shelved'
  if (job.shelved && !job.failed && !job.done) return 'shelved'
  if (job.done === job.total) return 'done'
  if (job.done) return 'partial'
  return job.failed ? 'failed' : 'cancelled'
}
export function useChange(clear: () => void) {
  const cache = useQueryClient()
  const key = useExportKey()
  const { t } = useTranslation('settings')
  return useMutation({
    networkMode: 'always', retry: false,
    mutationFn: async (change: Change) => 'ids' in change
      ? request<Outcome[]>('jobs/batch', change)
      : [await request<Outcome>('jobs/' + change.id + '/' + change.action, { itemIds: change.itemIds })],
    onSuccess: (results, change) => {
      const counts = results.reduce((sum, r) => ({ changed: sum.changed + r.changed, skipped: sum.skipped + r.skipped }), { changed: 0, skipped: 0 })
      toast.info(t(change.action === 'hide' || change.action === 'restore' ? 'exports.jobResult' : 'exports.itemResult', counts))
      clear()
    },
    onSettled: () => refreshExports(cache, [...key, 'jobs']),
  })
}
export function filters(form: HTMLFormElement) {
  const query = new URLSearchParams()
  for (const [name, field] of new FormData(form)) {
    const value = String(field).trim()
    if (!value) continue
    if (name === 'since' || name === 'until') {
      const date = new Date(value + 'T00:00:00')
      if (name === 'until') date.setDate(date.getDate() + 1)
      query.set(name, String(date.getTime() / 1000))
    } else query.set(name, value)
  }
  return query.toString()
}
