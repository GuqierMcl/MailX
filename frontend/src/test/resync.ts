import type { testClient } from '@/features/accounts/test-fixtures'

/** Deliver a gap to all mounted consumers, in the same order as the Web stream. */
export function mockResync(client: ReturnType<typeof testClient>) {
  const listeners = new Set<() => void>()
  client.onResync.mockImplementation((listener) => {
    listeners.add(listener)
    return () => { listeners.delete(listener) }
  })
  return () => listeners.forEach((listener) => listener())
}
