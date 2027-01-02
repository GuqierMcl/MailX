import type { FolderRole, OfflineWindow } from '@/generated/accounts'

// Server-only DTOs. Copies are never converted to EmailSummary or SelectedEmail.
export type BackupBinding = { collectionId: string; sourceId: string; version: number }
export type BackupChoice = { requestId: string; accountId: string; mailboxSourceId: string; previousSourceId: string | null; history: BackupBinding | null }
export type BackupScope = {
  accountId: string; mailboxSourceId: string; backend: string
  binding: BackupBinding | null
  destinations: { previousSourceId: string | null; candidates: BackupBinding[] } | null
  canPrefetch: boolean; canFetchOriginal: boolean
  folders: { id: string; name: string; role: FolderRole; onDemand: boolean; selectedByDefault: boolean }[]
}
export type BackupSelection = Pick<BackupScope, 'accountId' | 'mailboxSourceId' | 'binding'> & {
  folderIds: string[]; since: string | null; timeZone: string | null
}
export type BackupPolicy = {
  version: number; state: 'off' | 'enabled' | 'paused'; folderIds: string[]; since: string | null; timeZone: string | null
  coverageGaps: number; pending: number; failed: number; unknownDate: number; latestRun: string | null
}
export type PolicyAction = 'enable' | 'pause' | 'resume' | 'disable' | 'recheck'
export type PolicyUpdate = { requestId: string; action: PolicyAction; selection: BackupSelection; version: number; fromNow: boolean }
export type RemovedSearch = { profileId: string; accountIds: string[]; folderIds: string[]; text: string; since?: string; until?: string }
export type ReadingCache = { done: number; total: number; failed: number; estimatedBytes: number; networkRequests: number; unknownSizeRequests: number }
export type BackupPreview = {
  waiting: number; failed: number; uncertain: number; incompleteFolders: number; verifiedAt: string | null
  details: { folderId: string; subject: string; reason: string }[]; more: boolean
  positions: number; expectedCopies: number; protectedCopies: number; protected: number; local: number; missingMembership: number; unavailable: number
  networkRequests: number; estimatedBytes: number; unknownSizeRequests: number; fetchPositions: number
  receptionGaps: number; unknownDate: number; needsChoice: boolean
}
export type BackupRun = {
  id: string; collectionId: string; state: 'registering' | 'running' | 'complete' | 'partial' | 'empty' | 'cancelled'
  retryBlockedReason?: 'paused' | 'disabled' | 'policyChanged' | 'sourceDetached' | 'bindingChanged' | null
  automatic: boolean; retryable: number; waiting: number; retryAt: string | null
  reason: string | null; version: number; registered: number; saved: number; copies: number; added: number
  failed: number; unknownDate: number; stopped: number; receptionGaps: number
}
export type BackupFailure = { id: string; folder: string; reason: string }
export type BackupImpact = {
  inScopeProtected: number; inScopeUnprotected: number; outsideProtected: number; outsideUnprotected: number
  originals: number; protected: number; uncertain: number; unfinished: number; unprotected: number; confirmation: string
}
type SourceRef = { collectionId: string; sourceId: string; sourceVersion: number }
type OriginalPath = { folderId: string; path: string }
export type BackupSource = SourceRef & {
  accountId: string | null; displayName: string; address: string; backend: string; detachedAt: string | null
  damaged: number; historical: number; removed: number; trashed: number
  copies: number; bytes: number; lastSavedAt: string | null; latestRun: string | null; folders: OriginalPath[]
}
export type BackupQuery = SourceRef & { folderId?: string; text?: string; since?: string; until?: string }
export type BackupCopy = SourceRef & { copyId: string; version: number }
type Address = { name: string | null; address: string }
export type BackupMessage = {
  copy: BackupCopy; dateKnown: boolean; receivedAt: string; savedAt: string; size: number; health: string; verifiedAt: string | null
  indexed: boolean; conflict: boolean; historicalVersion: boolean; folders: OriginalPath[]
  header: { subject: string; from: Address; to: Address[]; cc: Address[]; preview: string; encrypted: boolean }
}
export type BackupCursor = { scope: string; receivedAt: string; id: string }
export type BackupPage = { items: BackupMessage[]; next: BackupCursor | null }
export type BackupBody = {
  documentToken: string
  detail: {
    text: string; hasHtml: boolean; encrypted: boolean; decrypted: boolean; truncated: boolean
    attachments: { index: number; fileName: string; mimeType: string; size: number }[]
  }
}
export type BackupDownload = { kind: 'eml'; copy: BackupCopy } | { kind: 'attachment'; copy: BackupCopy; index: number; decrypt: boolean } | { kind: 'mbox'; query: BackupQuery }
export type ExportStatus = { state: 'preparing' | 'streaming' | 'complete' | 'interrupted'; sent: number; total: number }
export type RetentionDays = 0 | 7 | 30 | 90
export type BackupRetention = { version: number; days: RetentionDays; effectiveAt: string }
export type RetentionImpact = { eligible: number; deleted: number; unknown: number }
export type RetentionPreview = Pick<BackupRetention, 'version' | 'days'> & { id: string; expiresAt: string; impact: RetentionImpact }
export type CleanupScope = { kind: 'trashBatch'; batchId: string; version: number } | { kind: 'all' } | { kind: 'collection'; collectionId: string }
  | { kind: 'source'; binding: BackupBinding; folderId: string | null }
