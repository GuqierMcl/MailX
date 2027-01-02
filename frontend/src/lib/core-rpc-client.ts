import type {
  Account,
  AccountBackfillTask,
  AccountConnectionVerification,
  AccountCustomIconData,
  AccountFolderRoles,
  AccountRemoval,
  AccountSyncState,
  ActionItemExportInput,
  ActionItemStatus,
  AiCatalog,
  AiConsent,
  AiContactSignatureResult,
  AiMailRuleDraftRequest,
  AiMailRuleDraftResult,
  AiModel,
  AiModelRef,
  AiProviderIcon,
  AiState,
  AiTestResult,
  AppError,
  ApplyDraftSignatureRequest,
  ApplyDraftTemplateRequest,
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
  AssistantEvent,
  AssistantPurpose,
  AttachmentPolicy,
  AvatarImage,
  BackfillControlAction,
  BodyDownloadProgress,
  CachedEmailActionItems,
  CachedEmailSummary,
  ComposeAssistState,
  ComposeTask,
  CollectedContact,
  CollectedContactSort,
  ConnectionInput,
  Contact,
  ContactAggregation,
  ContactGroup,
  ContactInteractionStats,
  ContactSenderPreview,
  ContactSuggestion,
  CorrespondentAttachmentsPage,
  CsvExportResult,
  CsvImportResult,
  ConversationDetail,
  ConversationList,
  ConversationPage,
  ConversationsChanged,
  CreateAccountRequest,
  CreateDraftFromRequest,
  CreateDraftRequest,
  CreateMailTagRequest,
  CreateOAuthTokenAccountRequest,
  CreatedOAuthTokenAccount,
  DeleteFolderStrategy,
  DetectedActionItem,
  DiscoverEwsSettings,
  Draft,
  DraftChanged,
  DraftConnectionVerification,
  DraftSummary,
  E2eeChangePassphraseRequest,
  E2eeConnectionTestInput,
  E2eeConnectionTestResult,
  E2eeRecoveryKey,
  E2eeRecoveryKeyRequest,
  E2eeResetPassphraseRequest,
  E2eeSetupOrUnlockOutcome,
  E2eeSetupOrUnlockRequest,
  E2eeSyncChanged,
  E2eeSyncConfigInput,
  E2eeSyncStatus,
  EmailContextSnapshot,
  EmailDeletion,
  EmailDetail,
  EmailHeaderInsights,
  EmailListQuery,
  EmailMove,
  MoveBatchQuery,
  MoveBatchPage,
  MoveDetailQuery,
  MoveDetailPage,
  MoveBatchKey,
  MoveOriginal,
  SaveMoveOriginal,
  DiscardMoveFlag,
  EmailPage,
  EmailPreviews,
  EmailSelection,
  EwsSettingsDiscovery,
  ExtractedContactProfile,
  FlagBatchOutcome,
  FlagWriteBack,
  Folder,
  FolderBackupOutcome,
  FolderDeletion,
  FolderEmptyOutcome,
  FolderExportOutcome,
  FolderOfflineEstimate,
  FolderOfflineStatus,
  FolderPreferencePatch,
  FolderRole,
  FolderTransferProgress,
  IdentitySmtpTarget,
  IdentitySuggestion,
  LocalFolderDeletion,
  LocalFolderSave,
  CreateMailCategoryRequest,
  ListMailCategoriesRequest,
  MailCategory,
  MailCategoryDef,
  RestoreEmailsCategoryRequest,
  SetEmailsCategoryOutcome,
  SetEmailsCategoryRequest,
  UpdateMailCategoryRequest,
  MailOverview,
  MailOverviewQuery,
  MailStateChanged,
  MailTag,
  MailRule,
  MailRulePreview,
  MailRuleRunOutcome,
  UpsertMailRuleRequest,
  RunMailRuleRequest,
  OfflineDownload,
  OfflineStorageSummary,
  MarkReadScope,
  MarkScopeReadOutcome,
  MessagesDeleted,
  MessagesMoved,
  NetworkProxyPasswordState,
  NetworkRouteTestInput,
  NetworkRouteTestResult,
  OAuthTokenVerificationResult,
  OutboxChanged,
  OutboxItem,
  ProtocolVerification,
  QueueSendRequest,
  ReauthorizeOAuthTokenAccount,
  RemoveAccountRequest,
  RemoveAttachmentRequest,
  ResolveUnknownRequest,
  RunSnapshot,
  SaveAiConnection,
  SaveAiModel,
  SaveIdentityRequest,
  SaveIdentitySmtpRequest,
  SavePrimaryIdentityRequest,
  SaveSignatureRequest,
  SaveTemplateFromDraftRequest,
  SaveTemplateRequest,
  SavedAiConnection,
  SavedContactAggregation,
  SenderIdentity,
  SenderRuleState,
  SenderRulesSnapshot,
  SentCopiesChanged,
  ServiceRoute,
  SetAsideOutcome,
  SetAccountSignatureRequest,
  SetAccountTemplateRequest,
  SetDefaultIdentityRequest,
  SetDefaultSignatureRequest,
  SetDefaultTemplateRequest,
  SetEmailTagsOutcome,
  SetEmailTagsRequest,
  SettingsPatch,
  SettingsSnapshot,
  SignaturesState,
  SnoozeDue,
  SnoozeOutcome,
  RemindersDue,
  RemindersSnapshot,
  StartRun,
  TemplatesState,
  TranslationCacheStats,
  TranslationKeyState,
  TranslationProviderId,
  TranslationProxyPasswordState,
  TranslationStatus,
  TranslationTest,
  UpdateAccountRouteRequest,
  UpdateConnectionRequest,
  UpdateDraftRequest,
  UpdateMailTagRequest,
  SetAccountIconRequest,
  UpdateProfileRequest,
  UpsertContactGroupInput,
  UpsertContactInput,
  VerifyOAuthTokenAccount,
  MergeContactsInput,
  OrganizationPeer,
  VcardExportResult,
  VcardImportResult,
  VerificationCodeCopyOutcome,
  VerificationCodeStatus,
  DeleteOpenPgpKeyRequest,
  GenerateOpenPgpKeyRequest,
  ImportOpenPgpKeysRequest,
  LookupOpenPgpKeyRequest,
  OpenPgpComposeStatus,
  OpenPgpComposeStatusRequest,
  OpenPgpGenerateResult,
  OpenPgpImportPreview,
  OpenPgpImportResult,
  OpenPgpKeySource,
  OpenPgpLookupResult,
  OpenPgpMessageResult,
  OpenPgpState,
  RevokeOpenPgpKeyRequest,
  SetOpenPgpExpiryRequest,
  SetOpenPgpSenderDefaultsRequest,
  SetOpenPgpSenderKeyRequest,
} from '../generated/accounts'
import { RandomSourceUnavailable, randomUuid } from './uuid'

