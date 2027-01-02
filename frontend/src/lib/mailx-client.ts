import { invoke, isTauri } from '@tauri-apps/api/core'
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'
import type {
  ActionItemExportInput,
  AccountCustomIconData,
  SetAccountIconRequest,
  DeleteOpenPgpKeyRequest,
  ExportOpenPgpSecretKeyRequest,
  GenerateOpenPgpKeyRequest,
  LookupOpenPgpKeyRequest,
  OpenPgpComposeStatus,
  OpenPgpComposeStatusRequest,
  OpenPgpGenerateResult,
  OpenPgpLookupResult,
  RevokeOpenPgpKeyRequest,
  SetOpenPgpExpiryRequest,
  SetOpenPgpSenderDefaultsRequest,
  ImportOpenPgpKeysRequest,
  OpenPgpImportPreview,
  OpenPgpImportResult,
  OpenPgpKeySource,
  OpenPgpMessageResult,
  OpenPgpState,
  SetOpenPgpSenderKeyRequest,
  ActionItemStatus,
  AiCatalog,
  AiConsent,
  AiContactSignatureResult,
  AiMailRuleDraftRequest,
  AiMailRuleDraftResult,
  AssistantEvent,
  AssistantPurpose,
  CachedEmailActionItems,
  CachedEmailSummary,
  DetectedActionItem,
  ComposeAssistState,
  ComposeTask,
  ConversationDetail,
  ConversationList,
  ConversationsChanged,
  RunSnapshot,
  StartRun,
  AiModel,
  AiModelRef,
  AiProviderIcon,
  AiState,
  AiTestResult,
  SaveAiConnection,
  SaveAiModel,
  SavedAiConnection,
  ServiceRoute,
  Account,
  AccountFolderRoles,
  AccountRemoval,
  AccountConnectionVerification,
  BeginOAuthAccount,
  BeginOAuthReauthorization,
  ConfirmOAuthMailbox,
  ConnectionInput,
  CreateOAuthAccount,
  CreateOAuthTokenAccountRequest,
  CreatedOAuthTokenAccount,
  DraftConnectionVerification,
  OAuthSessionHandle,
  OAuthSignInResult,
  OAuthTokenVerificationResult,
  ReauthorizeOAuthTokenAccount,
  VerifyOAuthTokenAccount,
  AccountSyncState,
  AccountBackfillTask,
  BackfillControlAction,
  BodyDownloadProgress,
  AppError,
  ApiResult,
  AttachmentPolicy,
  AvatarImage,
  RemoteImageStatus,
  FlagWriteBack,
  EmailDeletion,
  EmailHeaderInsights,
  VerificationCodeStatus,
  VerificationCodeCopyOutcome,
  MessagesDeleted,
  EmailMove,
  MoveBatchQuery,
  MoveBatchPage,
  MoveDetailQuery,
  MoveDetailPage,
  MoveBatchKey,
  MoveOriginal,
  SaveMoveOriginal,
  DiscardMoveFlag,
  MessagesMoved,
  MailStateChanged,
  MailTag,
  MailRule,
  MailRulePreview,
  MailRuleRunOutcome,
  UpsertMailRuleRequest,
  RunMailRuleRequest,
  FolderBackupOutcome,
  FolderExportOutcome,
  FolderTransferProgress,
  OfflineDownload,
  OfflineStorageSummary,
  CreateMailTagRequest,
  UpdateMailTagRequest,
  SetEmailTagsRequest,
  SetEmailTagsOutcome,
  MarkReadScope,
  MarkScopeReadOutcome,
  ArchiveInboxCategoryRequest,
  ArchiveOutcome,
  MigrateLocalArchivesOutcome,
  CleanupSubscriptionsRequest,
  ListSubscriptionsRequest,
  OneClickUnsubscribeOutcome,
  OneClickUnsubscribeRequest,
  SetSubscriptionStateRequest,
  SubscriptionCleanupOutcome,
  SubscriptionSummary,
  CreateMailCategoryRequest,
  ListMailCategoriesRequest,
  MailCategory,
  MailCategoryDef,
  RestoreEmailsCategoryRequest,
  SetEmailsCategoryOutcome,
  SetEmailsCategoryRequest,
  UpdateMailCategoryRequest,
  SetAsideOutcome,
  SnoozeOutcome,
  SnoozeDue,
  RemindersDue,
  RemindersSnapshot,
  CreateAccountRequest,
  CreateDraftFromRequest,
  CreateDraftRequest,
  Draft,
  DraftChanged,
  InlineImage,
  DraftSummary,
  SignaturesState,
  StagedSignatureImage,
  SaveSignatureRequest,
  SaveIdentityRequest,
  SaveIdentitySmtpRequest,
  IdentitySmtpTarget,
  ProtocolVerification,
  SavePrimaryIdentityRequest,
  IdentitySuggestion,
  SenderIdentity,
  SetDefaultIdentityRequest,
  SetDefaultSignatureRequest,
  SetAccountSignatureRequest,
  ApplyDraftSignatureRequest,
  TemplatesState,
  SaveTemplateRequest,
  SaveTemplateFromDraftRequest,
  SetDefaultTemplateRequest,
  SetAccountTemplateRequest,
  ApplyDraftTemplateRequest,
  StagedTemplateAttachment,
  OutboxChanged,
  SentCopiesChanged,
  OutboxItem,
  QueueSendRequest,
  RemoveAttachmentRequest,
  ResolveUnknownRequest,
  UpdateDraftRequest,
  NotificationSound,
  ConversationPage,
  EmailDetail,
  EmailPreviews,
  EmailListQuery,
  EmailPage,
  DeleteFolderStrategy,
  Folder,
  FolderDeletion,
  FolderEmptyOutcome,
  FolderOfflineEstimate,
  FolderOfflineStatus,
  FolderPreferencePatch,
  FolderRole,
  LocalFolderDeletion,
  LocalFolderSave,
  LocalImportReport,
  SettingsSnapshot,
  SettingsPatch,
  NetworkProxyPasswordState,
  NetworkRouteTestInput,
  NetworkRouteTestResult,
  SystemFont,
  UpdateAccountRouteRequest,
  UpdateConnectionRequest,
  UpdateProfileRequest,
  RemoveAccountRequest,
  EmailSelection,
  FlagBatchOutcome,
  Contact,
  ContactAggregation,
  ContactGroup,
  ContactInteractionStats,
  ContactSenderPreview,
  ContactSuggestion,
  CollectedContact,
  CollectedContactSort,
  CorrespondentAttachmentsPage,
  CsvExportResult,
  CsvImportResult,
  EmailContextSnapshot,
  ExtractedContactProfile,
  MergeContactsInput,
  OrganizationPeer,
  UpsertContactGroupInput,
  UpsertContactInput,
  VcardExportResult,
  VcardImportResult,
  SavedContactAggregation,
  SenderRuleState,
  SenderRulesSnapshot,
  MailOverview,
  MailOverviewQuery,
  TranslationComparisonLayout,
  TranslationComparisonStyle,
  TranslationCacheStats,
  TranslationKeyState,
  TranslationProviderId,
  TranslationProxyPasswordState,
  TranslationStatus,
  TranslationTest,
  DiscoverEwsSettings,
  McpActivityEntry,
  E2eeBackupExportRequest,
  E2eeBackupImportOutcome,
  E2eeBackupImportRequest,
  E2eeBackupPreviewRequest,
  E2eeChangePassphraseRequest,
  E2eeConnectionTestInput,
  E2eeConnectionTestResult,
  E2eeMergePreview,
  E2eePickedBackup,
  E2eeRecoveryKey,
  E2eeRecoveryKeyRequest,
  E2eeResetPassphraseRequest,
  E2eeSetupOrUnlockOutcome,
  E2eeSetupOrUnlockRequest,
  E2eeSyncChanged,
  E2eeSyncConfigInput,
  E2eeSyncStatus,
  EwsSettingsDiscovery,
  DatabaseRepairReport,
  UiArea,
} from '@/generated/accounts'
import type { StartupStatus } from '@/generated/startup'
import type { McpAgent, McpAgentId, McpClientConfig, McpDiagnostic, McpSetupResult, McpStatus } from '@/features/mcp/types'
import type { UpdateSnapshot } from '@/features/updater/types'
import {
  HOST_EVENTS,
  MailxClientError,
  clientFailure,
  clientFailureCode,
  createCoreRpcMethods,
  type ClientFailure,
  type CoreRpcMethods,
  type RpcTransport,
} from './core-rpc-client'

export {
  HOST_EVENTS,
  MailxClientError,
  clientFailure,
  clientFailureCode,
  createCoreRpcMethods,
  type ClientFailure,
  type CoreRpcMethods,
  type RpcTransport,
}

export interface BodyActionItemRequest {
  emailId: string
  index: number
  documentToken: string
  requestId: string
  item: DetectedActionItem
}

export interface DocumentActions {
  documentToken: string
  items: DetectedActionItem[]
}

export interface NativeCalendarCapabilities {
  calendarWrite: boolean
  remindersWrite: boolean
}

export type NativeAddOutcome = 'added' | 'permissionDenied' | 'unavailable' | 'unsupported'

/** The host's native save dialog for an exported file. */
export type LocalSaveOutcome = 'saved' | 'cancelled'

/** One error record in the local diagnostic log, newest first in the overview. */
export interface DiagnosticsErrorSummary {
  timestamp: string
  event: string
  detail: string | null
}

/** Summary of the typed diagnostic logs kept in the local data directory. */
export interface DiagnosticsOverview {
  fileCount: number
  totalBytes: number
  entryCount: number
  errorCount: number
  lastRecordedAt: string | null
  lastErrorAt: string | null
  recentErrors: DiagnosticsErrorSummary[]
}

/** Current-user OS login registration, managed only by the desktop host. */
export interface AutostartSnapshot {
  enabled: boolean
  available: boolean
}

/** Current-user OS default email (`mailto:`) handler status, managed only by the desktop host. */
export interface DefaultMailClientSnapshot {
  isDefault: boolean
  available: boolean
  /** True on Windows where setting the default opens OS Settings for user confirmation. */
  opensSystemSettings: boolean
}

export type BodyImageSource =
  | { kind: 'part'; cid: string }
  | { kind: 'partIndex'; index: number }
  | { kind: 'remote'; index: number }
  | { kind: 'data'; index: number }

export interface PrintEmailItemRequest {
  emailId: string
  loadRemoteImages?: boolean
  translation?: string | null
  comparisonLayout?: TranslationComparisonLayout | null
  comparisonStyle?: TranslationComparisonStyle | null
  openpgpDecrypted?: boolean
}

export interface PrintEmailsResult {
  printToken: string
}

export interface PreparedBodyResult {
  documentToken: string
  hydrateImages?: boolean
  legacyWebviewVersion?: string
}

export interface BodySubresourceStatus {
  boundImageSlots: number
  subresourceHits: number
  hydrateImages: boolean
  reactiveFallbackAllowed: boolean
  legacyWebviewVersion?: string
}

export interface HydratedBodyImage {
  mimeType: string
  dataUrl: string
}

export type AttachmentOpenOutcome =
  | { status: 'opened'; fileName: string }
  | {
    status: 'confirmationRequired'
    fileName: string
    mimeType: string
    risk: 'none' | 'binary' | 'script'
    decrypted: boolean
  }

export type AttachmentCopyOutcome =
  | { status: 'copied'; fileName: string }
  | {
    status: 'confirmationRequired'
    fileName: string
    decrypted: boolean
  }

export type AttachmentSaveOutcome =
  | {
      status: 'saved'
      revealToken?: string
      usedDefaultDirectory: boolean
      fallbackFromMissingDirectory: boolean
    }
  /** The browser accepted the bytes and started its own download; nothing confirms where they landed. */
  | { status: 'downloaded' }
  | { status: 'cancelled' }

export type OAuthDeviceCodePrompt = {
  userCode: string
  verificationUri: string
  verificationUriComplete?: string | null
  expiresInSecs: number
}

export type OAuthSessionStart = OAuthSessionHandle & {
  deviceCode?: OAuthDeviceCodePrompt
}

export type StorageLocationMode = 'default' | 'custom' | 'portable' | 'envOverride'
export type StorageTargetAction = 'migrateToEmpty' | 'switchToExisting'
export type RestoreDefaultMode = 'migrate' | 'switchOnly'
export type RevealStorageTarget = 'current' | 'pendingCleanup'
export type StorageMigrationPhase = 'idle' | 'copying' | 'verifying' | 'switching' | 'completed' | 'cancelled' | 'failed'

