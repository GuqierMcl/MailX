import type { Account } from '@/generated/accounts'

/** null means all accounts; [] always means no accounts. */
export function narrowAccountIds(accountIds: string[] | null, accountId: string | null): string[] | null {
  if (accountId === null) return accountIds
  return accountIds === null || accountIds.includes(accountId) ? [accountId] : []
}

export function profileSender(accounts: Account[], preferences: readonly (string | null | undefined)[]): string | null {
  return preferences.find((id) => accounts.some((account) => account.id === id))
    ?? (accounts.length === 1 ? accounts[0].id : null)
}