export type ClientFailure = AppError | {
  code: 'hostUnavailable' | 'transport'
  message: string
  field: null
}

export class MailxClientError extends Error {
  readonly failure: ClientFailure

  constructor(failure: ClientFailure) {
    super(failure.message)
    this.name = 'MailxClientError'
    this.failure = failure
  }
}

export function clientFailure(error: unknown): ClientFailure {
  if (error instanceof MailxClientError) return error.failure
  if (error instanceof RandomSourceUnavailable) return error
  // Never display raw IPC exceptions: they may contain host paths or input values.
  return { code: 'transport', message: '与桌面应用的通信中断，请重新加载配置后重试。', field: null }
}

/** The machine-readable code of a failure, for deciding what to do rather than what to say. */
export function clientFailureCode(error: unknown): ClientFailure['code'] {
  return clientFailure(error).code
}

/** Host events (`mailx://...`) that the clients subscribe to. */
export const HOST_EVENTS = {
  backfill: 'mailx://backfill',
  outbox: 'mailx://outbox',
  sentCopies: 'mailx://sent-copies',
  drafts: 'mailx://drafts',
  appClosing: 'mailx://app-closing',
  appCloseCancelled: 'mailx://app-close-cancelled',
  composerCloseRequested: 'mailx://composer-close-requested',
  filesDropped: 'composer://files-dropped',
  settingsChanged: 'mailx://settings-changed',
  signaturesChanged: 'mailx://signatures-changed',
  identitiesChanged: 'mailx://identities-changed',
  templatesChanged: 'mailx://templates-changed',
  updater: 'mailx://updater-state',
  mcp: 'mailx://mcp-status-changed',
  assistant: 'mailx://assistant',
  assistantConversations: 'mailx://assistant-conversations',
  /** The event stream resumed after a gap; cached state may be stale. */
  resync: 'mailx://resync',
  syncState: 'mailx://sync-state',
  accountRemoved: 'mailx://account-removed',
  flags: 'mailx://flags',
  verificationCodeCopied: 'mailx://verification-code-copied',
  verificationCodeChanged: 'mailx://verification-code-changed',
  snoozeDue: 'mailx://snooze-due',
  remindersDue: 'mailx://reminders-due',
  mailStateChanged: 'mailx://mail-state-changed',
  deletions: 'mailx://deletions',
  moves: 'mailx://moves',
  emailPreviews: 'mailx://email-previews',
  bodyDownloadProgress: 'mailx://body-download-progress',
  offlineDownload: 'mailx://offline-download',
  folderTransfer: 'mailx://folder-transfer',
  linkRequest: 'mailx://link-request',
  actionItemRequest: 'mailx://action-item-request',
  e2eeSync: 'mailx://e2ee-sync',
} as const

/** Transport abstraction shared by Desktop (Tauri IPC), Web (HTTP/SSE), and future Mobile (FFI). */
export interface RpcTransport {
  call<T>(command: string, args?: Record<string, unknown>, signal?: AbortSignal): Promise<T>
  subscribe<T>(event: string, listener: (payload: T) => void): () => void
}

function abortError(): Error {
  if (typeof globalThis.DOMException === 'function') {
    return new globalThis.DOMException('Aborted', 'AbortError')
  }
  const error = new Error('Aborted')
  error.name = 'AbortError'
  return error
}

/**
 * Creates all host-agnostic domain RPC methods and core event subscriptions
 * backed by `mailx-host-rpc` (`SHARED_RPC_COMMANDS`).
 *
 * Kept strictly free of DOM, browser, and Tauri imports so it can be shared
 * across Desktop, Web, and React Native hosts.
 */