export interface StorageMigrationProgress {
  phase: StorageMigrationPhase
  sourceDir: string
  targetDir: string
  copiedBytes: number
  totalBytes: number
  copiedFiles: number
  totalFiles: number
  error: ClientFailure | null
}

export interface PendingStorageCleanup {
  path: string
  bytes: number
}

export type { DatabaseRepairReport }

export interface StorageTargetInspection {
  pickToken: string
  selectedDir: string
  resolvedDir: string
  action: StorageTargetAction
  sourceBytes: number
  availableBytes: number | null
  existingDatabase: boolean
  cloudSyncWarning?: boolean
}

export interface StorageLocationSnapshot {
  mode: StorageLocationMode
  currentDir: string
  defaultDir: string
  defaultDirHasDatabase: boolean
  canChange: boolean
  canRestoreDefault: boolean
  pendingCleanup: PendingStorageCleanup | null
  migration: StorageMigrationProgress | null
  lastMigrationError: ClientFailure | null
  mcpAgentsNeedRefresh: boolean
}

export interface MailxClient {
  readonly available: boolean
  getStartupStatus(): Promise<StartupStatus>
  retryStartup(): Promise<StartupStatus>
  listAccounts(): Promise<Account[]>
  getAccount(accountId: string): Promise<Account>
  discoverEwsSettings(request: DiscoverEwsSettings): Promise<EwsSettingsDiscovery>
  /** Authenticates both saved endpoints without sending mail; abort cancels this attempt only. */
  verifyAccountConnection(accountId: string, expectedRevision: number, signal?: AbortSignal): Promise<AccountConnectionVerification>
  /** Tests the supplied connection without saving an account or sending mail. */
  verifyDraftConnection(connection: ConnectionInput, signal?: AbortSignal): Promise<DraftConnectionVerification>
  /** Opens the fixed, reviewed help page for the selected supported provider. */
  openProviderHelp(providerId: string): Promise<void>
  createAccount(request: CreateAccountRequest): Promise<Account>
  /**
   * Starts browser sign-in for a reviewed provider and opens its sign-in page.
   * There is no address yet: it is learned from the sign-in. Only an opaque
   * session handle comes back; the host never returns URLs or tokens.
   */
  beginOAuthAccount(request: BeginOAuthAccount): Promise<OAuthSessionStart>
  /**
   * Waits for the browser. `verified` says the provider's mail server opened a
   * mailbox with this sign-in; `needsMailbox` asks for the address (with the
   * sign-in's own guess, if any). A session canceled meanwhile rejects with
   * `oauthSessionExpired`. The signed-in session is kept for about 15 minutes.
   */
  finishOAuthAccount(sessionId: string): Promise<OAuthSignInResult>
  /**
   * Tries a typed address with the token the session already holds, with no
   * second browser trip. Rejects with `oauthMailboxRefused` when the mail
   * server does not open it; a few failures end the session.
   */
  confirmOAuthMailbox(request: ConfirmOAuthMailbox): Promise<OAuthSignInResult>
  /** Creates the account from a verified session; only the profile comes from the page. */
  createOAuthAccount(request: CreateOAuthAccount): Promise<Account>
  /** Verifies an imported OAuth refresh token + client ID and holds a ready session for Step 3 naming. */
  verifyOAuthTokenAccount(request: VerifyOAuthTokenAccount): Promise<OAuthTokenVerificationResult>
  /** Verifies and creates an imported OAuth token account in one idempotent call (batch import). */
  createOAuthTokenAccount(request: CreateOAuthTokenAccountRequest): Promise<CreatedOAuthTokenAccount>
  /** Renews an existing imported-token OAuth account in place. */
  reauthorizeOAuthTokenAccount(request: ReauthorizeOAuthTokenAccount): Promise<CreatedOAuthTokenAccount>
  /** Abandons a pending or signed-in session and drops its tokens; unknown ones are ignored. */
  cancelOAuthAccount(sessionId: string): Promise<void>
  /** Starts signing an existing OAuth account in again; finish with `finishOAuthReauthorization`. */
  reauthorizeOAuthAccount(request: BeginOAuthReauthorization): Promise<OAuthSessionStart>
  /** Waits for the browser of a sign-in again and returns the renewed account. */
  finishOAuthReauthorization(sessionId: string): Promise<Account>
  /** Replaces the connection; the account's sync restarts with it right away. */
  updateConnection(request: UpdateConnectionRequest): Promise<Account>
  /** Renames or recolors the account; sync keeps running. */
  updateProfile(request: UpdateProfileRequest): Promise<Account>
  /** Sets or clears an account's custom icon (preset, emoji, or normalized upload). */
  setAccountIcon(request: SetAccountIconRequest): Promise<Account>
  /** Loads normalized custom uploaded icon bytes for an account, or `null` if none. */
  getAccountIcon(accountId: string): Promise<AccountCustomIconData | null>
  /** Replaces only the account's network route (works for OAuth2, IMAP/SMTP, POP3 and EWS). */
  updateAccountRoute(request: UpdateAccountRouteRequest): Promise<Account>
  /** Removes local data only. A sending item blocks removal; retries return the same receipt. */
  removeAccount(request: RemoveAccountRequest): Promise<AccountRemoval>
  /** Main and composer windows refresh accounts and retire the exact removed drafts. */
  onAccountRemoved(listener: (removal: AccountRemoval) => void): () => void
  listFolders(accountId: string): Promise<Folder[]>
  /** Creates a local or remote folder under `accountId`, optionally nested inside `parentId`. */
  createFolder(accountId: string, name: string, parentId?: string | null): Promise<Folder>
  /** Renames a user-created local or remote folder in place. */
  renameFolder(folderId: string, name: string): Promise<Folder>
  /** Deletes a user-created local or remote folder and its descendants. */
  deleteFolder(folderId: string, strategy: DeleteFolderStrategy): Promise<FolderDeletion>
  /** Permanently empties a local or remote Trash / Junk folder. */
  emptyFolder(folderId: string): Promise<FolderEmptyOutcome>
  /** Reads per-account special folder role auto-detections and manual overrides. */
  getFolderRoleOverrides(accountId: string): Promise<AccountFolderRoles>
  /** Sets or clears (`folderId = null`) a manual special folder role override offline. */
  setFolderRoleOverride(accountId: string, role: FolderRole, folderId?: string | null): Promise<AccountFolderRoles>
  /** Updates local sidebar preferences (pin, alias, hide, pause background sync) for a folder offline. */
  setFolderPreferences(patch: FolderPreferencePatch): Promise<Folder>
  /** Current per-folder offline download status (kept offline or holding pinned bodies). */
  listFolderOfflineStatus(): Promise<FolderOfflineStatus[]>
  /** Estimated size and disk headroom before downloading a folder offline. */
  estimateFolderOffline(folderId: string): Promise<FolderOfflineEstimate>
  /** One-shot offline download of the folder's currently known messages. */
  downloadFolderOffline(folderId: string): Promise<FolderOfflineEstimate>
  /** Immediately wakes a paused offline download queue for an account and resets retry backoff. */
  retryAccountOffline(accountId: string): Promise<FolderOfflineStatus[]>
  /** Clears the folder's offline cache and turns off keep-offline. */
  clearFolderOfflineCache(folderId: string): Promise<Folder>
  /** Clears every pinned offline body and turns off keep-offline everywhere. */
  clearAllOfflineCache(): Promise<OfflineStorageSummary>
  /** Offline cache usage total and per folder for settings. */
  getOfflineStorage(): Promise<OfflineStorageSummary>
  /** Throttled per-account offline download progress. */
  onOfflineDownload(listener: (progress: OfflineDownload) => void): () => void
  /** Exports a local or remote folder as an mboxrd archive (fetching missing/partial bodies first). */
  exportFolderMbox(folderId: string, jobId?: string): Promise<FolderExportOutcome>
  /** Backs up a remote folder into a newly created top-level local folder. */
  backupFolderToLocal(folderId: string, jobId?: string): Promise<FolderBackupOutcome>
  /** Requests cancellation of an active folder export or backup job. */
  cancelFolderTransfer(jobId: string): Promise<boolean>
  /** Progress events for active folder export and backup jobs. */
  onFolderTransfer(listener: (progress: FolderTransferProgress) => void): () => void
  /** Reorders pinned folders while keeping out-of-scope pinned slots intact. */
  reorderPinnedFolders(folderIds: string[]): Promise<void>
  /** Reorders sibling folders under `parentId` (`null` = top level) locally without changing server paths. */
  reorderFolders(accountId: string, parentId: string | null, folderIds: string[]): Promise<void>
  /** Resets local sibling folder sort order for an account (or one parent folder). */
  resetFolderOrder(accountId: string, parentId?: string | null): Promise<void>
  /** Creates a folder in the local container; the container appears on first use. */
  createLocalFolder(name: string, parentId?: string | null): Promise<Folder>
  /** Renames a user-created local folder. */
  renameLocalFolder(folderId: string, name: string): Promise<Folder>
  /** Deletes a local folder; its mail moves into the local Trash first. */
  deleteLocalFolder(folderId: string): Promise<LocalFolderDeletion>
  /**
   * Copies complete messages into a local folder, fetching bodies that are not
   * cached yet. With `deleteOriginal`, the originals are deleted afterwards
   * (five-second undo); `deletion` carries the batch to undo.
   */
  saveEmailsToLocal(emailIds: string[], targetFolderId: string, deleteOriginal: boolean): Promise<LocalFolderSave>
  /**
   * Opens the host's file picker and imports `.eml` / mbox files into a local
   * folder. `null` means the picker was cancelled; the batch can be undone.
   */
  importLocalMessages(folderId: string): Promise<LocalImportReport | null>
  /** Removes every message an import batch created. */
  undoLocalImport(batchId: string): Promise<number>
  /** Saves one message's exact stored MIME as `.eml` through the host dialog. */
  exportLocalMessage(emailId: string): Promise<LocalSaveOutcome>
  /** Saves a local folder as one mboxrd file through the host dialog. */
  exportLocalFolder(folderId: string): Promise<LocalSaveOutcome>
  listSyncStates(): Promise<AccountSyncState[]>
  /**
   * Changes read / starred in the local copy at once; writing it to the server
   * happens in the background. `localOnly` means the server cannot keep a starred
   * flag in that folder, so the star stays on this device.
   */
  setFlag(emailId: string, flag: 'read' | 'starred', wanted: boolean): Promise<'unchanged' | 'queued' | 'localOnly'>
  /** Hears each finished write-back round: what was confirmed, and stars kept local. */
  onFlagWriteBack(listener: (written: FlagWriteBack) => void): () => void
  /**
   * Hides the emails at once and deletes them on the server once `undoUntil`
   * passes: into Trash, or for good when they already are in Trash or the
   * account has none. Deleting for good fails with `confirmationRequired`
   * unless `confirmedPermanent` says the user agreed. With `partial`, ids that
   * cannot be deleted are skipped (`skippedIds`) instead of refusing the batch.
   */
  deleteEmails(emailIds: string[], confirmedPermanent: boolean, partial?: boolean): Promise<EmailDeletion>
  /** Takes a deletion back before it reaches the server; `alreadyDeleting` after. */
  undoDelete(batchId: string): Promise<void>
  /**
   * Moves emails to another folder of the same account. They show in the
   * target at once and move on the server once `undoUntil` passes; the email
   * ids stay the same. With `partial`, ids that cannot be moved are skipped.
   */
  moveEmails(emailIds: string[], targetFolderId: string, partial?: boolean): Promise<EmailMove>
  /** Takes a move back before it reaches the server; `alreadyMoving` after. */
  undoMove(batchId: string): Promise<void>
  moveBatches(request: MoveBatchQuery): Promise<MoveBatchPage>
  moveDetails(request: MoveDetailQuery): Promise<MoveDetailPage>
  claimMoveNotice(request: MoveBatchKey): Promise<boolean>
  recheckMove(request: MoveOriginal): Promise<boolean>
  saveMoveOriginal(request: SaveMoveOriginal): Promise<string | null>
  discardMoveFlag(request: DiscardMoveFlag): Promise<boolean>
  clearMovePin(request: MoveOriginal): Promise<boolean>
  /** Shared local recognition; only explicit bounded candidate reads may fetch. */
  getVerificationCode(emailId: string, allowFetch: boolean): Promise<VerificationCodeStatus>
  copyVerificationCode(emailId: string, recognitionId: string): Promise<VerificationCodeCopyOutcome>
  undoVerificationCodeDelete(batchId: string): Promise<void>
  /** Copies performed from system notifications, without exposing code values. */
  onVerificationCodeCopied(listener: (outcome: VerificationCodeCopyOutcome) => void): () => void
  onVerificationCodeChanged(listener: (change: { emailIds: string[] }) => void): () => void
  /**
   * Archives inbox emails on this device only (the server is not touched);
   * the whole batch is refused unless every id is a visible inbox email.
   * With `partial`, ids that cannot be archived are skipped (`skippedIds`) instead.
   */
  archiveEmails(emailIds: string[], partial?: boolean): Promise<ArchiveOutcome>
  /** Archives every visible inbox message matching a category (local or server per account mode). */
  archiveInboxCategory(request: ArchiveInboxCategoryRequest): Promise<ArchiveOutcome>
  /** Moves locally-archived inbox messages on eligible server-archive accounts to their server Archive folder. */
  migrateLocalArchives(
    scope?: string | { accountId?: string | null; accountIds?: string[] | null } | null,
  ): Promise<MigrateLocalArchivesOutcome>
  /** Lists aggregated subscriptions and local unsubscribe states. */
  listSubscriptions(request?: ListSubscriptionsRequest): Promise<SubscriptionSummary[]>
  /** Executes an RFC 8058 One-Click HTTPS POST unsubscribe for a sender. */
  unsubscribeOneClick(request: OneClickUnsubscribeRequest): Promise<OneClickUnsubscribeOutcome>
  /** Persists local unsubscribe state for a `(accountId, senderAddress)` pair. */
  setSubscriptionState(request: SetSubscriptionStateRequest): Promise<void>
  /** Bulk-archives or moves to Trash historical messages from one or more senders. */
  cleanupSubscriptions(request: CleanupSubscriptionsRequest): Promise<SubscriptionCleanupOutcome>
  /** Returns archived emails back to Inbox (clears local archive or moves from server Archive folder). */
  unarchiveEmails(emailIds: string[], partial?: boolean): Promise<ArchiveOutcome>
  /** Read / starred for up to 500 messages at once; each reports its own outcome. */
  setFlags(emailIds: string[], flag: 'read' | 'starred', wanted: boolean): Promise<FlagBatchOutcome>
  /** Adds and/or removes local tags on up to 500 messages at once. */
  setEmailTags(request: SetEmailTagsRequest, partial?: boolean): Promise<SetEmailTagsOutcome>
  /** Lists all local mail tags in display order with unread and total counts. */
  listMailTags(accountIds?: string[] | null): Promise<MailTag[]>
  /** Creates a local mail tag. */
  createMailTag(request: CreateMailTagRequest): Promise<MailTag>
  /** Renames and/or recolors a local mail tag. */
  updateMailTag(request: UpdateMailTagRequest): Promise<MailTag>
  /** Deletes a local mail tag without deleting any emails. */
  deleteMailTag(id: string): Promise<void>
  /** Reorders local mail tags by id. */
  reorderMailTags(tagIds: string[]): Promise<MailTag[]>
  /** Lists all built-in and custom mail categories with scoped inbox unread/total counts. */
  listMailCategories(request?: ListMailCategoriesRequest): Promise<MailCategoryDef[]>
  /** Creates a user-defined mail category. */
  createMailCategory(request: CreateMailCategoryRequest): Promise<MailCategoryDef>
  /** Updates a built-in or user-defined mail category. */
  updateMailCategory(request: UpdateMailCategoryRequest): Promise<MailCategoryDef>
  /** Deletes a user-defined mail category without deleting any emails. */
  deleteMailCategory(id: string): Promise<void>
  /** Reorders mail categories (keeping `personal` first). */
  reorderMailCategories(categoryIds: MailCategory[]): Promise<MailCategoryDef[]>
  /** Sets or clears per-message manual category overrides for up to 500 emails. */
  setEmailsCategory(request: SetEmailsCategoryRequest): Promise<SetEmailsCategoryOutcome>
  /** Restores prior per-message manual category overrides returned by `setEmailsCategory`. */
  restoreEmailsCategory(request: RestoreEmailsCategoryRequest): Promise<void>
  /** Lists incoming mail automation rules in execution priority order. */
  listMailRules(): Promise<MailRule[]>
  /** Creates or updates an incoming mail automation rule. */
  upsertMailRule(request: UpsertMailRuleRequest): Promise<MailRule>
  /** Deletes an incoming mail automation rule by id. */
  deleteMailRule(id: string): Promise<boolean>
  /** Reorders incoming mail automation rules by priority. */
  reorderMailRules(ruleIds: string[]): Promise<MailRule[]>
  /** Previews existing Inbox matches for a saved or draft incoming mail rule. */
  previewMailRule(request: RunMailRuleRequest): Promise<MailRulePreview>
  /** Executes a saved or draft incoming mail rule over up to 500 matching Inbox messages. */
  runMailRule(request: RunMailRuleRequest): Promise<MailRuleRunOutcome>
  /** Generates a structured incoming mail rule form draft from a natural-language prompt. */
  generateMailRuleDraft(request: AiMailRuleDraftRequest): Promise<AiMailRuleDraftResult>
  /** Marks every cached visible unread message in the given folder subtree, account, archived view, or unified role as read. */
  markScopeRead(scope: MarkReadScope, accountIds?: string[] | null): Promise<MarkScopeReadOutcome>
  /** The first 500 messages a list query matches (same order), for selecting them all. */
  selectEmails(query: EmailListQuery): Promise<EmailSelection>
  /** Saved contacts in the local address book (and future synced books). */
  listContacts(): Promise<Contact[]>
  /** Creates or updates a saved contact. */
  upsertContact(request: UpsertContactInput): Promise<Contact>
  /** Deletes a saved contact by ID. */
  deleteContact(id: string): Promise<boolean>
  /** Contact groups (mailing lists). */
  listContactGroups(): Promise<ContactGroup[]>
  /** Creates or updates a contact group and optionally replaces its members. */
  upsertContactGroup(request: UpsertContactGroupInput): Promise<ContactGroup>
  /** Deletes a contact group by ID. */
  deleteContactGroup(id: string): Promise<boolean>
  /** Automatically collected correspondents (optionally including saved contacts and recent-first ranking). */
  listCollectedContacts(options?: {
    query?: string
    limit?: number
    includeSaved?: boolean
    sort?: CollectedContactSort
  }): Promise<CollectedContact[]>
  /** Addresses explicitly suppressed from autocomplete and collected contacts. */
  listSuppressedSuggestions(): Promise<string[]>
  /** Suppresses or restores an address in autocomplete and collected contacts. */
  setSuggestionSuppression(address: string, suppressed: boolean): Promise<void>
  /** Imports vCard 2.1/3.0/4.0 UTF-8 text into the local address book. */
  importContactsVcard(vcardText: string): Promise<VcardImportResult>
  /** Exports all (or selected) contacts as vCard 4.0 UTF-8 text. */
  exportContactsVcard(contactIds?: string[]): Promise<VcardExportResult>
  /** Desktop-only: saves contacts directly as a `.vcf` file through the OS save dialog. */
  saveContactsVcardFile?: (contactIds?: string[]) => Promise<{ status: LocalSaveOutcome; count: number }>
  /** Merges one or more duplicate source contacts into a target contact. */
  mergeContacts(request: MergeContactsInput): Promise<Contact>
  /** Imports RFC 4180 UTF-8 CSV contacts into the local address book. */
  importContactsCsv(csvText: string): Promise<CsvImportResult>
  /** Exports all (or selected) contacts as UTF-8 CSV with BOM. */
  exportContactsCsv(contactIds?: string[]): Promise<CsvExportResult>
  /** Desktop-only: saves contacts directly as a `.csv` file through the OS save dialog. */
  saveContactsCsvFile?: (contactIds?: string[]) => Promise<{ status: LocalSaveOutcome; count: number }>
  /** Aggregated sent/received/last-interaction stats per correspondent address. */
  listContactStats(accountIds?: string[] | null): Promise<ContactInteractionStats[]>
  /** Cached non-inline attachments exchanged bidirectionally with the given addresses. */
  listCorrespondentAttachments(options: {
    addresses: string[]
    accountIds?: string[] | null
    limit?: number
  }): Promise<CorrespondentAttachmentsPage>
  /** Saved or frequently contacted peers sharing the same company or corporate domain. */
  listOrganizationPeers(options: {
    addresses: string[]
    company?: string | null
    accountIds?: string[] | null
    excludeContactId?: string | null
    limit?: number
  }): Promise<OrganizationPeer[]>
  /** Anchor-email Context Inspector snapshot (#379). */
  getEmailContext(options: {
    emailId: string
    accountIds?: string[] | null
    focusAddress?: string | null
  }): Promise<EmailContextSnapshot>
  /** Pure offline heuristic extraction of signature fields from recent cached inbound mail. */
  extractContactSignature(addresses: string[]): Promise<ExtractedContactProfile>
  /** Manual AI extraction of signature fields from recent permitted inbound mail. */
  extractContactSignatureAi(addresses: string[]): Promise<AiContactSignatureResult>
  /** Updates only the compose auto-save-contacts preference fields (safe for composer windows). */
  setContactAutoSavePreference(options: {
    autoSaveContacts?: boolean
    autoSaveContactsPromptDismissed?: boolean
  }): Promise<SettingsSnapshot>
  /** Global priority and blocked sender rules alongside own addresses. */
  listSenderRules(): Promise<SenderRulesSnapshot>
  /** Sets priority/blocked/category state for an exact sender address; returns previous state for Undo. */
  setSenderRule(
    address: string,
    isPriority: boolean,
    isBlocked: boolean,
    options?: { categoryOverride?: MailCategory | null; showInMainList?: boolean; clearMessageOverrides?: boolean },
  ): Promise<SenderRuleState>
  /** The senders whose mail collapses into one row in inbox lists, with their visible message counts. */
  listContactAggregations(): Promise<ContactAggregation[]>
  /**
   * Starts, updates, or stops aggregating a sender address or `(address + senderName)`
   * pair across all accounts, returning the replaced/removed rules for single-step undo.
   */
  setContactAggregation(
    address: string,
    aggregated: boolean,
    options?: { senderName?: string | null; customName?: string | null; groupBySubject?: boolean; exempt?: boolean },
  ): Promise<SavedContactAggregation[]>
  /** Updates or clears the local custom display name of an existing aggregation rule. */
  renameContactAggregation(
    address: string,
    customName: string | null,
    senderName?: string | null,
  ): Promise<ContactAggregation>
  /** Inspects distinct sender names and active rules on `address` before choosing scope. */
  inspectContactAggregation(address: string, senderName?: string | null): Promise<ContactSenderPreview>
  /**
   * Recipient suggestions for a composer address field, from mail already on this device:
   * people you wrote to first. `limit` defaults to 8, at most 20; a blank query returns none.
   */
  suggestContacts(query: string, limit?: number, includeGroups?: boolean): Promise<ContactSuggestion[]>
  /** Restores only an archive operation's changes; newer changes are never overwritten. */
  undoArchive(undoToken: string): Promise<void>
  /** Parks inbox emails locally outside the inbox without a reminder; the server is not touched. */
  setAsideEmails(emailIds: string[], partial?: boolean): Promise<SetAsideOutcome>
  /** Returns set-aside emails back to the inbox immediately. */
  unsetAsideEmails(emailIds: string[], partial?: boolean): Promise<SetAsideOutcome>
  /** Restores only a set-aside operation's changes; newer changes are never overwritten. */
  undoSetAside(undoToken: string): Promise<void>
  /** Snoozes inbox emails locally until `snoozedUntil`; the server is not touched. */
  snoozeEmails(emailIds: string[], snoozedUntil: string, partial?: boolean): Promise<SnoozeOutcome>
  /** Cancels snooze and returns inbox emails immediately. */
  unsnoozeEmails(emailIds: string[], partial?: boolean): Promise<SnoozeOutcome>
  /** Restores only a snooze operation's changes; newer changes are never overwritten. */
  undoSnooze(undoToken: string): Promise<void>
  /** Dismisses the pending-reminder badge on awakened inbox emails without moving them. */
  acknowledgeSnooze(emailIds: string[]): Promise<void>
  /** Enables or updates Watch-for-Reply tracking on sent/own-sent messages. */
  watchReplyEmails(emailIds: string[], dueAt: string, partial?: boolean): Promise<SnoozeOutcome>
  /** Cancels or ends Watch-for-Reply tracking on sent/own-sent messages. */
  unwatchReplyEmails(emailIds: string[], partial?: boolean): Promise<SnoozeOutcome>
  /** Restores only a Watch-for-Reply operation's changes. */
  undoWatchReply(undoToken: string): Promise<void>
  /** Lists currently due reminders and upcoming counts across the given accounts (or all). */
  listReminders(accountIds?: string[] | null): Promise<RemindersSnapshot>
  /** Dismisses due snooze reminders and/or ends watched reply reminders. */
  dismissReminders(request: { reminderIds?: string[]; emailIds?: string[] }): Promise<void>
  /** Reschedules any due or upcoming reminder by reminder id. */
  snoozeReminder(reminderId: string, dueAt: string): Promise<void>
  setReplyDismissed(emailIds: string[], dismissed: boolean): Promise<void>
  /** Fires when one or more snoozed emails reach their reminder time. */
  onSnoozeDue(listener: (due: SnoozeDue) => void): () => void
  /** Fires when one or more unified reminders (snooze, watch-for-reply, etc.) become due. */
  onRemindersDue(listener: (due: RemindersDue) => void): () => void
  /** Committed local flag/archive changes, including those made by agents. */
  onMailStateChanged(listener: (change: MailStateChanged) => void): () => void
  /** Hears when deletions reached the server or came back (`givenBack`). */
  onDeletions(listener: (deleted: MessagesDeleted) => void): () => void
  /** Hears when moves reached the server or came back to their source (`givenBack`). */
  onMoves(listener: (moved: MessagesMoved) => void): () => void
  /** Asks the account's sync worker to run its next round now. */
  refreshSync(accountId: string): Promise<void>
  /** Lists active, paused, or failed historical backfill tasks. */
  listBackfillTasks(): Promise<AccountBackfillTask[]>
  /** Extends one folder's covered history by 90 days earlier and wakes its worker. */
  loadOlderFolder(folderId: string): Promise<AccountBackfillTask[]>
  /** Pauses, resumes, or cancels one account's historical backfill. */
  controlBackfill(accountId: string, action: BackfillControlAction): Promise<AccountBackfillTask[]>
  /** Records the active selectable remote folder for fast rounds and triggers a throttled check. */
  focusSyncFolder(folderId: string | null): Promise<boolean>
  /** Signals that network connectivity returned, breaking transient backoff and nudging IDLE. */
  notifyNetworkOnline(): Promise<void>
  /** Receives historical backfill progress snapshots. */
  onBackfill(listener: (tasks: AccountBackfillTask[]) => void): () => void
  /** `null` unless sender avatars are enabled and the sender has one. */
  getAvatar(accountId: string, address: string): Promise<AvatarImage | null>
  /** Saves the selected attachments as a ZIP to the default folder or through the save dialog. */
  saveAttachmentArchive(emailId: string, attachmentIds: string[], options?: { prompt?: boolean }): Promise<AttachmentSaveOutcome>
  /** Saves one attachment to the default folder or through the save dialog. */
  saveAttachment(emailId: string, attachmentId: string, options?: { prompt?: boolean }): Promise<AttachmentSaveOutcome>
  /** Reveals a recently saved attachment in the system file manager using an opaque token. */
  revealSavedAttachment(token: string): Promise<void>
  /** Main window. Opens a stored attachment with the system default program. */
  openAttachment?(emailId: string, attachmentId: string, options?: { confirm?: boolean }): Promise<AttachmentOpenOutcome>
  /** Main window. Opens a decrypted OpenPGP attachment with the system default program. */
  openOpenPgpAttachment?(emailId: string, index: number, options?: { confirm?: boolean }): Promise<AttachmentOpenOutcome>
  /** Main window. Copies a stored attachment to the OS clipboard as a file reference. */
  copyAttachment?(emailId: string, attachmentId: string, options?: { confirm?: boolean }): Promise<AttachmentCopyOutcome>
  /** Main window. Copies a decrypted OpenPGP attachment to the OS clipboard as a file reference. */
  copyOpenPgpAttachment?(emailId: string, index: number, options?: { confirm?: boolean }): Promise<AttachmentCopyOutcome>
  /** Main window. Validated static raster preview (JPEG/PNG) of an image attachment for the lightbox. */
  attachmentImagePreview?(emailId: string, attachmentId: string): Promise<ArrayBuffer>
  /** Main window. Validated raster image bound to an active body document token for the lightbox. */
  bodyImagePreview?(request: { emailId: string; documentToken: string; source: BodyImageSource }): Promise<ArrayBuffer>
  /** Desktop only. Hydrates a bound body image as a passive `data:image/...` URL for legacy WebView2 runtimes. */
  hydrateBodyImage?(request: { emailId: string; documentToken: string; source: Exclude<BodyImageSource, { kind: 'data' }> }): Promise<HydratedBodyImage>
  /** Main window. Copies a validated body image (decoded RGBA bitmap) to the OS clipboard. */
  copyBodyImage?(request: { emailId: string; documentToken: string; source: BodyImageSource }): Promise<void>
  /** Main window. Always prompts with the native Save As dialog to save a validated body image, or the original of an embedded one too large to show. */
  saveBodyImage?(request: { emailId: string; documentToken: string; source: BodyImageSource }): Promise<AttachmentSaveOutcome>
  /** Main window. Copies the original http(s) URL of a remote image slot strictly from local cache. */
  copyBodyImageUrl?(request: { emailId: string; documentToken: string; index: number }): Promise<void>
  /** Main window. Copies plain text to the native OS clipboard. */
  copyText?(text: string): Promise<void>
  /** Deletes cached avatars, site icons and downloaded message images. */
  clearImageCache(): Promise<void>
  /** Local only: detected language and any cached translation, never the network. */
  translationStatus(emailId: string): Promise<TranslationStatus>
  /** Translates the cached body with the configured service; `targetLanguage` overrides the setting. */
  translateEmail(emailId: string, targetLanguage?: string): Promise<TranslationStatus>
  /** Stops a running translation of this message; it fails with `translationCancelled`. */
  cancelTranslation(emailId: string): Promise<void>
  /** Removes the cached translations of one message. */
  clearTranslation(emailId: string): Promise<void>
  /** Removes every cached translation. */
  clearTranslations(): Promise<void>
  translationCacheStats(): Promise<TranslationCacheStats>
  /** Which services have a key stored; the keys themselves are never returned. */
  translationKeys(): Promise<TranslationKeyState[]>
  /** Stores a service key and returns the list after the change. */
  setTranslationKey(provider: TranslationProviderId, key: string): Promise<TranslationKeyState[]>
  removeTranslationKey(provider: TranslationProviderId): Promise<TranslationKeyState[]>
  /** Whether a translation proxy password is stored; the password itself is never returned. */
  translationProxyPassword(): Promise<TranslationProxyPasswordState>
  /** Stores the proxy password exactly as typed and returns the state after the change. */
  setTranslationProxyPassword(password: string): Promise<TranslationProxyPasswordState>
  removeTranslationProxyPassword(): Promise<TranslationProxyPasswordState>
  /** Translates a fixed sentence with the saved settings to check key, region and route. */
  testTranslation(): Promise<TranslationTest>
  /** The AI connections (never their keys), the default model and the AI proxy. */
  aiState(): Promise<AiState>
  /** Creates (`id` null) or edits a connection; `apiKey` null keeps the key, `""` clears it. With `verify`, nothing is saved unless the provider answers. */
  aiSaveConnection(request: SaveAiConnection): Promise<SavedAiConnection>
  aiRemoveConnection(id: string): Promise<AiState>
  /** Adds or updates a custom model or per-model parameter overrides on a connection. */
  aiSaveModel(request: SaveAiModel): Promise<AiState>
  /** Removes a custom model or clears parameter overrides for `modelId` on a connection. */
  aiRemoveModel(connectionId: string, modelId: string): Promise<AiState>
  aiSetDefaultModel(model: AiModelRef | null): Promise<AiState>
  aiSetTranslationModel(model: AiModelRef | null): Promise<AiState>
  aiSetRoute(route: ServiceRoute): Promise<AiState>
  aiSetProxyPassword(password: string): Promise<AiState>
  aiRemoveProxyPassword(): Promise<AiState>
  /** The provider list; `refresh` asks the network, otherwise only the local copy is read. */
  aiCatalog(refresh: boolean): Promise<AiCatalog>
  aiListModels(connectionId: string, source: AiModel['source']): Promise<AiModel[] | null>
  aiTest(connectionId: string, modelId: string): Promise<AiTestResult>
  /** A downloaded provider logo as an SVG data payload, only ever used as a CSS mask; `null` when there is none. */
  aiProviderIcon(providerId: string): Promise<AiProviderIcon | null>
  /** Receives versioned account snapshots, including per-folder progress and cache revisions. */
  onSyncState(listener: (state: AccountSyncState) => void): () => void
  /** Fires when the event transport resumed after a gap, so cached data may have been missed. */
  onResync(listener: () => void): () => void
  listEmails(query: EmailListQuery): Promise<EmailPage>
  /**
   * The Now page's local statistics: inbox mail after `since` per account,
   * starred unread, recent verification codes and attachments. Read-only;
   * never downloads a body.
   */
  getMailOverview(query: MailOverviewQuery): Promise<MailOverview>
  getEmail(emailId: string): Promise<EmailDetail>
  /** The locally known messages of the email's conversation, oldest first. */
  getConversation(emailId: string): Promise<ConversationPage>
  /** Offline RFC 5322 header, timezone, authentication and delivery-hop insights from cached raw MIME. */
  getEmailHeaderInsights(emailId: string): Promise<EmailHeaderInsights>
  fetchBody(emailId: string, options?: { force?: boolean }): Promise<EmailDetail>
  /**
   * Asks for list previews of the rows now on screen. This is the complete set
   * wanted: it replaces any earlier request that has not started. Returns at
   * once; results arrive through `onEmailPreviews`. Rows that already have a
   * preview are ignored.
   */
  requestPreviews(emailIds: string[]): Promise<void>
  /**
   * Hints that this message's body, or one next to it, is likely to be opened
   * soon, so the core may open the mail connection ahead of time. Returns at
   * once and downloads nothing; the core decides whether a connection is
   * needed and ignores ids it cannot use.
   */
  warmBodySession(emailId: string): Promise<void>
  onEmailPreviews(listener: (previews: EmailPreviews) => void): () => void
  /** Throttled byte progress of an active foreground or full body download. */
  onBodyDownloadProgress?(listener: (progress: BodyDownloadProgress) => void): () => void
  /** Desktop only. A background pass stored the full MIME of these messages. */
  onInboxBodiesCached?(listener: (ids: string[]) => void): () => void
  /**
   * `translation` is the target language of the translated variant of the body;
   * the host serves it only while a current cached translation exists.
   */
  prepareBody(emailId: string, loadRemoteImages?: boolean, translation?: string, moveBatch?: MoveBatchKey): Promise<PreparedBodyResult>
  /** Prepares one or more messages for isolated light-paper printing (desktop opens a dedicated print window; web returns a token for `/body/print/{token}`). */
  printEmails(items: PrintEmailItemRequest[]): Promise<PrintEmailsResult>
  releaseBody(emailId: string, documentToken: string): Promise<void>
  /** Whether the body frame was actually served its document; a WebView error page also fires `load`. */
  bodyDelivered(emailId: string, documentToken: string): Promise<boolean>
  /** Desktop only. Reports bound image slot count vs protocol subresource hits for legacy WebView2 detection. */
  bodySubresourceStatus?(emailId: string, documentToken: string): Promise<BodySubresourceStatus>
  imageStatus(emailId: string, documentToken: string): Promise<RemoteImageStatus[]>
  retryImages(emailId: string, documentToken: string): Promise<PreparedBodyResult>
  bodyLinks(emailId: string, documentToken: string): Promise<BodyLinks>
  requestLink(request: BodyLinkIdentity): Promise<void>
  openLink(request: BodyLinkIdentity & { requestId: string }): Promise<BodyLinkOpenOutcome>
  /** Native actions for the desktop body context menu. */
  copyLink?(request: BodyLinkIdentity): Promise<BodyLinkKindOutcome>
  openContextLink?(request: BodyLinkIdentity): Promise<BodyLinkOpenOutcome>
  linkKind?(request: BodyLinkIdentity): Promise<BodyLinkKindOutcome>
  onLinkRequest(listener: (request: BodyLinkRequest) => void): () => void
  /** L0 `.ics` calendar events extracted from a received email, merged with user states. */
  getCalendarItems(emailId: string): Promise<DetectedActionItem[]>
  /** L1 locally detected items bound to a prepared reader document token. */
  listDocumentActions(emailId: string, documentToken: string): Promise<DocumentActions>
  /** Fires when the user clicks an L1 highlighted date or action phrase in the isolated body frame. */
  onActionItemRequest(listener: (request: BodyActionItemRequest) => void): () => void
  /** Persists `added`, `dismissed`, or `pending` state for one item on an email. */
  setActionItemStatus(emailId: string, itemId: string, status: ActionItemStatus, moveBatch?: MoveBatchKey): Promise<void>
  /** Generates a safe `.ics` file and opens it in the system default calendar (falling back to Save). */
  openActionItemCalendar(input: ActionItemExportInput): Promise<'saved' | 'cancelled'>
  /** Generates a safe `.ics` file and saves it through the system save dialog. */
  saveActionItemIcs(input: ActionItemExportInput): Promise<'saved' | 'cancelled'>
  /** Returns 'added' only if the host confirmed that it saved the status after copying. */
  copyActionItemText(input: ActionItemExportInput): Promise<'added' | void>
  /** Reports whether this platform supports native direct write to Calendar / Reminders (macOS EventKit). */
  getActionItemCapabilities(): Promise<NativeCalendarCapabilities>
  /** Writes a confirmed event or task directly via native EventKit on macOS. */
  addActionItemNative(input: ActionItemExportInput): Promise<NativeAddOutcome>
  /** Opens OS privacy settings for Calendar or Reminders on macOS. */
  openCalendarPrivacySettings(kind: 'event' | 'task'): Promise<void>
  /** App preferences from the core's `settings.json`; available even when startup failed. */
  getSettings(): Promise<SettingsSnapshot>
  /** Installed font families for the appearance picker; the caller falls back to a text field on failure. */
  listSystemFonts(): Promise<SystemFont[]>
  /** Updates preference sections (layout fields merge individually) and returns the canonical form. */
  updateSettings(settings: SettingsPatch): Promise<SettingsSnapshot>
  /** Whether a password is stored for the global custom proxy. */
  networkProxyPassword(): Promise<NetworkProxyPasswordState>
  /** Stores a password for the global custom proxy; never returned back. */
  setNetworkProxyPassword(password: string): Promise<NetworkProxyPasswordState>
  /** Removes the stored password for the global custom proxy. */
  removeNetworkProxyPassword(): Promise<NetworkProxyPasswordState>
  /** Tests connectivity along either the OS static proxy / direct route or an explicit proxy. */
  testNetworkRoute(request: NetworkRouteTestInput): Promise<NetworkRouteTestResult>
  /** Opens the native folder picker to set the default attachment download folder. */
  pickDownloadDirectory(): Promise<SettingsSnapshot | null>
  /** Clears the default attachment download folder and restores per-file prompts. */
  clearDownloadDirectory(): Promise<SettingsSnapshot>
  getAutostart(): Promise<AutostartSnapshot>
  setAutostart(enabled: boolean): Promise<AutostartSnapshot>
  getDefaultMailClient(): Promise<DefaultMailClientSnapshot>
  setDefaultMailClient(): Promise<DefaultMailClientSnapshot>
  getStorageLocation(): Promise<StorageLocationSnapshot>
  pickStorageDirectory(): Promise<StorageTargetInspection | null>
  applyStorageLocation(pickToken: string): Promise<void>
  cancelStorageMigration(): Promise<void>
  restoreDefaultStorageLocation(mode: RestoreDefaultMode): Promise<void>
  cleanupPreviousStorageLocation(dismissOnly: boolean): Promise<StorageLocationSnapshot>
  revealStorageDirectory(target: RevealStorageTarget): Promise<void>
  repairStorageDatabase(): Promise<DatabaseRepairReport>
  onStorageMigration(listener: (progress: StorageMigrationProgress) => void): () => void
  /** Resolves once the host event listener is registered. */
  onSettingsChanged(listener: (change: { revision: number }) => void): Promise<() => void>
  /** Shows a sample notification with the saved notification settings. */
  testNotification(): Promise<void>
  /** Plays one of MailX's own notification sounds; the system sound and none play nothing. */
  previewSound(sound: NotificationSound): Promise<void>
  /** Hears clicks on new-mail notifications: one message, or a whole account's arrivals. */
  onNotificationOpen(listener: (request: NotificationOpen) => void, onReady?: () => void): () => void

