import { useMemo, useState } from 'react'
import { useQueries } from '@tanstack/react-query'
import type { Account, Folder } from '@/generated/accounts'
import type { BackupBinding, BackupPolicy, BackupScope, BackupSelection, MailBackupClient } from '@/lib/mail-backup'
import { dayBoundary } from './date'
import { folderRange, type FolderPick } from './folder-range'

export type DatePick = { mode: 'saved' | 'all' | 'fixed' | 'now'; day?: string }
export type Draft = { ids: string[]; date: DatePick; version: number; binding: BackupBinding | null }
export type RangeRow = {
  account: Account; key: string; scope: BackupScope; policy: BackupPolicy; draft: Draft; pick: FolderPick
  selection: BackupSelection; lost: string[]; stale: boolean; changed: boolean; valid: boolean; fromNow: boolean
}
export const scopeKey = (a?: Account) => ['mail-backup', 'scope', a?.id, a?.mailboxSourceId] as const
export const accountKey = (a: Account) => a.id + '/' + a.mailboxSourceId
export const initialDate = (policy: BackupPolicy): DatePick => ({ mode: policy.state !== 'off' && policy.since ? 'saved' : 'all' })

// Bound requests independently of the number of checked mailboxes.
export function requestQueue(limit: number) {
  const pending: Array<() => void> = []
  let available = limit
  return async function run<T>(task: () => Promise<T>) {
    if (available) available--
    else await new Promise<void>(resolve => pending.push(resolve))
    try { return await task() } finally {
      const next = pending.shift()
      if (next) next()
      else available++
    }
  }
}

function sameBinding(a: BackupBinding | null, b: BackupBinding | null) {
  return a?.sourceId === b?.sourceId && a?.collectionId === b?.collectionId && a?.version === b?.version
}

function makeRow(account: Account, scope: BackupScope, policy: BackupPolicy, range: FolderPick['range'], draft: Draft): RangeRow {
  const { date, ids } = draft
  const fromNow = date.mode === 'now'
  const since = date.mode === 'fixed' ? dayBoundary(date.day ?? '') ?? null : date.mode === 'saved' ? policy.since : null
  const timeZone = date.mode === 'saved' ? policy.timeZone : date.mode === 'all' ? null : Intl.DateTimeFormat().resolvedOptions().timeZone
  const selection = { accountId: account.id, mailboxSourceId: account.mailboxSourceId, binding: scope.binding, folderIds: ids, since, timeZone }
  const lost = ids.filter(id => !range.allowed.has(id))
  const stale = !sameBinding(draft.binding, scope.binding) || policy.version !== draft.version
  const valid = !stale && !!ids.length && !lost.length && (date.mode !== 'fixed' || !!since) && !scope.destinations
  const saved = new Set(policy.folderIds)
  const sameStart = since && policy.since ? Date.parse(since) === Date.parse(policy.since) : since === policy.since
  const changed = policy.state === 'off' || fromNow || !sameStart || policy.timeZone !== timeZone ||
    ids.length !== saved.size || ids.some(id => !saved.has(id))
  return { account, key: accountKey(account), scope, policy, draft, pick: { range, ids, mailbox: account.emailAddress }, selection, lost, stale, changed, valid, fromNow }
}

export function useRanges(api: MailBackupClient, accounts: Account[], tree: Folder[] | undefined, automatic: boolean) {
  const queue = useMemo(() => requestQueue(4), [])
  const [drafts, setDrafts] = useState<Record<string, Draft>>({})
  const scopes = useQueries({ queries: accounts.map(a => ({
    queryKey: scopeKey(a), staleTime: 0,
    queryFn: () => queue(() => api.scope(a.id)),
    refetchInterval: (q: { state: { data?: BackupScope } }) => q.state.data?.folders.length === 0 ? 5000 : false as const,
  })) })
  const policies = useQueries({ queries: accounts.map(a => ({
    queryKey: ['mail-backup', 'policy', a.id, a.mailboxSourceId], staleTime: 0, refetchInterval: 30_000,
    queryFn: () => queue(() => api.policy(a.id)),
  })) })
  const next = { ...drafts }
  const errors: Account[] = []
  const rows: RangeRow[] = []
  for (const [i, account] of accounts.entries()) {
    const scope = scopes[i].data
    const policy = policies[i].data
    if (scopes[i].isError || policies[i].isError || (scope && (scope.mailboxSourceId !== account.mailboxSourceId || scope.accountId !== account.id))) {
      errors.push(account)
      continue
    }
    if (!scope || !policy || !tree) continue
    const key = accountKey(account)
    const range = folderRange(scope, tree)
    const savedDraft = drafts[key]
    const draft = savedDraft && !automatic && savedDraft.date.mode === 'now' ? { ...savedDraft, date: initialDate(policy) } : savedDraft ?? { binding: scope.binding, version: policy.version,
      ids: policy.state !== 'off' && policy.folderIds.length ? policy.folderIds : range.recommended,
      date: initialDate(policy) }
    // An empty mailbox may still be discovering its first selectable folders.
    if (draft !== savedDraft && (savedDraft || scope.folders.length)) next[key] = draft
    rows.push(makeRow(account, scope, policy, range, draft))
  }
  if (Object.keys(next).some(key => drafts[key] !== next[key])) setDrafts(next)
  const previews = useQueries({ queries: rows.map(row => ({
    queryKey: ['mail-backup', 'preview', row.selection], staleTime: 0, enabled: row.valid && !row.fromNow,
    queryFn: ({ signal }: { signal: AbortSignal }) => queue(() => {
      signal.throwIfAborted()
      return api.preview(row.selection)
    }),
  })) })
  function edit(changes: (row: RangeRow) => Partial<Draft> | undefined) {
    setDrafts(prev => {
      const result = { ...prev }
      for (const row of rows) {
        const change = changes(row)
        if (change) result[row.key] = { ...(prev[row.key] ?? row.draft), ...change }
      }
      return result
    })
  }
  function reset(keys: string[]) {
    setDrafts(prev => Object.fromEntries(Object.entries(prev).filter(([key]) => !keys.includes(key))))
  }
  const ready = rows.length === accounts.length && rows.every((row, i) => row.valid &&
    (row.fromNow || (previews[i].data && !previews[i].data.needsChoice && !previews[i].isFetching && !previews[i].isError)))
  return { rows, previews, errors, ready, edit, reset }
}
