import { useMemo } from 'react'
import { useSettings } from '@/features/settings/settings-queries'
import type { MailxClient } from '@/lib/mailx-client'

const NO_ORDER: readonly string[] = []

/** Display preferences never change the account list used for sender resolution. */
export function sortAccountsForDisplay<T extends { id: string }>(accounts: readonly T[], order: readonly string[]): T[] {
  const positions = new Map<string, number>()
  for (const id of order) if (!positions.has(id)) positions.set(id, positions.size)
  // Stable sorting preserves the original order of accounts absent from the preference.
  return [...accounts].sort((left, right) =>
    (positions.get(left.id) ?? positions.size) - (positions.get(right.id) ?? positions.size))
}

/**
 * Splices a reordered visible subset of accounts (e.g. within an active Mail Profile)
 * back into the full ordered remote account list so accounts outside the active
 * profile keep their saved slots.
 */
export function mergeAccountOrder(
  allOrderedIds: readonly string[],
  reorderedVisibleIds: readonly string[],
): string[] {
  const allSet = new Set(allOrderedIds)
  const queue: string[] = []
  const seen = new Set<string>()
  for (const id of reorderedVisibleIds) {
    if (allSet.has(id) && !seen.has(id)) {
      seen.add(id)
      queue.push(id)
    }
  }
  if (queue.length < 2) return [...allOrderedIds]
  let cursor = 0
  return allOrderedIds.map((id) => (seen.has(id) && cursor < queue.length ? queue[cursor++] : id))
}

/** Settings events keep every window's account menus in the same display order. */
export function useOrderedAccounts<T extends { id: string }>(client: MailxClient, accounts: readonly T[]): T[] {
  const settings = useSettings(client)
  const order = settings.data?.settings.layout.accountOrder ?? NO_ORDER
  return useMemo(() => sortAccountsForDisplay(accounts, order), [accounts, order])
}