  // --- Drafts and sending (docs/architecture/sending.md). Which window may call
  // what is enforced by the host: the composer window only reaches its own draft.
  /** Main window. Creates a blank draft; the host supplies the default sender account. */
  createDraft(request: CreateDraftRequest): Promise<Draft>
  /** Main window. Reply, reply-all or forward from a message whose body is cached (`bodyNotCached` otherwise). */
  createDraftFrom(request: CreateDraftFromRequest): Promise<Draft>
  listDrafts(accountId?: string | null): Promise<DraftSummary[]>
  getDraft(id: string): Promise<Draft>
  /** Main window. Isolated, read-only preview of this saved revision; no remote images. */
  prepareDraftBody(draftId: string, expectedRevision: number): Promise<PreparedBodyResult>
  /** Fails with `conflict` unless `expectedRevision` is current; `draftLocked` while a queue item holds the draft. */
  updateDraft(request: UpdateDraftRequest): Promise<Draft>
  /** Editors pass the revision they saw so closing a stale tab cannot delete a newer save. */
  deleteDraft(id: string, expectedRevision?: number): Promise<void>
  /**
   * Composer window, own draft only. The host opens the native picker and attaches the chosen files; no path
   * reaches the page. Resolves `null` when the picker was cancelled. An error after some files were added leaves
   * those attached, so reload the draft on failure.
   */
  addAttachments(draftId: string, expectedRevision: number): Promise<Draft | null>
  /**
   * Composer window (own draft) or the main window's inline composer. Adds the files of the drop `dropId` names, as
   * attachments or as body images; an image the body refuses is attached instead and counted in `attachedInstead`.
   * `null` when that drop is gone (claimed, or replaced by a newer drag).
   */
  addDroppedAttachments(request: AddDroppedRequest): Promise<DroppedFilesAdded | null>
  /**
   * Composer window (own draft) or the main window's inline composer. Reads file paths directly from the OS
   * clipboard in the desktop host (no path crosses IPC), stores valid image files for insertion into the body,
   * and attaches the rest; `null` when the OS clipboard holds no file list.
   */
  addClipboardAttachments(draftId: string, expectedRevision: number): Promise<ClipboardFilesAdded | null>
  /** Composer window (own draft) or the main window's inline composer. Attaches one pasted file from its raw bytes. */
  addAttachmentBytes(draftId: string, expectedRevision: number, fileName: string, bytes: Uint8Array): Promise<Draft>
  /**
   * Composer window, own draft only. Opens the host's image picker and adds the chosen images as inline images
   * (each gets a Content-ID the body references as `cid:`). `null` when the picker was cancelled.
   */
  addInlineImages(draftId: string, expectedRevision: number): Promise<{ draft: Draft; inserted: InlineImage[] } | null>
  /** Composer window. Adds one pasted or dropped image from its bytes; fails with `unsupportedImage` for other formats. */
  addInlineImageBytes(draftId: string, expectedRevision: number, fileName: string, bytes: Uint8Array): Promise<{ draft: Draft; inserted: InlineImage[] }>
  /** Composer window. A displayable copy of an inline image (PNG / JPEG ...); `notFound` when the attachment is gone. */
  inlineImagePreview(draftId: string, attachmentId: string): Promise<ArrayBuffer>
  /** Both windows. Every account's sending addresses: the primary, then its aliases. */
  listIdentities(): Promise<SenderIdentity[]>
  /** Main window. Adds (no `id`) or changes an alias and returns the full list. */
  saveIdentity(request: SaveIdentityRequest): Promise<SenderIdentity[]>
  saveIdentitySmtp(request: SaveIdentitySmtpRequest): Promise<SenderIdentity[]>
  removeIdentitySmtp(target: IdentitySmtpTarget): Promise<SenderIdentity[]>
  verifyIdentitySmtp(target: IdentitySmtpTarget, signal?: AbortSignal): Promise<ProtocolVerification>
  saveIdentityPrimary(request: SavePrimaryIdentityRequest): Promise<SenderIdentity[]>
  listIdentitySuggestions(): Promise<IdentitySuggestion[]>
  dismissIdentitySuggestion(accountId: string, address: string): Promise<IdentitySuggestion[]>
  /** Main window. Removes an alias and returns the full list. */
  deleteIdentity(id: string): Promise<SenderIdentity[]>
  /** Main window. Makes an alias (or, with `null`, the primary) the account's default address. */
  setDefaultIdentity(request: SetDefaultIdentityRequest): Promise<SenderIdentity[]>
  /** Both windows. Fires with the full list whenever aliases change. */
  onIdentitiesChanged(listener: (list: SenderIdentity[]) => void): () => void
  /** Main window. Stored OpenPGP keys, the user's own addresses and each address's personal key. */
  openPgpState(): Promise<OpenPgpState>
  /** Main window. Reads key data without storing it, for the import confirmation. */
  previewOpenPgpImport(source: OpenPgpKeySource): Promise<OpenPgpImportPreview>
  /** Main window. Imports the chosen keys; protected secret keys need their passphrase. */
  importOpenPgpKeys(request: ImportOpenPgpKeysRequest): Promise<OpenPgpImportResult>
  /** Main window. Deletes a key; one with a secret key needs `confirmSecret`. */
  deleteOpenPgpKey(request: DeleteOpenPgpKeyRequest): Promise<OpenPgpState>
  /** Main window. The ASCII-armored public key. Secret keys are never exported. */
  exportOpenPgpPublicKey(fingerprint: string): Promise<string>
  /** Main window. Sets or clears (`null`) the personal key of one of the user's addresses. */
  setOpenPgpSenderKey(request: SetOpenPgpSenderKeyRequest): Promise<OpenPgpState>
  /** Main window. Decrypts a downloaded message in memory; nothing is stored. */
  decryptOpenPgpMessage(emailId: string): Promise<OpenPgpMessageResult>
  /** Main window. Saves an attachment of a decrypted message, by its `OpenPgpDecryptedAttachment.index`. */
  saveOpenPgpAttachment(emailId: string, index: number, options?: { prompt?: boolean }): Promise<AttachmentSaveOutcome>
  /** Main window. Prepares the decrypted HTML of a PGP/MIME message for the isolated body view. */
  prepareOpenPgpBody(emailId: string): Promise<PreparedBodyResult>
  /** Main window. Generates a key for one of the user's addresses; it becomes the personal key when the address has none. */
  generateOpenPgpKey(request: GenerateOpenPgpKeyRequest): Promise<OpenPgpGenerateResult>
  /** Main window. Moves the expiry of a key whose secret key is stored. */
  setOpenPgpExpiry(request: SetOpenPgpExpiryRequest): Promise<OpenPgpState>
  /** Main window. Revokes a key whose secret key is stored; permanent. */
  revokeOpenPgpKey(request: RevokeOpenPgpKeyRequest): Promise<OpenPgpState>
  /** Main window. Whether new messages from an address start encrypted and / or signed. */
  setOpenPgpSenderDefaults(request: SetOpenPgpSenderDefaultsRequest): Promise<OpenPgpState>
  /** Main window. Looks a public key up online through the account's network route; stores nothing. */
  lookupOpenPgpKey(request: LookupOpenPgpKeyRequest): Promise<OpenPgpLookupResult>
  /** Main window. Saves a backup of a secret key protected with the chosen passphrase; always asks where (desktop) or downloads (web). */
  saveOpenPgpSecretKeyBackup(request: ExportOpenPgpSecretKeyRequest): Promise<AttachmentSaveOutcome>
  /** Both windows. The sending address's personal key and defaults, and which recipients have a usable key. */
  openPgpComposeStatus(request: OpenPgpComposeStatusRequest): Promise<OpenPgpComposeStatus>
  /** Both windows. Lists all saved signatures and each account's default signature binding. */
  listSignatures(): Promise<SignaturesState>
  /** Main window. Creates or updates a signature and returns the updated state. */
  saveSignature(request: SaveSignatureRequest): Promise<SignaturesState>
  /** Main window. Deletes a signature and clears any account override pointing to it. */
  deleteSignature(id: string): Promise<SignaturesState>
  /** Main window. Sets or clears the global default signature (`null` clears). */
  setDefaultSignature(request: SetDefaultSignatureRequest): Promise<SignaturesState>
  /** Main window. Sets an account's signature preference (`followDefault`, `none`, or `specific`). */
  setAccountDefaultSignature(request: SetAccountSignatureRequest): Promise<SignaturesState>
  /** Main window. Opens the image picker for the signature editor and returns staged images, or `null` if cancelled. */
  addSignatureImages(): Promise<StagedSignatureImage[] | null>
  /** Main window. Stages one pasted image for the signature editor from raw bytes. */
  addSignatureImageBytes(fileName: string, bytes: Uint8Array): Promise<StagedSignatureImage>
  /** Main window. Returns validated preview bytes for a saved or staged signature image. */
  signatureImagePreview(signatureId: string | null, imageId: string): Promise<ArrayBuffer>
  /** Both windows. Fires whenever signatures or account defaults change. */
  onSignaturesChanged(listener: (state: SignaturesState) => void): () => void
  /** Both windows (draft-scoped). Replaces or removes a draft's signature block and updates inline images. */
  applyDraftSignature(request: ApplyDraftSignatureRequest): Promise<Draft>
  /** Both windows. Lists all saved templates, the default per kind and each account's overrides. */
  listTemplates(): Promise<TemplatesState>
  /** Main window. Creates or updates a template; images come from `addSignatureImages` / `addSignatureImageBytes`. */
  saveTemplate(request: SaveTemplateRequest): Promise<TemplatesState>
  /** Both windows (draft-scoped). Saves what the user wrote in a draft as a new template. */
  saveTemplateFromDraft(request: SaveTemplateFromDraftRequest): Promise<TemplatesState>
  /** Main window. Deletes a template and the defaults that pointed to it. */
  deleteTemplate(id: string): Promise<TemplatesState>
  /** Main window. Sets or clears the global default template for new mail, replies or forwards. */
  setDefaultTemplate(request: SetDefaultTemplateRequest): Promise<TemplatesState>
  /** Main window. Sets an account's template for one kind of draft. */
  setAccountDefaultTemplate(request: SetAccountTemplateRequest): Promise<TemplatesState>
  /** Main window. Opens the file picker for the template editor; the files join the template when it is saved. `null` when cancelled. */
  addTemplateAttachments(): Promise<StagedTemplateAttachment[] | null>
  /** Main window. Validated preview bytes for a saved template image, or a staged one (`templateId` `null`). */
  templateImagePreview(templateId: string | null, imageId: string): Promise<ArrayBuffer>
  /** Both windows. Fires whenever templates or their defaults change. */
  onTemplatesChanged(listener: (state: TemplatesState) => void): () => void
  /** Both windows (draft-scoped). Replaces what the user wrote with a template, or clears it. */
  applyDraftTemplate(request: ApplyDraftTemplateRequest): Promise<Draft>
  /** Composer window, own draft only. `draftLocked` once the draft is queued. */
  removeAttachment(request: RemoveAttachmentRequest): Promise<Draft>
  /** Limits for drafts of this account; `serverLimitMb` is only a hint, the core stays authoritative. */
  attachmentPolicy(accountId: string): Promise<AttachmentPolicy>
  /** Both windows. Reports an OS file drag over the window: where it is and what it holds; the paths stay in the host. */
  onFilesDropped(listener: (event: FileDragEvent) => void): () => void
  /** A composer window (own draft only) or the main window's inline composer. Queues the draft; the undo window comes from settings. */
  queueSend(request: QueueSendRequest): Promise<OutboxItem>
  listOutbox(options?: { accountId?: string | null; includeAll?: boolean }): Promise<OutboxItem[]>
  getOutbox(id: string): Promise<OutboxItem>
  /** Undo send; only while still `queued` (`alreadySending` otherwise). */
  cancelOutbox(id: string): Promise<OutboxItem>
  /** Main window. Deletes a `failed` item and its draft (`draftLocked` once the draft is queued again). */
  deleteFailedOutbox(id: string): Promise<void>
  /** Main window. Atomically deletes an unsent (`queued` or `failed`) item and its draft (`alreadySending` once in flight). */
  deleteOutbox(id: string): Promise<void>
  /** Main window. Sends a `queued` (including scheduled) item immediately. */
  sendOutboxNow(id: string): Promise<OutboxItem>
  retryOutboxNow(id: string): Promise<OutboxItem>
  retrySentCopy(id: string): Promise<OutboxItem>
  /** Main window. Removes a local-only sent copy (`local-sent:` id) from this device; the server is untouched. */
  removeLocalCopy(emailId: string): Promise<void>
  /** Settles an `unknown` item; `resend` is an explicit new attempt and returns the new item. */
  resolveUnknown(request: ResolveUnknownRequest): Promise<OutboxItem>
  /** Main window. Opens or focuses the draft's composer window; `fresh` marks a draft created for it. */
  openComposer(draftId: string, fresh?: boolean, scheduledAt?: string | null): Promise<void>
  /** Main window. Focuses the draft's composer window if one is open; false when none is (nothing is opened). */
  focusComposer(draftId: string): Promise<boolean>
  /** Main window. Reports the inline composer's draft (`null`: none), so agents leave it alone while it is edited. */
  setInlineComposer(draftId: string | null): Promise<void>
  /** Composer window. Closes its own window; flush the draft first. */
  closeComposer(force?: boolean, generation?: number): Promise<void>
  /** Cancels the matching close or app quit attempt without discarding edits. */
  cancelComposerClose(generation: number): Promise<void>
  /** Every queue state change, for the main window and the draft's composer. No addresses or subject. */
  onOutbox(listener: (change: OutboxChanged) => void): () => void
  /** An account's local sent copies changed (one was removed from this device); lists showing its Sent folder refetch. */
  onSentCopiesChanged(listener: (change: SentCopiesChanged) => void): () => void
  /** A draft was created, edited, deleted, or locked / released by the queue. */
  onDrafts(listener: (change: DraftChanged) => void): () => void
  /** Composer window. Explicit app quit: flush, then acknowledge the generation or cancel. */
  onAppClosing(listener: (request: { generation: number }) => void): () => void
  /** Composer window. Close this window after saving or the user's explicit discard. */
  onComposerCloseRequested(listener: (request: { generation: number }) => void): () => void
  onAppCloseCancelled(listener: (request: { generation: number }) => void): () => void

