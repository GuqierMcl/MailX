import type { OfflineWindow, SyncWindow } from '@/generated/accounts'

export const OFFLINE_WINDOWS: OfflineWindow[] = ['off', 'days7', 'days30', 'days90', 'year1', 'all']

export function offlineExceedsSync(offline: OfflineWindow, sync: SyncWindow): boolean {
  if (offline === 'off') return false
  const offlineRank: Record<OfflineWindow, number> = { off: 0, days7: 1, days30: 2, days90: 3, year1: 4, all: 5 }
  const syncRank: Record<SyncWindow, number> = { days30: 2, days90: 3, year1: 4, all: 5 }
  return offlineRank[offline] > syncRank[sync]
}
