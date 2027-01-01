import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react'
import { useIsMutating, useMutation, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import { toast } from '@/components/ui/toast'
import type { Account, AccountSyncState, BodyFailureCode, EmailDetail, EmailSummary, Folder } from '@/generated/accounts'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { isGraphAccount } from '@/features/accounts/account-status'
import type { BodyDownloadQueue } from './body-download-queue'
import { subscribeSyncStates } from './mail-sync-store'

export function bodyFailureMessage(code: BodyFailureCode): string {
  switch (code) {
    case 'tooLarge': return t('mail:messageTooLarge')
    case 'corrupt': return t('mail:bodyCorrupt')
    case 'parse': return t('mail:bodyParseFailed')
    case 'stale': return t('mail:messageMovedOrDeleted')
    case 'network': return t('mail:mailConnectionFailed')
    case 'authentication': return t('mail:mailAuthenticationFailed')
    case 'providerPolicy': return t('mail:mailProviderPolicyFailed')
    case 'protocol': return t('mail:mailDownloadFailed')
    case 'storage': return t('mail:bodyStorageFailed')
  }
}

/** True when a message belongs to a remote-linked folder on an on-demand backend (IMAP / EWS / Graph). */
export function canRefetchEmailBody(
  summary: EmailSummary | null | undefined,
  accounts: readonly Account[],
  folders: readonly Folder[],
): boolean {
  if (!summary || summary.localOnly) return false
  const account = accounts.find((item) => item.id === summary.accountId)
  if (!account || !('imap' in account || 'ews' in account || isGraphAccount(account))) return false
  const folder = folders.find((item) => item.id === summary.folderId)
  if (folder && folder.origin === 'local') return false
  return true
}

export const BODY_AUTO_RETRY_COOLDOWN_MS = 15_000
const MAX_TRACKED_BODY_ATTEMPTS = 512
const clientBodyAttempts = new WeakMap<QueryClient, Map<string, number>>()

function bodyAttempts(queryClient: QueryClient) {
  let map = clientBodyAttempts.get(queryClient)
  if (!map) {
    map = new Map<string, number>()
    clientBodyAttempts.set(queryClient, map)
  }
  return map
}

function recordBodyAttempt(attempts: Map<string, number>, flight: string, now: number) {
  attempts.delete(flight)
  if (attempts.size >= MAX_TRACKED_BODY_ATTEMPTS) {
    for (const [key, timestamp] of attempts) {
      if (now - timestamp >= BODY_AUTO_RETRY_COOLDOWN_MS || attempts.size >= MAX_TRACKED_BODY_ATTEMPTS) {
        attempts.delete(key)
      }
      if (attempts.size < MAX_TRACKED_BODY_ATTEMPTS) break
    }
  }
  attempts.set(flight, now)
}

export function isRetryableBodyFailure(failure: BodyFailureCode | null | undefined) {
  return failure == null || failure === 'network' || failure === 'protocol' || failure === 'storage'
}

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

/**
 * Reads a message for the reader's cache entry. A download that never reached the
 * core leaves nothing there, so the core still calls the body `missing`. Taking that
 * over a failure on screen would swap the error and its retry button for a loading
 * placeholder, with nothing loading.
 */
async function readEmail(client: MailxClient, queryClient: QueryClient, key: readonly unknown[], id: string): Promise<EmailDetail> {
  const email = await client.getEmail(id)
  const shown = queryClient.getQueryData<EmailDetail>(key)
  if (email.summary.bodyState !== 'missing' || shown?.summary.bodyState !== 'failed') return email
  return { ...email, summary: { ...email.summary, bodyState: 'failed' }, bodyFailure: shown.bodyFailure }
}

export function useEmailBody(client: MailxClient, opened: OpenedEmail | null,
  accounts: Account[], states: Record<string, AccountSyncState>) {
  const queryClient = useQueryClient()
  // The opened message's query key carries its account's sync identity, so this
  // hook must re-render when that one account's snapshot changes — not when any
  // other account syncs (the workbench no longer re-renders on sync events).
  const openedAccount = opened ? accounts.find((account) => account.id === opened.accountId) : undefined
  useSyncExternalStore(subscribeSyncStates, () => (openedAccount ? bodyIdentity(openedAccount, states[openedAccount.id]) : ''))
  const [removedAccounts, setRemovedAccounts] = useState(() => new Set<string>())
  const identities = new Map(accounts.filter((account) => !removedAccounts.has(account.id))
    .map((account) => [account.id, bodyIdentity(account, states[account.id])]))
  const identity = opened ? identities.get(opened.accountId) ?? '' : ''
  const id = opened?.id ?? ''
  const key = useMemo(() => [...mailKeys.email(id), identity] as const, [id, identity])
  const attempts = bodyAttempts(queryClient)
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

  const [reloadVersion, setReloadVersion] = useState(0)
  const detail = useQuery({
    queryKey: key,
    queryFn: () => readEmail(client, queryClient, key, id),
    enabled: Boolean(id && identity),
  })
  const { mutate } = useMutation({
    mutationKey: ['body-download'],
    mutationFn: async (input: { email: EmailDetail; identity: string; key: typeof key; flight: string; force?: boolean }) => {
      await queryClient.cancelQueries({ queryKey: input.key, exact: true })
      return input.force
        ? client.fetchBody(input.email.summary.id, { force: true })
        : client.fetchBody(input.email.summary.id)
    },
    onSuccess: async (email, input) => {
      await queryClient.cancelQueries({ queryKey: input.key, exact: true })
      if (current.current.get(input.email.summary.accountId) !== input.identity ||
        email.summary.id !== input.email.summary.id || email.summary.accountId !== input.email.summary.accountId ||
        email.summary.folderId !== input.email.summary.folderId) return
      if (input.force) {
        if (email.summary.bodyState === 'ready' && email.body && email.bodyFailure !== null) {
          queryClient.setQueryData(input.key, { ...email, bodyFailure: null } satisfies EmailDetail)
          toast.error(t('mail:bodyRefetchFailed'), { description: bodyFailureMessage(email.bodyFailure) })
          return
        }
        queryClient.setQueryData(input.key, email)
        if (email.summary.bodyState === 'ready' && email.body) {
          attempts.delete(input.flight)
          setReloadVersion((value) => value + 1)
          toast.success(t('mail:bodyRefetched'))
        } else {
          toast.error(t('mail:bodyRefetchFailed'), {
            description: email.bodyFailure ? bodyFailureMessage(email.bodyFailure) : t('mail:bodyFetchFailed'),
          })
        }
        await queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
        return
      }
      queryClient.setQueryData(input.key, email)
      if (email.summary.bodyState === 'ready' && email.body) attempts.delete(input.flight)
      // Invalidation retains all loaded infinite-query pages and their cursors.
      await queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    },
    onError: async (error, input) => {
      await queryClient.cancelQueries({ queryKey: input.key, exact: true })
      if (current.current.get(input.email.summary.accountId) !== input.identity) return
      if (input.force && input.email.body && input.email.summary.bodyState === 'ready') {
        toast.error(t('mail:bodyRefetchFailed'), { description: errorText(error) })
        return
      }
      queryClient.setQueryData(input.key, {
        ...input.email, summary: { ...input.email.summary, bodyState: 'failed' }, bodyFailure: null,
      } satisfies EmailDetail)
      if (input.force) {
        toast.error(t('mail:bodyRefetchFailed'), { description: errorText(error) })
      }
    },
    onSettled: (_data, _error, input) => { flights.current.delete(input.flight) },
  })
  const flightKey = JSON.stringify(key)
  const pending = useIsMutating({
    mutationKey: ['body-download'],
    predicate: (mutation) => (mutation.state.variables as { flight?: string } | undefined)?.flight === flightKey,
  }) > 0
  const refetching = useIsMutating({
    mutationKey: ['body-download'],
    predicate: (mutation) => {
      const vars = mutation.state.variables as { flight?: string; force?: boolean } | undefined
      return vars?.flight === flightKey && vars.force === true
    },
  }) > 0
  const download = useCallback(() => {
    if (!detail.data || !identity || pending) return
    if (flights.current.has(flightKey)) return
    recordBodyAttempt(attempts, flightKey, Date.now())
    flights.current.add(flightKey)
    const force = detail.data.summary.bodyState === 'failed'
      && detail.data.bodyFailure === 'parse'
    mutate({ email: detail.data, identity, key, flight: flightKey, force })
  }, [attempts, detail.data, identity, pending, flightKey, key, mutate])
  const refetch = useCallback(() => {
    if (!detail.data || !identity || pending) return
    if (flights.current.has(flightKey)) return
    recordBodyAttempt(attempts, flightKey, Date.now())
    flights.current.add(flightKey)
    mutate({ email: detail.data, identity, key, flight: flightKey, force: true })
  }, [attempts, detail.data, identity, pending, flightKey, key, mutate])
  useEffect(() => {
    const state = detail.data?.summary.bodyState
    const canAutoDownload = detail.data?.summary.offlineState !== 'bodyUnavailable'
    const lastAttemptAt = attempts.get(flightKey)
    const cooledDown = lastAttemptAt === undefined || Date.now() - lastAttemptAt >= BODY_AUTO_RETRY_COOLDOWN_MS
    const retryableFailure = state === 'failed' && isRetryableBodyFailure(detail.data?.bodyFailure)
    if (canAutoDownload && !pending && cooledDown &&
      (state === 'missing' || state === 'fetching' || retryableFailure)) download()
  }, [attempts, detail.data, pending, flightKey, download])

  // Reading a message hints that one next to it comes next. The core opens a
  // mail connection ahead of time only when a neighbour still needs its body
  // and no connection is open yet; the hint never downloads anything.
  const warmable = Boolean(id && identity && detail.data?.summary.id === id &&
    detail.data.summary.bodyState === 'ready' && !detail.data.summary.localOnly)
  useEffect(() => {
    if (warmable) void client.warmBodySession(id).catch(() => undefined)
  }, [client, id, warmable])

  // The message is the single source for what the reader shows, flags included:
  // the core returns the same read, starred and waiting-change values the list
  // gets. A change made elsewhere reaches it when a sync has it read again
  // (`MAIL_AFTER_SYNC`), and through the events for changes made in MailX.
  const email = detail.data ?? null
  return { detail, email, identity, pending, refetching, reloadVersion, download, refetch }
}

/**
 * Reads a message into the same cache entry the reader uses, so opening it right
 * after shows its header and cached body without waiting for that read. Never
 * downloads a body; a message already in the cache is left as it is.
 */
export function usePrefetchEmail(client: MailxClient, accounts: Account[], states: Record<string, AccountSyncState>) {
  const queryClient = useQueryClient()
  const latest = useRef({ accounts, states })
  useLayoutEffect(() => { latest.current = { accounts, states } })
  return useCallback((summary: OpenedEmail) => {
    const account = latest.current.accounts.find((item) => item.id === summary.accountId)
    if (!account) return
    const key = [...mailKeys.email(summary.id), bodyIdentity(account, latest.current.states[account.id])]
    void queryClient.prefetchQuery({
      queryKey: key,
      queryFn: () => readEmail(client, queryClient, key, summary.id),
    })
  }, [client, queryClient])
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
  const attempts = bodyAttempts(queryClient)
  const flightAbort = useRef<AbortController | null>(null)
  const latestIdentity = useRef(identity)
  useLayoutEffect(() => { latestIdentity.current = identity })
  useEffect(() => () => { flightAbort.current?.abort() }, [])

  const [reloadVersion, setReloadVersion] = useState(0)
  const detail = useQuery({
    queryKey: key,
    queryFn: () => readEmail(client, queryClient, key, message.id),
    enabled: Boolean(enabled && message.id && identity),
  })

  const { mutate } = useMutation({
    mutationKey: ['body-download'],
    mutationFn: async (input: { email: EmailDetail; identity: string; key: typeof key; flight: string; priority: number; signal: AbortSignal; force?: boolean }) => {
      await queryClient.cancelQueries({ queryKey: input.key, exact: true })
      return queue.enqueue({
        accountId: input.email.summary.accountId,
        priority: input.priority,
        signal: input.signal,
        run: () => (
          input.force
            ? client.fetchBody(input.email.summary.id, { force: true })
            : client.fetchBody(input.email.summary.id)
        ),
      })
    },
    onSuccess: async (email, input) => {
      await queryClient.cancelQueries({ queryKey: input.key, exact: true })
      if (latestIdentity.current !== input.identity ||
        email.summary.id !== input.email.summary.id ||
        email.summary.accountId !== input.email.summary.accountId ||
        email.summary.folderId !== input.email.summary.folderId) return
      if (input.force) {
        if (email.summary.bodyState === 'ready' && email.body && email.bodyFailure !== null) {
          queryClient.setQueryData(input.key, { ...email, bodyFailure: null } satisfies EmailDetail)
          toast.error(t('mail:bodyRefetchFailed'), { description: bodyFailureMessage(email.bodyFailure) })
          return
        }
        queryClient.setQueryData(input.key, email)
        if (email.summary.bodyState === 'ready' && email.body) {
          attempts.delete(input.flight)
          setReloadVersion((value) => value + 1)
          toast.success(t('mail:bodyRefetched'))
        } else {
          toast.error(t('mail:bodyRefetchFailed'), {
            description: email.bodyFailure ? bodyFailureMessage(email.bodyFailure) : t('mail:bodyFetchFailed'),
          })
        }
        await queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
        return
      }
      queryClient.setQueryData(input.key, email)
      if (email.summary.bodyState === 'ready' && email.body) attempts.delete(input.flight)
      await queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    },
    onError: async (error, input) => {
      if (error instanceof DOMException && error.name === 'AbortError') {
        attempts.delete(input.flight)
        return
      }
      await queryClient.cancelQueries({ queryKey: input.key, exact: true })
      if (latestIdentity.current !== input.identity) return
      if (input.force && input.email.body && input.email.summary.bodyState === 'ready') {
        toast.error(t('mail:bodyRefetchFailed'), { description: errorText(error) })
        return
      }
      queryClient.setQueryData(input.key, {
        ...input.email, summary: { ...input.email.summary, bodyState: 'failed' }, bodyFailure: null,
      } satisfies EmailDetail)
      if (input.force) {
        toast.error(t('mail:bodyRefetchFailed'), { description: errorText(error) })
      }
    },
  })

  const flightId = JSON.stringify(key)
  const pending = useIsMutating({
    mutationKey: ['body-download'],
    predicate: (mutation) => (mutation.state.variables as { flight?: string } | undefined)?.flight === flightId,
  }) > 0
  const refetching = useIsMutating({
    mutationKey: ['body-download'],
    predicate: (mutation) => {
      const vars = mutation.state.variables as { flight?: string; force?: boolean } | undefined
      return vars?.flight === flightId && vars.force === true
    },
  }) > 0

  const download = useCallback(() => {
    if (!detail.data || !identity || pending) return
    recordBodyAttempt(attempts, flightId, Date.now())
    flightAbort.current?.abort()
    const controller = new AbortController()
    flightAbort.current = controller
    const force = detail.data.summary.bodyState === 'failed'
      && detail.data.bodyFailure === 'parse'
    mutate({ email: detail.data, identity, key, flight: flightId, priority, signal: controller.signal, force })
  }, [attempts, detail.data, identity, pending, flightId, mutate, key, priority])

  const refetch = useCallback(() => {
    if (!detail.data || !identity || pending) return
    recordBodyAttempt(attempts, flightId, Date.now())
    flightAbort.current?.abort()
    const controller = new AbortController()
    flightAbort.current = controller
    mutate({ email: detail.data, identity, key, flight: flightId, priority: Math.max(priority, 1), signal: controller.signal, force: true })
  }, [attempts, detail.data, identity, pending, flightId, mutate, key, priority])

  useEffect(() => {
    if (!enabled) return
    const state = detail.data?.summary.bodyState
    const canAutoDownload = detail.data?.summary.offlineState !== 'bodyUnavailable'
    const lastAttemptAt = attempts.get(flightId)
    const cooledDown = lastAttemptAt === undefined || Date.now() - lastAttemptAt >= BODY_AUTO_RETRY_COOLDOWN_MS
    const retryableFailure = state === 'failed' && isRetryableBodyFailure(detail.data?.bodyFailure)
    if (canAutoDownload && !pending && cooledDown &&
      (state === 'missing' || state === 'fetching' || retryableFailure)) {
      download()
    }
  }, [attempts, enabled, detail.data, pending, flightId, download])

  return { detail, email: detail.data ?? null, pending, refetching, reloadVersion, download, refetch }
}