  // --- Built-in assistant (docs/contracts/app-api.md, "AI 助手（主窗口）"). Main window only.
  /**
   * Starts a run (a Now summary or one chat message). Without the user's consent the snapshot is
   * `awaitingConsent` and has already ended: call `assistantGrantConsent`, then start again.
   * Everything after the first snapshot arrives through `onAssistantEvent`.
   */
  assistantStart(request: StartRun): Promise<RunSnapshot>
  /** Stops a run; it ends `canceled`. A finished run is left as it is. */
  assistantCancel(runId: string): Promise<void>
  /** The run as it is now, including its pending confirmation; `notFound` ten minutes after it ended. */
  assistantSnapshot(runId: string): Promise<RunSnapshot>
  /**
   * Answers the confirmation the run waits on. `conflict` when that request is no longer pending
   * (answered, timed out, canceled, or another request). The request id comes from the `confirm` event.
   */
  assistantRespond(
    runId: string,
    requestId: string,
    approved: boolean,
    options?: { runRuleNow?: boolean },
  ): Promise<void>
  /** Records the consent to send mail content to the connection the assistant would use now. The only way to set it. */
  assistantGrantConsent(purpose?: AssistantPurpose): Promise<AiConsent>
  /** Takes the consent back and stops every run that is going. */
  assistantRevokeConsent(): Promise<void>
  /** Run events in `seq` order: state, text, tool activity, confirmation requests, the end. */
  onAssistantEvent(listener: (event: AssistantEvent) => void): () => void
  /**
   * Saved chat conversations, newest first (kept on this device unless `assistant.saveHistory` is off).
   * `limit` is 1 to 100 (default 50); `cursor` is the previous page's `nextCursor`.
   */
  assistantListConversations(page?: { limit?: number; cursor?: string | null }): Promise<ConversationList>
  /** A saved conversation as turns that render like a live one; `notFound` when it is gone. */
  assistantGetConversation(conversationId: string): Promise<ConversationDetail>
  /** Deletes a conversation and stops the run that uses it, if any. `notFound` when it is gone. */
  assistantDeleteConversation(conversationId: string): Promise<void>
  /** Deletes every saved conversation and stops running chats. */
  assistantClearConversations(): Promise<void>
  /**
   * The newest summary kept on this device for an email whose body has not changed since, of any style and
   * language; `null` when there is none. Local data only, no consent needed. `bodyNotCached` when the body
   * is not downloaded, `notFound` outside the assistant's accounts, `assistantDisabled` when it is off.
   */
  assistantEmailSummary(emailId: string): Promise<CachedEmailSummary | null>
  /** Cached L2 AI-extracted action items for `emailId` merged with user states; `null` when absent or stale. */
  assistantEmailActionItems(emailId: string, timeZone?: string): Promise<CachedEmailActionItems | null>
  /** Deletes every kept email summary; resolves with how many there were. */
  assistantClearEmailSummaries(): Promise<number>
  // --- Writing help in the composer (ai-chat-ui.md 5.3). Composer windows and the inline composer, each for its own draft.
  /** Whether writing help can be offered: the assistant is on with a usable model, and whether consent was given. */
  composeAssistState(): Promise<ComposeAssistState>
  /** The same consent as `assistantGrantConsent`, from a composer. */
  composeAssistGrantConsent(): Promise<AiConsent>
  /** Starts a compose run for the draft; its events arrive on `onAssistantEvent` in the window that has the draft. */
  composeAssistStart(draftId: string, task: ComposeTask): Promise<RunSnapshot>
  /** Stops a compose run of this window's draft. */
  composeAssistCancel(runId: string): Promise<void>
  composeAssistSnapshot(runId: string): Promise<RunSnapshot>
  /** Saved conversations changed (a turn was saved, one was deleted, an account's were removed): refetch the list. */
  onAssistantConversationsChanged(listener: (changed: ConversationsChanged) => void): () => void

