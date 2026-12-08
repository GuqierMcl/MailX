import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { useIsMutating, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import type { Account, AccountSyncState, EmailDetail, EmailSummary } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import type { BodyDownloadQueue } from './body-download-queue'

export const BODY_AUTO_RETRY_COOLDOWN_MS = 15_000

// The prefix still supports invalidating email(id); the suffix prevents an old
// account revision or worker generation from populating the new reader's cache.
export function bodyIdentity(account: Account, state?: AccountSyncState) {
  return JSON.stringify([account.id, account.mailboxSourceId, account.revision,
    state?.mailboxSourceId === account.mailboxSourceId ? state.generation : 0])
}

/**
 * The message the reader shows. It is only an id and the account it belongs to:
 * the reader reads everything else, flags included, from the message itself, so
 * it never depends on whether the list currently contains this message.
 */
export type OpenedEmail = Pick<EmailSummary, 'id' | 'accountId'>

export function useEmailBody(client: MailxClient, opened: OpenedEmail | null,
  accounts: Account[], states: Record<string, AccountSyncState>) {
  const queryClient = useQueryClient()
  const [removedAccounts, setRemovedAccounts] = useState(() => new Set<string>())
  const identities = new Map(accounts.filter((account) => !removedAccounts.has(account.id))
    .map((account) => [account.id, bodyIdentity(account, states[account.id])]))
  const identity = opened ? identities.get(opened.accountId) ?? '' : ''
  const id = opened?.id ?? ''
  const key = useMemo(() => [...mailKeys.email(id), identity] as const, [id, identity])
  const attempted = useRef(new Map<string, number>())
  const [, setRetryWake] = useState(0)
  const flights = useRef(new Set<string>())
  const current = useRef(identities)
  useLayoutEffect(() => { current.current = identities })
  useEffect(() => () => { current.current = new Map() }, [])
  useEffect(() => client.onAccountRemoved(({ accountId }) => {
    // An in-flight fetch can finish before the tree update renders. Revoke its
    // authority synchronously so it cannot repopulate a removed account's cache.
    current.current.delete(accountId)
    setRemovedAccounts((previous) => new Set(previous).add(accountId))
  }), [client])

  const detail = useQuery({
    queryKey: key,
    queryFn: () => client.getEmail(id),
    enabled: Boolean(id && identity),
  })
  const { mutate } = useMutation({
    mutationKey: ['body-download'],
    mutationFn: async (input: { email: EmailDetail; identity: string; key: typeof key; flight: string }) => {
      await queryClient.cancelQueries({ queryKey: input.key, exact: true })
      return client.fetchBody(input.email.summary.id)
    },
    onSuccess: async (email, input) => {
      await queryClient.cancelQueries({ queryKey: input.key, exact: true })
      if (current.current.get(input.email.summary.accountId) !== input.identity ||
        email.summary.id !== input.email.summary.id || email.summary.accountId !== input.email.summary.accountId ||
        email.summary.folderId !== input.email.summary.folderId) return
      queryClient.setQueryData(input.key, email)
      if (email.summary.bodyState === 'ready' && email.body) attempted.current.delete(input.flight)
      // Invalidation retains all loaded infinite-query pages and their cursors.
      await queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    },
    onError: async (_error, input) => {
      await queryClient.cancelQueries({ queryKey: input.key, exact: true })
      if (current.current.get(input.email.summary.accountId) !== input.identity) return
      queryClient.setQueryData(input.key, {
        ...input.email, summary: { ...input.email.summary, bodyState: 'failed' }, bodyFailure: null,
      } satisfies EmailDetail)
    },
    onSettled: (_data, _error, input) => { flights.current.delete(input.flight) },
  })
  const flightKey = JSON.stringify(key)
  const pending = useIsMutating({
    mutationKey: ['body-download'],
    predicate: (mutation) => (mutation.state.variables as { flight?: string } | undefined)?.flight === flightKey,
  }) > 0
  const download = useCallback(() => {
    if (!detail.data || !identity || pending) return
    if (flights.current.has(flightKey)) return
    attempted.current.set(flightKey, Date.now())
    flights.current.add(flightKey)
    mutate({ email: detail.data, identity, key, flight: flightKey })
  }, [detail.data, identity, pending, flightKey, key, mutate])
  useEffect(() => {
    const state = detail.data?.summary.bodyState
    const canAutoDownload = detail.data?.summary.offlineState !== 'bodyUnavailable'
    const lastAttemptAt = attempted.current.get(flightKey)
    const cooledDown = lastAttemptAt === undefined || Date.now() - lastAttemptAt >= BODY_AUTO_RETRY_COOLDOWN_MS
    const retryableFailure = state === 'failed' && lastAttemptAt !== undefined &&
      (detail.data?.bodyFailure == null || ['network', 'protocol', 'storage'].includes(detail.data.bodyFailure))
    if (canAutoDownload && !pending && cooledDown &&
      (state === 'missing' || state === 'fetching' || retryableFailure)) download()
  }, [detail.data, pending, flightKey, download])
  useEffect(() => {
    const lastAttemptAt = attempted.current.get(flightKey)
    if (detail.data?.summary.bodyState !== 'failed' || lastAttemptAt === undefined) return
    const delay = BODY_AUTO_RETRY_COOLDOWN_MS - (Date.now() - lastAttemptAt)
    if (delay <= 0) return
    const timer = window.setTimeout(() => setRetryWake((value) => value + 1), delay)
    return () => window.clearTimeout(timer)
  }, [detail.data?.summary.bodyState, flightKey])

  // The message is the single source for what the reader shows, flags included:
  // the core returns the same read, starred and waiting-change values the list
  // gets. A change made elsewhere reaches it through `refreshOpened`.
  const email = detail.data ?? null
  return { detail, email, identity, pending, download }
}

/**
 * Per-card email detail & queued body download hook for the conversation stream.
 * Shares the exact same React Query cache entry as `useEmailBody`, while
 * routing missing-body downloads through the per-account concurrency queue.
 */
export function useConversationCardBody({
  client,
  message,
  identity,
  queue,
  enabled,
  priority,
}: {
  client: MailxClient
  message: Pick<EmailSummary, 'id' | 'accountId'>
  identity: string
  queue: BodyDownloadQueue
  enabled: boolean
  priority: number
}) {
  const queryClient = useQueryClient()
  const key = useMemo(() => [...mailKeys.email(message.id), identity] as const, [message.id, identity])
  const attempted = useRef(new Map<string, number>())
  const [, setRetryWake] = useState(0)
  const flightAbort = useRef<AbortController | null>(null)
  const latestIdentity = useRef(identity)
  useLayoutEffect(() => { latestIdentity.current = identity })
  useEffect(() => () => { flightAbort.current?.abort() }, [])

  const detail = useQuery({
    queryKey: key,
    queryFn: () => client.getEmail(message.id),
    enabled: Boolean(enabled && message.id && identity),
  })

  const { mutate } = useMutation({
    mutationKey: ['body-download'],
    mutationFn: async (input: { email: EmailDetail; identity: string; key: typeof key; flight: string; priority: number; signal: AbortSignal }) => {
      await queryClient.cancelQueries({ queryKey: input.key, exact: true })
      return queue.enqueue({
        accountId: input.email.summary.accountId,
        priority: input.priority,
        signal: input.signal,
        run: () => client.fetchBody(input.email.summary.id),
      })
    },
    onSuccess: async (email, input) => {
      await queryClient.cancelQueries({ queryKey: input.key, exact: true })
      if (latestIdentity.current !== input.identity ||
        email.summary.id !== input.email.summary.id ||
        email.summary.accountId !== input.email.summary.accountId ||
        email.summary.folderId !== input.email.summary.folderId) return
      queryClient.setQueryData(input.key, email)
      if (email.summary.bodyState === 'ready' && email.body) attempted.current.delete(input.flight)
      await queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    },
    onError: async (error, input) => {
      if (error instanceof DOMException && error.name === 'AbortError') return
      await queryClient.cancelQueries({ queryKey: input.key, exact: true })
      if (latestIdentity.current !== input.identity) return
      queryClient.setQueryData(input.key, {
        ...input.email, summary: { ...input.email.summary, bodyState: 'failed' }, bodyFailure: null,
      } satisfies EmailDetail)
    },
  })

  const flightId = JSON.stringify(key)
  const pending = useIsMutating({
    mutationKey: ['body-download'],
    predicate: (mutation) => (mutation.state.variables as { flight?: string } | undefined)?.flight === flightId,
  }) > 0

  const download = useCallback(() => {
    if (!detail.data || !identity || pending) return
    attempted.current.set(flightId, Date.now())
    flightAbort.current?.abort()
    const controller = new AbortController()
    flightAbort.current = controller
    mutate({ email: detail.data, identity, key, flight: flightId, priority, signal: controller.signal })
  }, [detail.data, identity, pending, flightId, mutate, key, priority])

  useEffect(() => {
    if (!enabled) return
    const state = detail.data?.summary.bodyState
    const canAutoDownload = detail.data?.summary.offlineState !== 'bodyUnavailable'
    const lastAttemptAt = attempted.current.get(flightId)
    const cooledDown = lastAttemptAt === undefined || Date.now() - lastAttemptAt >= BODY_AUTO_RETRY_COOLDOWN_MS
    const retryableFailure = state === 'failed' && lastAttemptAt !== undefined &&
      (detail.data?.bodyFailure == null || ['network', 'protocol', 'storage'].includes(detail.data.bodyFailure))
    if (canAutoDownload && cooledDown &&
      (state === 'missing' || state === 'fetching' || retryableFailure)) {
      download()
    }
  }, [enabled, detail.data, flightId, download])
  useEffect(() => {
    const lastAttemptAt = attempted.current.get(flightId)
    if (detail.data?.summary.bodyState !== 'failed' || lastAttemptAt === undefined) return
    const delay = BODY_AUTO_RETRY_COOLDOWN_MS - (Date.now() - lastAttemptAt)
    if (delay <= 0) return
    const timer = window.setTimeout(() => setRetryWake((value) => value + 1), delay)
    return () => window.clearTimeout(timer)
  }, [detail.data?.summary.bodyState, flightId])

  return { detail, email: detail.data ?? null, pending, download }
}
