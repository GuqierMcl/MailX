import { useRef, useSyncExternalStore } from 'react'
import type { Account, AccountSyncState } from '@/generated/accounts'

/**
 * Account sync snapshots live outside React. A sync event used to sit in
 * Workbench's own `useState`, so every event re-rendered the whole workbench
 * (sidebar, list, reader). Now each account has its own listener set:
 * components subscribe per account with `useAccountSyncState`, and only the
 * places that genuinely need the whole map use `useSyncStates`.
 */
let snapshot: Record<string, AccountSyncState> = {}
const allListeners = new Set<() => void>()
const accountListeners = new Map<string, Set<() => void>>()

export function getSyncStates(): Record<string, AccountSyncState> {
  return snapshot
}

export function getAccountSyncState(accountId: string): AccountSyncState | undefined {
  return snapshot[accountId]
}

function notifyAccount(accountId: string) {
  const listeners = accountListeners.get(accountId)
  if (!listeners) return
  for (const listener of [...listeners]) listener()
}

/** Replaces the account map and wakes the subscribers of the accounts whose state changed. */
export function publishSyncStates(next: Record<string, AccountSyncState>) {
  const previous = snapshot
  snapshot = next
  const ids = new Set([...Object.keys(previous), ...Object.keys(next)])
  for (const id of ids) {
    if (previous[id] !== next[id]) notifyAccount(id)
  }
  for (const listener of [...allListeners]) listener()
}

function subscribeAll(listener: () => void) {
  allListeners.add(listener)
  return () => { allListeners.delete(listener) }
}

function subscribeAccount(accountId: string, listener: () => void) {
  let listeners = accountListeners.get(accountId)
  if (!listeners) {
    listeners = new Set()
    accountListeners.set(accountId, listeners)
  }
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
    if (listeners.size === 0) accountListeners.delete(accountId)
  }
}

export function useSyncStates(): Record<string, AccountSyncState> {
  return useSyncExternalStore(subscribeAll, getSyncStates)
}

export function useAccountSyncState(accountId: string | null | undefined): AccountSyncState | undefined {
  return useSyncExternalStore(
    (listener) => subscribeAccount(accountId ?? '', listener),
    () => (accountId ? snapshot[accountId] : undefined),
  )
}

/** Every sync-state change wakes this listener; use inside effects to react without re-rendering. */
export function subscribeSyncStates(listener: () => void): () => void {
  allListeners.add(listener)
  return () => { allListeners.delete(listener) }
}

/**
 * Re-renders the caller only when `select(snapshot)` changes according to
 * `isEqual`. A sync round publishes per-folder deltas, so selecting a small
 * derived value (a status, a revision string) keeps a big component from
 * re-rendering on every folder transition.
 */
export function useSyncSelector<T>(
  select: (states: Record<string, AccountSyncState>) => T,
  isEqual: (a: T, b: T) => boolean = Object.is,
): T {
  const cache = useRef<{ value: T } | null>(null)
  const getSelected = () => {
    const next = select(snapshot)
    if (cache.current !== null && isEqual(cache.current.value, next)) return cache.current.value
    cache.current = { value: next }
    return next
  }
  return useSyncExternalStore(subscribeAll, getSelected)
}

/** Keeps only the accounts that exist now and match the account's mailbox source. */
export function filterSyncStates(
  states: Record<string, AccountSyncState>,
  accounts: readonly Pick<Account, 'id' | 'mailboxSourceId'>[],
): Record<string, AccountSyncState> {
  return Object.fromEntries(accounts.flatMap((account) => {
    const state = states[account.id]
    return state?.mailboxSourceId === account.mailboxSourceId ? [[account.id, state]] : []
  })) as Record<string, AccountSyncState>
}

/**
 * A live, stable-identity view over the store for one account list: reading a
 * property returns that account's current snapshot. The workbench hands this
 * to children instead of holding the map in its own state, so sync events do
 * not re-render it; regions that display sync state subscribe with
 * `<SyncScope>` (or `useAccountSyncState` / `useSyncSelector`).
 */
export function liveSyncStates(
  accounts: readonly Pick<Account, 'id' | 'mailboxSourceId'>[],
): Record<string, AccountSyncState> {
  const view: Record<string, AccountSyncState> = {}
  for (const account of accounts) {
    Object.defineProperty(view, account.id, {
      enumerable: true,
      get(): AccountSyncState {
        const state = snapshot[account.id]
        return (state?.mailboxSourceId === account.mailboxSourceId ? state : undefined) as AccountSyncState
      },
    })
  }
  return view
}