  // --- Updates (docs/architecture/updater.md). Main window only.
  /** The current update state, including whether this edition can install one. */
  getUpdateState(): Promise<UpdateSnapshot>
  /** Consumes the matching successful-install notice after displaying it. */
  acknowledgeUpdateInstalled(version: string): Promise<void>
  /** Checks the release manifest now; a failure comes back as a `failed` snapshot. */
  checkForUpdates(): Promise<UpdateSnapshot>
  /** Starts downloading the version that was found; progress arrives through `onUpdateState`. */
  downloadUpdate(): Promise<UpdateSnapshot>
  /** Stops a download in progress and returns to `available`. */
  cancelUpdate(): Promise<UpdateSnapshot>
  /** Quits gracefully, installs, and relaunches. Refused (`alreadySending`) while mail is being sent. */
  restartToUpdate(): Promise<UpdateSnapshot>
  /** Opens an app-provided or release-notes link in the system browser; the host accepts `https:` only. */
  openExternalLink(url: string): Promise<void>

  // --- Local MCP server (docs/contracts/mcp.md). Main window only.
  /** Current status of the local MCP server. */
  getMcpStatus(): Promise<McpStatus>
  /** Persists `mcp.enabled`, starts or stops the server, and returns the resulting status. */
  setMcpEnabled(enabled: boolean): Promise<McpStatus>
  /** Persists `mcp.allowTrash`, updates any running server, and returns the resulting status. */
  setMcpAllowTrash(allowTrash: boolean): Promise<McpStatus>
  /** Persists `mcp.readHtml`, updates any running server, and returns the resulting status. */
  setMcpReadHtml(readHtml: boolean): Promise<McpStatus>
  /** Persists `mcp.maxConnections` (4..=64), updates any running server, and returns the resulting status. */
  setMcpMaxConnections(maxConnections: number): Promise<McpStatus>
  /** Persists `mcp.excludedAccounts`, updates any running server, and returns the resulting status. */
  setMcpExcludedAccounts(excludedAccounts: string[]): Promise<McpStatus>
  /** Returns recent privacy-safe in-memory MCP tool activity entries (newest first). */
  getMcpActivity(): Promise<McpActivityEntry[]>
  /** Command and arguments for a client's `mcpServers` entry; `--discovery` is always among them. */
  getMcpClientConfig(): Promise<McpClientConfig>
  /** Lists host-owned client adapters and their configuration state, not live connections. */
  getMcpAgents(): Promise<McpAgent[]>
  /** Adds only MailX's entry. Replacing a conflicting entry requires an explicit choice. */
  setupMcpAgent(id: McpAgentId, replace?: boolean): Promise<McpSetupResult>
  /** Removes only the MailX entry recognized by the selected adapter. */
  removeMcpAgent(id: McpAgentId): Promise<McpSetupResult>
  /** Checks the bridge using initialize/tools/list without reading mail. */
  diagnoseMcp(): Promise<McpDiagnostic>
  /** Logs that an area of the interface failed to render; only its name is sent. */
  reportUiFailure(area: UiArea): Promise<void>
  /** Summarizes the diagnostic logs kept on this device; fields only, never metadata. */
  getDiagnosticsOverview(): Promise<DiagnosticsOverview>
  /** Exports the local diagnostic logs through the host's save dialog. */
  exportDiagnostics(): Promise<LocalSaveOutcome>
  /** Status changes: connections coming and going, start failures, stop. */
  onMcpStatus(listener: (status: McpStatus) => void): () => void
  /** Every change of the update state. */
  onUpdateState(listener: (snapshot: UpdateSnapshot) => void): () => void

