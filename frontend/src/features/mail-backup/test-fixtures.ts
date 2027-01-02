import { vi } from 'vitest'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { MailBackupClient, BackupPreview, BackupRun } from '@/lib/mail-backup'

export function pendingPreview() {
  let resolve!: (value: BackupPreview) => void
  const promise = new Promise<BackupPreview>(done => { resolve = done })
  return { promise, resolve }
}

export function fixture() {
  const account = exampleAccount()
  const client = testClient([account])
  const run: BackupRun = { automatic: false, retryable: 0, waiting: 0, retryAt: null, id: 'job', collectionId: 'collection', state: 'complete', reason: null, version: 2, registered: 1, saved: 1, copies: 1, added: 1, failed: 0, unknownDate: 0, stopped: 0, receptionGaps: 0 }
  const policy = { version: 0, state: 'off', folderIds: [], since: null, timeZone: null, coverageGaps: 0, pending: 0, failed: 0, unknownDate: 0, latestRun: null } as const
  const api = {
    retention: vi.fn().mockResolvedValue({ settings: { version: 1, days: 0 }, impact: { eligible: 0, deleted: 0, unknown: 0 } }),
    previewRetention: vi.fn(), confirmRetention: vi.fn(),
    previewCleanup: vi.fn(), confirmCleanup: vi.fn(), batches: vi.fn().mockResolvedValue([]), restore: vi.fn(),
    choose: vi.fn<MailBackupClient['choose']>(), policy: vi.fn<MailBackupClient['policy']>().mockResolvedValue({ ...policy, folderIds: [] }),
    retry: vi.fn(), updatePolicy: vi.fn(), coverage: vi.fn(), searchRemoved: vi.fn(),
    updateWindow: vi.fn().mockResolvedValue(undefined), readingCache: vi.fn().mockResolvedValue({ done: 0, total: 1, failed: 0, networkRequests: 1, estimatedBytes: 0, unknownSizeRequests: 1 }),
    scope: vi.fn<MailBackupClient['scope']>().mockResolvedValue({ accountId: account.id, mailboxSourceId: account.mailboxSourceId, backend: 'imapSmtp',
      folders: ['INBOX', 'Sent', 'Archive'].map((name, i) => ({ id: name, name, role: (['inbox', 'sent', 'archive'] as const)[i], selectedByDefault: i < 2, onDemand: false })),
      canFetchOriginal: true, canPrefetch: true, destinations: null, binding: null }),
    sources: vi.fn<MailBackupClient['sources']>().mockResolvedValue([]),
    preview: vi.fn<MailBackupClient['preview']>().mockResolvedValue({ waiting: 1, failed: 0, uncertain: 0, incompleteFolders: 0, verifiedAt: null, details: [], more: false, positions: 1, expectedCopies: 1, protected: 0, protectedCopies: 0, missingMembership: 0, unknownDate: 0, local: 0, unavailable: 0, fetchPositions: 1,
      estimatedBytes: 0, unknownSizeRequests: 1, networkRequests: 1, receptionGaps: 0, needsChoice: false }),
    start: vi.fn<MailBackupClient['start']>().mockResolvedValue(run),
    runs: vi.fn<MailBackupClient['runs']>().mockResolvedValue([]),
    run: vi.fn<MailBackupClient['run']>().mockResolvedValue(run),
    subscribe: vi.fn(() => () => undefined),
    impact: vi.fn(), failures: vi.fn(), cancel: vi.fn(), library: vi.fn(), download: vi.fn(), status: vi.fn(), read: vi.fn(),
  } satisfies MailBackupClient
  return { account, client, api, run, policy }
}
