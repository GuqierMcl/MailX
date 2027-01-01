import { useSyncExternalStore } from 'react'
import type { AccountSyncState } from '@/generated/accounts'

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