  // --- End-to-End Encrypted Config Sync & Backup (docs/architecture/e2ee-sync.md) ---
  e2eeSyncStatus(): Promise<E2eeSyncStatus>
  e2eeSyncSaveConfig(request: E2eeSyncConfigInput): Promise<E2eeSyncStatus>
  e2eeSyncTestConnection(request: E2eeConnectionTestInput): Promise<E2eeConnectionTestResult>
  e2eeSyncSetupOrUnlock(request: E2eeSetupOrUnlockRequest): Promise<E2eeSetupOrUnlockOutcome>
  e2eeSyncRunNow(): Promise<E2eeSyncStatus>
  e2eeSyncRestoreFromRemote(): Promise<E2eeSyncStatus>
  e2eeSyncLock(): Promise<E2eeSyncStatus>
  e2eeSyncDisconnect(): Promise<E2eeSyncStatus>
  e2eeSyncChangePassphrase(request: E2eeChangePassphraseRequest): Promise<E2eeSyncStatus>
  /** Returns the vault key as a recovery phrase once the passphrase is confirmed. */
  e2eeSyncRecoveryKey(request: E2eeRecoveryKeyRequest): Promise<E2eeRecoveryKey>
  /** Sets a new passphrase from the recovery phrase, without the old one. */
  e2eeSyncResetPassphrase(request: E2eeResetPassphraseRequest): Promise<E2eeSyncStatus>
  e2eeSyncClearRemoteSecrets(): Promise<E2eeSyncStatus>
  onE2eeSync(listener: (changed: E2eeSyncChanged) => void): () => void
  /** Desktop native save dialog: exports an encrypted `.mailxbak` archive. */
  e2eeBackupExport(request: E2eeBackupExportRequest): Promise<LocalSaveOutcome>
  /** Desktop native open dialog: stages a `.mailxbak` file behind an opaque token. */
  e2eeBackupPick(): Promise<E2eePickedBackup | null>
  /** Decrypts a staged `.mailxbak` file and previews counts without writing local state. */
  e2eeBackupPreview(request: E2eeBackupPreviewRequest): Promise<E2eeMergePreview>
  /** Imports a staged `.mailxbak` file using the chosen merge strategy. */
  e2eeBackupImport(request: E2eeBackupImportRequest): Promise<E2eeBackupImportOutcome>
  /**
   * Saves the sync recovery phrase to a text file the user picks.
   * Takes the finished file text so the desktop host never re-reads the vault.
   */
  saveSyncRecoveryKey(text: string): Promise<LocalSaveOutcome>
}