export function createCoreRpcMethods({ call, subscribe }: RpcTransport, createVerificationId = randomUuid) {
  async function withSavedVerificationCancel<T>(
    accountId: string,
    signal: AbortSignal | undefined,
    run: (verificationId: string, activeSignal?: AbortSignal) => Promise<T>,
  ): Promise<T> {
    if (signal?.aborted) throw abortError()
    const verificationId = createVerificationId()
    const abort = () => {
      void call<void>('accounts_cancel_verification', {
        request: { accountId, verificationId },
      }).catch(() => undefined)
    }
    signal?.addEventListener('abort', abort, { once: true })
    try {
      const result = await run(verificationId, signal)
      if (signal?.aborted) throw abortError()
      return result
    } finally {
      signal?.removeEventListener('abort', abort)
    }
  }

  return {
    // --- Accounts ---
    listAccounts: () => call<Account[]>('accounts_list'),
    getAccount: (accountId: string) => call<Account>('accounts_get', { accountId }),
    discoverEwsSettings: (request: DiscoverEwsSettings) =>
      call<EwsSettingsDiscovery>('accounts_discover_ews_settings', { request }),
    verifyOAuthTokenAccount: (request: VerifyOAuthTokenAccount) =>
      call<OAuthTokenVerificationResult>('accounts_oauth_token_verify', { request }),
    createOAuthTokenAccount: (request: CreateOAuthTokenAccountRequest) =>
      call<CreatedOAuthTokenAccount>('accounts_oauth_token_create', { request }),
    reauthorizeOAuthTokenAccount: (request: ReauthorizeOAuthTokenAccount) =>
      call<CreatedOAuthTokenAccount>('accounts_oauth_token_reauthorize', { request }),
    verifyAccountConnection: (accountId: string, expectedRevision: number, signal?: AbortSignal) =>
      withSavedVerificationCancel(accountId, signal, (verificationId, activeSignal) =>
        call<AccountConnectionVerification>(
          'accounts_verify_connection',
          { request: { accountId, expectedRevision, verificationId } },
          activeSignal,
        ),
      ),
    async verifyDraftConnection(connection: ConnectionInput, signal?: AbortSignal): Promise<DraftConnectionVerification> {
      if (signal?.aborted) throw abortError()
      const verificationId = createVerificationId()
      const abort = () => {
        void call<void>('accounts_cancel_draft_verification', {
          request: { verificationId },
        }).catch(() => undefined)
      }
      signal?.addEventListener('abort', abort, { once: true })
      try {
        const result = await call<DraftConnectionVerification>(
          'accounts_verify_draft_connection',
          { request: { verificationId, connection } },
          signal,
        )
        if (signal?.aborted) throw abortError()
        if (result.verificationId !== verificationId) {
          throw new MailxClientError(clientFailure(null))
        }
        return result
      } finally {
        signal?.removeEventListener('abort', abort)
      }
    },
    createAccount: (request: CreateAccountRequest) => call<Account>('accounts_create', { request }),
    updateConnection: (request: UpdateConnectionRequest) => call<Account>('accounts_update_connection', { request }),
    updateProfile: (request: UpdateProfileRequest) => call<Account>('accounts_update_profile', { request }),
    setAccountIcon: (request: SetAccountIconRequest) => call<Account>('accounts_set_icon', { request }),
    getAccountIcon: (accountId: string) => call<AccountCustomIconData | null>('accounts_get_icon', { accountId }),
    updateAccountRoute: (request: UpdateAccountRouteRequest) => call<Account>('accounts_update_route', { request }),
    removeAccount: (request: RemoveAccountRequest) => call<AccountRemoval>('accounts_remove', { request }),
    onAccountRemoved: (listener: (removal: AccountRemoval) => void) =>
      subscribe<AccountRemoval>(HOST_EVENTS.accountRemoved, listener),

    // --- Folders ---
    listFolders: (accountId: string) => call<Folder[]>('folders_list', { accountId }),
    createFolder: (accountId: string, name: string, parentId: string | null = null) =>
      call<Folder>('folders_create', { accountId, name, parentId }),
    renameFolder: (folderId: string, name: string) =>
      call<Folder>('folders_rename', { folderId, name }),
    deleteFolder: (folderId: string, strategy: DeleteFolderStrategy) =>
      call<FolderDeletion>('folders_delete', { folderId, strategy }),
    emptyFolder: (folderId: string) =>
      call<FolderEmptyOutcome>('folders_empty', { folderId }),
    getFolderRoleOverrides: (accountId: string) =>
      call<AccountFolderRoles>('folders_role_overrides_get', { accountId }),
    setFolderRoleOverride: (accountId: string, role: FolderRole, folderId: string | null = null) =>
      call<AccountFolderRoles>('folders_role_overrides_set', { accountId, role, folderId }),
    setFolderPreferences: (patch: FolderPreferencePatch) =>
      call<Folder>('folders_preferences_set', patch),
    listFolderOfflineStatus: () =>
      call<FolderOfflineStatus[]>('folders_offline_status'),
    estimateFolderOffline: (folderId: string) =>
      call<FolderOfflineEstimate>('folders_offline_estimate', { folderId }),
    downloadFolderOffline: (folderId: string) =>
      call<FolderOfflineEstimate>('folders_offline_download', { folderId }),
    retryAccountOffline: (accountId: string) =>
      call<FolderOfflineStatus[]>('folders_offline_retry', { accountId }),
    clearFolderOfflineCache: (folderId: string) =>
      call<Folder>('folders_offline_clear', { folderId }),
    clearAllOfflineCache: () =>
      call<OfflineStorageSummary>('folders_offline_clear_all'),
    getOfflineStorage: () =>
      call<OfflineStorageSummary>('folders_offline_storage'),
    onOfflineDownload: (listener: (progress: OfflineDownload) => void) =>
      subscribe<OfflineDownload>(HOST_EVENTS.offlineDownload, listener),
    exportFolderMbox: (folderId: string, jobId?: string) =>
      call<FolderExportOutcome>('folders_export_mbox', jobId ? { folderId, jobId } : { folderId }),
    backupFolderToLocal: (folderId: string, jobId?: string) =>
      call<FolderBackupOutcome>('folders_backup_to_local', jobId ? { folderId, jobId } : { folderId }),
    cancelFolderTransfer: (jobId: string) =>
      call<boolean>('folders_transfer_cancel', { jobId }),
    onFolderTransfer: (listener: (progress: FolderTransferProgress) => void) =>
      subscribe<FolderTransferProgress>(HOST_EVENTS.folderTransfer, listener),
    reorderPinnedFolders: (folderIds: string[]) =>
      call<void>('folders_pinned_reorder', { folderIds }),
    reorderFolders: (accountId: string, parentId: string | null, folderIds: string[]) =>
      call<void>('folders_reorder', { accountId, parentId, folderIds }),
    resetFolderOrder: (accountId: string, parentId: string | null = null) =>
      call<void>('folders_order_reset', { accountId, parentId }),
    createLocalFolder: (name: string, parentId: string | null = null) =>
      call<Folder>('folders_create_local', { name, parentId }),
    renameLocalFolder: (folderId: string, name: string) =>
      call<Folder>('folders_rename_local', { folderId, name }),
    deleteLocalFolder: (folderId: string) =>
      call<LocalFolderDeletion>('folders_delete_local', { folderId }),
    saveEmailsToLocal: (emailIds: string[], targetFolderId: string, deleteOriginal: boolean) =>
      call<LocalFolderSave>('emails_save_to_local', { emailIds, targetFolderId, deleteOriginal }),
    undoLocalImport: (batchId: string) => call<number>('local_import_undo', { batchId }),

    // --- Sync ---
    listSyncStates: () => call<AccountSyncState[]>('sync_states'),
    refreshSync: (accountId: string) => call<void>('sync_refresh', { accountId }),
    listBackfillTasks: () => call<AccountBackfillTask[]>('sync_backfill_tasks'),
    loadOlderFolder: (folderId: string) => call<AccountBackfillTask[]>('sync_load_older_folder', { folderId }),
    controlBackfill: (accountId: string, action: BackfillControlAction) =>
      call<AccountBackfillTask[]>('sync_control_backfill', { accountId, action }),
    focusSyncFolder: (folderId: string | null) =>
      call<boolean>('sync_focus_folder', { folderId }),
    notifyNetworkOnline: () => call<void>('sync_network_online'),
    onBackfill: (listener: (tasks: AccountBackfillTask[]) => void) =>
      subscribe<AccountBackfillTask[]>(HOST_EVENTS.backfill, listener),
    onSyncState: (listener: (state: AccountSyncState) => void) =>
      subscribe<AccountSyncState>(HOST_EVENTS.syncState, listener),

    // --- Emails & Flags ---
    listEmails: (query: EmailListQuery) => call<EmailPage>('emails_list', { query }),
    getMailOverview: (query: MailOverviewQuery) => call<MailOverview>('emails_overview', { query }),
    getEmail: (emailId: string) => call<EmailDetail>('emails_get', { emailId }),
    getConversation: (emailId: string) => call<ConversationPage>('emails_get_conversation', { emailId }),
    getEmailHeaderInsights: (emailId: string) =>
      call<EmailHeaderInsights>('emails_header_insights', { emailId }),
    fetchBody: (emailId: string, options?: { force?: boolean }) =>
      call<EmailDetail>('emails_fetch_body', options?.force ? { emailId, force: true } : { emailId }),
    requestPreviews: (emailIds: string[]) => call<void>('emails_request_previews', { emailIds }),
    warmBodySession: (emailId: string) => call<void>('emails_warm_body_session', { emailId }),
    onEmailPreviews: (listener: (previews: EmailPreviews) => void) =>
      subscribe<EmailPreviews>(HOST_EVENTS.emailPreviews, listener),
    setFlag: (emailId: string, flag: 'read' | 'starred', wanted: boolean) =>
      call<'unchanged' | 'queued' | 'localOnly'>('emails_set_flag', { emailId, flag, wanted }),
    onFlagWriteBack: (listener: (written: FlagWriteBack) => void) =>
      subscribe<FlagWriteBack>(HOST_EVENTS.flags, listener),
    deleteEmails: (emailIds: string[], confirmedPermanent: boolean, partial = false) =>
      call<EmailDeletion>('emails_delete', { emailIds, confirmedPermanent, partial }),
    undoDelete: (batchId: string) => call<void>('emails_undo_delete', { batchId }),
    moveEmails: (emailIds: string[], targetFolderId: string, partial = false) =>
      call<EmailMove>('emails_move', { emailIds, targetFolderId, partial }),
    undoMove: (batchId: string) => call<void>('emails_undo_move', { batchId }),
    moveBatches: (request: MoveBatchQuery) => call<MoveBatchPage>('emails_move_batches', { request }),
    moveDetails: (request: MoveDetailQuery) => call<MoveDetailPage>('emails_move_details', { request }),
    claimMoveNotice: (request: MoveBatchKey) => call<boolean>('emails_claim_move_notice', { request }),
    recheckMove: (request: MoveOriginal) => call<boolean>('emails_recheck_move', { request }),
    saveMoveOriginal: (request: SaveMoveOriginal) => call<string | null>('emails_save_move_original', { request }),
    discardMoveFlag: (request: DiscardMoveFlag) => call<boolean>('emails_discard_move_flag', { request }),
    clearMovePin: (request: MoveOriginal) => call<boolean>('emails_clear_move_pin', { request }),
    getVerificationCode: (emailId: string, allowFetch: boolean) =>
      call<VerificationCodeStatus>('emails_verification_code_status', { emailId, allowFetch }),
    onVerificationCodeCopied: (listener: (outcome: VerificationCodeCopyOutcome) => void) =>
      subscribe<VerificationCodeCopyOutcome>(HOST_EVENTS.verificationCodeCopied, listener),
    onVerificationCodeChanged: (listener: (change: { emailIds: string[] }) => void) =>
      subscribe<{ emailIds: string[] }>(HOST_EVENTS.verificationCodeChanged, listener),
    archiveEmails: (emailIds: string[], partial = false) =>
      call<ArchiveOutcome>('emails_archive', { emailIds, partial }),
    archiveInboxCategory: (request: ArchiveInboxCategoryRequest) =>
      call<ArchiveOutcome>('emails_archive_category', { ...request }),
    migrateLocalArchives: (
      scope?: string | { accountId?: string | null; accountIds?: string[] | null } | null,
    ) => {
      if (scope && typeof scope === 'object') {
        if (scope.accountIds !== undefined) {
          return call<MigrateLocalArchivesOutcome>('emails_migrate_local_archives', { accountIds: scope.accountIds })
        }
        return call<MigrateLocalArchivesOutcome>('emails_migrate_local_archives', { accountId: scope.accountId ?? null })
      }
      return call<MigrateLocalArchivesOutcome>('emails_migrate_local_archives', { accountId: scope ?? null })
    },
    listSubscriptions: (request: ListSubscriptionsRequest = {}) =>
      call<SubscriptionSummary[]>('subscriptions_list', { request }),
    unsubscribeOneClick: (request: OneClickUnsubscribeRequest) =>
      call<OneClickUnsubscribeOutcome>('subscriptions_unsubscribe_one_click', { request }),
    setSubscriptionState: (request: SetSubscriptionStateRequest) =>
      call<void>('subscriptions_set_state', { request }),
    cleanupSubscriptions: (request: CleanupSubscriptionsRequest) =>
      call<SubscriptionCleanupOutcome>('subscriptions_cleanup', { request }),
    unarchiveEmails: (emailIds: string[], partial = false) =>
      call<ArchiveOutcome>('emails_unarchive', { emailIds, partial }),
    undoArchive: (undoToken: string) => call<void>('emails_undo_archive', { undoToken }),
    setAsideEmails: (emailIds: string[], partial = false) =>
      call<SetAsideOutcome>('emails_set_aside', { emailIds, partial }),
    unsetAsideEmails: (emailIds: string[], partial = false) =>
      call<SetAsideOutcome>('emails_unset_aside', { emailIds, partial }),
    undoSetAside: (undoToken: string) => call<void>('emails_undo_set_aside', { undoToken }),
    snoozeEmails: (emailIds: string[], snoozedUntil: string, partial = false) =>
      call<SnoozeOutcome>('emails_snooze', { emailIds, snoozedUntil, partial }),
    unsnoozeEmails: (emailIds: string[], partial = false) =>
      call<SnoozeOutcome>('emails_unsnooze', { emailIds, partial }),
    undoSnooze: (undoToken: string) => call<void>('emails_undo_snooze', { undoToken }),
    acknowledgeSnooze: (emailIds: string[]) => call<void>('emails_acknowledge_snooze', { emailIds }),
    watchReplyEmails: (emailIds: string[], dueAt: string, partial = false) =>
      call<SnoozeOutcome>('emails_watch_reply', { emailIds, dueAt, partial }),
    unwatchReplyEmails: (emailIds: string[], partial = false) =>
      call<SnoozeOutcome>('emails_unwatch_reply', { emailIds, partial }),
    undoWatchReply: (undoToken: string) => call<void>('emails_undo_watch_reply', { undoToken }),
    listReminders: (accountIds?: string[] | null) =>
      accountIds == null
        ? call<RemindersSnapshot>('reminders_list', {})
        : call<RemindersSnapshot>('reminders_list', { accountIds }),
    dismissReminders: (request: { reminderIds?: string[]; emailIds?: string[] }) =>
      call<void>('reminders_dismiss', {
        reminderIds: request.reminderIds ?? [],
        emailIds: request.emailIds ?? [],
      }),
    snoozeReminder: (reminderId: string, dueAt: string) =>
      call<void>('reminders_snooze', { reminderId, dueAt }),
    setReplyDismissed: (emailIds: string[], dismissed: boolean) => call<void>('emails_set_reply_dismissed', { emailIds, dismissed }),
    setFlags: (emailIds: string[], flag: 'read' | 'starred', wanted: boolean) =>
      call<FlagBatchOutcome>('emails_set_flags', { emailIds, flag, wanted }),
    setEmailTags: (request: SetEmailTagsRequest, partial = false) =>
      call<SetEmailTagsOutcome>('emails_set_tags', { ...request, partial }),
    setEmailsCategory: (request: SetEmailsCategoryRequest) =>
      call<SetEmailsCategoryOutcome>('emails_set_category', { request }),
    restoreEmailsCategory: (request: RestoreEmailsCategoryRequest) =>
      call<void>('emails_restore_category', { request }),
    markScopeRead: (scope: MarkReadScope, accountIds?: string[] | null) => call<MarkScopeReadOutcome>('emails_mark_scope_read', accountIds == null ? { scope } : { scope, accountIds }),
    selectEmails: (query: EmailListQuery) => call<EmailSelection>('emails_select', { query }),
    listMailCategories: (request?: ListMailCategoriesRequest) =>
      request && (request.accountId !== undefined || request.accountIds !== undefined)
        ? call<MailCategoryDef[]>('categories_list', request as Record<string, unknown>)
        : call<MailCategoryDef[]>('categories_list'),
    createMailCategory: (request: CreateMailCategoryRequest) =>
      call<MailCategoryDef>('categories_create', { request }),
    updateMailCategory: (request: UpdateMailCategoryRequest) =>
      call<MailCategoryDef>('categories_update', { request }),
    deleteMailCategory: (id: string) => call<void>('categories_delete', { id }),
    reorderMailCategories: (categoryIds: MailCategory[]) =>
      call<MailCategoryDef[]>('categories_reorder', { request: { categoryIds } }),
    listMailTags: (accountIds?: string[] | null) => accountIds == null ? call<MailTag[]>('tags_list') : call<MailTag[]>('tags_list', { accountIds }),
    createMailTag: (request: CreateMailTagRequest) => call<MailTag>('tags_create', { request }),
    updateMailTag: (request: UpdateMailTagRequest) => call<MailTag>('tags_update', { request }),
    deleteMailTag: (id: string) => call<void>('tags_delete', { id }),
    reorderMailTags: (tagIds: string[]) => call<MailTag[]>('tags_reorder', { request: { tagIds } }),
    listMailRules: () => call<MailRule[]>('rules_list'),
    upsertMailRule: (request: UpsertMailRuleRequest) => call<MailRule>('rules_upsert', { request }),
    deleteMailRule: (id: string) => call<boolean>('rules_delete', { id }),
    reorderMailRules: (ruleIds: string[]) => call<MailRule[]>('rules_reorder', { request: { ruleIds } }),
    previewMailRule: (request: RunMailRuleRequest) => call<MailRulePreview>('rules_preview', { request }),
    runMailRule: (request: RunMailRuleRequest) => call<MailRuleRunOutcome>('rules_run', { request }),
    generateMailRuleDraft: (request: AiMailRuleDraftRequest) =>
      call<AiMailRuleDraftResult>('rules_ai_draft', { request }),
    getAvatar: (accountId: string, address: string) =>
      call<AvatarImage | null>('avatars_get', { accountId, address }),
    clearImageCache: () => call<void>('image_cache_clear'),
    onSnoozeDue: (listener: (due: SnoozeDue) => void) =>
      subscribe<SnoozeDue>(HOST_EVENTS.snoozeDue, listener),
    onRemindersDue: (listener: (due: RemindersDue) => void) =>
      subscribe<RemindersDue>(HOST_EVENTS.remindersDue, listener),
    onMailStateChanged: (listener: (change: MailStateChanged) => void) =>
      subscribe<MailStateChanged>(HOST_EVENTS.mailStateChanged, listener),
    onBodyDownloadProgress: (listener: (progress: BodyDownloadProgress) => void) =>
      subscribe<BodyDownloadProgress>(HOST_EVENTS.bodyDownloadProgress, listener),
    onDeletions: (listener: (deleted: MessagesDeleted) => void) =>
      subscribe<MessagesDeleted>(HOST_EVENTS.deletions, listener),
    onMoves: (listener: (moved: MessagesMoved) => void) =>
      subscribe<MessagesMoved>(HOST_EVENTS.moves, listener),

    // --- Contacts & Sender Rules ---
    listContacts: () => call<Contact[]>('contacts_list'),
    upsertContact: (request: UpsertContactInput) => call<Contact>('contacts_upsert', { request }),
    deleteContact: (id: string) => call<boolean>('contacts_delete', { id }),
    listContactGroups: () => call<ContactGroup[]>('contacts_list_groups'),
    upsertContactGroup: (request: UpsertContactGroupInput) =>
      call<ContactGroup>('contacts_upsert_group', { request }),
    deleteContactGroup: (id: string) => call<boolean>('contacts_delete_group', { id }),
    listCollectedContacts: (options?: {
      query?: string
      limit?: number
      includeSaved?: boolean
      sort?: CollectedContactSort
    }) =>
      call<CollectedContact[]>('contacts_list_collected', {
        ...(options?.query !== undefined ? { query: options.query } : {}),
        ...(options?.limit !== undefined ? { limit: options.limit } : {}),
        ...(options?.includeSaved !== undefined ? { includeSaved: options.includeSaved } : {}),
        ...(options?.sort !== undefined ? { sort: options.sort } : {}),
      }),
    listSuppressedSuggestions: () => call<string[]>('contacts_list_suppressions'),
    setSuggestionSuppression: (address: string, suppressed: boolean) =>
      call<void>('contacts_set_suppression', { address, suppressed }),
    importContactsVcard: (vcardText: string) =>
      call<VcardImportResult>('contacts_import_vcard', { vcardText }),
    exportContactsVcard: (contactIds?: string[]) =>
      call<VcardExportResult>(
        'contacts_export_vcard',
        contactIds === undefined ? {} : { contactIds },
      ),
    mergeContacts: (request: MergeContactsInput) =>
      call<Contact>('contacts_merge', { request }),
    importContactsCsv: (csvText: string) =>
      call<CsvImportResult>('contacts_import_csv', { csvText }),
    exportContactsCsv: (contactIds?: string[]) =>
      call<CsvExportResult>(
        'contacts_export_csv',
        contactIds === undefined ? {} : { contactIds },
      ),
    listContactStats: (accountIds?: string[] | null) =>
      call<ContactInteractionStats[]>(
        'contacts_list_stats',
        accountIds ? { accountIds } : {},
      ),
    listCorrespondentAttachments: (options: {
      addresses: string[]
      accountIds?: string[] | null
      limit?: number
    }) =>
      call<CorrespondentAttachmentsPage>('contacts_list_attachments', {
        addresses: options.addresses,
        ...(options.accountIds ? { accountIds: options.accountIds } : {}),
        ...(options.limit !== undefined ? { limit: options.limit } : {}),
      }),
    listOrganizationPeers: (options: {
      addresses: string[]
      company?: string | null
      accountIds?: string[] | null
      excludeContactId?: string | null
      limit?: number
    }) =>
      call<OrganizationPeer[]>('contacts_list_org_peers', {
        addresses: options.addresses,
        ...(options.company ? { company: options.company } : {}),
        ...(options.accountIds ? { accountIds: options.accountIds } : {}),
        ...(options.excludeContactId ? { excludeContactId: options.excludeContactId } : {}),
        ...(options.limit !== undefined ? { limit: options.limit } : {}),
      }),
    getEmailContext: (options: {
      emailId: string
      accountIds?: string[] | null
      focusAddress?: string | null
    }) =>
      call<EmailContextSnapshot>('contacts_email_context', {
        emailId: options.emailId,
        ...(options.accountIds ? { accountIds: options.accountIds } : {}),
        ...(options.focusAddress ? { focusAddress: options.focusAddress } : {}),
      }),
    extractContactSignature: (addresses: string[]) =>
      call<ExtractedContactProfile>('contacts_extract_signature', { addresses }),
    extractContactSignatureAi: (addresses: string[]) =>
      call<AiContactSignatureResult>('contacts_ai_extract_signature', { addresses }),
    setContactAutoSavePreference: (options: {
      autoSaveContacts?: boolean
      autoSaveContactsPromptDismissed?: boolean
    }) =>
      call<SettingsSnapshot>('contacts_set_auto_save_preference', {
        ...(options.autoSaveContacts !== undefined
          ? { autoSaveContacts: options.autoSaveContacts }
          : {}),
        ...(options.autoSaveContactsPromptDismissed !== undefined
          ? { autoSaveContactsPromptDismissed: options.autoSaveContactsPromptDismissed }
          : {}),
      }),
    listSenderRules: () => call<SenderRulesSnapshot>('contacts_list_sender_rules'),
    setSenderRule: (
      address: string,
      isPriority: boolean,
      isBlocked: boolean,
      options?: { categoryOverride?: MailCategory | null; showInMainList?: boolean; clearMessageOverrides?: boolean },
    ) =>
      call<SenderRuleState>('contacts_set_sender_rule', {
        address,
        isPriority,
        isBlocked,
        ...(options?.categoryOverride !== undefined ? { categoryOverride: options.categoryOverride } : {}),
        ...(options?.showInMainList !== undefined ? { showInMainList: options.showInMainList } : {}),
        ...(options?.clearMessageOverrides ? { clearMessageOverrides: true } : {}),
      }),
    listContactAggregations: () => call<ContactAggregation[]>('contacts_list_aggregations'),
    setContactAggregation: (
      address: string,
      aggregated: boolean,
      options?: { senderName?: string | null; customName?: string | null; groupBySubject?: boolean; exempt?: boolean },
    ) =>
      call<SavedContactAggregation[]>('contacts_set_aggregation', {
        address,
        aggregated,
        ...(options?.senderName != null ? { senderName: options.senderName } : {}),
        ...(options?.customName != null ? { customName: options.customName } : {}),
        ...(options?.groupBySubject !== undefined ? { groupBySubject: options.groupBySubject } : {}),
        ...(options?.exempt !== undefined ? { exempt: options.exempt } : {}),
      }),
    renameContactAggregation: (
      address: string,
      customName: string | null,
      senderName?: string | null,
    ) =>
      call<ContactAggregation>('contacts_rename_aggregation', {
        address,
        customName,
        ...(senderName != null ? { senderName } : {}),
      }),
    inspectContactAggregation: (address: string, senderName?: string | null) =>
      call<ContactSenderPreview>(
        'contacts_inspect_aggregation',
        senderName != null ? { address, senderName } : { address },
      ),
    suggestContacts: (query: string, limit?: number, includeGroups?: boolean) =>
      call<ContactSuggestion[]>('contacts_suggest', {
        query,
        ...(limit !== undefined ? { limit } : {}),
        ...(includeGroups ? { includeGroups: true } : {}),
      }),

    // --- Translation ---
    translationStatus: (emailId: string) => call<TranslationStatus>('translation_status', { emailId }),
    translateEmail: (emailId: string, targetLanguage?: string) =>
      call<TranslationStatus>('translation_translate', targetLanguage ? { emailId, targetLanguage } : { emailId }),
    cancelTranslation: (emailId: string) => call<void>('translation_cancel', { emailId }),
    clearTranslation: (emailId: string) => call<void>('translation_clear', { emailId }),
    clearTranslations: () => call<void>('translation_clear_all'),
    translationCacheStats: () => call<TranslationCacheStats>('translation_cache_stats'),
    translationKeys: () => call<TranslationKeyState[]>('translation_keys'),
    setTranslationKey: (provider: TranslationProviderId, key: string) =>
      call<TranslationKeyState[]>('translation_set_key', { provider, key }),
    removeTranslationKey: (provider: TranslationProviderId) =>
      call<TranslationKeyState[]>('translation_remove_key', { provider }),
    translationProxyPassword: () => call<TranslationProxyPasswordState>('translation_proxy_password'),
    setTranslationProxyPassword: (password: string) =>
      call<TranslationProxyPasswordState>('translation_set_proxy_password', { password }),
    removeTranslationProxyPassword: () =>
      call<TranslationProxyPasswordState>('translation_remove_proxy_password'),
    testTranslation: () => call<TranslationTest>('translation_test'),

    // --- AI ---
    aiState: () => call<AiState>('ai_state'),
    aiSaveConnection: (request: SaveAiConnection) => call<SavedAiConnection>('ai_save_connection', { request }),
    aiRemoveConnection: (id: string) => call<AiState>('ai_remove_connection', { id }),
    aiSaveModel: (request: SaveAiModel) => call<AiState>('ai_save_model', { request }),
    aiRemoveModel: (connectionId: string, modelId: string) =>
      call<AiState>('ai_remove_model', { connectionId, modelId }),
    aiSetDefaultModel: (model: AiModelRef | null) => call<AiState>('ai_set_default_model', { model }),
    aiSetTranslationModel: (model: AiModelRef | null) => call<AiState>('ai_set_translation_model', { model }),
    aiSetRoute: (route: ServiceRoute) => call<AiState>('ai_set_route', { route }),
    aiSetProxyPassword: (password: string) => call<AiState>('ai_set_proxy_password', { password }),
    aiRemoveProxyPassword: () => call<AiState>('ai_remove_proxy_password'),
    aiCatalog: (refresh: boolean) => call<AiCatalog>('ai_catalog', { refresh }),
    aiListModels: (connectionId: string, source: AiModel['source']) =>
      call<AiModel[] | null>('ai_list_models', { connectionId, source }),
    aiTest: (connectionId: string, modelId: string) =>
      call<AiTestResult>('ai_test', { connectionId, modelId }),
    aiProviderIcon: (providerId: string) => call<AiProviderIcon | null>('ai_provider_icon', { providerId }),

    // --- Action Items ---
    getCalendarItems: (emailId: string) => call<DetectedActionItem[]>('mail_get_calendar_items', { emailId }),
    formatActionItemText: (request: ActionItemExportInput) => call<string>('mail_format_action_item_text', { request }),
    setActionItemStatus: (emailId: string, itemId: string, status: ActionItemStatus, moveBatch?: MoveBatchKey) =>
      call<void>('mail_set_action_item_status', { emailId, itemId, status, ...(moveBatch ? { moveBatch } : {}) }),

    // --- Settings & Network ---
    getSettings: () => call<SettingsSnapshot>('settings_get'),
    updateSettings: (request: SettingsPatch) => call<SettingsSnapshot>('settings_update', { request }),
    networkProxyPassword: () => call<NetworkProxyPasswordState>('network_proxy_password'),
    setNetworkProxyPassword: (password: string) =>
      call<NetworkProxyPasswordState>('network_set_proxy_password', { password }),
    removeNetworkProxyPassword: () => call<NetworkProxyPasswordState>('network_remove_proxy_password'),
    testNetworkRoute: (request: NetworkRouteTestInput) =>
      call<NetworkRouteTestResult>('network_test_route', { request }),

    // --- Drafts & Attachment Metadata ---
    createDraft: (request: CreateDraftRequest) => call<Draft>('drafts_create', { request }),
    createDraftFrom: (request: CreateDraftFromRequest) => call<Draft>('drafts_create_from', { request }),
    listDrafts: (accountId: string | null = null) => call<DraftSummary[]>('drafts_list', { accountId }),
    getDraft: (id: string) => call<Draft>('drafts_get', { id }),
    updateDraft: (request: UpdateDraftRequest) => call<Draft>('drafts_update', { request }),
    deleteDraft: (id: string, expectedRevision?: number) =>
      call<void>('drafts_delete', expectedRevision === undefined ? { id } : { id, expectedRevision }),
    removeAttachment: (request: RemoveAttachmentRequest) => call<Draft>('attachments_remove', { request }),
    attachmentPolicy: (accountId: string) => call<AttachmentPolicy>('attachments_policy', { accountId }),
    onDrafts: (listener: (change: DraftChanged) => void) =>
      subscribe<DraftChanged>(HOST_EVENTS.drafts, listener),

    // --- Identities ---
    listIdentities: () => call<SenderIdentity[]>('identities_list'),
    saveIdentity: (request: SaveIdentityRequest) => call<SenderIdentity[]>('identities_save', { request }),
    saveIdentitySmtp: (request: SaveIdentitySmtpRequest) =>
      call<SenderIdentity[]>('identities_save_smtp', { request }),
    removeIdentitySmtp: (request: IdentitySmtpTarget) =>
      call<SenderIdentity[]>('identities_remove_smtp', { request }),
    verifyIdentitySmtp: (target: IdentitySmtpTarget, signal?: AbortSignal) =>
      withSavedVerificationCancel(target.accountId, signal, (verificationId, activeSignal) =>
        call<ProtocolVerification>(
          'identities_verify_smtp',
          { request: { ...target, verificationId } },
          activeSignal,
        ),
      ),
    saveIdentityPrimary: (request: SavePrimaryIdentityRequest) =>
      call<SenderIdentity[]>('identities_save_primary', { request }),
    listIdentitySuggestions: () => call<IdentitySuggestion[]>('identities_suggestions'),
    dismissIdentitySuggestion: (accountId: string, address: string) =>
      call<IdentitySuggestion[]>('identities_dismiss_suggestion', { accountId, address }),
    deleteIdentity: (id: string) => call<SenderIdentity[]>('identities_delete', { id }),
    setDefaultIdentity: (request: SetDefaultIdentityRequest) =>
      call<SenderIdentity[]>('identities_set_default', { request }),
    onIdentitiesChanged: (listener: (list: SenderIdentity[]) => void) =>
      subscribe<SenderIdentity[]>(HOST_EVENTS.identitiesChanged, listener),
    // OpenPGP (docs/architecture/openpgp.md). Decryption and key commands are
    // main window only; `openPgpComposeStatus` also serves composer windows.
    openPgpState: () => call<OpenPgpState>('openpgp_state'),
    previewOpenPgpImport: (source: OpenPgpKeySource) => call<OpenPgpImportPreview>('openpgp_preview_import', { source }),
    importOpenPgpKeys: (request: ImportOpenPgpKeysRequest) => call<OpenPgpImportResult>('openpgp_import', { request }),
    deleteOpenPgpKey: (request: DeleteOpenPgpKeyRequest) => call<OpenPgpState>('openpgp_delete_key', { request }),
    exportOpenPgpPublicKey: (fingerprint: string) => call<string>('openpgp_export_public_key', { fingerprint }),
    setOpenPgpSenderKey: (request: SetOpenPgpSenderKeyRequest) => call<OpenPgpState>('openpgp_set_sender_key', { request }),
    setOpenPgpSenderDefaults: (request: SetOpenPgpSenderDefaultsRequest) =>
      call<OpenPgpState>('openpgp_set_sender_defaults', { request }),
    generateOpenPgpKey: (request: GenerateOpenPgpKeyRequest) => call<OpenPgpGenerateResult>('openpgp_generate_key', { request }),
    setOpenPgpExpiry: (request: SetOpenPgpExpiryRequest) => call<OpenPgpState>('openpgp_set_expiry', { request }),
    revokeOpenPgpKey: (request: RevokeOpenPgpKeyRequest) => call<OpenPgpState>('openpgp_revoke_key', { request }),
    lookupOpenPgpKey: (request: LookupOpenPgpKeyRequest) => call<OpenPgpLookupResult>('openpgp_lookup_key', { request }),
    openPgpComposeStatus: (request: OpenPgpComposeStatusRequest) =>
      call<OpenPgpComposeStatus>('openpgp_compose_status', { request }),
    decryptOpenPgpMessage: (emailId: string) => call<OpenPgpMessageResult>('openpgp_decrypt_message', { emailId }),

    // --- Signatures ---
    listSignatures: () => call<SignaturesState>('signatures_list'),
    saveSignature: (request: SaveSignatureRequest) => call<SignaturesState>('signatures_save', { request }),
    deleteSignature: (id: string) => call<SignaturesState>('signatures_delete', { id }),
    setDefaultSignature: (request: SetDefaultSignatureRequest) =>
      call<SignaturesState>('signatures_set_default', { request }),
    setAccountDefaultSignature: (request: SetAccountSignatureRequest) =>
      call<SignaturesState>('signatures_set_account_default', { request }),
    applyDraftSignature: (request: ApplyDraftSignatureRequest) =>
      call<Draft>('drafts_apply_signature', { request }),
    onSignaturesChanged: (listener: (state: SignaturesState) => void) =>
      subscribe<SignaturesState>(HOST_EVENTS.signaturesChanged, listener),

    // --- Templates ---
    listTemplates: () => call<TemplatesState>('templates_list'),
    saveTemplate: (request: SaveTemplateRequest) => call<TemplatesState>('templates_save', { request }),
    saveTemplateFromDraft: (request: SaveTemplateFromDraftRequest) =>
      call<TemplatesState>('templates_save_from_draft', { request }),
    deleteTemplate: (id: string) => call<TemplatesState>('templates_delete', { id }),
    setDefaultTemplate: (request: SetDefaultTemplateRequest) =>
      call<TemplatesState>('templates_set_default', { request }),
    setAccountDefaultTemplate: (request: SetAccountTemplateRequest) =>
      call<TemplatesState>('templates_set_account_default', { request }),
    applyDraftTemplate: (request: ApplyDraftTemplateRequest) =>
      call<Draft>('drafts_apply_template', { request }),
    onTemplatesChanged: (listener: (state: TemplatesState) => void) =>
      subscribe<TemplatesState>(HOST_EVENTS.templatesChanged, listener),

    // --- Outbox ---
    queueSend: ({ draftId, expectedRevision, clientMutationId, scheduledAt, openpgp }: QueueSendRequest) =>
      call<OutboxItem>('outbox_queue_send', {
        draftId,
        expectedRevision,
        clientMutationId,
        ...(scheduledAt != null ? { scheduledAt } : {}),
        ...(openpgp != null ? { openpgp } : {}),
      }),
    listOutbox: ({ accountId = null, includeAll = false }: { accountId?: string | null; includeAll?: boolean } = {}) =>
      call<OutboxItem[]>('outbox_list', { accountId, includeAll }),
    getOutbox: (id: string) => call<OutboxItem>('outbox_get', { id }),
    cancelOutbox: (id: string) => call<OutboxItem>('outbox_cancel', { id }),
    deleteFailedOutbox: (id: string) => call<void>('outbox_delete_failed', { id }),
    deleteOutbox: (id: string) => call<void>('outbox_delete', { id }),
    sendOutboxNow: (id: string) => call<OutboxItem>('outbox_send_now', { id }),
    retryOutboxNow: (id: string) => call<OutboxItem>('outbox_retry_now', { id }),
    retrySentCopy: (id: string) => call<OutboxItem>('outbox_retry_sent_copy', { id }),
    removeLocalCopy: (emailId: string) => call<void>('outbox_remove_local_copy', { emailId }),
    resolveUnknown: ({ id, resolution, clientMutationId }: ResolveUnknownRequest) =>
      call<OutboxItem>('outbox_resolve_unknown', { id, choice: resolution, clientMutationId }),
    onOutbox: (listener: (change: OutboxChanged) => void) =>
      subscribe<OutboxChanged>(HOST_EVENTS.outbox, listener),
    onSentCopiesChanged: (listener: (change: SentCopiesChanged) => void) =>
      subscribe<SentCopiesChanged>(HOST_EVENTS.sentCopies, listener),

    // --- Built-in Assistant & Compose Assist ---
    assistantStart: (request: StartRun) => call<RunSnapshot>('assistant_start', { request }),
    assistantCancel: (runId: string) => call<void>('assistant_cancel', { runId }),
    assistantSnapshot: (runId: string) => call<RunSnapshot>('assistant_snapshot', { runId }),
    assistantRespond: (
      runId: string,
      requestId: string,
      approved: boolean,
      options?: { runRuleNow?: boolean },
    ) =>
      call<void>('assistant_respond', {
        runId,
        requestId,
        approved,
        ...(options?.runRuleNow ? { runRuleNow: true } : {}),
      }),
    assistantGrantConsent: (purpose?: AssistantPurpose) =>
      purpose
        ? call<AiConsent>('assistant_grant_consent', { purpose })
        : call<AiConsent>('assistant_grant_consent'),
    assistantRevokeConsent: () => call<void>('assistant_revoke_consent'),
    onAssistantEvent: (listener: (event: AssistantEvent) => void) =>
      subscribe<AssistantEvent>(HOST_EVENTS.assistant, listener),
    assistantListConversations: (page?: { limit?: number; cursor?: string | null }) =>
      call<ConversationList>('assistant_list_conversations', { limit: page?.limit, cursor: page?.cursor }),
    assistantGetConversation: (conversationId: string) =>
      call<ConversationDetail>('assistant_get_conversation', { conversationId }),
    assistantDeleteConversation: (conversationId: string) =>
      call<void>('assistant_delete_conversation', { conversationId }),
    assistantClearConversations: () => call<void>('assistant_clear_conversations'),
    assistantEmailSummary: (emailId: string) =>
      call<CachedEmailSummary | null>('assistant_email_summary', { emailId }),
    assistantEmailActionItems: (emailId: string, timeZone?: string) =>
      call<CachedEmailActionItems | null>(
        'assistant_email_action_items',
        timeZone ? { emailId, timeZone } : { emailId },
      ),
    assistantClearEmailSummaries: () => call<number>('assistant_clear_email_summaries'),
    composeAssistState: () => call<ComposeAssistState>('compose_assist_state'),
    composeAssistGrantConsent: () => call<AiConsent>('compose_assist_grant_consent'),
    composeAssistStart: (draftId: string, task: ComposeTask) =>
      call<RunSnapshot>('compose_assist_start', { request: { draftId, task } }),
    composeAssistCancel: (runId: string) => call<void>('compose_assist_cancel', { runId }),
    composeAssistSnapshot: (runId: string) => call<RunSnapshot>('compose_assist_snapshot', { runId }),
    onAssistantConversationsChanged: (listener: (changed: ConversationsChanged) => void) =>
      subscribe<ConversationsChanged>(HOST_EVENTS.assistantConversations, listener),

    // --- End-to-End Encrypted Sync ---
    e2eeSyncStatus: () => call<E2eeSyncStatus>('e2ee_sync_status'),
    e2eeSyncSaveConfig: (request: E2eeSyncConfigInput) =>
      call<E2eeSyncStatus>('e2ee_sync_save_config', { request }),
    e2eeSyncTestConnection: (request: E2eeConnectionTestInput) =>
      call<E2eeConnectionTestResult>('e2ee_sync_test_connection', { request }),
    e2eeSyncSetupOrUnlock: (request: E2eeSetupOrUnlockRequest) =>
      call<E2eeSetupOrUnlockOutcome>('e2ee_sync_setup_or_unlock', { request }),
    e2eeSyncRunNow: () => call<E2eeSyncStatus>('e2ee_sync_run_now'),
    e2eeSyncRestoreFromRemote: () => call<E2eeSyncStatus>('e2ee_sync_restore_from_remote'),
    e2eeSyncLock: () => call<E2eeSyncStatus>('e2ee_sync_lock'),
    e2eeSyncDisconnect: () => call<E2eeSyncStatus>('e2ee_sync_disconnect'),
    e2eeSyncChangePassphrase: (request: E2eeChangePassphraseRequest) =>
      call<E2eeSyncStatus>('e2ee_sync_change_passphrase', { request }),
    e2eeSyncRecoveryKey: (request: E2eeRecoveryKeyRequest) =>
      call<E2eeRecoveryKey>('e2ee_sync_recovery_key', { request }),
    e2eeSyncResetPassphrase: (request: E2eeResetPassphraseRequest) =>
      call<E2eeSyncStatus>('e2ee_sync_reset_passphrase', { request }),
    e2eeSyncClearRemoteSecrets: () => call<E2eeSyncStatus>('e2ee_sync_clear_remote_secrets'),
    onE2eeSync: (listener: (changed: E2eeSyncChanged) => void) =>
      subscribe<E2eeSyncChanged>(HOST_EVENTS.e2eeSync, listener),
  }
}

export type CoreRpcMethods = ReturnType<typeof createCoreRpcMethods>
