//! Shared, host-independent foundation for MailX.
//!
//! Hosts supply a data directory, system secret store and async runtime. The core owns
//! account configuration, IMAP sync and IDLE, cached message reading and search,
//! flag writes, deletion, local archiving, drafts, attachments and the SMTP send queue.
//! The transport-independent tool layer exposes authorized operations to local MCP;
//! AI provider connections are configured here; no mail goes to a model yet. The
//! self-hosted server opens one core for the lifetime of the instance.

pub mod accounts;
pub mod ai;
mod app;
pub mod assistant;
pub mod auth;
#[cfg(feature = "test-support")]
pub mod bench_support;
pub mod contacts;
pub mod diagnostics;
pub mod drafts;
pub mod e2ee_sync;
pub mod error;
pub mod events;
mod ews;
pub mod fonts;
mod graph;
pub mod identities;
mod imap;
pub mod localization;
pub mod mail;
mod net;
pub mod openpgp;
mod pop3;
mod providers;
pub mod secrets;
mod send;
pub mod settings;
mod smtp;
mod startup;
mod storage;
#[cfg(feature = "test-support")]
pub mod storage_perf_bench;
mod sync;
pub mod tools;
pub mod translate;
pub mod updater;

pub use accounts::AccountService;
pub use accounts::backend::{BackendCapabilities, MailBackend, OwnershipMode};
pub use accounts::types::*;
pub use ai::{
    AiCatalog, AiCatalogProvider, AiConnection, AiModel, AiModelConfig, AiModelRef, AiModelSource,
    AiModelTarget, AiProtocol, AiProviderIcon, AiSettings, AiTestResult, AiThinkingOverride,
    ModelThinking, ThinkingCapabilities, ThinkingLevel,
};
pub use app::{
    AccountConnectionVerification, AccountMailCount, Activity, AiConnectionState, AiHeaderInput,
    AiService, AiState, ArchiveOutcome, AttachmentCopyKey, AttachmentFile, AttachmentInfo,
    AttachmentSink, AvatarImage, AvatarKind, AwaitingReplyItem, BeginOAuthAccount,
    BeginOAuthReauthorization, BodyBinding, BodyDocument, BodyLinks, CancelConnectionVerification,
    CancelDraftVerification, CleanupReport, CodeCandidate, ConfirmOAuthMailbox,
    ConnectionVerificationCode, ConnectionVerificationStage, ConnectionVerificationStatus,
    CoreOpenOptions, CreateOAuthAccount, DECRYPTED_RETENTION_DAYS, DayActivity, DraftBodyBinding,
    DraftConnectionVerification, EmailFlagResult, FlagBatchItem, FlagBatchItemOutcome,
    FlagBatchOutcome, FlagChange, LocalFolderExportPlan, MAX_IMPORT_FILES, MailOverview,
    MailOverviewQuery, MailxCore, MessageFlag, MoveBodyBinding, NetworkProxyPasswordState,
    NewMailOverview, OAuthBrowserAuthorization, OAuthClientCredentialsInput,
    OAuthDeviceAuthorization, OAuthSessionHandle, OAuthSessionRequest, OAuthSignInResult,
    OPENED_ATTACHMENTS_DIR, OpenPgpBodyBinding, OpenPgpLiveGuard, OpenedAttachmentStore,
    OverviewActionItem, OverviewActivity, OverviewCode, OverviewContact, OverviewSender,
    OverviewSnoozes, ProtocolVerification, REGULAR_RETENTION_DAYS, RecentAttachment,
    RemoteImageStatus, RemoveAiModel, SaveAiConnection, SaveAiModel, SavedAiConnection,
    SetAsideOutcome, SnoozeOutcome, StageRequest, StagedCopy, TodayActivity, TranslationCacheStats,
    TranslationInfo, TranslationKeyState, TranslationProxyPasswordState, TranslationStatus,
    TranslationTest, VerificationCodeCleanup, VerificationCodeCopyOutcome,
    VerificationCodeCopyPolicy, VerificationCodeState, VerificationCodeStatus,
    VerifyAccountConnection, VerifyDraftConnection, VerifyIdentitySmtp, attachment_part_index,
    unix_now,
};
pub use app::{BackupAttachment, BackupBodyBinding, BackupDetail};
pub use app::{DiscoverEwsSettings, EwsDiscoveryStatus, EwsSettingsDiscovery};
pub use assistant::{
    ActionItemStatusRestore, AiMailRuleCurrentForm, AiMailRuleDraftRequest, AiMailRuleDraftResult,
    AiMailRuleGeneratedDraft, Assistant, AssistantEvent, AssistantEventKind, AssistantPurpose,
    CachedEmailActionItems, CachedEmailSummary, ChatContext, ComposeAssistState, ComposeTask,
    ConfirmAction, ConfirmAttachment, ConfirmDraftChange, ConfirmRuleActions, ConfirmRuleChange,
    ConfirmRuleWarning, ConfirmWarning, ConfirmationDetails, ConfirmationRequest, FinishedReason,
    FlagRestore, Occasion, OrganizeChange, PendingConfirmation, RewriteStyle, RunKind, RunKindTag,
    RunReasoning, RunSnapshot, RunState, StartRun, TagRestore, ToolActivity, ToolActivitySummary,
    ToolStatus, ToolUndo,
};
pub use assistant::{
    ChatTurn, ChatTurnConfirmation, ChatTurnReasoning, ChatTurnTool, ConfirmOutcome,
    ConversationChange, ConversationDetail, ConversationList, ConversationSummary,
    ConversationsChanged, TurnState,
};
pub use contacts::{
    AiContactSignatureResult, CollectedContact, CollectedContactSort, Contact, ContactEmail,
    ContactEmailInput, ContactGroup, ContactInteractionStats, ContactSource, ContextParticipant,
    ContextParticipantRole, CorrespondentAttachment, CorrespondentAttachmentsPage, CsvExportResult,
    CsvImportResult, EmailContextSnapshot, ExtractedContactProfile, LOCAL_DEFAULT_BOOK_ID,
    MAX_CONTACT_DISPLAY_NAME_CHARS, MAX_CONTACT_EMAIL_LABEL_CHARS, MAX_CONTACT_EMAILS,
    MAX_CONTACT_FIELD_CHARS, MAX_CONTACT_GROUP_NAME_CHARS, MAX_CONTACT_NOTES_CHARS,
    MAX_CORRESPONDENT_ADDRESSES, MAX_VCARD_EXTRA_BYTES, MAX_VCARD_IMPORT_BYTES,
    MAX_VCARD_IMPORT_CARDS, MergeContactsInput, OrganizationPeer, UpsertContactGroupInput,
    UpsertContactInput, VcardExportResult, VcardImportResult,
};
pub use drafts::attachments::{
    AddAttachmentRequest, AttachmentOrigin, AttachmentPolicy, DraftAttachmentSummary, InlineImage,
    RemoveAttachmentRequest,
};
pub use drafts::mailto::{MailtoPrefill, parse_mailto_url};
pub use drafts::signatures::{
    AccountReplySignatureDefault, AccountReplySignatureMode, AccountSignatureDefault,
    AccountSignatureMode, ApplyDraftSignatureRequest, DraftSignatureSelection,
    GlobalReplySignatureMode, MAX_SIGNATURE_HTML_BYTES, MAX_SIGNATURE_IMAGE_BYTES,
    MAX_SIGNATURE_IMAGES, MAX_SIGNATURE_NAME_BYTES, MAX_SIGNATURES, SaveSignatureRequest,
    SetAccountSignatureRequest, SetDefaultSignatureRequest, Signature, SignatureEditorMode,
    SignatureImage, SignaturesState, StagedSignatureImage,
};
pub use drafts::templates::{
    AccountTemplateDefault, AccountTemplateMode, ApplyDraftTemplateRequest, DraftTemplateSelection,
    MAX_TEMPLATE_HTML_BYTES, MAX_TEMPLATE_IMAGE_BYTES, MAX_TEMPLATE_IMAGES,
    MAX_TEMPLATE_NAME_BYTES, MAX_TEMPLATES, SaveTemplateFromDraftRequest, SaveTemplateRequest,
    SetAccountTemplateRequest, SetDefaultTemplateRequest, Template, TemplateDefault, TemplateImage,
    TemplatesState,
};
pub use drafts::templates::{
    MAX_TEMPLATE_ATTACHMENT_BYTES, MAX_TEMPLATE_ATTACHMENTS, StagedTemplateAttachment,
    TemplateAttachment,
};
pub use drafts::types::*;
pub use drafts::variables::TemplateVariable;
pub use e2ee_sync::CloudSyncManager;
pub use e2ee_sync::backup::MAX_BACKUP_FILE_BYTES;
pub use e2ee_sync::model::{
    E2eeBackendConfigInput, E2eeBackendKind, E2eeBackendSummary, E2eeBackupExportRequest,
    E2eeBackupImportOutcome, E2eeBackupImportRequest, E2eeBackupPreviewRequest,
    E2eeChangePassphraseRequest, E2eeConnectionTestInput, E2eeConnectionTestResult,
    E2eeDocumentSource, E2eeMergePreview, E2eeMergeStrategy, E2eePickedBackup, E2eeRecoveryKey,
    E2eeRecoveryKeyRequest, E2eeResetPassphraseRequest, E2eeSetupOrUnlockOutcome,
    E2eeSetupOrUnlockRequest, E2eeSyncCategories, E2eeSyncChanged, E2eeSyncConfigInput,
    E2eeSyncPhase, E2eeSyncStatus,
};
pub use error::{ApiFailure, ApiResult, ApiSuccess, AppError, ErrorCode};
pub use events::{
    BodyDownloadProgress, CoreEvent, EmailPreviewItem, EmailPreviews, EventSink, Events,
    MailChangeSource, MailStateChangeKind, MailStateChanged, NewMail, NewMailMessage, RemindersDue,
    SentCopiesChanged, SnoozeDue, SnoozeDueItem,
};
pub use fonts::SystemFont;
pub use identities::{
    IdentityReplySignature, IdentitySignature, IdentitySmtpSummary, IdentitySmtpTarget,
    IdentitySuggestion, IdentityTemplateDefault, MAX_IDENTITIES_PER_ACCOUNT, SaveIdentityRequest,
    SaveIdentitySmtpRequest, SavePrimaryIdentityRequest, SenderIdentity, SetDefaultIdentityRequest,
};
pub use localization::{LanguagePreference, SupportedLocale};
pub use mail::action_items::{
    ActionItemExportInput, ActionItemKind, ActionItemSource, ActionItemStatus, DetectedActionItem,
};
pub use mail::attachment_risk::{AttachmentRisk, attachment_risk};
pub use mail::*;
pub use net::certificate::{CertificateDetails, CertificateProblem};
pub use net::images::ImageFetchError;
pub use net::install_platform_tls_root_certs;
pub use net::probe::{
    DetectedSystemProxy, NetworkProxySecretScope, NetworkProxyTestPassword, NetworkRouteTestInput,
    NetworkRouteTestResult, NetworkTestFailureKind, NetworkTestStepId, NetworkTestStepResult,
    NetworkTestStepStatus, PROBE_TARGET_HOST, PROBE_TARGET_PORT,
};
pub use net::{OutboundPolicy, connect_outbound_tcp, set_outbound_policy};
pub use openpgp::{
    DeleteOpenPgpKeyRequest, ImportOpenPgpKeysRequest, MAX_OPENPGP_IMPORT_BYTES,
    MAX_OPENPGP_IMPORT_KEYS, OpenPgpExisting, OpenPgpImportCandidate, OpenPgpImportChange,
    OpenPgpImportOutcome, OpenPgpImportPreview, OpenPgpImportResult, OpenPgpKeyInfo,
    OpenPgpKeySource, OpenPgpKeyStatus, OpenPgpSenderKey, OpenPgpState, OpenPgpSubkey,
    OpenPgpUserId, SetOpenPgpSenderKeyRequest,
};
pub use openpgp::{
    ExportOpenPgpSecretKeyRequest, GenerateOpenPgpKeyRequest, LookupOpenPgpKeyRequest,
    OpenPgpComposeStatus, OpenPgpComposeStatusRequest, OpenPgpDecryptedAttachment,
    OpenPgpDecryptedMessage, OpenPgpEncryptionKind, OpenPgpGenerateResult, OpenPgpKeyAlgorithm,
    OpenPgpLookupResult, OpenPgpLookupSource, OpenPgpMessageResult, OpenPgpRecipientKey,
    OpenPgpRevocationReason, OpenPgpSendOptions, OpenPgpSignatureStatus, RevokeOpenPgpKeyRequest,
    SetOpenPgpExpiryRequest, SetOpenPgpSenderDefaultsRequest,
};
pub use providers::help_url as provider_help_url;
pub use send::types::*;
pub use settings::{
    ActionItemSettings, AiConsent, AppIcon, AppSettings, AppearanceSettings, AssistantMode,
    AssistantSendMode, AssistantSettings, AttachmentDisplay, AttachmentPosition, BadgeSettings,
    CloseBehavior, ComposeOpenMode, ComposeSettings, ConversationDeleteSentPolicy,
    ConversationMode, DEFAULT_MCP_MAX_CONNECTIONS, DefaultNetworkRoute, GeneralSettings,
    INTERFACE_FONT_SIZE_DEFAULT, INTERFACE_FONT_SIZE_MAX, INTERFACE_FONT_SIZE_MIN, InboxView,
    LayoutSettings, LayoutSettingsPatch, ListDensity, MAIL_FONT_SIZE_DEFAULT, MAIL_FONT_SIZE_MAX,
    MAIL_FONT_SIZE_MIN, MAX_MCP_MAX_CONNECTIONS, MAX_MUTED_SENDERS, MIN_MCP_MAX_CONNECTIONS,
    MailProfile, MailSettings, MailTheme, MailboxLabel, McpSettings, NETWORK_PROXY_PASSWORD_SECRET,
    NetworkSettings, NotificationAction, NotificationScope, NotificationSettings,
    NotificationSound, NowAmbientMode, NowArrangement, NowSettings, OfflineWindow, PreviewLines,
    ProfilesSettings, ProfilesSettingsPatch, QuoteFoldMode, ReadingMode, RemoteImagePolicy,
    SecuritySettings, ServiceRoute, SettingsChanged, SettingsPatch, SettingsSnapshot,
    SettingsStore, SidebarFolderStyle, SidebarMotion, SidebarSettings, StartupView,
    SubjectChangeThreading, SwipeAction, SyncInterval, SyncWindow, TagIndicatorStyle, ThemeMode,
    ThreadExpand, ThreadOrder, TranslationComparisonLayout, TranslationComparisonStyle,
    TranslationProviderId, TranslationSettings, UpdateSource, WeekStartsOn, mail_body_css,
};
pub use startup::{StartupMigrationStatus, StartupStatus};
pub use storage::backup::cleanup::{
    BackupBatch, BackupRetention, CleanupAction, CleanupDecision, CleanupPreview, CleanupScope,
    CleanupSelection, PolicyImpact, RestoreBatch, RetentionChoice, RetentionConfirmation,
    RetentionImpact, RetentionPreview,
};
pub use storage::backup::history::{BackupChoice, Destinations};
pub use storage::backup::library::{
    BackupCopyRef, BackupCursor, BackupPage, BackupPath, BackupQuery, BackupSearch, BackupSource,
    BackupSummary,
};
pub use storage::backup::policy::{BackupPolicy, BackupPolicyAction, BackupPolicyUpdate};
pub use storage::backup::runs::{
    BackupFailure, BackupPreview, BackupRun, BackupRunSummary, BackupSelection,
};
pub use storage::backup::{BackupBinding, BackupChange, BackupFolder, BackupImpact, BackupScope};
pub use storage::offline::OfflineFolderMetrics;
pub use storage::verify_existing_schema;
pub use storage::{
    DataDirLock, DatabaseRepairReport, MigrationProgress, available_disk_space,
    bound_database_name, export_database_snapshot, initialize_bound_database,
    repair_profile_database, try_lock_data_dir, validate_candidate_database,
    validate_profile_directory, validate_profile_maintenance, verify_database_binding,
    verify_database_integrity,
};
pub use sync::backfill::{AccountBackfillTask, BackfillControlAction, BackfillPhase};
pub use sync::manager::{
    AccountSyncState, FlagWriteBack, FolderSyncPhase, FolderSyncState, MessagesDeleted,
    MessagesMoved, SyncFailure, SyncFailureCode, SyncPhase,
};
pub use tools::McpActivityEntry;

/// The core crate version, available without initializing storage or networking.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