export type CleanupSelection = { scope: CleanupScope; action: 'trash' | 'permanent'; since: string | null; until: string | null; timeZone: string | null }
export type CleanupPreview = {
  folderPaths: string[]; undated: number; shared: number; otherFolders: string[]
  id: string; version: number; expiresAt: string; present: number; deleted: number; unknown: number
  policies: { sourceId: string; count: number; unknown: number; paused: boolean; since: string | null; folderIds: string[]; change: PolicyUpdate | null; adjustBlockedReason?: 'folderUnavailable' | null }[]
}
export type CleanupDecision = Pick<CleanupPreview, 'id' | 'version'> & {
  action: CleanupSelection['action']; present: boolean; deleted: boolean; unknown: boolean; adjust: boolean; count: number
}
export type BackupBatch = {
  id: string; version: number; confirmedAt: string; folderPaths: string[]; selection: CleanupSelection; adjusted: boolean; running: boolean
  restoring: boolean; selected: number; retained: number; moved: number; skipped: number; restored: number; existing: number
  deleted: number; expired: number; purged: number; conflicts: number; remaining: number; logicalBytes: number; storedBytes: number; releasedBytes: number
}
export interface MailBackupClient {
  retention(): Promise<{ settings: BackupRetention; impact: RetentionImpact }>
  previewRetention(choice: Pick<BackupRetention, 'version' | 'days'>): Promise<RetentionPreview>
  confirmRetention(request: Pick<RetentionPreview, 'id' | 'version' | 'days'>): Promise<BackupRetention>
  previewCleanup(selection: CleanupSelection): Promise<CleanupPreview>
  confirmCleanup(decision: CleanupDecision): Promise<string>
  batches(before: string | null, id?: string): Promise<BackupBatch[]>
  restore(request: { requestId: string; id: string; version: number }): Promise<string>
  choose(choice: BackupChoice): Promise<BackupBinding>
  policy(accountId: string): Promise<BackupPolicy>
  updatePolicy(update: PolicyUpdate): Promise<string | null>
  updateWindow(update: { accountId: string; mailboxSourceId: string; expected: OfflineWindow | null; window: OfflineWindow | null }): Promise<void>
  readingCache(accountId: string): Promise<ReadingCache>
  retry(runId: string): Promise<BackupRun>
  coverage(selection: BackupSelection, offset: number): Promise<BackupPreview>
  searchRemoved(query: RemovedSearch, cursor: BackupCursor | null): Promise<BackupPage>
  scope(accountId: string): Promise<BackupScope>
  impact(accountId: string, change: 'remove' | 'replace' | 'replaceKeepingLocalFolders'): Promise<BackupImpact>
  preview(selection: BackupSelection): Promise<BackupPreview>
  start(requestId: string, selection: BackupSelection): Promise<BackupRun>
  runs(binding: BackupBinding, before: string | null): Promise<(Pick<BackupRun, 'id' | 'state' | 'automatic'> & { createdAt: string })[]>
  run(runId: string): Promise<BackupRun>
  cancel(runId: string): Promise<BackupRun>
  failures(runId: string, after: string): Promise<BackupFailure[]>
  sources(): Promise<BackupSource[]>
  library(query: BackupQuery, cursor: BackupCursor | null): Promise<BackupPage>
  read(copy: BackupCopy, decrypt: boolean): Promise<BackupBody>
  download(selection: BackupDownload): Promise<string>
  status(requestId: string): Promise<ExportStatus>
  subscribe(refresh: () => void): () => void
}