/** An OS file drag over the window. `position` is in CSS pixels of the window; `null` once it left. */
export type FileDragEvent = {
  dropId: string
  phase: 'enter' | 'over' | 'drop' | 'leave'
  position: { x: number; y: number } | null
  /** Regular files that can be attached. */
  files: number
  /** Folders and other entries, which are left out. */
  folders: number
  /** Every file looks like an image the body can show. */
  images: boolean
}
export type AddDroppedRequest = { draftId: string; expectedRevision: number; dropId: string; placement: 'attachment' | 'inline' }
export type DroppedFilesAdded = { draft: Draft; inserted: InlineImage[]; attachedInstead: number }
export type ClipboardFilesAdded = { draft: Draft | null; inserted: InlineImage[]; folders: number }

export type NotificationOpen = { accountId: string; emailId: string | null; outboxId?: string | null }

export type BodyLinkIdentity = { emailId: string; index: number; documentToken: string }
export type BodyLinkKind = 'web' | 'mailto'
export type BodyLinkOpenOutcome = { mailto: string | null }
export type BodyLinkKindOutcome = { kind: BodyLinkKind }
export type BodyLinkRequest = BodyLinkIdentity & { url: string; requestId: string }
export type BodyLinks = { documentToken: string; links: { emailId: string; index: number; url: string }[] }

function isApiResult(value: unknown): value is ApiResult<unknown> {
  return typeof value === 'object' && value !== null && 'ok' in value && typeof (value as { ok: unknown }).ok === 'boolean'
}

/** Raw-body commands reject with the host's `AppError`; anything else is a transport failure. */
function rawFailure(cause: unknown): ClientFailure {
  if (typeof cause === 'object' && cause !== null && typeof (cause as { code?: unknown }).code === 'string') {
    const { code, message, field } = cause as { code: AppError['code']; message?: string; field?: string | null }
    return { code, message: message ?? '', field: field ?? null }
  }
  return clientFailure(null)
}

