import { useEffect, useRef } from 'react'
import { useQueries, useQueryClient } from '@tanstack/react-query'
import type { Account, MoveBatch, MoveBatchCursor, MoveBatchKey, MoveItem } from '@/generated/accounts'
import { toast } from '@/components/ui/toast'
import { t } from '@/i18n'
import { isGraphAccount } from '@/features/accounts/account-status'
import { subscribeWebInitialOpen } from '@/lib/http-client'
import type { MailxClient } from '@/lib/mailx-client'

export const moveHistoryKey = (id: string) => ['move-history', id] as const
export const batchKey = (accountId: string, batch: MoveBatch): MoveBatchKey => ({
  accountId, batchId: batch.batchId, version: batch.version,
})

/** A batch can move between pages as receipts arrive. Versions are decimal strings. */
export function latestBatches(old: MoveBatch[], incoming: MoveBatch[]) {
  const prior = new Map(old.map((b) => [b.batchId, b]))
  const current = new Map<string, MoveBatch>()
  for (const b of incoming) {
    const previous = current.get(b.batchId) ?? prior.get(b.batchId)
    current.set(b.batchId, previous && BigInt(previous.version) >= BigInt(b.version) ? previous : b)
  }
  return [...current.values()]
}

export async function readBatches(client: MailxClient, accountId: string) {
  const rows: MoveBatch[] = []
  let before: MoveBatchCursor | null = null
  do {
    const page = await client.moveBatches({ accountId, before })
    rows.push(...page.batches)
    before = page.next
  } while (before)
  return latestBatches([], rows)
}

export async function readMoveItems(client: MailxClient, batch: MoveBatchKey) {
  const rows: MoveItem[] = []
  let after: string | null = null
  do {
    const page = await client.moveDetails({ batch, after })
    rows.push(...page.items)
    after = page.next
  } while (after)
  return rows
}

export async function moveImpact(client: MailxClient, accountId: string) {
  let remaining = 0
  let complete = 0
  let pinned = 0
  for (const batch of await readBatches(client, accountId)) {
    if (!batch.pending && !batch.unresolved) continue
    const items = await readMoveItems(client, batchKey(accountId, batch))
    for (const item of items) {
      if (item.state === 'executing') continue
      remaining++
      if (item.complete) complete++
      if (item.pinned) pinned++
    }
  }
  return { remaining, complete, pinned }
}

export function useMoveHistory(client: MailxClient, accounts: Account[]) {
  const cache = useQueryClient()
  const sources = accounts.filter((a) => 'imap' in a || 'ews' in a || isGraphAccount(a))
  const results = useQueries({ queries: sources.map((account) => historyQuery(client, account)) })
  useEffect(() => subscribeWebInitialOpen(client, () => {
    void cache.invalidateQueries({ queryKey: ['move-history'] })
  }), [cache, client])

  useEffect(() => client.onDrafts(({ change, accountId }) => {
    if (change === 'deleted') void cache.invalidateQueries({ queryKey: moveHistoryKey(accountId) })
  }), [cache, client])

  return useNotices(sources, results, client)
}

export function historyQuery(client: MailxClient, account: Account) {
  return {
    queryKey: [...moveHistoryKey(account.id), account.mailboxSourceId],
    queryFn: () => readBatches(client, account.id),
    structuralSharing: (old: unknown, next: unknown) => latestBatches((old as MoveBatch[]) ?? [], next as MoveBatch[]),
    staleTime: 0,
    gcTime: 0,
    refetchOnWindowFocus: true,
  }
}

function useNotices(sources: Account[], results: Array<{ data?: MoveBatch[]; dataUpdatedAt: number }>, client: MailxClient) {
  const cache = useQueryClient()
  const attempts = useRef(new Map<string, number | null>())
  const history = sources.map((account, i) => ({ account, batches: results[i]?.data ?? [], readAt: results[i]?.dataUpdatedAt ?? 0 }))
  useEffect(() => {
    // Retry a lost claim only on a fresh read. Rendering the task list must not poll the server.
    const active = new Set<string>()
    for (const { account, batches, readAt } of history) {
      const pending = batches.flatMap((batch) => {
        if (!batch.needsNotice) return []
        const id = JSON.stringify([account.id, account.mailboxSourceId, batch.batchId, batch.version])
        active.add(id)
        if (attempts.current.get(id) === null || attempts.current.get(id) === readAt) return []
        attempts.current.set(id, null)
        return [{ id, batch }]
      })
      if (!pending.length) continue
      void Promise.allSettled(pending.map(async ({ id, batch }) => {
        const won = await client.claimMoveNotice(batchKey(account.id, batch)).catch((error) => {
          if (attempts.current.has(id)) attempts.current.set(id, readAt)
          throw error
        })
        if (won) toast.error(t(batch.returned && !batch.unresolved && !batch.unconfirmed ? 'mail:moveReturned' : 'mail:moveNeedsAttention', {
          account: account.displayName,
        }))
        return won
      })).then((claims) => {
        if (claims.some((result) => result.status === 'fulfilled')) {
          void cache.invalidateQueries({ queryKey: moveHistoryKey(account.id) })
        }
      })
    }
    for (const id of attempts.current.keys()) if (!active.has(id)) attempts.current.delete(id)
  }, [history, client, cache])
  return history
}