export function createDesktopClient(): MailxClient {
  const available = isTauri()
  async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
    if (!available) {
      throw new MailxClientError({ code: 'hostUnavailable', message: '请在 MailX 桌面应用中管理账号。', field: null })
    }
    let result: ApiResult<T>
    try {
      result = await invoke<ApiResult<T>>(command, args)
    } catch {
      throw new MailxClientError(clientFailure(null))
    }
    if (result.ok === false) throw new MailxClientError(result.error)
    return result.data
  }

  function subscribe<T>(event: string, listener: (payload: T) => void): () => void {
    if (!available) return () => undefined
    let disposed = false
    let unlisten: (() => void) | undefined
    getCurrentWebviewWindow()
      .listen<T>(event, (e) => { if (!disposed) listener(e.payload) })
      .then((stop) => (disposed ? stop() : (unlisten = stop)), () => undefined)
    return () => { disposed = true; unlisten?.() }
  }

  return {
    available,
    ...createCoreRpcMethods({ call, subscribe }),

    // --- Startup ---
    getStartupStatus: () => call<StartupStatus>('app_get_startup_status'),
    retryStartup: () => call<StartupStatus>('app_retry_startup'),

    // --- Provider Help & Desktop OAuth ---
    openProviderHelp: (providerId) => call<void>('accounts_open_provider_help', { providerId }),
    beginOAuthAccount: (request) => call<OAuthSessionHandle>('accounts_oauth_begin', { request }),
    finishOAuthAccount: (sessionId) => call<OAuthSignInResult>('accounts_oauth_finish', { request: { sessionId } }),
    confirmOAuthMailbox: (request) => call<OAuthSignInResult>('accounts_oauth_confirm_mailbox', { request }),
    createOAuthAccount: (request) => call<Account>('accounts_oauth_create', { request }),
    cancelOAuthAccount: (sessionId) => call<void>('accounts_oauth_cancel', { request: { sessionId } }),
    reauthorizeOAuthAccount: (request) => call<OAuthSessionHandle>('accounts_oauth_reauthorize', { request }),
    finishOAuthReauthorization: (sessionId) => call<Account>('accounts_oauth_reauthorize_finish', { request: { sessionId } }),

    // --- Local Import/Export & Attachments (OS dialogs) ---
    importLocalMessages: (folderId) => call<LocalImportReport | null>('local_import', { folderId }),
    exportLocalMessage: (emailId) => call<LocalSaveOutcome>('local_export_message', { emailId }),
    exportLocalFolder: (folderId) => call<LocalSaveOutcome>('local_export_folder', { folderId }),
    saveContactsVcardFile: (contactIds) => call<{ status: LocalSaveOutcome; count: number }>('contacts_save_vcard_file', contactIds ? { contactIds } : {}),
    saveContactsCsvFile: (contactIds) => call<{ status: LocalSaveOutcome; count: number }>('contacts_save_csv_file', contactIds ? { contactIds } : {}),
    copyVerificationCode: (emailId, recognitionId) => call<VerificationCodeCopyOutcome>('emails_copy_verification_code', { emailId, recognitionId }),
    undoVerificationCodeDelete: (batchId) => call<void>('emails_undo_verification_code_delete', { batchId }),
    saveAttachmentArchive: (emailId, attachmentIds, options) =>
      call<AttachmentSaveOutcome>('attachments_save', options?.prompt ? { emailId, attachmentIds, prompt: true } : { emailId, attachmentIds }),
    saveAttachment: (emailId, attachmentId, options) =>
      call<AttachmentSaveOutcome>('attachments_save', options?.prompt ? { emailId, attachmentId, prompt: true } : { emailId, attachmentId }),
    revealSavedAttachment: (token) => call<void>('attachments_reveal', { token }),
    openAttachment: (emailId, attachmentId, options) =>
      call<AttachmentOpenOutcome>('attachments_open', {
        emailId,
        attachmentId,
        confirm: Boolean(options?.confirm),
      }),
    openOpenPgpAttachment: (emailId, index, options) =>
      call<AttachmentOpenOutcome>('attachments_open', {
        emailId,
        decryptedIndex: index,
        confirm: Boolean(options?.confirm),
      }),
    copyAttachment: (emailId, attachmentId, options) =>
      call<AttachmentCopyOutcome>('attachments_copy', {
        emailId,
        attachmentId,
        confirm: Boolean(options?.confirm),
      }),
    copyOpenPgpAttachment: (emailId, index, options) =>
      call<AttachmentCopyOutcome>('attachments_copy', {
        emailId,
        decryptedIndex: index,
        confirm: Boolean(options?.confirm),
      }),
    async attachmentImagePreview(emailId, attachmentId) {
      if (!available) throw new MailxClientError({ code: 'hostUnavailable', message: '请在 MailX 桌面应用中管理账号。', field: null })
      try {
        return await invoke<ArrayBuffer>('attachments_preview_image', { emailId, attachmentId })
      } catch (cause) {
        throw new MailxClientError(rawFailure(cause))
      }
    },
    async bodyImagePreview({ emailId, documentToken, source }) {
      if (!available) throw new MailxClientError({ code: 'hostUnavailable', message: '请在 MailX 桌面应用中管理账号。', field: null })
      try {
        return await invoke<ArrayBuffer>('emails_preview_body_image', { emailId, documentToken, source })
      } catch (cause) {
        throw new MailxClientError(rawFailure(cause))
      }
    },
    hydrateBodyImage: ({ emailId, documentToken, source }) =>
      call<HydratedBodyImage>('emails_hydrate_body_image', { emailId, documentToken, source }),
    copyBodyImage: ({ emailId, documentToken, source }) => call<void>('emails_copy_body_image', { emailId, documentToken, source }),
    saveBodyImage: ({ emailId, documentToken, source }) => call<AttachmentSaveOutcome>('emails_save_body_image', { emailId, documentToken, source }),
    copyBodyImageUrl: ({ emailId, documentToken, index }) => call<void>('emails_copy_body_image_url', { emailId, documentToken, index }),
    copyText: (text) => call<void>('clipboard_write_text', { text }),

    // --- Desktop Event Transport & Body Sandbox ---
    // The desktop host delivers events over IPC with no resumable stream.
    onResync: () => () => undefined,
    onInboxBodiesCached: (listener) => subscribe<string[]>('mailx://inbox-bodies-cached', listener),
    prepareBody: (emailId, loadRemoteImages = false, translation, moveBatch) =>
      call('emails_prepare_body', moveBatch ? { emailId, moveBatch } : { emailId, loadRemoteImages, translation }),
    printEmails: (items) => call<PrintEmailsResult>('emails_print', { items }),
    releaseBody: (emailId, documentToken) => call('emails_release_body', { emailId, documentToken }),
    bodyDelivered: (emailId, documentToken) => call<boolean>('emails_body_delivered', { emailId, documentToken }),
    bodySubresourceStatus: (emailId, documentToken) => call<BodySubresourceStatus>('emails_body_subresource_status', { emailId, documentToken }),
    imageStatus: (emailId, documentToken) => call('emails_image_status', { emailId, documentToken }),
    retryImages: (emailId, documentToken) => call('emails_retry_images', { emailId, documentToken }),
    bodyLinks: (emailId, documentToken) => call('emails_body_links', { emailId, documentToken }),
    requestLink: ({ emailId, index, documentToken }) => call('links_request', { emailId, index, documentToken }),
    openLink: ({ emailId, index, documentToken, requestId }) => call('links_open', { emailId, index, documentToken, requestId }),
    copyLink: ({ emailId, index, documentToken }) => call('links_copy', { emailId, index, documentToken }),
    openContextLink: ({ emailId, index, documentToken }) => call('links_open_context', { emailId, index, documentToken }),
    linkKind: ({ emailId, index, documentToken }) => call('links_kind', { emailId, index, documentToken }),
    onLinkRequest: (listener) => subscribe<BodyLinkRequest>(HOST_EVENTS.linkRequest, listener),

    // --- Document Action Items & Native Calendar/Clipboard ---
    listDocumentActions: (emailId, documentToken) => call<DocumentActions>('mail_list_document_actions', { emailId, documentToken }),
    onActionItemRequest: (listener) => subscribe<BodyActionItemRequest>(HOST_EVENTS.actionItemRequest, listener),
    openActionItemCalendar: (input) => call<'saved' | 'cancelled'>('mail_open_action_item_calendar', { input }),
    saveActionItemIcs: (input) => call<'saved' | 'cancelled'>('mail_save_action_item_ics', { input }),
    copyActionItemText: (input) => call<void>('mail_copy_action_item_text', { input }),
    getActionItemCapabilities: () => call<NativeCalendarCapabilities>('mail_action_item_capabilities', {}),
    addActionItemNative: (input) => call<NativeAddOutcome>('mail_add_action_item_native', { input }),
    openCalendarPrivacySettings: (kind) => call<void>('mail_open_calendar_privacy_settings', { kind }),

    // --- OS Preferences, Notifications & Autostart ---
    listSystemFonts: () => call<SystemFont[]>('settings_list_system_fonts'),
    async onSettingsChanged(listener) {
      if (!available) return () => undefined
      return getCurrentWebviewWindow().listen<{ revision: number }>(HOST_EVENTS.settingsChanged, (event) => listener(event.payload))
    },
    pickDownloadDirectory: () => call<SettingsSnapshot | null>('settings_pick_download_directory'),
    clearDownloadDirectory: () => call<SettingsSnapshot>('settings_clear_download_directory'),
    getAutostart: () => call<AutostartSnapshot>('autostart_get'),
    setAutostart: (enabled) => call<AutostartSnapshot>('autostart_set', { enabled }),
    getDefaultMailClient: () => call<DefaultMailClientSnapshot>('default_mail_get'),
    setDefaultMailClient: () => call<DefaultMailClientSnapshot>('default_mail_set'),
    getStorageLocation: () => call<StorageLocationSnapshot>('storage_get_location'),
    pickStorageDirectory: () => call<StorageTargetInspection | null>('storage_pick_directory'),
    applyStorageLocation: (pickToken) => call<void>('storage_apply_location', { pickToken }),
    cancelStorageMigration: () => call<void>('storage_cancel_migration'),
    restoreDefaultStorageLocation: (mode) => call<void>('storage_restore_default', { mode }),
    cleanupPreviousStorageLocation: (dismissOnly) => call<StorageLocationSnapshot>('storage_cleanup_previous', { dismissOnly }),
    revealStorageDirectory: (target) => call<void>('storage_reveal_directory', { target }),
    repairStorageDatabase: () => call<DatabaseRepairReport>('storage_repair_database'),
    onStorageMigration: (listener) => subscribe<StorageMigrationProgress>('mailx://storage-migration', listener),
    testNotification: () => call<void>('notifications_test'),
    previewSound: (sound) => call<void>('notifications_preview_sound', { sound }),
    onNotificationOpen(listener, onReady) {
      if (!available) { onReady?.(); return () => undefined }
      let disposed = false
      let unlisten: (() => void) | undefined
      getCurrentWebviewWindow()
        .listen<NotificationOpen>('mailx://notification-open', (event) => { if (!disposed) listener(event.payload) })
        .then((stop) => {
          if (disposed) stop()
          else { unlisten = stop; onReady?.() }
        }, () => { if (!disposed) onReady?.() })
      return () => { disposed = true; unlisten?.() }
    },

    // --- Draft/Signature/Template Binary Files & Previews ---
    prepareDraftBody: (draftId, expectedRevision) => call('drafts_prepare_body', { draftId, expectedRevision }),
    addAttachments: (draftId, expectedRevision) => call<Draft | null>('attachments_add', { request: { draftId, expectedRevision } }),
    addDroppedAttachments: (request) => call<DroppedFilesAdded | null>('attachments_add_dropped', { request }),
    addClipboardAttachments: (draftId, expectedRevision) =>
      call<ClipboardFilesAdded | null>('attachments_add_clipboard', { request: { draftId, expectedRevision } }),
    async addAttachmentBytes(draftId, expectedRevision, fileName, bytes) {
      if (!available) throw new MailxClientError({ code: 'hostUnavailable', message: '请在 MailX 桌面应用中管理账号。', field: null })
      const headers = {
        'x-mailx-draft-id': draftId,
        'x-mailx-expected-revision': String(expectedRevision),
        'x-mailx-file-name': encodeURIComponent(fileName),
      }
      let result: unknown
      try {
        result = await invoke<unknown>('attachments_add_bytes', bytes, { headers })
      } catch (cause) {
        throw new MailxClientError(rawFailure(cause))
      }
      if (isApiResult(result)) {
        if (result.ok === false) throw new MailxClientError(result.error)
        return result.data as Draft
      }
      return result as Draft
    },
    addInlineImages: (draftId, expectedRevision) =>
      call<{ draft: Draft; inserted: InlineImage[] } | null>('inline_images_add', { request: { draftId, expectedRevision } }),
    async addInlineImageBytes(draftId, expectedRevision, fileName, bytes) {
      if (!available) throw new MailxClientError({ code: 'hostUnavailable', message: '请在 MailX 桌面应用中管理账号。', field: null })
      const headers = {
        'x-mailx-draft-id': draftId,
        'x-mailx-expected-revision': String(expectedRevision),
        'x-mailx-file-name': encodeURIComponent(fileName),
      }
      let result: unknown
      try {
        result = await invoke<unknown>('inline_images_add_bytes', bytes, { headers })
      } catch (cause) {
        throw new MailxClientError(rawFailure(cause))
      }
      if (isApiResult(result)) {
        if (result.ok === false) throw new MailxClientError(result.error)
        return result.data as { draft: Draft; inserted: InlineImage[] }
      }
      return result as { draft: Draft; inserted: InlineImage[] }
    },
    async inlineImagePreview(draftId, attachmentId) {
      if (!available) throw new MailxClientError({ code: 'hostUnavailable', message: '请在 MailX 桌面应用中管理账号。', field: null })
      try {
        return await invoke<ArrayBuffer>('inline_image_preview', { draftId, attachmentId })
      } catch (cause) {
        throw new MailxClientError(rawFailure(cause))
      }
    },
    saveOpenPgpAttachment: (emailId, index, options) =>
      call<AttachmentSaveOutcome>('attachments_save', options?.prompt ? { emailId, decryptedIndex: index, prompt: true } : { emailId, decryptedIndex: index }),
    prepareOpenPgpBody: (emailId) => call('openpgp_prepare_body', { emailId }),
    saveOpenPgpSecretKeyBackup: (request) => call<AttachmentSaveOutcome>('attachments_save', { openpgpBackup: request }),
    addSignatureImages: () => call<StagedSignatureImage[] | null>('signatures_add_image'),
    async addSignatureImageBytes(fileName, bytes) {
      if (!available) throw new MailxClientError({ code: 'hostUnavailable', message: '请在 MailX 桌面应用中管理账号。', field: null })
      const headers = { 'x-mailx-file-name': encodeURIComponent(fileName) }
      let result: unknown
      try {
        result = await invoke<unknown>('signatures_add_image_bytes', bytes, { headers })
      } catch (cause) {
        throw new MailxClientError(rawFailure(cause))
      }
      if (isApiResult(result)) {
        if (result.ok === false) throw new MailxClientError(result.error)
        return result.data as StagedSignatureImage
      }
      return result as StagedSignatureImage
    },
    async signatureImagePreview(signatureId, imageId) {
      if (!available) throw new MailxClientError({ code: 'hostUnavailable', message: '请在 MailX 桌面应用中管理账号。', field: null })
      try {
        return await invoke<ArrayBuffer>('signatures_image_preview', { signatureId, imageId })
      } catch (cause) {
        throw new MailxClientError(rawFailure(cause))
      }
    },
    addTemplateAttachments: () => call<StagedTemplateAttachment[] | null>('templates_add_attachments'),
    async templateImagePreview(templateId, imageId) {
      if (!available) throw new MailxClientError({ code: 'hostUnavailable', message: '请在 MailX 桌面应用中管理账号。', field: null })
      try {
        return await invoke<ArrayBuffer>('templates_image_preview', { templateId, imageId })
      } catch (cause) {
        throw new MailxClientError(rawFailure(cause))
      }
    },
    onFilesDropped: (listener) => subscribe<FileDragEvent>(HOST_EVENTS.filesDropped, listener),

    // --- Composer Window Lifecycle ---
    openComposer: (draftId, fresh = false, scheduledAt = null) => call<void>('composer_open', {
      draftId,
      ...(fresh ? { fresh } : {}),
      ...(scheduledAt ? { scheduledAt } : {}),
    }),
    focusComposer: (draftId) => call<boolean>('composer_focus', { draftId }),
    setInlineComposer: (draftId) => call<void>('composer_set_inline', { draftId }),
    closeComposer: (force = false, generation) => call<void>('composer_close', { force, generation: generation ?? null }),
    cancelComposerClose: (generation) => call<void>('composer_cancel_close', { generation }),
    onAppClosing: (listener) => subscribe<{ generation: number }>(HOST_EVENTS.appClosing, listener),
    onComposerCloseRequested: (listener) => subscribe<{ generation: number }>(HOST_EVENTS.composerCloseRequested, listener),
    onAppCloseCancelled: (listener) => subscribe<{ generation: number }>(HOST_EVENTS.appCloseCancelled, listener),

    // --- Desktop Updater & External Links ---
    getUpdateState: () => call<UpdateSnapshot>('updater_get_state'),
    acknowledgeUpdateInstalled: (version) => call<void>('updater_acknowledge_installed', { version }),
    checkForUpdates: () => call<UpdateSnapshot>('updater_check'),
    downloadUpdate: () => call<UpdateSnapshot>('updater_download'),
    cancelUpdate: () => call<UpdateSnapshot>('updater_cancel'),
    restartToUpdate: () => call<UpdateSnapshot>('updater_restart'),
    openExternalLink: (url) => call<void>('links_open_external', { url }),
    onUpdateState: (listener) => subscribe<UpdateSnapshot>(HOST_EVENTS.updater, listener),

    // --- Local MCP & UI Diagnostics ---
    getMcpStatus: () => call<McpStatus>('mcp_get_status'),
    setMcpEnabled: (enabled) => call<McpStatus>('mcp_set_enabled', { enabled }),
    setMcpAllowTrash: (allowTrash) => call<McpStatus>('mcp_set_allow_trash', { allowTrash }),
    setMcpReadHtml: (readHtml) => call<McpStatus>('mcp_set_read_html', { readHtml }),
    setMcpMaxConnections: (maxConnections) => call<McpStatus>('mcp_set_max_connections', { maxConnections }),
    setMcpExcludedAccounts: (excludedAccounts) => call<McpStatus>('mcp_set_excluded_accounts', { excludedAccounts }),
    getMcpActivity: () => call<McpActivityEntry[]>('mcp_get_activity'),
    getMcpClientConfig: () => call<McpClientConfig>('mcp_client_config'),
    getMcpAgents: () => call<McpAgent[]>('mcp_agents'),
    setupMcpAgent: (id, replace = false) => call<McpSetupResult>('mcp_agent_setup', { id, replace }),
    removeMcpAgent: (id) => call<McpSetupResult>('mcp_agent_remove', { id }),
    diagnoseMcp: () => call<McpDiagnostic>('mcp_diagnose'),
    reportUiFailure: (area) => call<void>('diagnostics_report_ui_failure', { area }),
    getDiagnosticsOverview: () => call<DiagnosticsOverview>('diagnostics_overview'),
    exportDiagnostics: () => call<LocalSaveOutcome>('diagnostics_export'),
    onMcpStatus: (listener) => subscribe<McpStatus>(HOST_EVENTS.mcp, listener),

    // --- Desktop Native Encrypted Backup Dialogs ---
    e2eeBackupExport: (request) => call<LocalSaveOutcome>('e2ee_backup_export', { request }),
    e2eeBackupPick: () => call<E2eePickedBackup | null>('e2ee_backup_pick'),
    e2eeBackupPreview: (request) => call<E2eeMergePreview>('e2ee_backup_preview', { request }),
    e2eeBackupImport: (request) => call<E2eeBackupImportOutcome>('e2ee_backup_import', { request }),
    saveSyncRecoveryKey: async (text) => {
      const outcome = await call<AttachmentSaveOutcome>('attachments_save', {
        syncRecoveryKeyText: text,
      })
      return outcome.status === 'saved' ? 'saved' : 'cancelled'
    },
  }
}

export async function createAppClient(): Promise<MailxClient> {
  if (isTauri()) {
    return createDesktopClient()
  }
  const { createHttpClient } = await import('./http-client')
  return createHttpClient()
}
