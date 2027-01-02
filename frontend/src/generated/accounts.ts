// Generated from Rust by `cargo run -p mailx-core --example export_types`. Do not edit.

export type ErrorCode = "validation" | "notFound" | "conflict" | "idempotencyConflict" | "draftLocked" | "senderUnavailable" | "forbidden" | "alreadySending" | "confirmationRequired" | "authoritativeDestroyConfirmationRequired" | "alreadyDeleting" | "alreadyMoving" | "bodyNotCached" | "bodyFetchFailed" | "attachmentTooLarge" | "tooManyAttachments" | "unsupportedImage" | "attachmentOpenFailed" | "unsupported" | "network" | "proxy" | "tls" | "certificate" | "timeout" | "authentication" | "signInRequired" | "serverBusy" | "providerPolicy" | "credentialUntrusted" | "credentialMissing" | "protocol" | "folderUnavailable" | "folderAlreadyExists" | "folderRejected" | "oauthNetwork" | "oauthProxy" | "oauthTls" | "oauthRateLimited" | "oauthServerUnavailable" | "oauthTimeout" | "oauthAuthorizationDenied" | "oauthSessionExpired" | "oauthInvalidResponse" | "oauthReauthorizationRequired" | "oauthMailboxRefused" | "oauthMailboxNetwork" | "oauthMailboxProxy" | "oauthMailboxTls" | "oauthMailboxTimeout" | "oauthUsePersonalEntry" | "oauthUseOrganizationEntry" | "translationNotConfigured" | "translationConsentRequired" | "translationKeyRejected" | "translationQuotaExceeded" | "translationRateLimited" | "translationNetwork" | "translationProxy" | "translationTimeout" | "translationUnavailable" | "translationInvalidResponse" | "translationLanguageUnsupported" | "translationTooLarge" | "translationCancelled" | "aiNotConfigured" | "aiKeyRejected" | "aiQuotaExceeded" | "aiModelNotFound" | "aiContextTooLong" | "aiToolsUnsupported" | "aiRateLimited" | "aiRequestRejected" | "aiUnavailable" | "aiNetwork" | "aiProxy" | "aiTimeout" | "aiInvalidResponse" | "assistantDisabled" | "assistantBusy" | "assistantContextFull" | "syncNotConfigured" | "syncLocked" | "syncPassphraseInvalid" | "syncRecoveryKeyInvalid" | "syncRecoveryKeyVaultMismatch" | "syncVaultIncompatible" | "syncCorruptData" | "syncRemoteConflict" | "syncAuthFailed" | "syncResourceNotFound" | "syncDirectoryMissing" | "syncNetwork" | "syncProxy" | "syncTls" | "syncCertificate" | "syncTimeout" | "syncUnavailable" | "syncRateLimited" | "openPgpNoKeys" | "openPgpKeyTooLarge" | "openPgpPassphraseRequired" | "openPgpWrongPassphrase" | "openPgpNoSecretKey" | "openPgpDecryptFailed" | "openPgpLookupFailed" | "openPgpRecipientKeyMissing" | "openPgpSenderKeyMissing" | "storageUnavailable" | "storageCorrupt" | "storageIncompatible" | "alreadyOpen" | "secretStoreLocked" | "secretStoreUnavailable" | "secretMissing" | "coreNotReady" | "internal";

export type AppError = { code: ErrorCode, message: string, field: string | null,
/**
 * Affected item count for confirmation guards (such as authoritative mail count).
 */
affectedCount?: number, };

export type StartupMigrationStatus = { fromVersion: number, toVersion: number, currentVersion: number, };

export type StartupStatus = { "state": "initializing", revision: number, migration?: StartupMigrationStatus, } | { "state": "ready", revision: number, } | { "state": "failed", revision: number, error: AppError, canRetry: boolean, };

export type ApiSuccess<T> = { ok: true, data: T, requestId: string, };

export type ApiFailure = { ok: false, error: AppError, requestId: string, };

export type ApiResult<T> = ApiSuccess<T> | ApiFailure;

export type TlsMode = "implicit" | "startTls" | "none";

export type ConnectionConfig = { host: string, port: number, tls: TlsMode, username: string,
/**
 * SHA-256 (64 lower-case hex characters) of a server certificate the
 * user chose to trust although the system refuses it. Only that exact
 * certificate is accepted; absent means system verification only.
 */
trustedCertificate?: string, };

export type EwsConnectionConfig = { url: string, username: string,
/**
 * SHA-256 (64 lower-case hex characters) of a server certificate the
 * user chose to trust although the system refuses it. HTTPS only.
 */
trustedCertificate?: string, };

export type EwsBackend = "ews";

export type GraphBackend = "graph";

export type LocalBackend = "local";

export type Pop3Backend = "pop3";

export type LeaveOnServerPolicy = "keepForever" | "deleteAfterFetch" | "deleteAfterDays";

export type Pop3Connection = { host: string, port: number, tls: TlsMode, username: string,
/**
 * SHA-256 (64 lower-case hex characters) of a server certificate the
 * user chose to trust although the system refuses it. Only that exact
 * certificate is accepted; absent means system verification only.
 */
trustedCertificate?: string,
/**
 * What happens to the server's copy after a message is stored locally.
 */
leaveOnServer: LeaveOnServerPolicy,
/**
 * Days the server keeps a message under [`LeaveOnServerPolicy::DeleteAfterDays`].
 * Required by that policy and absent for every other one.
 */
leaveOnServerDays?: number,
/**
 * Delete the server's copy when the user deletes the local one.
 */
deleteOnServerWhenDeletedLocally: boolean,
/**
 * Mark the mail that was already on the server as read once, on the round
 * that completes this account's first full sync. Mail that arrives later
 * keeps whatever state the server gave it. Off unless the user asks.
 */
markHistoryReadOnFirstSync: boolean,
/**
 * When the first complete sync finished, and therefore when the one-time
 * option above stopped applying. Part of the account's sync history, not
 * a setting: written by the round and ignored on input.
 */
initialSyncCompletedAt?: string,
/**
 * What the last CAPA probe said about `UIDL`. A probe result, not a
 * setting: written by the sync round and ignored on input. Absent means
 * not probed yet.
 */
supportsUidl?: boolean,
/**
 * What the last CAPA probe said about `TOP`. Same rules as `supports_uidl`.
 */
supportsTop?: boolean, };

export type MailConnection = { backend: EwsBackend, ews: EwsConnectionConfig, } | { backend: GraphBackend, } | { backend: LocalBackend, } | { backend: Pop3Backend, pop3: Pop3Connection,
/**
 * POP3 accounts may send through an optional SMTP server. Without one
 * the account is receive-only and the outbox never starts.
 */
smtp?: ConnectionConfig, } | { imap: ConnectionConfig, smtp: ConnectionConfig, };

export type SecretUpdate = { "action": "keep" } | { "action": "replace", value: string, };

export type AuthenticationMode = "shared" | "separate";

export type PasswordAuthenticationInput = { "mode": "shared", password: SecretUpdate, } | { "mode": "separate", imapPassword: SecretUpdate, smtpPassword: SecretUpdate, } | { "mode": "pop3", password: SecretUpdate, smtpPassword: SecretUpdate | null, };

export type MicrosoftCloud = "global" | "china21Vianet";

export type OAuthReauthorizationMode = "browser" | "importedToken";

export type OAuth2Configuration = { providerId: string, issuer: string, clientRegistrationId: string,
/**
 * Non-secret OAuth client ID for providers that use a user-supplied client
 * (Gmail BYO OAuth or Microsoft imported OAuth token). Never contains a client secret.
 */
customClientId?: string, authorizationSubject: string | null, targetMailboxResource: string | null,
/**
 * How this OAuth account should reauthorize when its grant expires or is revoked.
 */
reauthorization?: OAuthReauthorizationMode,
/**
 * Whether the OAuth grant includes sending permission (`Mail.Send` / `SMTP.Send`).
 */
canSend?: boolean,
/**
 * Whether the OAuth grant includes remote mailbox mutation permission (`Mail.ReadWrite` / IMAP).
 */
canWrite?: boolean, };

export type OAuthClientCredentialsInput = { clientId: string, clientSecret: string, };

export type OAuthTokenProtocolPreference = "auto" | "graph" | "imapSmtp";

export type ResolvedOAuthMailProtocol = "graph" | "imapSmtp";

export type OAuthClientSecretUpdate = { "action": "keep" } | { "action": "clear" } | { "action": "replace", value: string, };

export type VerifyOAuthTokenAccount = { providerId: string, cloud?: MicrosoftCloud, emailAddress: string, clientId: string, refreshToken: string, clientSecret?: string, protocol: OAuthTokenProtocolPreference, tenant?: string, route: RouteInput, };

export type OAuthTokenVerificationResult = { sessionId: string, emailAddress: string, providerId: string, protocol: ResolvedOAuthMailProtocol, canWrite: boolean, canSend: boolean, };

export type CreateOAuthTokenAccountRequest = { requestId: string, providerId: string, cloud?: MicrosoftCloud, emailAddress: string, clientId: string, refreshToken: string, clientSecret?: string, protocol: OAuthTokenProtocolPreference, tenant?: string, route: RouteInput, profile: AccountProfileInput, };

export type CreatedOAuthTokenAccount = { account: Account, protocol: ResolvedOAuthMailProtocol, canWrite: boolean, canSend: boolean, };

export type ReauthorizeOAuthTokenAccount = { accountId: string, expectedRevision: number, clientId: string, refreshToken: string, clientSecret: OAuthClientSecretUpdate, tenant?: string, cloud?: MicrosoftCloud, };

export type BeginOAuthAccount = { providerId: string,
/**
 * How MailX reaches the provider; also the new account's route.
 */
route: RouteInput,
/**
 * Optional user-supplied Desktop OAuth client credentials (Gmail only).
 */
customClient?: OAuthClientCredentialsInput,
/**
 * Optional cloud environment selector (`global` default vs `china21Vianet` for `microsoft-work`).
 */
cloud?: MicrosoftCloud,
/**
 * Optional user/admin-supplied 21Vianet Entra Application (client) ID (`microsoft-work` + `china21Vianet`).
 */
clientId?: string,
/**
 * Optional 21Vianet Entra tenant UUID or domain (`microsoft-work` + `china21Vianet`; defaults to `organizations`).
 */
tenant?: string,
/**
 * Optional client secret for confidential 21Vianet Entra clients (`microsoft-work` + `china21Vianet`).
 */
clientSecret?: string, };

export type BeginOAuthReauthorization = { providerId: string, accountId: string, expectedRevision: number,
/**
 * Optional replacement Desktop OAuth client credentials (Gmail only).
 * When omitted on the same device, MailX reuses the stored client secret.
 */
customClient?: OAuthClientCredentialsInput,
/**
 * Optional replacement 21Vianet Entra Application (client) ID (`ms-cn-byo-v1:*` accounts).
 */
clientId?: string,
/**
 * Optional replacement 21Vianet Entra tenant UUID or domain (`ms-cn-byo-v1:*` accounts; blank resets to `organizations`).
 */
tenant?: string,
/**
 * Optional update policy for an optional client secret (`ms-cn-byo-v1:*` accounts).
 */
clientSecret?: OAuthClientSecretUpdate, };

export type OAuthSessionRequest = { sessionId: string, };

export type OAuthSessionHandle = { sessionId: string, };

export type ConfirmOAuthMailbox = { sessionId: string, emailAddress: string, };

export type CreateOAuthAccount = { sessionId: string, requestId: string, profile: AccountProfileInput, };

export type OAuthSignInResult = { "kind": "verified", emailAddress: string, } | { "kind": "needsMailbox", suggestion: string | null, };

export type AuthenticationInput = { "kind": "password", } & ({ "mode": "shared", password: SecretUpdate, } | { "mode": "separate", imapPassword: SecretUpdate, smtpPassword: SecretUpdate, } | { "mode": "pop3", password: SecretUpdate, smtpPassword: SecretUpdate | null, }) | { "kind": "oauth2", configuration: OAuth2Configuration, };

export type ProxyKind = "socks5" | "httpConnect";

export type DnsPolicy = "proxy";

export type ProxyAuthenticationInput = { username: string, password: SecretUpdate, };

export type RouteInput = { "kind": "direct" } | { "kind": "inherit" } | { "kind": "custom", proxyKind: ProxyKind, host: string, port: number, dns: DnsPolicy,
/**
 * HTTPS images may delegate target DNS to this configured proxy.
 */
imageProxyDns: boolean,
/**
 * Explicit grant for the endpoint supplied in this request. Never persisted.
 */
confirmImageProxyDns: boolean, authentication: ProxyAuthenticationInput | null, };

export type AccountProfileInput = { displayName: string,
/**
 * `#rrggbb`, or `null` for the neutral default.
 */
color: string | null,
/**
 * The name recipients see in `From`; `null` or empty sends with the bare
 * address. Unlike `displayName` it is never shown only to the user.
 */
senderName: string | null,
/**
 * Prefer known provider artwork when available; omitted defaults to true.
 */
useProviderIcon: boolean,
/**
 * Optional per-account override of the global history sync window.
 */
syncWindow: SyncWindow | null,
/**
 * Optional per-account override of the global mail sync interval.
 */
syncInterval: SyncInterval | null,
/**
 * Optional per-account override of the global offline download window.
 */
offlineWindow: OfflineWindow | null, };

export type ConnectionInput = { emailAddress: string, providerId: string | null, authentication: AuthenticationInput, route: RouteInput, } & ({ backend: EwsBackend, ews: EwsConnectionConfig, } | { backend: GraphBackend, } | { backend: LocalBackend, } | { backend: Pop3Backend, pop3: Pop3Connection,
/**
 * POP3 accounts may send through an optional SMTP server. Without one
 * the account is receive-only and the outbox never starts.
 */
smtp?: ConnectionConfig, } | { imap: ConnectionConfig, smtp: ConnectionConfig, });

export type AccountConfigInput = { displayName: string,
/**
 * `#rrggbb`; omitted or `null` for the neutral default.
 */
color: string | null,
/**
 * The name recipients see in `From`; omitted, `null` or empty for none.
 */
senderName: string | null,
/**
 * Prefer known provider artwork when available; omitted defaults to true.
 */
useProviderIcon: boolean,
/**
 * Optional per-account override of the global history sync window.
 */
syncWindow: SyncWindow | null,
/**
 * Optional per-account override of the global mail sync interval.
 */
syncInterval: SyncInterval | null,
/**
 * Optional per-account override of the global offline download window.
 */
offlineWindow: OfflineWindow | null, emailAddress: string, providerId: string | null, authentication: AuthenticationInput, route: RouteInput, } & ({ backend: EwsBackend, ews: EwsConnectionConfig, } | { backend: GraphBackend, } | { backend: LocalBackend, } | { backend: Pop3Backend, pop3: Pop3Connection,
/**
 * POP3 accounts may send through an optional SMTP server. Without one
 * the account is receive-only and the outbox never starts.
 */
smtp?: ConnectionConfig, } | { imap: ConnectionConfig, smtp: ConnectionConfig, });

export type CreateAccountRequest = { requestId: string, config: AccountConfigInput, };

export type LocalFolderSourcePolicy = "reject" | "migrateLocalFolders";

export type UpdateConnectionRequest = { accountId: string, expectedRevision: number, connection: ConnectionInput, confirmAuthoritativeDestroy?: boolean, localFolderSourcePolicy?: LocalFolderSourcePolicy, };

export type UpdateProfileRequest = { accountId: string, profile: AccountProfileInput, };

export type AccountIcon = { "kind": "preset", id: string, } | { "kind": "emoji", value: string, } | { "kind": "custom", hash: string, mimeType: string, };

export type AccountIconInput = { "kind": "preset", id: string, } | { "kind": "emoji", value: string, } | { "kind": "upload", dataBase64: string, };

export type SetAccountIconRequest = { accountId: string,
/**
 * `null` clears the custom icon and restores the default provider logo / initial.
 */
icon: AccountIconInput | null, };

export type AccountCustomIconData = { hash: string, mimeType: string,
/**
 * Base64-encoded image bytes (`image/png` or sanitized `image/svg+xml`).
 */
data: string, };

export type UpdateAccountRouteRequest = { accountId: string, expectedRevision: number, route: RouteInput, };

export type RemoveAccountRequest = { accountId: string, expectedRevision: number, confirmAuthoritativeDestroy?: boolean, };

export type AccountRemoval = { accountId: string,
/**
 * Includes every deleted local draft so hosts can retire its editor.
 */
draftIds: Array<string>,
/**
 * Local removal committed; host-owned credentials will be retried later.
 */
credentialsPending: boolean, };

export type CredentialTrust = "trusted" | "needsConfirmation";

export type AuthenticationSummary = { id: string, generation: number, passwordConfigured: boolean, trust: CredentialTrust, };

export type PasswordAuthenticationSummary = { mode: AuthenticationMode, imap: AuthenticationSummary, smtp: AuthenticationSummary, };

export type EwsAuthenticationSummary = { credential: AuthenticationSummary, };

export type Pop3AuthenticationSummary = { pop3: ProtocolAuthenticationSummary, smtp?: ProtocolAuthenticationSummary, };

export type ProtocolAuthenticationSummary = { id: string, generation: number, credentialConfigured: boolean, trust: CredentialTrust, };

export type OAuthAuthenticationState = "connected" | "needsReauthorization";

export type OAuthAuthenticationSummary = { configuration: OAuth2Configuration, state: OAuthAuthenticationState, imap: ProtocolAuthenticationSummary, smtp: ProtocolAuthenticationSummary, };

export type AccountAuthenticationSummary = { "kind": "password" } & PasswordAuthenticationSummary | { "kind": "oauth2" } & OAuthAuthenticationSummary | { "kind": "ewsNtlm" } & EwsAuthenticationSummary | { "kind": "pop3" } & Pop3AuthenticationSummary | { "kind": "local" };

export type ProxyAuthenticationSummary = { username: string, passwordConfigured: boolean, trust: CredentialTrust, };

export type RouteConfig = { "kind": "direct" } | { "kind": "inherit" } | { "kind": "custom", proxyKind: ProxyKind, host: string, port: number, dns: DnsPolicy,
/**
 * Defaults closed when reading snapshots written before this policy existed.
 */
imageProxyDns: boolean, authentication: ProxyAuthenticationSummary | null, };

export type ConnectionStatus = "unverified";

export type Account = { id: string,
/**
 * Version of the connection settings. Profile changes do not advance it.
 */
revision: number, displayName: string,
/**
 * `#rrggbb`, or `null` for the neutral default. Defaulted so credential
 * journals written before colors existed still load.
 */
color: string | null,
/**
 * The name recipients see in `From`, or `null` to send the bare address.
 */
senderName: string | null,
/**
 * Appearance only. Defaults to true for credential journals from older builds.
 */
useProviderIcon: boolean,
/**
 * Optional custom icon overriding the default provider logo / initial.
 */
icon?: AccountIcon,
/**
 * Optional per-account override of the global history sync window.
 */
syncWindow: SyncWindow | null,
/**
 * Optional per-account override of the global mail sync interval.
 */
syncInterval: SyncInterval | null,
/**
 * Optional per-account override of the global offline download window.
 */
offlineWindow: OfflineWindow | null, emailAddress: string, providerId: string | null, mailboxSourceId: string, authentication: AccountAuthenticationSummary, route: RouteConfig, routeRevision: number,
/**
 * The initial application default is direct at revision 1.
 */
defaultRouteRevision: number | null, connectionStatus: ConnectionStatus, createdAt: string, updatedAt: string, } & ({ backend: EwsBackend, ews: EwsConnectionConfig, } | { backend: GraphBackend, } | { backend: LocalBackend, } | { backend: Pop3Backend, pop3: Pop3Connection,
/**
 * POP3 accounts may send through an optional SMTP server. Without one
 * the account is receive-only and the outbox never starts.
 */
smtp?: ConnectionConfig, } | { imap: ConnectionConfig, smtp: ConnectionConfig, });

export type DiscoverEwsSettings = { emailAddress: string, route: RouteInput, targetGrant: string | null, username: string | null, password: string | null, };

export type EwsDiscoveryStatus = "found" | "authRequired" | "confirmationRequired" | "notFound" | "rejected" | "network" | "proxy" | "tls" | "timeout" | "unsupported" | "protocol";

export type EwsSettingsDiscovery = { status: EwsDiscoveryStatus, endpoint: EwsConnectionConfig | null, source: string | null, targetGrant: string | null, };

export type VerifyAccountConnection = { accountId: string, expectedRevision: number,
/**
 * Unique per attempt, so closing an old view cannot cancel a newer attempt.
 */
verificationId: string, };

export type VerifyIdentitySmtp = { accountId: string, identityId: string, verificationId: string, };

export type CancelConnectionVerification = { accountId: string, verificationId: string, };

export type VerifyDraftConnection = { verificationId: string, connection: ConnectionInput, };

export type CancelDraftVerification = { verificationId: string, };

export type ConnectionVerificationStatus = "verified" | "failed";

export type ConnectionVerificationStage = "configuration" | "connection" | "tls" | "authentication" | "mailbox" | "complete";

export type ConnectionVerificationCode = "credentialUntrusted" | "credentialMissing" | "secretStore" | "network" | "proxy" | "tls" | "certificate" | "timeout" | "authentication" | "serverBusy" | "providerPolicy" | "authUnavailable" | "protocol" | "cancelled" | "unsupported" | "configuration";

export type CertificateProblem = "nameMismatch" | "expired" | "notYetValid" | "untrustedIssuer" | "revoked" | "badSignature" | "wrongPurpose" | "other";

export type CertificateDetails = { problem: CertificateProblem, subject: string, issuer: string,
/**
 * DNS names and IP addresses the certificate is valid for.
 */
names: Array<string>,
/**
 * RFC 3339; empty when the certificate cannot be parsed.
 */
notBefore: string, notAfter: string, selfSigned: boolean,
/**
 * Lower-case hexadecimal SHA-256 of the DER certificate.
 */
sha256: string, };

export type ProtocolVerification = { status: ConnectionVerificationStatus, stage: ConnectionVerificationStage, code: ConnectionVerificationCode | null,
/**
 * The refused server certificate, with code `certificate`. The user may
 * trust it by saving its `sha256` as the endpoint's `trustedCertificate`.
 */
certificate?: CertificateDetails, };

export type AccountConnectionVerification = { accountId: string, revision: number, imap: ProtocolVerification, smtp: ProtocolVerification, ews?: ProtocolVerification, graph?: ProtocolVerification, };

export type DraftConnectionVerification = { verificationId: string, imap: ProtocolVerification, smtp: ProtocolVerification, ews?: ProtocolVerification, graph?: ProtocolVerification, };

export type FolderRole = "inbox" | "sent" | "drafts" | "archive" | "junk" | "trash" | "other";

export type FolderOrigin = "remote" | "local";

export type MigrateLocalArchivesOutcome = { movedCount: number, remainingCount: number, };

export type Folder = { id: string, accountId: string, parentId: string | null, name: string, role: FolderRole,
/**
 * `remote` for server folders; `local` for the local container.
 */
origin: FolderOrigin,
/**
 * `false` for IMAP `\Noselect` containers that only group child folders.
 */
selectable: boolean,
/**
 * Whether a successful STATUS has supplied these counts. Unknown is not zero.
 */
countsKnown: boolean,
/**
 * Server unread count; for an inbox minus the locally archived unread mail.
 */
unreadCount: number, totalCount: number,
/**
 * Locally archived messages of this inbox (0 for other folders).
 */
archivedCount: number,
/**
 * Locally archived unread messages of this inbox (0 for other folders).
 */
archivedUnreadCount: number,
/**
 * Actively snoozed messages of this inbox (`None` when 0 or non-inbox).
 */
snoozedCount?: number,
/**
 * Actively snoozed unread messages of this inbox (`None` when 0 or non-inbox).
 */
snoozedUnreadCount?: number,
/**
 * Locally set-aside messages of this inbox (`None` when 0 or non-inbox).
 */
setAsideCount?: number,
/**
 * Locally set-aside unread messages of this inbox (`None` when 0 or non-inbox).
 */
setAsideUnreadCount?: number,
/**
 * `true` when child folders cannot be created under this folder (such as
 * IMAP `\NoInferiors`, flat servers without a hierarchy delimiter, Trash,
 * or provider-managed root containers).
 */
noInferiors?: boolean,
/**
 * `true` when a `FolderRole::Other` folder is provider-managed and must
 * not be renamed or deleted (for example Gmail's `[Gmail]` container).
 */
systemProtected?: boolean,
/**
 * `true` when the server marks this folder as a virtual summary view
 * (`\All`, `\Flagged`, `\Important`), so its unread count must not be
 * added to parent or account totals or shown as a folder unread badge.
 */
virtualSummary?: boolean,
/**
 * `true` when this remote folder is tagged `\All` / `\AllMail`.
 */
allMail?: boolean,
/**
 * `true` when this remote folder is the account's resolved server-archive
 * destination (the active selectable `role == 'archive'` folder, or `\All`
 * on providers such as Gmail).
 */
serverArchiveTarget?: boolean,
/**
 * `true` when the folder is a virtual mirror (`\Flagged`, `\Important`)
 * skipped during automatic background polling and synced on demand when
 * opened directly.
 */
onDemandSync?: boolean,
/**
 * `true` when this folder's effective `role` comes from a user-configured
 * special-folder override rather than server auto-detection.
 */
roleOverridden?: boolean,
/**
 * Zero-based position in the sidebar's Pinned section (`None` when not pinned).
 */
pinnedPosition?: number,
/**
 * Optional custom display label in the sidebar's Pinned section.
 */
pinnedAlias?: string,
/**
 * `true` when hidden from the sidebar's default folder tree.
 */
hidden?: boolean,
/**
 * `true` when automatic background sync is paused by the user (still syncs on demand when opened).
 */
syncPaused?: boolean,
/**
 * `true` when the user asked MailX to keep the folder's bodies available offline.
 */
keepOffline?: boolean,
/**
 * Optional zero-based local display order among siblings under the same parent.
 */
sortOrder?: number, };

export type MailAddress = { name: string | null, address: string, };

export type EmailRecipients = {
/**
 * At most three addresses.
 */
addresses: Array<MailAddress>, total: number, };

export type BodyState = "missing" | "fetching" | "ready" | "failed";

export type BodyFailureCode = "tooLarge" | "corrupt" | "parse" | "stale" | "network" | "authentication" | "providerPolicy" | "protocol" | "storage";

export type PreviewState = "missing" | "ready" | "failed";

export type OfflineState = "offlineReady" | "headersOnly" | "bodyUnavailable";

export type EmailSummary = { id: string, accountId: string, folderId: string, subject: string, from: MailAddress,
/**
 * Leading recipients for Sent-style rows (at most three) and the total.
 */
to: EmailRecipients,
/**
 * Short plain-text excerpt for list rows, never HTML.
 */
preview: string,
/**
 * RFC 3339 timestamp.
 */
receivedAt: string, isRead: boolean, isStarred: boolean, isReplied?: boolean, isForwarded?: boolean, hasAttachment: boolean, bodyState: BodyState, previewState: PreviewState,
/**
 * Derived offline availability (`offlineReady | headersOnly | bodyUnavailable`).
 */
offlineState: OfflineState,
/**
 * Local read or star changes not yet confirmed by the server. A queued
 * folder move is not included, so the desktop still auto-marks a moved
 * message read when it is opened.
 */
pendingChanges: boolean,
/**
 * A copy of an accepted send kept only on this device (`local-sent:` ids).
 */
localOnly: boolean,
/**
 * Archived on this device only (inbox messages; the server still has it in INBOX).
 */
archived: boolean,
/**
 * Parked on this device only in Set Aside (inbox messages; timeless reference).
 */
setAside?: boolean,
/**
 * When actively snoozed, the RFC 3339 timestamp when the reminder is due.
 */
snoozedUntil?: string,
/**
 * When a snoozed message has woken back into the inbox, the RFC 3339 wake timestamp
 * used to place it at the top of Today without changing `received_at`.
 */
snoozeAwakenedAt?: string,
/**
 * True while a woken snoozed message still awaits the user's attention (local-only).
 */
snoozePending?: boolean,
/**
 * When actively watching a sent message for a reply (not yet overdue), the RFC 3339 deadline.
 */
watchReplyUntil?: string,
/**
 * When a watched sent message passed its deadline without a reply, the RFC 3339 overdue timestamp.
 */
watchReplyOverdueAt?: string,
/**
 * True while an overdue watched sent message awaits user follow-up or dismissal.
 */
watchReplyPending?: boolean, isPriority?: boolean, isBlocked?: boolean, category?: MailCategory, categoryGroup?: CategoryGroup,
/**
 * Local user tags attached to this message, ordered by tag `sort_order`.
 */
tagIds?: Array<string>,
/**
 * Plain-text excerpt around a full-text hit in the body or attachment
 * names; `None` when there is no text search or the hit is only in the
 * subject or people.
 */
matchSnippet: Array<SnippetSegment> | null,
/**
 * Set when this row stands for every message of an aggregated sender in
 * the list (see [`EmailListQuery::group_senders`]); the row itself is
 * that sender's newest message in scope.
 */
senderGroup: SenderGroup | null,
/**
 * Set when this row stands for a collapsed conversation in the list
 * (see [`EmailListQuery::group_conversations`]).
 */
threadGroup?: ThreadGroup, };

export type SenderGroup = {
/**
 * Exact subject for a multi-message subject row within this sender rule.
 */
subject?: string,
/**
 * Normalized (ASCII lowercase) sender address.
 */
address: string,
/**
 * Trimmed sender display name when scoped to `(address + senderName)`;
 * `None` for address-wide rules.
 */
senderName?: string,
/**
 * Effective display title (`customName` -> rule `senderName` ->
 * single-sender `from_name`, or `address` when multi-sender).
 */
displayName?: string,
/**
 * User-defined custom display name for this group, if set.
 */
customName?: string, total: number, unread: number, };

export type ThreadParticipant = { name: string | null, address: string, isSelf: boolean, hasUnread: boolean, };

export type ThreadGroup = { conversationId: string,
/**
 * Total deduplicated messages in the conversation (matching `mail_conversation`).
 */
total: number,
/**
 * Unread messages of this conversation within the current list scope.
 */
unread: number,
/**
 * Ordered distinct participants (up to 4) for rendering the participant chain.
 */
participants: Array<ThreadParticipant>,
/**
 * Total distinct participants in the conversation.
 */
participantCount: number,
/**
 * Newest external (non-own) participant, used for the row avatar in non-Sent views.
 */
counterpart?: MailAddress,
/**
 * Visible messages of this conversation within the current list query's scope (newest first).
 */
members: Array<SelectedEmail>,
/**
 * Deduplicated Sent-folder or local-sent siblings of this conversation that
 * are outside the current list query's `members` (newest first).
 */
sentMembers?: Array<SelectedEmail>, };

export type ContactAggregation = {
/**
 * Split this rule by non-empty exact subject. Off for existing rules.
 */
groupBySubject?: boolean,
/**
 * True when this rule exempts the sender from automatic sender grouping.
 */
exempt?: boolean,
/**
 * Normalized (ASCII lowercase) sender address.
 */
address: string,
/**
 * Display name of the newest visible message matching this rule.
 */
name: string | null,
/**
 * Trimmed sender display name when scoped to `(address + senderName)`;
 * `None` for address-wide rules.
 */
senderName?: string,
/**
 * User-defined custom display name, if set.
 */
customName?: string,
/**
 * Effective display title (`customName` -> `senderName` -> single-sender
 * `name`, or `address` when multi-sender).
 */
displayName?: string,
/**
 * True when the underlying `address` has multiple distinct non-empty sender names.
 */
multiSenderAddress?: boolean,
/**
 * Visible messages matching this rule in every account, outside junk and trash.
 */
messageCount: number, latestReceivedAt: string | null, createdAt: string, };

export type SavedContactAggregation = {
/**
 * Split this rule by non-empty exact subject. Off for existing rules.
 */
groupBySubject?: boolean,
/**
 * True when the saved rule was an automatic-grouping exemption.
 */
exempt?: boolean,
/**
 * Normalized (ASCII lowercase) sender address.
 */
address: string, senderName?: string, customName?: string, };

export type ContactSenderPreview = {
/**
 * Normalized (ASCII lowercase) sender address.
 */
address: string,
/**
 * Up to five recent distinct non-empty display names seen on this address.
 */
distinctSenderNames: Array<string>,
/**
 * Total distinct non-empty display names seen on this address (capped at 50).
 */
distinctSenderCount: number,
/**
 * True when the address has multiple senders, existing sub-sender rules,
 * or matches a shared notification relay address with an individual sender name.
 */
isSharedAddress: boolean,
/**
 * Count of existing sub-sender (`address + senderName`) aggregation rules on this address.
 */
existingSubRuleCount: number,
/**
 * True if an address-wide aggregation rule currently exists on this address.
 */
hasAddressRule: boolean, };

export type SenderRuleState = { isPriority: boolean, isBlocked: boolean, categoryOverride?: MailCategory, showInMainList?: boolean, };

export type SenderRule = {
/**
 * Normalized (ASCII lowercase) exact sender address.
 */
address: string,
/**
 * Display name of the newest visible message from this address outside junk and trash.
 */
name: string | null, isPriority: boolean, isBlocked: boolean, categoryOverride?: MailCategory, detectedCategory?: MailCategory, showInMainList?: boolean,
/**
 * Visible messages from this address in every account outside junk and trash.
 */
messageCount: number, latestReceivedAt: string | null, updatedAt: string, };

export type SenderRulesSnapshot = { rules: Array<SenderRule>,
/**
 * Normalized (ASCII lowercase) addresses belonging to the user's accounts or aliases.
 */
ownAddresses: Array<string>, };

export type MailCategory = "personal" | "notifications" | "newsletters" | (string & {});

export type CategoryIcon = "user" | "notification" | "news" | "academic" | "briefcase" | "finance" | "calendar" | "code" | "shopping" | "travel" | "heart" | "shield" | "document" | "chat" | "megaphone" | "folder";

export type CategoryAutoRule = { sendersAndDomains: Array<string>, subjectKeywords: Array<string>, accountIds: Array<string>, };

export type MailCategoryDef = { id: MailCategory, isBuiltin: boolean,
/**
 * Custom display name; empty string for built-in categories means use the localized default name.
 */
name: string, icon: CategoryIcon, color: string, sortOrder: number, enabled: boolean, foldInFocused: boolean, muteNotifications: boolean, autoRule?: CategoryAutoRule, inboxUnreadCount: number, inboxTotalCount: number, createdAt: string, updatedAt: string, };

export type ListMailCategoriesRequest = { accountId?: string, accountIds?: Array<string> | null, };

export type CreateMailCategoryRequest = { name: string, icon: CategoryIcon, color: string, foldInFocused?: boolean, muteNotifications?: boolean, autoRule?: CategoryAutoRule, applyToExisting?: boolean, };

export type UpdateMailCategoryRequest = { id: MailCategory, name?: string, icon?: CategoryIcon, color?: string, enabled?: boolean, foldInFocused?: boolean, muteNotifications?: boolean,
/**
 * `None` leaves `auto_rule` unchanged; `Some(None)` clears it; `Some(Some(rule))` replaces it.
 */
autoRule?: CategoryAutoRule | null, applyToExisting?: boolean, };

export type ReorderMailCategoriesRequest = { categoryIds: Array<MailCategory>, };

export type SetEmailsCategoryRequest = { emailIds: Array<string>,
/**
 * `Some(id)` sets a per-message manual override; `None` clears the manual override (restore auto).
 */
category: MailCategory | null, };

export type PreviousEmailCategoryOverride = { undoVersion?: string, emailId: string, category: MailCategory | null, };

export type SetEmailsCategoryOutcome = { processedCount: number, changedCount: number, previousOverrides: Array<PreviousEmailCategoryOverride>, };

export type RestoreEmailsCategoryRequest = { entries: Array<PreviousEmailCategoryOverride>, };

export type CategoryGroup = { category: MailCategory, total: number, unread: number,
/**
 * Display names (or addresses when unnamed) of up to three most recent distinct senders.
 */
senders: Array<string>, };

export type CategoryUnreadCounts = { notifications: number, newsletters: number, };

export type CategoryUnreadItem = { category: MailCategory, unread: number, };

export type ArchiveInboxCategoryRequest = { category: MailCategory, accountId?: string,
/**
 * Omit for all accounts. An empty list matches no accounts.
 */
accountIds?: Array<string> | null,
/**
 * When true, archive only folded items (excluding main-list passthrough items).
 */
focusedOnly?: boolean, };

export type MailTag = { id: string, name: string, color: string, sortOrder: number, unreadCount: number, totalCount: number, createdAt: string, updatedAt: string, };

export type CreateMailTagRequest = { name: string, color: string, };

export type UpdateMailTagRequest = { id: string, name?: string, color?: string, };

export type ReorderMailTagsRequest = { tagIds: Array<string>, };

export type SetEmailTagsRequest = { undoVersion?: string, emailIds: Array<string>, addTagIds: Array<string>, removeTagIds: Array<string>, };

export type SetEmailTagsOutcome = { processedCount: number, changedCount: number, skippedIds: Array<string>, };

export type MailRuleMatchMode = "all" | "any";

export type MailRuleTextOp = "contains" | "notContains" | "equals" | "domainEquals" | "startsWith" | "endsWith";

export type MailRuleCondition = { "field": "from", op: MailRuleTextOp, values: Array<string>, } | { "field": "recipient", op: MailRuleTextOp, values: Array<string>, } | { "field": "subject", op: MailRuleTextOp, values: Array<string>, } | { "field": "attachment", hasAttachment: boolean, };

export type MailRuleActions = { tagIds: Array<string>, skipInbox: boolean, moveToFolderId: string | null, markRead: boolean, markStarred: boolean, muteNotification: boolean, moveToTrash: boolean, setCategory: MailCategory | null, };

export type MailRule = { id: string, name: string, enabled: boolean, sortOrder: number, accountId: string | null, matchMode: MailRuleMatchMode, conditions: Array<MailRuleCondition>, actions: MailRuleActions, stopProcessing: boolean, hitCount: number, lastHitAt: string | null,
/**
 * Populated when a synced remote folder target has not appeared on this device yet.
 */
unresolvedFolderName: string | null, createdAt: string, updatedAt: string, };

export type UpsertMailRuleRequest = { id: string | null, name: string, enabled: boolean, accountId: string | null, matchMode: MailRuleMatchMode, conditions: Array<MailRuleCondition>, actions: MailRuleActions, stopProcessing: boolean,
/**
 * When updating a synced rule whose remote folder has not appeared on this
 * device yet, setting this to `true` preserves `move_to_folder_remote_name`.
 */
keepUnresolvedFolder?: boolean, };

export type RunMailRuleRequest = { ruleId: string | null, draft: UpsertMailRuleRequest | null, includeArchived: boolean, };

export type MailRulePreviewSample = { id: string, accountId: string, from: MailAddress, subject: string, receivedAt: string, };

export type MailRulePreview = { totalMatched: number, actionableCount: number, capped: boolean, samples: Array<MailRulePreviewSample>, };

export type MailRuleRunOutcome = { matchedCount: number, appliedCount: number, capped: boolean, };

export type ContactSource = "manual" | "autoSent" | "import" | "remote";

export type ContactEmail = {
/**
 * Normalized ASCII-lowercased exact email address.
 */
address: string,
/**
 * Optional short label (`work`, `personal`, `other`, or custom).
 */
label: string, isPrimary: boolean, };

export type ContactEmailInput = { address: string, label: string, isPrimary: boolean, };

export type Contact = { id: string, bookId: string, displayName: string, emails: Array<ContactEmail>, company: string, title: string, phone: string, notes: string, isStarred: boolean, source: ContactSource, groupIds: Array<string>, createdAt: string, updatedAt: string, };

export type UpsertContactInput = { id?: string | null, displayName: string, emails: Array<ContactEmailInput>, company: string, title: string, phone: string, notes: string, isStarred: boolean, groupIds: Array<string>, };

export type ContactGroup = { id: string, bookId: string, name: string, sortOrder: number, memberCount: number, memberContactIds: Array<string>, createdAt: string, updatedAt: string, };

export type UpsertContactGroupInput = { id?: string | null, name: string,
/**
 * When `Some`, replaces the group's membership with these contact IDs.
 */
memberContactIds?: Array<string> | null, };

export type CollectedContact = {
/**
 * ASCII-lowercased email address.
 */
address: string,
/**
 * Newest non-empty display name seen in correspondence, if any.
 */
name: string | null, sentCount: number, receivedCount: number,
/**
 * RFC 3339 timestamp of the newest exchange with this address.
 */
lastInteractionAt: string,
/**
 * RFC 3339 timestamp of the newest message sent to this address, if any.
 */
lastSentAt?: string | null,
/**
 * RFC 3339 timestamp of the newest message received from this address, if any.
 */
lastReceivedAt?: string | null, };

export type CollectedContactSort = "frequency" | "recent";

export type VcardImportResult = { imported: number, updated: number, skipped: number, };

export type VcardExportResult = { vcardText: string, count: number, };

export type MergeContactsInput = { targetId: string, sourceIds: Array<string>, displayName: string, primaryAddress?: string | null, company: string, title: string, phone: string, notes: string, isStarred: boolean, };

export type CsvImportResult = { imported: number, updated: number, skipped: number, };

export type CsvExportResult = { csvText: string, count: number, };

export type ContactInteractionStats = { address: string, sentCount: number, receivedCount: number, lastInteractionAt: string, };

export type CorrespondentAttachment = { emailId: string, accountId: string, attachment: AttachmentSummary, subject: string, from: MailAddress, receivedAt: string, isOutbound: boolean, };

export type CorrespondentAttachmentsPage = { items: Array<CorrespondentAttachment>, uncachedMessageCount: number, };

export type OrganizationPeer = { contactId: string | null, displayName: string, address: string, company: string, title: string, isSaved: boolean, };

export type ContextParticipantRole = "from" | "to" | "cc";

export type ContextParticipant = { key: string, contactId: string | null, displayName: string, primaryAddress: string, addresses: Array<string>, role: ContextParticipantRole, isSelf: boolean, isStarred: boolean, isPriority: boolean, company: string, title: string, notes: string, };

export type EmailContextSnapshot = { anchorEmailId: string, focusAddress: string | null, focusName: string | null, participants: Array<ContextParticipant>, coRecipientEmails: Array<EmailSummary>, fromCorrespondent: Array<EmailSummary>, toCorrespondent: Array<EmailSummary>, sharedAttachments: Array<CorrespondentAttachment>, sameOrgPeers: Array<OrganizationPeer>, };

export type ExtractedContactProfile = { displayName: string | null, company: string | null, title: string | null, phone: string | null, sourceEmailId: string | null, sourceReceivedAt: string | null, };

export type AiContactSignatureResult = { needsConsent: boolean, profile: ExtractedContactProfile | null, };

export type ContactSuggestion = {
/**
 * Display name: saved contact display name, group name, or newest mail display name.
 */
name: string | null,
/**
 * UTF-16 `[start, end)` code-unit span in `name` matched by the query, when `name` matched.
 */
nameMatch?: [number, number],
/**
 * ASCII-lowercased address (empty for contact-group suggestions).
 */
address: string,
/**
 * Saved contact ID when backed by a formal contact.
 */
contactId?: string,
/**
 * Contact group ID when this suggestion expands a mailing group.
 */
groupId?: string,
/**
 * Primary email addresses of members when `group_id` is set.
 */
groupMembers?: Array<MailAddress>,
/**
 * True when this entry comes from a saved contact (rather than mail history).
 */
isSaved?: boolean, };

export type SnippetSegment = { text: string, hit: boolean, };

export type BlockedScope = "exclude" | "only" | "include";

export type EmailListQuery = {
/**
 * `None` searches every account.
 */
accountIds: Array<string> | null, folderId: string | null,
/**
 * Matches folders with this role in every selected account, e.g. a unified inbox.
 */
folderRole: FolderRole | null,
/**
 * Folders with these roles are left out, e.g. junk and trash in the
 * Starred view. Only narrows the result; an explicit `folder_role` is
 * not affected by it. Empty (the default) excludes nothing.
 */
excludeFolderRoles: Array<FolderRole>,
/**
 * `None` hides archived messages, except in a text search, which finds them.
 */
archive: ArchiveScope | null,
/**
 * When `Some(true)`, lists the resolved server-archive folder of each scoped
 * account (and on `\All` accounts excludes messages still present in Inbox,
 * Sent, Drafts, Trash, or Junk).
 */
serverArchive?: boolean,
/**
 * `None` hides actively snoozed messages, except in a text search, which finds them.
 */
snooze?: SnoozeScope,
/**
 * `None` hides set-aside messages, except in a text search, which finds them.
 */
setAside?: SetAsideScope,
/**
 * When true on an Inbox query, also resurface overdue watched Sent messages at top of Inbox.
 */
includeOverdueWatches?: boolean,
/**
 * Unified "Reminders & Follow-ups" list filter (`all`, `due`, `snoozed`, `watching`).
 */
reminderFilter?: ReminderViewFilter, text: string | null,
/**
 * Sender display name or email substring/keyword search.
 */
fromQuery?: string | null,
/**
 * Recipient (`To` / `Cc`) display name or email substring/keyword search.
 */
toQuery?: string | null,
/**
 * Keyword search restricted to the message subject.
 */
subjectQuery?: string | null,
/**
 * Keyword search restricted to the cached body text / preview.
 */
bodyQuery?: string | null,
/**
 * Keyword search restricted to attachment filenames.
 */
attachmentQuery?: string | null, unread: boolean | null,
/**
 * Messages that pass the `unread` filter whatever their read state, so
 * mail opened from an Unread view stays listed after it is read. Every
 * other filter still applies. At most [`MAX_KEEP_IDS`].
 */
keepIds: Array<string>,
/**
 * Match the local desired star state, including pending server writes.
 */
starred: boolean | null, priority?: boolean | null, blocked?: BlockedScope | null, category?: MailCategory | null, focusedInbox?: boolean | null, tagId?: string | null,
/**
 * Multi-tag AND filter used when combining tag filters in search.
 */
tagIds?: Array<string>, hasAttachment: boolean | null,
/**
 * Only messages from this sender address (case-insensitive). Local Sent
 * copies match on the account's own address.
 */
fromAddress: string | null,
/**
 * Optional sender display name filter paired with `from_address` (trimmed,
 * ASCII case-insensitive). Rejected when `from_address` is `None`.
 */
fromSenderName?: string | null,
/**
 * Exact subject within a from_address scope (case sensitive).
 */
exactSubject?: string | null,
/**
 * Select unread single rows without changing the original grouping scope.
 */
selectUnreadOnly?: boolean | null,
/**
 * Bidirectional correspondence filter: matches messages received from OR sent
 * to any of these normalized email addresses (including local Sent copies).
 * Mutually exclusive with `from_address` / `from_sender_name`.
 */
correspondentAddresses?: Array<string>,
/**
 * Collapse messages of aggregated senders into one row each. Ignored in
 * a text search and together with `from_address`.
 */
groupSenders: boolean,
/**
 * Automatically collapse non-exempt senders with two or more in-scope
 * messages into one `SenderGroup` row when `group_senders` is active.
 */
autoGroupSenders?: boolean,
/**
 * Collapse messages sharing a conversation into one row each. Ignored in
 * search, exact-subject, snoozed, blocked, junk, and trash views.
 */
groupConversations?: boolean, receivedAfter: string | null, receivedBefore: string | null, limit: number | null, cursor: string | null, };

export type Coverage = { headersComplete: boolean,
/**
 * At least one matching selectable folder exceeded the per-round UID limit.
 */
windowCapped: boolean, bodiesComplete: boolean,
/**
 * True when every matching selectable folder has synced all available history.
 */
historyReachedEnd: boolean,
/**
 * Messages in scope whose body text is in the local search index.
 */
indexedBodies: number, syncedAfter: string | null, syncedBefore: string | null, };

export type EmailPage = { items: Array<EmailSummary>, nextCursor: string | null, coverage: Coverage, };

export type MailOverviewQuery = {
/**
 * RFC 3339; the last time the user looked at the Now page. `None` asks
 * for no new-mail section: `newMail` is then empty. The caller decides
 * what to send on first use (for example the start of today).
 */
since: string | null,
/**
 * RFC 3339; exactly fourteen strictly ascending instants, each the start
 * of a local day, the last one the start of today and not in the future.
 * Day `i` runs to the next start, the last day to now. Omitted or `null`
 * asks for no activity section.
 */
dayStarts?: Array<string>,
/**
 * Omitted or null includes all accounts. An empty selection includes none.
 */
accountIds?: Array<string> | null, };

export type AccountMailCount = { accountId: string, count: number, };

export type NewMailOverview = { total: number,
/**
 * Only accounts with new mail, ordered by account id.
 */
accounts: Array<AccountMailCount>,
/**
 * The newest five, newest first.
 */
latest: Array<EmailSummary>,
/**
 * The senders of that new mail by lowercased address, in the scope of
 * `total`: most messages first, then the most recent, at most five.
 * Empty without `since`.
 */
senders: Array<OverviewSender>, };

export type CodeCandidate = { emailId: string, accountId: string, folderId: string, from: MailAddress,
/**
 * RFC 3339.
 */
receivedAt: string,
/**
 * The stored body state, as in [`OverviewCode`].
 */
bodyState: BodyState, };

export type OverviewCode = { emailId: string, accountId: string, folderId: string, from: MailAddress, code: string,
/**
 * RFC 3339.
 */
receivedAt: string,
/**
 * The stored body state, so hosts can key the shared verification-code
 * status (which reads the full body) to the same message version.
 */
bodyState: BodyState, };

export type RecentAttachment = { email: EmailSummary,
/**
 * Names of the non-inline attachments, known once the body has been
 * downloaded; empty before that. Untrusted text from the sender.
 */
fileNames: Array<string>,
/**
 * Metadata of the non-inline attachments (`id`, `filename`, `mimeType`,
 * `size`), known once the body has been downloaded; empty before that.
 */
attachments?: Array<AttachmentSummary>, };

export type OverviewSnoozes = { awakened: Array<EmailSummary>, dueTodayCount: number, activeCount: number, nextDueAt: string | null, overdueWatches?: Array<EmailSummary>, activeWatchCount?: number, nextWatchDueAt?: string, };

export type OverviewActionItem = { email: EmailSummary, item: DetectedActionItem, };

export type AwaitingReplyItem = { email: EmailSummary, draftId?: string, };

export type DayActivity = {
/**
 * RFC 3339 UTC; the requested day start, normalized.
 */
start: string, received: number, };

export type OverviewContact = {
/**
 * Lowercased.
 */
address: string,
/**
 * The most recent non-empty display name among the counted messages.
 * Untrusted text.
 */
name: string | null, count: number, };

export type OverviewSender = {
/**
 * Lowercased.
 */
address: string,
/**
 * The most recent non-empty display name among the counted messages.
 * Untrusted text.
 */
name: string | null, count: number,
/**
 * Validated `List-Unsubscribe` targets from the newest matching message
 * that carries them, when available in SQLite.
 */
unsubscribe?: EmailUnsubscribe,
/**
 * Owning account id of a recent matching message (preferring the one that
 * carries `unsubscribe`), used when opening a `mailto:` unsubscribe draft.
 */
sampleAccountId?: string, };

export type TodayActivity = {
/**
 * Inbox mail received since the last day start, as the inbox lists it:
 * locally archived mail is left out.
 */
received: number,
/**
 * How many of those are unread.
 */
unread: number, };

export type OverviewActivity = {
/**
 * One entry per requested day start, oldest first: inbox mail received
 * that day, locally archived mail included. Junk, Trash and Sent never
 * count. The last day ends at `generatedAt`.
 */
days: Array<DayActivity>,
/**
 * Sum of the last seven days.
 */
receivedLastWeek: number,
/**
 * Sum of the seven days before them.
 */
receivedPreviousWeek: number,
/**
 * Messages of the unified Sent view (sent-role folders and local Sent
 * copies, a copy matched to its server copy counted once) in the last
 * seven days.
 */
sentLastWeek: number,
/**
 * The same for the seven days before them.
 */
sentPreviousWeek: number,
/**
 * Whether the local cache can be trusted to hold both weeks, so the
 * week-over-week comparison means something. True only when every
 * account has an inbox and every current inbox and sent-role folder
 * generation has finished at least one sync round not capped by the
 * per-round limit (a later round in progress keeps it), is not capped
 * now, and started its sync window at least one UTC day before the
 * first day start (the margin covers servers that read the window's
 * date in their own time zone).
 */
previousWeekComplete: boolean,
/**
 * At most three addresses with the most messages in the last seven days:
 * inbox mail received from them (archived included) plus Sent view
 * messages addressed to them. Only addresses the Sent view holds at least
 * one message to qualify, and the accounts' own addresses never do.
 * Most messages first, then the most recent.
 */
topContacts: Array<OverviewContact>, today: TodayActivity, };

export type MailOverview = { newMail: NewMailOverview,
/**
 * Starred unread messages, in the Starred view's scope.
 */
starredUnread: number,
/**
 * Unread inbox messages from priority senders.
 */
priorityUnread?: number,
/**
 * Up to six newest unread inbox messages belonging to the Focused Inbox main list.
 */
focusedUnread?: Array<EmailSummary>,
/**
 * Unread counts of folded non-main-list inbox messages (`notifications`, `newsletters`).
 */
categoryUnread?: CategoryUnreadCounts,
/**
 * Dynamic unread counts across all enabled folded inbox categories (built-in and custom).
 */
categoryUnreads?: Array<CategoryUnreadItem>,
/**
 * Senders with at least three unread messages in the unified inbox
 * (locally archived mail left out), most unread first, then the most
 * recent; at most five.
 */
unreadSenders: Array<OverviewSender>,
/**
 * Newest first, at most three, from the last fifteen minutes.
 */
verificationCodes: Array<OverviewCode>,
/**
 * Inbox messages from the same fifteen minutes whose subject looks like
 * a verification mail but that have no code here yet (no preview, no
 * downloaded body, or none found). Newest first, at most five. Hosts
 * hand them to the shared verification-code recognizer, which may
 * download the body; one counts as a code only once it answers.
 */
codeCandidates: Array<CodeCandidate>,
/**
 * Newest first, at most five inbox messages from the last seven days.
 */
recentAttachments: Array<RecentAttachment>,
/**
 * Awakened snoozed messages awaiting acknowledgement and today's upcoming snooze summary.
 */
snoozes?: OverviewSnoozes,
/**
 * Up to six pending calendar invitations (`.ics`) and extracted action items from recent inbox mail.
 */
actionItems?: Array<OverviewActionItem>,
/**
 * Up to five recent read personal messages addressed directly to the user with no reply yet.
 */
awaitingReplies?: Array<AwaitingReplyItem>,
/**
 * Received, sent and contact statistics of the last two weeks; present
 * only when the query sent `dayStarts`.
 */
activity?: OverviewActivity,
/**
 * RFC 3339; the core's clock when the overview was computed. The code
 * and attachment windows end here, and so does the last activity day.
 */
generatedAt: string, };

export type ConversationPage = { messages: Array<EmailSummary>,
/**
 * True when local headers might be incomplete (some older messages may be missing).
 */
possiblyIncomplete: boolean, };

export type SelectedEmail = { id: string, accountId: string, folderId: string, isRead: boolean, isStarred: boolean, archived: boolean, localOnly: boolean, setAside?: boolean, snoozed?: boolean, watchingReply?: boolean, tagIds?: Array<string>, senderAddress?: string, };

export type EmailSelection = { items: Array<SelectedEmail>, truncated: boolean, };

export type AttachmentSummary = { id: string, filename: string, mimeType: string, size: number, isInline: boolean, };

export type EmailBody = { text: string | null, hasHtml: boolean, truncated: boolean, remoteImagesBlocked: number, };

export type EmailUnsubscribe = { webUrl: string | null, mailtoUrl: string | null, oneClick?: boolean, };

export type EmailDetail = { summary: EmailSummary, to: Array<MailAddress>, cc: Array<MailAddress>,
/**
 * The alias that received the message, when one matched its headers.
 */
receivedAs: string | null, replyTo: Array<MailAddress>,
/**
 * `None` until `summary.body_state` is `ready`.
 */
body: EmailBody | null, bodyFailure: BodyFailureCode | null, attachments: Array<AttachmentSummary>,
/**
 * Validated `List-Unsubscribe` targets when the message provides one.
 */
unsubscribe?: EmailUnsubscribe, };

export type AuthMechanismStatus = "pass" | "fail" | "softfail" | "neutral" | "none" | "temperror" | "permerror" | "policy";

export type AuthCheckResult = { status: AuthMechanismStatus, detail: string | null, };

export type MailAuthSummary = { authservId: string | null, spf: AuthCheckResult | null, dkim: AuthCheckResult | null, dmarc: AuthCheckResult | null, };

export type SenderDateInfo = {
/**
 * RFC 3339 UTC timestamp parsed from the `Date` header.
 */
sentAtUtc: string,
/**
 * Wall-clock local date-time (`YYYY-MM-DD HH:MM:SS`) in the sender's offset.
 */
senderLocalTime: string,
/**
 * Fixed UTC offset in minutes (e.g., `+480` for `UTC+08:00`, `-480` for `UTC-08:00`).
 */
utcOffsetMinutes: number,
/**
 * Human-readable offset label (e.g., `UTC+08:00`, `UTC-05:00`).
 */
utcOffsetLabel: string,
/**
 * False when the `Date` header uses `-0000` (RFC 5322 §3.3) or omits a zone.
 */
localZoneKnown: boolean, };

export type OriginSourceKind = "clientIp" | "providerRelay" | "unavailable";

export type EmailOriginInsight = { kind: OriginSourceKind, clientIp: string | null, clientIpHeader: string | null, relayProvider: string | null, relayHost: string | null, };

export type DeliveryHop = {
/**
 * 1-based chronological hop index (1 = earliest hop, N = final delivery).
 */
hop: number, fromHost: string | null, byHost: string | null, withProtocol: string | null, ip: string | null, timestampUtc: string | null, };

export type EmailHeaderInsights = { available: boolean, senderDate: SenderDateInfo | null, auth: MailAuthSummary, origin: EmailOriginInsight, hops: Array<DeliveryHop>, hopsTruncated: boolean, messageId: string | null, returnPath: string | null, userAgent: string | null, rawHeaders: string, rawHeadersTruncated: boolean, };

export type VerificationCodeState = "unchecked" | "ready" | "notFound" | "ambiguous" | "unavailable";

export type VerificationCodeStatus = { emailId: string, state: VerificationCodeState, code: string | null, recognitionId: string | null, };

export type VerificationCodeCleanup = "disabled" | "queued" | "unavailable" | "failed";

export type VerificationCodeCopyOutcome = { emailId: string, accountId: string, markedRead: boolean, cleanup: VerificationCodeCleanup, deletion: EmailDeletion | null, };

export type SyncPhase = "syncing" | "idle" | "failed";

export type SyncFailureCode = "authentication" | "signInRequired" | "serverBusy" | "providerPolicy" | "credentialUntrusted" | "credentialMissing" | "network" | "proxy" | "tls" | "certificate" | "timeout" | "unsupported" | "protocol" | "folderUnavailable" | "flagsIncomplete" | "storage";

export type SyncFailure = { code: SyncFailureCode, message: string,
/**
 * Sanitized protocol or network reason, for display only.
 */
detail: string | null,
/**
 * Fixed classification when `code == SyncFailureCode::Certificate`.
 */
certificateProblem?: CertificateProblem,
/**
 * Whether the worker will try again on its own.
 */
willRetry: boolean, };

export type FolderSyncPhase = "waiting" | "syncing" | "idle" | "failed";

export type FolderSyncState = { folderId: string, phase: FolderSyncPhase, lastSyncedAt: string | null, failure: SyncFailure | null,
/**
 * RFC 3339 time the current run of failures began; cleared on success.
 * Survives round boundaries so a host can wait before showing a
 * retryable failure that may just be a network blip.
 */
failureSince: string | null, dataRevision: number, };

export type AccountSyncState = { accountId: string, mailboxSourceId: string | null,
/**
 * Incremented synchronously whenever account settings restart the worker.
 */
generation: number,
/**
 * Event order within the worker generation.
 */
sequence: number,
/**
 * Complete LIST commits; consumers refresh the folder tree on change.
 */
folderRevision: number, folders: Array<FolderSyncState>, phase: SyncPhase,
/**
 * RFC 3339 time of the last entirely successful round in this session.
 */
lastSyncedAt: string | null, failure: SyncFailure | null,
/**
 * RFC 3339 time the current run of retryable failures began; cleared by a
 * fully successful round or a new worker generation.
 */
failureSince: string | null, };

export type BackfillPhase = "running" | "paused" | "failed";

export type BackfillControlAction = "pause" | "resume" | "cancel";

export type AccountBackfillTask = { accountId: string, phase: BackfillPhase, targetDate: string | null, coveredSince: string | null, fetched: number, total: number | null, activeFolderName: string | null, failure: SyncFailure | null, };

export type SyncWindow = "days30" | "days90" | "year1" | "all";

export type ArchiveMode = "local" | "server";

export type ThemeMode = "system" | "light" | "dark";

export type AppIcon = "dark" | "light";

export type MailTheme = "follow" | "light";

export type WeekStartsOn = "sunday" | "monday" | "tuesday" | "wednesday" | "thursday" | "friday" | "saturday";

export type ConversationMode = "readerOnly" | "listAndReader" | "off";

export type QuoteFoldMode = "always" | "conversationOnly" | "never";

export type ThreadOrder = "oldestFirst" | "newestFirst";

export type ThreadExpand = "all" | "unreadAndLatest";

export type SidebarMotion = "full" | "selection" | "off";

export type SidebarFolderStyle = "standard" | "compact";

export type AppearanceSettings = { theme: ThemeMode, appIcon: AppIcon, windowTranslucency: boolean,
/**
 * `""` or a lowercase `#rrggbb` color.
 */
accentColor: string,
/**
 * `""` or comma-separated font families, tried in order.
 */
interfaceFont: string,
/**
 * `""` or comma-separated font families for message bodies, tried in order.
 */
mailFont: string, mailTheme: MailTheme,
/**
 * Root interface font size in CSS pixels, `14..=20`.
 */
interfaceFontSize: number,
/**
 * Base message body font size in CSS pixels, `12..=20`.
 */
mailFontSize: number, attachmentDisplay: AttachmentDisplay,
/**
 * Where the attachment list sits inside an open message card.
 */
attachmentPosition: AttachmentPosition, listDensity: ListDensity,
/**
 * Draw subtle horizontal dividers between rows in message, draft and outbox lists.
 */
listDividers: boolean,
/**
 * Show the check that marks a message whose complete original is on this device.
 */
showOfflineMarker: boolean, previewLines: PreviewLines, mailboxLabel: MailboxLabel,
/**
 * How user mail tags appear on message rows in mail lists.
 */
tagIndicator: TagIndicatorStyle,
/**
 * Where conversation grouping applies across the list and reading pane.
 */
conversationMode?: ConversationMode,
/**
 * Which end of a conversation shows the newest message.
 */
threadOrder: ThreadOrder,
/**
 * Which messages open expanded by default when entering a conversation.
 */
threadExpand: ThreadExpand,
/**
 * Collapse long runs of middle collapsed messages in long conversations.
 */
collapseLongThreads: boolean,
/**
 * Where trailing quoted messages in received replies are folded behind a toggle.
 */
foldQuotedReplies: QuoteFoldMode, groupByDate: boolean, weekStartsOn: WeekStartsOn,
/**
 * Interactive motion level for the sidebar and folded icon rail.
 */
sidebarMotion: SidebarMotion,
/**
 * How nested folders are drawn in the sidebar.
 */
sidebarFolderStyle: SidebarFolderStyle, };

export type SystemFont = { family: string, label: string, };

export type RemoteImagePolicy = "ask" | "automatic" | "never";

export type ImageFetchError = "targetBlocked" | "proxyPolicyRequired" | "dns" | "connect" | "proxy" | "tls" | "httpStatus" | "notFound" | "unsupportedType" | "invalidImage" | "tooLarge" | "timeout" | "cancelled";

export type RemoteImageRole = "decorative" | "content" | "important";

export type RemoteImageStatus = { index: number,
/**
 * First occurrence of this URL in the bound document.
 */
group: number, role: RemoteImageRole, loading: boolean, error: ImageFetchError | null, };

export type SecuritySettings = { remoteImages: RemoteImagePolicy,
/**
 * Look sender avatars up on Gravatar (which learns a hash of each sender
 * address) and DuckDuckGo / Google (which learn non-personal sender domains).
 * On by default; can be turned off in Privacy & Security settings.
 */
senderAvatars: boolean,
/**
 * Lowercased exact sender addresses whose remote images load without asking
 * when `remote_images` is `Ask`.
 */
trustedImageSenders?: Array<string>,
/**
 * Lowercased sender domains (without leading `@`) whose remote images load
 * without asking when `remote_images` is `Ask`.
 */
trustedImageDomains?: Array<string>, };

export type ReadingMode = "split" | "single";

export type AccountGroup = { id: string, name: string, color: string | null, accountIds: string[], };

export type SidebarSettings = {
/**
 * Item ids fixed in the non-scrolling top header (below Compose).
 */
header: Array<string>,
/**
 * Item ids in the primary scrolling list.
 */
main: Array<string>,
/**
 * Item ids tucked inside the collapsible "More" section.
 */
more: Array<string>,
/**
 * Item ids hidden from the sidebar and folded rail.
 */
hidden: Array<string>,
/**
 * Ordered lower sidebar section ids (e.g. `pinned`, `tags`, `mailboxes`, `localFolders`).
 */
sections?: Array<string>,
/**
 * Lower sidebar section ids currently collapsed by the user
 * (`pinned`, `tags`, `mailboxes`; `localFolders` uses per-account tree expansion).
 */
collapsedSections?: Array<string>,
/**
 * Hide the lower `Tags` section when `true`.
 */
hideTagsSection?: boolean,
/**
 * Canonical UUIDs of user tags pinned into the `Pinned` section.
 */
pinnedTagIds?: Array<string>,
/**
 * Interleaved order tokens (`folder:<id>` / `tag:<uuid>`) for the `Pinned` section.
 */
pinnedOrder?: Array<string>,
/**
 * Per-account custom placement for the virtual `Archived` row in the account folder tree:
 * maps account id -> `"__start__"` (before all root folders) or local root `folder_id`.
 */
archivedPlacement?: { [key in string]?: string }, };

export type LayoutSettings = {
/**
 * Width of the navigation sidebar, `220..=420`.
 */
navWidth: number,
/**
 * The navigation sidebar is folded to its icon rail. A narrow window may
 * show the rail on its own without changing this.
 */
navCollapsed: boolean,
/**
 * Width of the message list beside the reader, `300..=2000`, applied when
 * the window opens. In a window that is too narrow for it, list and reader
 * shrink together, each down to its own minimum.
 */
listWidth: number,
/**
 * The reader beside the message list is folded away. Like the sidebar's
 * rail, this survives a restart: the window comes back as it was left.
 */
readerCollapsed: boolean,
/**
 * Whether to show the list and reader side by side or one at a time.
 */
readingMode: ReadingMode,
/**
 * Width of the assistant's own island beside the mail, `320..=560`.
 */
assistantWidth: number,
/**
 * Width of the contacts list pane beside the contact detail pane, `260..=800`.
 */
contactsListWidth: number,
/**
 * Whether the reader's email context & participants inspector is open.
 */
contextInspectorOpen: boolean,
/**
 * Display order only; unknown account ids are ignored by the UI.
 */
accountOrder: Array<string>,
/**
 * Custom collapsible account groups in the Mailboxes sidebar section.
 */
accountGroups?: Array<AccountGroup>,
/**
 * Top-level interleaved order of `group:<uuid>` and ungrouped `account:<uuid>` tokens.
 */
accountTreeOrder?: Array<string>,
/**
 * User placement and ordering of top-level sidebar views.
 */
sidebar: SidebarSettings, };

export type LayoutSettingsPatch = { navWidth?: number, navCollapsed?: boolean, listWidth?: number, readerCollapsed?: boolean, readingMode?: ReadingMode, assistantWidth?: number, contactsListWidth?: number, contextInspectorOpen?: boolean, accountOrder?: Array<string>, accountGroups?: Array<AccountGroup>, accountTreeOrder?: Array<string>, sidebar?: SidebarSettings, };

export type AttachmentDisplay = "full" | "compact" | "hover";

export type AttachmentPosition = "bottom" | "top";

export type ListDensity = "compact" | "default" | "comfortable";

export type PreviewLines = "none" | "one" | "two" | "three";

export type MailboxLabel = "name" | "bar" | "icon";

export type TagIndicatorStyle = "dotAndName" | "dotOnly" | "hidden";

export type NotificationAction = "star" | "read" | "archive" | "delete";

export type NotificationScope = "all" | "mainList" | "priorityOnly";

export type NotificationSound = "system" | "chime" | "ding" | "droplet" | "bubble" | "marimba" | "sparkle" | "knock" | "chord" | "none";

export type NotificationSettings = { enabled: boolean,
/**
 * Include sender and subject. Off, a notification only says how many.
 */
showPreview: boolean,
/**
 * Also notify while the MailX window is in front.
 */
whenFocused: boolean, sound: NotificationSound,
/**
 * Accounts whose new mail never notifies.
 */
mutedAccounts: Array<string>,
/**
 * Lowercased sender addresses whose new mail never notifies.
 */
mutedSenders: Array<string>,
/**
 * Flash the tray icon when new mail arrives while the MailX window is
 * not in front, until the window is opened. Only hosts with a tray that
 * can flash use it (Windows).
 */
trayFlash: boolean,
/**
 * Only notify for mail from priority senders (still subject to account and
 * sender mute rules).
 */
priorityOnly?: boolean,
/**
 * Scope of new-mail notifications (`all`, `mainList`, `priorityOnly`).
 */
scope?: NotificationScope,
/**
 * Quick-action buttons shown on single-message Windows notifications
 * (and previewed on test notifications). Defaults to star, read, archive.
 */
actions?: Array<NotificationAction>,
/**
 * System/browser notifications when user-scheduled reminders (snooze,
 * watch-for-reply, etc.) become due. Independent of passive new-mail mutes
 * and foreground suppression.
 */
remindersEnabled?: boolean,
/**
 * Persistent top-center in-app reminder banner when reminders become due.
 */
remindersInAppBanner?: boolean,
/**
 * Flash the Windows tray icon when reminders become due while MailX is not focused.
 */
remindersTrayFlash?: boolean, };

export type BadgeSettings = { enabled: boolean,
/**
 * Accounts whose unread mail is left out of the number.
 */
excludedAccounts: Array<string>,
/**
 * Include unacknowledged due reminders (awakened read snoozes and overdue
 * watch-for-reply messages) in the app badge count.
 */
includeReminders?: boolean, };

export type NowAmbientMode = "full" | "static" | "off";

export type NowArrangement = "auto" | "fixed";

export type NowSettings = { arrangement: NowArrangement,
/**
 * Module ids in the user's order; empty means the default order.
 */
order: Array<string>,
/**
 * Module ids that are never shown.
 */
hidden: Array<string>,
/**
 * Backdrop animation mode (`full`, `static`, or `off`).
 */
ambientMode?: NowAmbientMode,
/**
 * Registered ambient scene id; empty string means the default (`auto`).
 */
ambientScene?: string, };

export type ComposeOpenMode = "window" | "floating" | "inline";

export type ComposeSettings = {
/**
 * Account used for new mail outside any account's folders; `""` for none.
 * It is not checked against the accounts here: a missing account falls
 * back to the first one when a draft is created.
 */
defaultAccountId: string,
/**
 * One of 0 (send at once), 5, 10, 20, 30 or 60.
 */
undoSendSeconds: number,
/**
 * Where new mail, replies and continued drafts open. Files written
 * before the setting existed open a composer window.
 */
openMode: ComposeOpenMode,
/**
 * Automatically add newly messaged UI recipients to the default local
 * contact book once the undo-send window completes. Off by default.
 */
autoSaveContacts?: boolean,
/**
 * True once the user dismissed the in-composer reminder to enable
 * `auto_save_contacts`.
 */
autoSaveContactsPromptDismissed?: boolean,
/**
 * Fold the sender and recipient rows into one summary line while the
 * cursor is in the body (sending.md section 17.2). On by default; turning
 * it off keeps the full header expanded while writing.
 */
collapseHeader?: boolean,
/**
 * Automatically insert a short light-blue horizontal divider above visual
 * signatures when creating or switching a draft's signature. On by default.
 */
signatureDivider?: boolean, };

export type McpSettings = {
/**
 * Off until the user turns it on.
 */
enabled: boolean,
/**
 * Lets connected MCP clients move mail to Trash (never permanent delete).
 * Off until the user explicitly turns it on in Settings.
 */
allowTrash: boolean,
/**
 * Lets connected MCP clients request sanitized HTML bodies via
 * `mailx_mail_read` (`includeHtml: true`). Off until explicitly confirmed.
 */
readHtml: boolean,
/**
 * Maximum simultaneous authenticated local MCP sessions (4..=64, default 32).
 */
maxConnections: number,
/**
 * Account IDs excluded from MCP access. Newly added accounts not listed
 * here remain accessible by default.
 */
excludedAccounts: Array<string>, };

export type LanguagePreference = "system" | "zh-CN" | "en" | "zh-TW" | "ja";

export type SupportedLocale = "zh-CN" | "en" | "zh-TW" | "ja";

export type CloseBehavior = "ask" | "background" | "quit";

export type UpdateSource = "github" | "cnb";

export type StartupView = "inbox" | "now";

export type GeneralSettings = { language: LanguagePreference,
/**
 * Download new versions automatically and install on a normal application
 * exit. Update checks always run; the desktop never restarts by itself.
 */
autoUpdate: boolean,
/**
 * Preferred host for desktop update checks and downloads (`github` by
 * default, or `cnb` mirror); the other source acts as fallback.
 */
updateSource: UpdateSource,
/**
 * Ask until the user chooses whether closing should keep MailX running.
 * The desktop host applies platform and tray availability constraints.
 */
closeBehavior: CloseBehavior,
/**
 * Destroy the main window WebView when closing to background (or during
 * silent login startup) to release UI memory; keep only the Rust core.
 */
releaseUiInBackground: boolean,
/**
 * Linux 桌面端启动时选择兼容渲染路径，仅保存在本机。
 */
linuxGraphicsCompatibility?: boolean,
/**
 * Optional macOS menu bar shortcut.
 */
showMenuBarIcon: boolean,
/**
 * Show the configured unread badge count next to the macOS menu bar icon even while the Dock icon remains visible.
 */
showMenuBarUnreadCount: boolean, hideDockInBackground: boolean,
/**
 * Hide the main window only on a registered desktop login launch. The
 * desktop host still requires an available Dock/tray recovery entry.
 */
silentStart: boolean,
/**
 * Single-key mail shortcuts in the main window (`j`, `e`, `s`, ...).
 * Modifier shortcuts such as Cmd/Ctrl+N stay on regardless.
 */
singleKeyShortcuts: boolean,
/**
 * The view shown when the main window starts: the Now page (the default,
 * also for files written before the setting existed) or the unified inbox
 * (now-page.md section 2).
 */
startupView: StartupView,
/**
 * Host-chosen default folder for saving attachments. Ignored by general
 * settings patches and only updated through the native folder picker.
 */
downloadDirectory: string | null,
/**
 * Prompt with the system save dialog before saving an attachment. When
 * false and `download_directory` is set, attachments save directly there.
 */
askDownloadLocation: boolean, };

export type DefaultNetworkRoute = { "kind": "system" } | { "kind": "direct" } | { "kind": "custom", proxyKind: ProxyKind, host: string, port: number, username: string, imageProxyDns: boolean, };

export type NetworkSettings = { route: DefaultNetworkRoute, };

export type NetworkProxyPasswordState = { configured: boolean, };

export type NetworkProxySecretScope = "network" | "translation" | "ai" | "e2eeSync";

export type NetworkProxyTestPassword = { "kind": "none" } | { "kind": "stored", scope: NetworkProxySecretScope, } | { "kind": "inline", value: string, };

export type NetworkRouteTestInput = { "kind": "system" } | { "kind": "proxy", proxyKind: ProxyKind, host: string, port: number, username: string, password: NetworkProxyTestPassword, };

export type DetectedSystemProxy = { proxyKind: ProxyKind, host: string, port: number, };

export type NetworkTestStepId = "proxyConnect" | "targetConnect";

export type NetworkTestStepStatus = "passed" | "failed" | "skipped";

export type NetworkTestFailureKind = "dnsFailed" | "connectionRefused" | "timeout" | "authFailed" | "protocolError" | "proxyRejected" | "targetUnreachable" | "tlsFailed" | "connectFailed" | "blockedByPolicy";

export type NetworkTestStepResult = { step: NetworkTestStepId, status: NetworkTestStepStatus, durationMs: number | null, failure: NetworkTestFailureKind | null,
/**
 * Numeric HTTP status when an HTTP CONNECT proxy rejected the tunnel (e.g. 407, 502).
 * Never contains untrusted text or headers from the proxy.
 */
httpStatus: number | null, };

export type NetworkRouteTestResult = { ok: boolean, targetHost: string, targetPort: number, checkedSystemProxy: boolean, detectedSystemProxy: DetectedSystemProxy | null, steps: Array<NetworkTestStepResult>, };

export type InboxView = "focused" | "split" | "simple";

export type SubjectChangeThreading = "keep" | "split";

export type ConversationDeleteSentPolicy = "ask" | "keepSent" | "includeSent";

export type OfflineWindow = "off" | "days7" | "days30" | "days90" | "year1" | "all";

export type SyncInterval = "seconds30" | "minute1" | "minutes3" | "minutes5" | "minutes15" | "manual";

export type SwipeAction = "none" | "read" | "archive" | "snooze" | "setAside" | "delete" | "star" | "summary" | "aiTranslate";

export type MailSettings = {
/**
 * Background full-message offline download window across regular remote folders.
 */
offlineWindow?: OfflineWindow,
/**
 * Copy newly arrived, unambiguous verification codes to the system clipboard.
 * Independent of notification delivery; never cleans up the email.
 */
autoCopyVerificationCodes: boolean,
/**
 * After a dedicated verification-code copy succeeds, mark that email as read.
 */
markVerificationMailReadAfterCopy: boolean,
/**
 * After a dedicated verification-code copy succeeds, move that email to
 * the account's Trash. Never authorizes a permanent deletion.
 */
trashVerificationMailAfterCopy: boolean,
/**
 * Global default synchronization history depth; individual accounts may override.
 */
syncWindow: SyncWindow,
/**
 * Global default mail check frequency; individual accounts may override.
 */
syncInterval?: SyncInterval,
/**
 * Highlight detected dates and high-signal action phrases in the reader body.
 */
detectActionItems: boolean,
/**
 * Show the reply / reply all / forward strip at the bottom of a message card in the reader.
 */
quickReplyBar: boolean,
/**
 * Action for a left swipe on a message in the mail list. Defaults to archive.
 */
swipeLeft: SwipeAction,
/**
 * Action for a right swipe on a message in the mail list. Defaults to toggling read status.
 */
swipeRight: SwipeAction,
/**
 * Automatically mark unread messages as read when opened in the reader.
 */
autoMarkAsRead: boolean,
/**
 * Seconds to wait after opening an unread message before automatically marking
 * it as read (`0`, `1`, `2`, `3`, or `5`), when `auto_mark_as_read` is enabled.
 */
autoMarkAsReadDelaySeconds?: number,
/**
 * Automatically mark unread messages as read when archived locally or moved to Trash.
 */
markReadOnArchiveOrDelete: boolean,
/**
 * Global default archive behavior (`local` for zero-surprise upgrade compatibility;
 * `server` to move mail into the account's server Archive folder / Gmail All Mail).
 */
archiveMode?: ArchiveMode,
/**
 * Per-account archive mode overrides keyed by canonical lowercase account UUID.
 * Accounts omitted from this map inherit `archive_mode`.
 */
accountArchiveModes?: { [key in string]?: ArchiveMode },
/**
 * Inbox list presentation mode (`focused`, `simple`).
 */
inboxView?: InboxView,
/**
 * How conversation threading handles replies whose normalized base subject changed.
 */
subjectChangeThreading?: SubjectChangeThreading,
/**
 * How deleting a conversation outside Sent handles Sent messages in that thread.
 */
conversationDeleteSent?: ConversationDeleteSentPolicy,
/**
 * Exclude folded non-main-list categories from Inbox folder unread counts and badge.
 */
unreadCountsMainListOnly?: boolean,
/**
 * Resurface overdue Watch-for-Reply sent messages at the top of Inbox.
 */
resurfaceOverdueWatchInInbox?: boolean,
/**
 * Automatically collapse messages from any non-exempt sender with two or
 * more matching messages into one row in Inbox and custom folders.
 */
autoGroupSenders?: boolean, };

export type MailProfile = { id: string, name: string, color: string, accountIds: string[], defaultSenderAccountId: string | null, };

export type ProfilesSettings = { profiles: Array<MailProfile>,
/**
 * `None` selects the built-in All Accounts view.
 */
activeProfileId: string | null,
/**
 * Index zero is Command-1. Empty positions keep their number after deletion.
 */
shortcutSlots: (string | null)[], };

export type ProfilesSettingsPatch = { profiles?: Array<MailProfile>,
/**
 * Omit to preserve the current selection. Send null to select All Accounts.
 */
activeProfileId?: string | null, shortcutSlots?: (string | null)[], };

export type AppSettings = { general: GeneralSettings, network: NetworkSettings, mail: MailSettings, appearance: AppearanceSettings, security: SecuritySettings, layout: LayoutSettings, notifications: NotificationSettings, badge: BadgeSettings, compose: ComposeSettings, mcp: McpSettings, translation: TranslationSettings, assistant: AssistantSettings, now: NowSettings, profiles: ProfilesSettings, };

export type SettingsPatch = { general?: GeneralSettings, mail?: MailSettings, appearance?: AppearanceSettings, security?: SecuritySettings, layout?: LayoutSettingsPatch, notifications?: NotificationSettings, badge?: BadgeSettings, compose?: ComposeSettings, translation?: TranslationSettings, assistant?: AssistantSettings, now?: NowSettings, profiles?: ProfilesSettingsPatch, network?: NetworkSettings, };

export type SettingsSnapshot = { settings: AppSettings,
/**
 * False until a settings file exists on disk.
 */
stored: boolean,
/**
 * The previous file could not be used and was moved to `settings.json.bak`.
 */
recovered: boolean, effectiveLocale: SupportedLocale,
/**
 * Monotonic within this settings-store lifetime; never persisted.
 */
revision: number, };

export type SettingsChanged = { revision: number, };

export type AvatarKind = "photo" | "icon";

export type FlagWriteBack = { accountId: string,
/**
 * Changes the server confirmed; the list's "waiting" markers may clear.
 */
sent: number,
/**
 * Starred changes kept on this device only because the folder cannot store
 * the flag.
 */
localOnlyStars: number, };

export type MailChangeSource = "user" | "mcp" | "ai";

export type MailStateChangeKind = "flags" | "archive" | "unarchive" | "undoArchive" | "setAside" | "unsetAside" | "undoSetAside" | "snooze" | "unsnooze" | "undoSnooze" | "snoozeAwakened" | "watchReply" | "unwatchReply" | "undoWatchReply" | "reminderDue" | "reminderDismissed" | "senderRule" | "tags" | "categories" | "rules" | "actionItems";

export type MailStateChanged = { accountIds: Array<string>, emailIds: Array<string>, source: MailChangeSource, kind: MailStateChangeKind, changedCount: number,
/**
 * A short-lived, one-use capability delivered only to the trusted UI.
 */
undoToken: string | null, };

export type BodyDownloadProgress = { emailId: string, downloadedBytes: number,
/**
 * Total wire bytes expected (`Some` from the IMAP literal declaration or
 * known `RFC822.SIZE`; `None` only when neither is known).
 */
totalBytes: number | null, done: boolean, };

export type MessagesDeleted = { accountId: string, deleted: number, givenBack: number, };

export type EmailDeletion = { batchId: string,
/**
 * RFC 3339, UTC.
 */
undoUntil: string,
/**
 * `true` when the messages are expunged for good instead of going to
 * Trash (they were in Trash, or the account has none).
 */
permanent: boolean,
/**
 * Ids skipped by a `partial` request, in input order; always empty
 * otherwise.
 */
skippedIds: Array<string>, };

export type LocalFolderDeletion = { folderId: string,
/**
 * Present messages moved into Trash (their ids and bodies are unchanged).
 */
movedMessages: number, trashFolderId: string, };

export type DeleteFolderStrategy = "moveToTrash" | "permanent";

export type FolderDeletion = { folderId: string,
/**
 * All deleted folder ids in the subtree, including `folder_id`.
 */
deletedFolderIds: Array<string>,
/**
 * Messages moved into Trash before removing the folder (0 for permanent
 * deletion or providers whose folder delete preserves messages).
 */
movedMessages: number, trashFolderId: string | null, };

export type FolderEmptyOutcome = { folderId: string, deletedCount: number, };

export type FolderRoleEntry = { role: FolderRole, overrideFolderId: string | null, detectedFolderId: string | null, effectiveFolderId: string | null, };

export type AccountFolderRoles = { accountId: string, roles: Array<FolderRoleEntry>, };

export type FolderPreferencePatch = { folderId: string, pinned?: boolean,
/**
 * `Some("")` (or whitespace) clears the alias; non-empty sets a trimmed 1..=120 char alias.
 */
pinnedAlias?: string, hidden?: boolean, syncPaused?: boolean, keepOffline?: boolean, };

export type FolderOfflinePhase = "idle" | "downloading" | "paused" | "complete";

export type OfflinePauseReason = "syncPaused" | "network" | "authentication" | "providerPolicy" | "protocol" | "storage";

export type OfflineFailureCount = { code: BodyFailureCode, count: number, };

export type FolderOfflineStatus = { folderId: string, accountId: string, keepOffline: boolean,
/**
 * True when this folder is only participating because of the global
 * `offlineWindow` setting (not an explicit per-folder `keep_offline` or
 * one-shot download). Hidden from the sidebar folder tree.
 */
windowOnly?: boolean, phase: FolderOfflinePhase, pauseReason?: OfflinePauseReason,
/**
 * Messages whose complete RFC 5322 payload is stored locally.
 */
done: number,
/**
 * Known linked messages in the folder considered for offline download.
 */
total: number,
/**
 * Messages permanently skipped (oversized, corrupt, or stale).
 */
failed: number,
/**
 * Bytes of complete bodies kept for offline use in this folder.
 */
bytes: number,
/**
 * Known bytes of distinct pending full-message requests in this snapshot.
 */
estimatedBytes: number, fetchPositions?: number, networkRequests?: number, unknownSizeRequests?: number, failureReasons?: Array<OfflineFailureCount>, };

export type OfflineDownload = { accountId: string, folders: Array<FolderOfflineStatus>,
/**
 * Message IDs newly cached/pinned since the previous event for this account.
 */
cachedEmailIds?: Array<string>, };

export type FolderOfflineStorage = { folderId: string, accountId: string, folderName: string, accountName: string, keepOffline?: boolean, bytes: number, messages: number, };

export type OfflineStorageSummary = { totalBytes: number, totalMessages: number, folders: Array<FolderOfflineStorage>, };

export type FolderOfflineEstimate = { folderId: string, accountId: string, keepOffline?: boolean, total: number, ready: number, pending: number, failed: number, estimatedBytes: number, fetchPositions?: number, networkRequests?: number, unknownSizeRequests?: number, failureReasons?: Array<OfflineFailureCount>,
/**
 * Free space on the volume that holds the local data directory, when known.
 */
diskFreeBytes: number | null,
/**
 * `false` when the folder still has unsynced remote history to backfill.
 */
historyComplete: boolean, };

export type FolderTransferKind = "export" | "backup";

export type FolderTransferPhase = "preparing" | "downloading" | "writing" | "complete" | "cancelled" | "failed";

export type FolderTransferProgress = { jobId: string, folderId: string, kind: FolderTransferKind, phase: FolderTransferPhase, done: number, total: number, skipped: number, bytes: number, };

export type FolderExportStatus = "saved" | "ready" | "cancelled";

export type FolderExportOutcome = { status: FolderExportStatus, filename: string, totalCount: number, exportedCount: number, skippedCount: number, bytesWritten: number, failureReasons?: Array<OfflineFailureCount>, };

export type FolderBackupStatus = "complete" | "cancelled";

export type FolderBackupOutcome = { status: FolderBackupStatus,
/**
 * Target local folder created for this backup (`None` if cancelled before any batch committed).
 */
targetFolder: Folder | null, totalCount: number, backedUpCount: number, skippedCount: number, failureReasons?: Array<OfflineFailureCount>, };

export type LocalFolderSave = {
/**
 * The new messages in the local folder, in input order.
 */
copiedIds: Array<string>,
/**
 * The scheduled deletion of the originals, when the user asked for it.
 */
deletion: EmailDeletion | null,
/**
 * The copies committed but the requested deletion could not be scheduled.
 */
deletionFailed?: boolean, };

export type LocalImportReport = { batchId: string, folderId: string, imported: number, duplicates: number, failed: number, };

export type MessagesMoved = { accountId: string, moved: number, givenBack: number, pending: number, unresolved: number, };

export type EmailMove = { batchId: string,
/**
 * RFC 3339, UTC. For a local move this is the moment it was carried out.
 */
undoUntil: string,
/**
 * Whether `undo_move` can still take the move back. False for a move
 * into a local folder, which happened at once.
 */
undoable: boolean,
/**
 * How many restored messages the server no longer holds a copy of. They
 * are back in the inbox on this device only.
 */
serverCopiesGone: number,
/**
 * Ids skipped by a `partial` request, in input order; always empty
 * otherwise.
 */
skippedIds: Array<string>, };

export type MoveBatchCursor = { updatedAt: string, batchId: string, };

export type MoveBatchQuery = { accountId: string, before: MoveBatchCursor | null, };

export type MoveBatch = { batchId: string, updatedAt: string, version: string, total: number, executing: number, pending: number, unresolved: number, confirmed: number, returned: number, cancelled: number, unconfirmed: number, needsNotice: boolean, };

export type MoveBatchPage = { batches: Array<MoveBatch>, next: MoveBatchCursor | null, };

export type MoveBatchKey = { accountId: string, batchId: string, version: string, };

export type MoveDetailQuery = { batch: MoveBatchKey, after: string | null, };

export type MoveOriginal = { batch: MoveBatchKey, emailId: string, };

export type MoveFlagIntent = { flag: string, wanted: boolean, operation: string, };

export type MoveItemState = "executing" | "pending" | "unresolved";

export type MoveItem = { emailId: string, subject: string, state: MoveItemState, reason: string | null, hasBody: boolean, complete: boolean, pinned: boolean, hasDraft: boolean, actionIds: Array<string>, flags: Array<MoveFlagIntent>, };

export type MoveDetailPage = { items: Array<MoveItem>, next: string | null, };

export type SaveMoveOriginal = { original: MoveOriginal, targetFolderId: string, requestId: string, };

export type DiscardMoveFlag = { original: MoveOriginal, flag: string, operation: string, };

export type ArchiveScope = "exclude" | "only" | "include";

export type ArchiveOutcome = { processedCount: number, changedCount: number,
/**
 * For the trusted host UI only. Tool results must not expose this token.
 */
undoToken: string | null,
/**
 * Ids a `partial` request skipped, in input order; always empty otherwise.
 */
skippedIds: Array<string>, };

export type SetAsideScope = "exclude" | "only" | "include";

export type SetAsideOutcome = { processedCount: number, changedCount: number,
/**
 * For the trusted host UI only. Tool results must not expose this token.
 */
undoToken: string | null,
/**
 * Ids a `partial` request skipped, in input order; always empty otherwise.
 */
skippedIds: Array<string>, };

export type SnoozeScope = "exclude" | "only" | "include";

export type SnoozeOutcome = { processedCount: number, changedCount: number,
/**
 * For the trusted host UI only.
 */
undoToken: string | null,
/**
 * Ids a `partial` request skipped, in input order; always empty otherwise.
 */
skippedIds: Array<string>, };

export type SnoozeDueItem = { emailId: string, accountId: string, accountName: string, from: MailAddress, subject: string, isPriority?: boolean, };

export type SnoozeDue = { count: number, items: Array<SnoozeDueItem>, };

export type ReminderKind = "snooze" | "watchReply";

export type ReminderViewFilter = "all" | "due" | "snoozed" | "watching";

export type ReminderItem = {
/**
 * Stable reminder identifier (`snooze:<account_id>:<archive_key>` or `watchReply:<account_id>:<archive_key>`).
 */
id: string, kind: ReminderKind, accountId: string, accountName: string,
/**
 * Current message id to open (`messages.id` or `local-sent:<outbox_id>`).
 */
emailId: string, conversationId?: string,
/**
 * Counterpart to display: sender for Snooze; primary recipient for WatchReply.
 */
counterpart: MailAddress, additionalRecipients?: number, subject: string,
/**
 * Original message timestamp (`received_at` or `sent_at` / `accepted_at`).
 */
messageAt: string,
/**
 * Scheduled deadline while upcoming, or wake/overdue timestamp once due.
 */
dueAt: string,
/**
 * True when due/overdue and awaiting user attention; false when upcoming.
 */
isDue: boolean,
/**
 * Whether the underlying message is already read (always true for sent watches;
 * used by Web badge calculation to avoid double-counting unread awakened snoozes).
 */
isRead?: boolean, };

export type AccountReminderCounts = { accountId: string, dueCount: number, upcomingCount: number, };

export type RemindersSnapshot = { due: Array<ReminderItem>, upcomingCount: number, accounts: Array<AccountReminderCounts>, };

export type RemindersDue = { count: number, items: Array<ReminderItem>, };

export type FlagBatchItemOutcome = "unchanged" | "queued" | "localOnly" | "failed";

export type FlagBatchItem = { emailId: string, outcome: FlagBatchItemOutcome,
/**
 * Set only when `outcome` is `failed`.
 */
code: ErrorCode | null, };

export type FlagBatchOutcome = { results: Array<FlagBatchItem>, };

export type MarkReadScope = { "kind": "folder", folderId: string, } | { "kind": "account", accountId: string, } | { "kind": "archived", accountId: string | null, } | { "kind": "setAside", accountId: string | null, } | { "kind": "unifiedRole", role: FolderRole, } | { "kind": "inboxCategory", category: MailCategory, accountId: string | null, focusedOnly?: boolean, } | { "kind": "tag", tagId: string, };

export type MarkScopeReadOutcome = { changedCount: number, };

export type NewMailMessage = { emailId: string, from: MailAddress, subject: string,
/**
 * RFC 3339 timestamp.
 */
receivedAt: string, isPriority?: boolean, inMainList?: boolean, };

export type NewMail = { accountId: string, accountName: string,
/**
 * Every new message, including those not described below.
 */
count: number,
/**
 * All arrivals in this sync round, newest first, so a host can identify
 * verification mail before grouping. Empty when previews are turned off.
 */
messages: Array<NewMailMessage>, };

export type EmailPreviewItem = { emailId: string, preview: string, previewState: PreviewState, };

export type EmailPreviews = { items: Array<EmailPreviewItem>, };

export type SentCopiesChanged = { accountId: string, };

export type AvatarImage = { mimeType: string,
/**
 * Base64 of the re-encoded, validated image.
 */
data: string, kind: AvatarKind, };

export type DraftKind = "new" | "reply" | "replyAll" | "forward";

export type DraftOrigin = "user" | "mcp" | "ai";

export type Draft = { id: string, accountId: string,
/**
 * The address it is sent from; `null` is the account's primary address
 * (identities.md section 3).
 */
senderAddress: string | null, kind: DraftKind,
/**
 * The message this draft answers or forwards. Cleared if that message
 * disappears; the quoted text and headers were copied at creation.
 */
sourceEmailId: string | null, to: Array<MailAddress>, cc: Array<MailAddress>, bcc: Array<MailAddress>, subject: string,
/**
 * Sanitized, authoritative editable HTML fragment.
 */
bodyHtml: string,
/**
 * Read-only plain-text projection generated by the core.
 */
bodyText: string,
/**
 * Original `Message-ID` in angle brackets, for replies.
 */
inReplyTo: string | null,
/**
 * Space-separated `<message-id>` list, for replies.
 */
references: string | null, createdAt: string, updatedAt: string,
/**
 * Advances on every saved change; updates must present the one they saw.
 */
revision: number,
/**
 * Original subject of the message being replied to (for subject-change detection in composer).
 */
sourceSubject?: string,
/**
 * True when the user explicitly detached a reply draft from its original conversation.
 */
threadDetached?: boolean, attachments: Array<DraftAttachmentSummary>, origin: DraftOrigin,
/**
 * The template last applied to this draft, if it still exists.
 */
templateId: string | null,
/**
 * Fingerprint of the content the app produced (at creation or when a
 * template was applied). While the draft still matches it, the user has
 * not written anything: a new draft counts as blank, and switching
 * templates needs no confirmation. `null` once nothing app-made is left
 * to compare with, e.g. drafts created with text by MCP.
 */
untouchedFingerprint: string | null,
/**
 * Lowercased addresses in `to`, `cc`, and `bcc` added by the currently
 * applied template so switching or clearing templates replaces only them.
 */
templateRecipients?: DraftTemplateRecipients, };

export type DraftSummary = { id: string, accountId: string,
/**
 * `null` is the account's primary address.
 */
senderAddress: string | null, kind: DraftKind, sourceEmailId: string | null, to: Array<MailAddress>, subject: string,
/**
 * Start of the body on one line.
 */
preview: string, updatedAt: string, revision: number, origin: DraftOrigin, };

export type CreateDraftRequest = {
/**
 * `null` picks the default sender account, else the first account.
 */
accountId: string | null,
/**
 * One of the account's sending addresses; omitted picks the account's
 * default address. With `accountId` null, the account that
 * has this address sends it.
 */
senderAddress?: string, to: Array<MailAddress>, cc: Array<MailAddress>, bcc: Array<MailAddress>, subject: string, bodyHtml: string, clientMutationId: string,
/**
 * Optional signature override; omitted uses the sending account's default.
 */
signature?: DraftSignatureSelection,
/**
 * Optional template override; omitted uses the sending account's default
 * for this kind of draft.
 */
template?: DraftTemplateSelection, };

export type CreateDraftFromRequest = { emailId: string,
/**
 * `reply`, `replyAll`, `forward` or `new` (edit the message as a brand-new mail).
 */
kind: DraftKind, clientMutationId: string,
/**
 * One of the account's sending addresses; omitted picks the account's
 * default address, or the one the message was sent to
 * (identities.md section 5).
 */
senderAddress?: string,
/**
 * Optional signature override; omitted uses the sending account's default.
 */
signature?: DraftSignatureSelection,
/**
 * Optional template override; omitted uses the sending account's default
 * for this kind of draft.
 */
template?: DraftTemplateSelection,
/**
 * Optional plain-text excerpt selected by the user; when present on a
 * `reply` or `replyAll`, quotes only this excerpt instead of the full body.
 */
quotedText?: string, };

export type UpdateDraftRequest = { id: string, expectedRevision: number,
/**
 * `null` keeps the current sender account.
 */
accountId: string | null,
/**
 * One of the account's sending addresses; `null` is its primary
 * address. Omitted keeps the current one, or uses the new account's
 * default address when `accountId` changes the account.
 */
senderAddress?: string | null, to: Array<MailAddress>, cc: Array<MailAddress>, bcc: Array<MailAddress>, subject: string, bodyHtml: string,
/**
 * Explicitly detach (`Some(true)`) or re-attach (`Some(false)`) a reply draft's threading headers.
 */
detachThread?: boolean, };

export type AddAttachmentRequest = { draftId: string, expectedRevision: number,
/**
 * The name the host got from the user; the core cleans it up.
 */
fileName: string, };

export type RemoveAttachmentRequest = { draftId: string, attachmentId: string, expectedRevision: number, };

export type DraftAttachmentSummary = { id: string, fileName: string, mediaType: string, size: number, origin: AttachmentOrigin,
/**
 * An image shown inside the body through `cid:`; not listed as a file.
 */
inline: boolean,
/**
 * The Content-ID, without angle brackets, that the body's `<img>` uses.
 * Set exactly when `inline` is true.
 */
contentId: string | null,
/**
 * A regular attachment a template brought in; switching templates
 * replaces it.
 */
fromTemplate: boolean, };

export type InlineImage = { attachmentId: string,
/**
 * Without angle brackets.
 */
contentId: string, fileName: string, };

export type SignatureImage = { id: string, fileName: string, mediaType: string, size: number, contentId: string, };

export type StagedSignatureImage = { id: string, fileName: string, mediaType: string, size: number, contentId: string, blobHash: string, };

export type Signature = { id: string, name: string,
/**
 * Sanitized HTML fragment; its profile follows `editor_mode`.
 */
bodyHtml: string,
/**
 * Read-only plain-text projection generated by the core.
 */
bodyText: string, editorMode: SignatureEditorMode, images: Array<SignatureImage>,
/**
 * Whether this signature is the global default for accounts set to follow default.
 */
isDefault: boolean, createdAt: string, updatedAt: string, };

export type SignatureEditorMode = "visual" | "source";

export type GlobalReplySignatureMode = { "mode": "followNew" } | { "mode": "none" } | { "mode": "specific", signatureId: string, };

export type AccountSignatureMode = { "mode": "followDefault" } | { "mode": "none" } | { "mode": "specific", signatureId: string, };

export type AccountReplySignatureMode = { "mode": "auto" } | { "mode": "followGlobal" } | { "mode": "sameAsNew" } | { "mode": "none" } | { "mode": "specific", signatureId: string, };

export type AccountSignatureDefault = { accountId: string, selection: AccountSignatureMode, };

export type AccountReplySignatureDefault = { accountId: string, selection: AccountReplySignatureMode, };

export type SignaturesState = { signatures: Array<Signature>, accountDefaults: Array<AccountSignatureDefault>,
/**
 * Global reply/forward default signature (`followNew` when omitted).
 */
replyDefault: GlobalReplySignatureMode,
/**
 * Per-account reply/forward signature overrides (omitted accounts use `auto`).
 */
accountReplyDefaults: Array<AccountReplySignatureDefault>, };

export type SaveSignatureRequest = { id: string | null, name: string, bodyHtml: string,
/**
 * Omitted keeps the stored mode when updating and uses `visual` when
 * creating, so an older client cannot downgrade a source signature.
 */
editorMode?: SignatureEditorMode, stagedImages: Array<StagedSignatureImage>, };

export type SetDefaultSignatureRequest = { signatureId: string | null, replySelection?: GlobalReplySignatureMode, };

export type SetAccountSignatureRequest = { accountId: string, selection?: AccountSignatureMode, replySelection?: AccountReplySignatureMode, };

export type ApplyDraftSignatureRequest = { draftId: string, expectedRevision: number,
/**
 * `null` removes the signature block from the draft.
 */
signatureId: string | null, };

export type DraftSignatureSelection = { "mode": "default" } | { "mode": "none" } | { "mode": "specific", signatureId: string, };

export type IdentitySignature = { "mode": "followAccount" } | { "mode": "none" } | { "mode": "specific", signatureId: string, };

export type IdentityReplySignature = { "mode": "auto" } | { "mode": "followAccount" } | { "mode": "sameAsNew" } | { "mode": "none" } | { "mode": "specific", signatureId: string, };

export type IdentityTemplateDefault = { kind: DraftKind, selection: AccountTemplateMode, };

export type SenderIdentity = {
/**
 * `null` for the account's primary address, which has no row of its own.
 */
id: string | null, accountId: string, address: string,
/**
 * The name recipients see. `null` on an alias uses the account's sender
 * name; on the primary address it is the account's sender name itself.
 */
senderName: string | null,
/**
 * Written as `Reply-To` when set.
 */
replyTo: string | null, bcc: Array<string>, isWildcard: boolean,
/**
 * Always `followAccount` on the primary address.
 */
signature: IdentitySignature,
/**
 * Reply/forward signature override; always `auto` on the primary address.
 */
replySignature: IdentityReplySignature,
/**
 * Per-kind template overrides; empty on the primary address, which
 * follows the account.
 */
template: Array<IdentityTemplateDefault>,
/**
 * Left out of the composer's list (still used for replies).
 */
hidden: boolean, isPrimary: boolean,
/**
 * The address new mail from this account starts with.
 */
isDefault: boolean,
/**
 * The alias's own outgoing server. Primary addresses always use the account connection.
 */
smtp: IdentitySmtpSummary | null,
/**
 * Local folder ID for the server's sent copy. Null uses the default.
 */
sentFolder: string | null, };

export type IdentitySmtpSummary = { passwordConfigured: boolean, trust: CredentialTrust, host: string, port: number, tls: TlsMode, username: string,
/**
 * SHA-256 (64 lower-case hex characters) of a server certificate the
 * user chose to trust although the system refuses it. Only that exact
 * certificate is accepted; absent means system verification only.
 */
trustedCertificate?: string, };

export type SaveIdentitySmtpRequest = { accountId: string, identityId: string, smtp: ConnectionConfig, password: SecretUpdate, };

export type IdentitySmtpTarget = { accountId: string, identityId: string, };

export type IdentitySuggestion = { accountId: string, address: string, count: number, lastSentAt: string, };

export type SaveIdentityRequest = { accountId: string, sentFolder?: string | null, id?: string, address: string, senderName?: string, replyTo?: string, bcc?: Array<string>, signature?: IdentitySignature,
/**
 * Omit to keep the stored reply/forward signature override.
 */
replySignature?: IdentityReplySignature,
/**
 * Omit to keep the overrides, or use an empty list to follow the account.
 */
template?: Array<IdentityTemplateDefault>, hidden?: boolean, };

export type SavePrimaryIdentityRequest = { accountId: string, sentFolder?: string | null,
/**
 * Omit to keep the address, or use `null` to clear it.
 */
replyTo?: string | null,
/**
 * Omit to keep the list, or use an empty list to clear it.
 */
bcc?: Array<string>, };

export type SetDefaultIdentityRequest = { accountId: string, identityId: string | null, };

export type OpenPgpKeySource = { "kind": "armored", text: string, } | { "kind": "file", base64: string, };

export type OpenPgpKeyStatus = "valid" | "expired" | "revoked";

export type OpenPgpUserId = {
/**
 * The User ID as written, usually `Name <address>`.
 */
value: string, name: string | null,
/**
 * Lowercased address, when the User ID has one.
 */
email: string | null, primary: boolean, revoked: boolean, };

export type OpenPgpSubkey = { fingerprint: string, keyId: string,
/**
 * Display label such as `RSA 4096` or `Curve25519`.
 */
algorithm: string, createdAt: string, expiresAt: string | null, status: OpenPgpKeyStatus, canEncrypt: boolean, canSign: boolean, canAuthenticate: boolean, };

export type OpenPgpKeyInfo = {
/**
 * Uppercase hex fingerprint of the primary key.
 */
fingerprint: string, keyId: string, version: number, algorithm: string, createdAt: string, expiresAt: string | null, status: OpenPgpKeyStatus,
/**
 * Primary User ID first.
 */
userIds: Array<OpenPgpUserId>, subkeys: Array<OpenPgpSubkey>,
/**
 * A usable (unexpired, unrevoked) component can encrypt.
 */
canEncrypt: boolean,
/**
 * A usable component can sign.
 */
canSign: boolean,
/**
 * The secret key is stored in MailX.
 */
hasSecret: boolean,
/**
 * When this key was first imported; `null` in an import preview.
 */
importedAt: string | null, };

export type OpenPgpExisting = "none" | "public" | "secret";

export type OpenPgpImportCandidate = { key: OpenPgpKeyInfo,
/**
 * The secret key is passphrase protected; importing it needs the passphrase.
 */
secretLocked: boolean, existing: OpenPgpExisting, };

export type OpenPgpImportPreview = { candidates: Array<OpenPgpImportCandidate>,
/**
 * Keys in the data that MailX cannot use (no valid self-signed User ID,
 * unsupported algorithm or damaged packets).
 */
skipped: number, };

export type ImportOpenPgpKeysRequest = { source: OpenPgpKeySource,
/**
 * Fingerprints from the preview the user chose to import.
 */
fingerprints: Array<string>,
/**
 * Unlocks protected secret keys. MailX then protects them with its own
 * passphrase in the system secret store; this one is not kept.
 */
passphrase: string | null, };

export type OpenPgpImportChange = "added" | "updated" | "unchanged";

export type OpenPgpImportOutcome = { fingerprint: string, change: OpenPgpImportChange,
/**
 * This import added the secret key.
 */
secretAdded: boolean, };

export type OpenPgpImportResult = { outcomes: Array<OpenPgpImportOutcome>, state: OpenPgpState, };

export type OpenPgpSenderKey = { address: string, fingerprint: string,
/**
 * New messages from this address start with encryption on.
 */
encryptByDefault: boolean,
/**
 * New messages from this address start with signing on.
 */
signByDefault: boolean, };

export type OpenPgpState = {
/**
 * Keys with a secret key first, then by primary User ID.
 */
keys: Array<OpenPgpKeyInfo>,
/**
 * The user's own sending addresses (lowercased, wildcards excluded).
 */
ownAddresses: Array<string>, senderKeys: Array<OpenPgpSenderKey>, };

export type DeleteOpenPgpKeyRequest = { fingerprint: string,
/**
 * Required to delete a key whose secret key is stored: without a backup
 * the user can no longer read mail encrypted to it.
 */
confirmSecret: boolean, };

export type SetOpenPgpSenderKeyRequest = { address: string,
/**
 * `null` turns OpenPGP off for the address.
 */
fingerprint: string | null, };

export type OpenPgpEncryptionKind = "pgpMime" | "inline";

export type OpenPgpSignatureStatus = { "kind": "unsigned" } | { "kind": "verified", fingerprint: string,
/**
 * The signing key's primary User ID.
 */
signer: string | null, keyStatus: OpenPgpKeyStatus,
/**
 * Addresses in the signing key's valid User IDs.
 */
signerAddresses: Array<string>,
/**
 * One of `signer_addresses` is the message's `From` address. When not,
 * the content is intact but the sender is not who the key says.
 */
matchesSender: boolean, } | { "kind": "unknownKey", keyId: string | null, } | { "kind": "invalid", fingerprint: string | null, };

export type OpenPgpDecryptedAttachment = {
/**
 * Pass to `openpgp_save_attachment` (via the attachment save command).
 */
index: number, fileName: string, mimeType: string, size: number, };

export type OpenPgpDecryptedMessage = { encryption: OpenPgpEncryptionKind,
/**
 * Fingerprint of the stored key that decrypted it.
 */
decryptedWith: string,
/**
 * The protected subject inside the encryption, when there is one.
 */
subject: string | null,
/**
 * The decrypted content as plain text; HTML is converted to text.
 */
text: string,
/**
 * The decrypted content has an HTML body: the reader shows it in the
 * isolated body view (`openpgp_prepare_body`) and falls back to `text`.
 */
hasHtml: boolean,
/**
 * Inline PGP only: the message also has text outside the encrypted
 * block. It is not protected, so it is left out of `text`.
 */
hasUnencryptedText: boolean, truncated: boolean, attachments: Array<OpenPgpDecryptedAttachment>, signature: OpenPgpSignatureStatus, };

export type OpenPgpMessageResult = { "status": "notEncrypted" } | { "status": "signed", signature: OpenPgpSignatureStatus, } | { "status": "noSecretKey", encryption: OpenPgpEncryptionKind,
/**
 * Key IDs (or fingerprints) the message is encrypted to.
 */
recipientKeyIds: Array<string>, } | { "status": "decrypted", message: OpenPgpDecryptedMessage, };

export type OpenPgpKeyAlgorithm = "curve25519" | "rsa3072" | "rsa4096";

export type GenerateOpenPgpKeyRequest = { address: string,
/**
 * Display name in the User ID; empty means the address only.
 */
name: string, algorithm: OpenPgpKeyAlgorithm,
/**
 * Days until the key expires; `null` never expires.
 */
expiresInDays: number | null, };

export type OpenPgpGenerateResult = { fingerprint: string, state: OpenPgpState, };

export type SetOpenPgpExpiryRequest = { fingerprint: string,
/**
 * Days from now; `null` never expires.
 */
expiresInDays: number | null, };

export type OpenPgpRevocationReason = "noReason" | "superseded" | "compromised" | "retired";

export type RevokeOpenPgpKeyRequest = { fingerprint: string, reason: OpenPgpRevocationReason,
/**
 * Must be `true`: revocation is permanent.
 */
confirm: boolean, };

export type ExportOpenPgpSecretKeyRequest = { fingerprint: string, passphrase: string, };

export type LookupOpenPgpKeyRequest = { accountId: string, address: string, };

export type OpenPgpLookupSource = "wkd" | "keysOpenpgpOrg";

export type OpenPgpLookupResult = { "status": "notFound" } | { "status": "found", source: OpenPgpLookupSource, armored: string, preview: OpenPgpImportPreview, };

export type OpenPgpSendOptions = {
/**
 * Encrypt to every recipient and to the sender; sending fails when any
 * recipient has no usable public key, never falling back to plain text.
 */
encrypt: boolean,
/**
 * Sign with the sending address's personal key.
 */
sign: boolean, };

export type OpenPgpComposeStatusRequest = {
/**
 * The sending address; `null` means the account's primary address.
 */
accountId: string, senderAddress: string | null, recipients: Array<string>, };

export type OpenPgpRecipientKey = { address: string,
/**
 * The key mail would be encrypted to; `null` when none is usable.
 */
fingerprint: string | null, };

export type OpenPgpComposeStatus = {
/**
 * The sending address's personal key, when it has a usable one.
 */
senderKey: string | null,
/**
 * Defaults for new messages from this address.
 */
encryptByDefault: boolean, signByDefault: boolean, recipients: Array<OpenPgpRecipientKey>, };

export type SetOpenPgpSenderDefaultsRequest = { address: string, encryptByDefault: boolean, signByDefault: boolean, };

export type TemplateImage = { id: string, fileName: string, mediaType: string, size: number, contentId: string, };

export type TemplateAttachment = { id: string, fileName: string, mediaType: string, size: number, };

export type StagedTemplateAttachment = { id: string, fileName: string, mediaType: string, size: number, blobHash: string, };

export type TemplateVariable = "recipientName" | "recipientEmail" | "myName" | "myEmail" | "today" | "originalSender" | "originalSubject" | "originalDate";

export type Template = { id: string, name: string,
/**
 * Subject used for new mail when the draft has none yet; empty for none.
 * Replies and forwards keep their generated subject.
 */
subject: string,
/**
 * Optional preset To recipients merged when this template is applied.
 */
to: Array<MailAddress>,
/**
 * Optional preset Cc recipients merged when this template is applied.
 */
cc: Array<MailAddress>,
/**
 * Optional preset Bcc recipients merged when this template is applied.
 */
bcc: Array<MailAddress>,
/**
 * Sanitized composer-whitelist HTML fragment.
 */
bodyHtml: string,
/**
 * Read-only plain-text projection generated by the core.
 */
bodyText: string, images: Array<TemplateImage>, attachments: Array<TemplateAttachment>,
/**
 * The variables the subject and body use, each once, in order.
 */
variables: Array<TemplateVariable>, createdAt: string, updatedAt: string, };

export type TemplateDefault = { kind: DraftKind, templateId: string, };

export type AccountTemplateMode = { "mode": "followDefault" } | { "mode": "none" } | { "mode": "specific", templateId: string, };

export type AccountTemplateDefault = { accountId: string, kind: DraftKind, selection: AccountTemplateMode, };

export type TemplatesState = { templates: Array<Template>, defaults: Array<TemplateDefault>, accountDefaults: Array<AccountTemplateDefault>, };

export type SaveTemplateRequest = { id: string | null, name: string, subject: string, to?: Array<MailAddress>, cc?: Array<MailAddress>, bcc?: Array<MailAddress>, bodyHtml: string, stagedImages: Array<StagedSignatureImage>,
/**
 * Ids of the template's current attachments to keep; omitted keeps all.
 */
keptAttachments?: Array<string>, stagedAttachments: Array<StagedTemplateAttachment>, };

export type SaveTemplateFromDraftRequest = { draftId: string, name: string,
/**
 * Also keep the draft's attachments (its inline images always come along).
 */
includeAttachments: boolean,
/**
 * Also keep the draft's To, Cc and Bcc recipients on the template.
 */
includeRecipients?: boolean, };

export type SetDefaultTemplateRequest = { kind: DraftKind, templateId: string | null, };

export type SetAccountTemplateRequest = { accountId: string, kind: DraftKind, selection: AccountTemplateMode, };

export type ApplyDraftTemplateRequest = { draftId: string, expectedRevision: number,
/**
 * `null` clears the written part back to an empty line.
 */
templateId: string | null, };

export type DraftTemplateSelection = { "mode": "default" } | { "mode": "none" } | { "mode": "specific", templateId: string, };

export type DraftTemplateRecipients = { to: Array<string>, cc: Array<string>, bcc: Array<string>, };

export type AttachmentOrigin = "user" | "forwarded" | "mcp" | "ai";

export type AttachmentPolicy = {
/**
 * Sum of the raw attachment bytes of one draft.
 */
maxTotalBytes: number, maxCount: number,
/**
 * Raw attachment capacity, in whole MB, that the account's SMTP server
 * advertised (`SIZE` / 1.37 for base64 and MIME overhead, rounded down).
 * Only a hint for the composer; `maxTotalBytes` stays the enforced limit.
 * `None` until a send has learned it.
 */
serverLimitMb: number | null, };

export type OutboxState = "queued" | "sending" | "accepted" | "failed" | "unknown" | "canceled";

export type SentCopyStatus = "notNeeded" | "pending" | "written" | "failed";

export type OutboxResolution = "markedSent" | "resent";

export type UnknownResolution = "markSent" | "resend";

export type RejectedRecipientInfo = { address: string, code: number,
/**
 * Sanitized server text.
 */
text: string, };

export type OutboxError = {
/**
 * A fixed code such as `connect`, `authRejected`, `recipientsRejected`,
 * `messageTooLarge` (the server named a size limit and refused, before the
 * body at `MAIL FROM` or in the final reply), `rejectedAfterData`,
 * `retryExhausted`, `accountChanged`, `unknown`.
 */
reason: string, smtpCode: number | null, text: string | null, rejected: Array<RejectedRecipientInfo>, };

export type ServerReplyInfo = {
/**
 * SMTP reply code. EWS acceptance has no SMTP code.
 */
code: number | null, text: string, };

export type OutboxItem = { id: string,
/**
 * Cleared when the draft is deleted (after `accepted`, the item is the
 * local Sent copy and outlives its draft).
 */
draftId: string | null, accountId: string,
/**
 * Sender address frozen in the SMTP envelope when this item was queued.
 */
senderEmailAddress: string,
/**
 * With angle brackets.
 */
messageId: string, subject: string,
/**
 * The first few explicitly addressed recipients.
 */
recipients: Array<string>, recipientCount: number, state: OutboxState,
/**
 * Earliest time of the first attempt (end of the undo window or scheduled time).
 */
notBefore: string,
/**
 * Explicit scheduled send timestamp when the user or agent scheduled this message.
 */
scheduledAt: string | null, dataStartedAt: string | null,
/**
 * Attempts started so far.
 */
attempts: number, nextAttemptAt: string | null, firstQueuedAt: string, error: OutboxError | null, acceptedAt: string | null, serverReply: ServerReplyInfo | null,
/**
 * The server's copy in a synced folder, once matched by Message-ID.
 */
serverCopyMessageId: string | null, copyStatus: SentCopyStatus,
/**
 * Fixed reason for a failed or deferred server-copy write.
 */
copyError: string | null,
/**
 * Set on an `unknown` item the user has settled; it is then not live.
 */
resolution: OutboxResolution | null,
/**
 * The item queued by `resend` for a settled `unknown` one.
 */
supersededBy: string | null, createdAt: string, updatedAt: string, };

export type QueueSendRequest = { draftId: string, expectedRevision: number, clientMutationId: string,
/**
 * Optional RFC 3339 future timestamp for scheduled sending.
 */
scheduledAt?: string,
/**
 * Optional RFC 3339 future deadline to remind the user if no reply arrives.
 */
watchReplyUntil?: string,
/**
 * Sign and/or encrypt with OpenPGP (docs/architecture/openpgp.md).
 * Absent sends the message as composed.
 */
openpgp?: OpenPgpSendOptions, };

export type ResolveUnknownRequest = { id: string, resolution: UnknownResolution, clientMutationId: string, };

export type OutboxChanged = { accountId: string, outboxId: string, draftId: string | null, state: OutboxState, attempts: number, nextAttemptAt: string | null,
/**
 * The failure code when the item failed, was requeued after a failure or
 * is `unknown`.
 */
errorReason: string | null, };

export type DraftChange = "created" | "updated" | "locked" | "unlocked" | "deleted";

export type DraftChanged = { draftId: string, accountId: string, change: DraftChange, };

export type TranslationProviderId = "deepl" | "microsoft" | "google" | "microsoftFree" | "googleFree" | "ai";

export type TranslationComparisonLayout = "inline" | "stacked";

export type TranslationComparisonStyle = "quote" | "dashed" | "tint" | "plain";

export type ServiceRoute = { "kind": "inherit" } | { "kind": "direct" } | { "kind": "proxy", proxyKind: ProxyKind, host: string, port: number, username: string, };

export type AiConsent = { connectionId: string, baseUrl: string, };

export type TranslationSettings = { reasoning?: { [key in string]?: ThinkingLevel },
/**
 * `None` means the user turned translation off; a missing field is the default.
 */
provider: TranslationProviderId | null,
/**
 * Azure resource region; `""` for a global resource.
 */
microsoftRegion: string, route: ServiceRoute,
/**
 * `"auto"` (follow the UI language) or one of `translate::languages::TARGETS`.
 */
targetLanguage: string,
/**
 * Offer to translate when a mail is in another language.
 */
suggest: boolean,
/**
 * Base language codes that never get the offer.
 */
neverSuggest: Array<string>,
/**
 * Base language codes translated without asking.
 */
alwaysTranslate: Array<string>,
/**
 * Translate folded quoted text too.
 */
includeQuotes: boolean,
/**
 * Arrangement used when the reader opens original-vs-translation comparison.
 */
comparisonLayout: TranslationComparisonLayout,
/**
 * Visual style applied to translated text while comparison mode is active.
 */
comparisonStyle: TranslationComparisonStyle, consentedProvider: TranslationProviderId | null,
/**
 * With `consented_provider = ai`: which connection the agreement covers.
 */
consentedAi: AiConsent | null, };

export type TranslationKeyState = { provider: TranslationProviderId, configured: boolean, };

export type TranslationProxyPasswordState = { configured: boolean, };

export type TranslationTest = { translated: string, };

export type TranslationStatus = { emailId: string,
/**
 * Resolved: the explicit target, else the setting, with `auto` following the UI language.
 */
targetLanguage: string,
/**
 * Base code from local detection; `None` when unknown.
 */
detectedLanguage: string | null, detectionReliable: boolean, suggested: boolean, autoTranslate: boolean,
/**
 * Present when a current cached translation exists for the target and quote setting.
 */
translation: TranslationInfo | null, };

export type TranslationInfo = { provider: TranslationProviderId, sourceLanguage: string | null, subject: string | null,
/**
 * Some text was left untranslated (size budget).
 */
partial: boolean, };

export type TranslationCacheStats = { count: number, bytes: number, };

export type AiProtocol = "openaiCompatible" | "anthropic";

export type AiThinkingOverride = { "mode": "unsupported" } | { "mode": "toggle" } | { "mode": "effort", levels?: Array<ThinkingLevel>, } | { "mode": "budget", minBudget: number, maxBudget?: number, };

export type AiModelConfig = { id: string,
/**
 * Custom display name; `None` uses the provider/catalog name, else `id`.
 */
name?: string,
/**
 * Custom context window override in tokens (`1024..=10_000_000`).
 */
contextLength?: number,
/**
 * Custom max output tokens override (`256..=1_000_000`).
 */
outputLength?: number,
/**
 * Custom tool-calling capability override (`None` = auto).
 */
toolCall?: boolean,
/**
 * Custom thinking capability override (`None` = auto).
 */
thinking?: AiThinkingOverride,
/**
 * Custom sampling temperature override (`0.0..=2.0`; `None` omits the field).
 */
temperature?: number,
/**
 * Custom nucleus sampling (`top_p`) override (`0.0..=1.0`; `None` omits the field).
 */
topP?: number, };

export type AiConnection = {
/**
 * Generated by the core.
 */
id: string,
/**
 * A catalog id, or `custom`.
 */
providerId: string, name: string, protocol: AiProtocol,
/**
 * Normalized: no trailing `/`; the version segment is part of it.
 */
baseUrl: string,
/**
 * Goes through the AI proxy when one is set; otherwise connects directly.
 */
useProxy: boolean,
/**
 * Names of custom HTTP headers whose values are kept in `SecretStore`.
 */
headerNames?: Array<string>,
/**
 * User-added custom models and per-model parameter overrides.
 */
models?: Array<AiModelConfig>, };

export type ThinkingLevel = "default" | "none" | "enabled" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra" | { "budget": number };

export type ThinkingCapabilities = { toggle: boolean, efforts: Array<ThinkingLevel>, minBudget: number | null, maxBudget: number | null, };

export type ModelThinking = { scope: string, owner: string | null, capabilities: ThinkingCapabilities, };

export type AiModelRef = { reasoning?: ModelThinking, connectionId: string, modelId: string, name: string, contextLength: number | null, outputLength: number | null,
/**
 * Whether the model supports tool calls, when the catalog knew. `None`
 * (unknown, and every older settings file) is treated as "try".
 */
toolCall?: boolean,
/**
 * Custom sampling temperature override (`None` lets the server decide).
 */
temperature?: number,
/**
 * Custom `top_p` override (`None` lets the server decide).
 */
topP?: number, };

export type AiSettings = { connections: Array<AiConnection>, defaultModel: AiModelRef | null,
/**
 * The model that translates mail; `None` follows `default_model`.
 */
translationModel: AiModelRef | null,
/**
 * The AI proxy, shared by every connection that uses it and by the
 * catalog and icon downloads.
 */
route: ServiceRoute, };

export type AiHeaderInput = { name: string, value: string | null, };

export type AiConnectionState = { hasKey: boolean,
/**
 * Number of models in the local `/models` cache (`None` when never fetched or unsupported).
 */
cachedModelCount?: number,
/**
 * RFC 3339 timestamp of the last `/models` fetch (`None` when never fetched).
 */
modelsFetchedAt?: string,
/**
 * `Some(true)` when the last `/models` fetch returned 404/405.
 */
modelsUnsupported?: boolean,
/**
 * Generated by the core.
 */
id: string,
/**
 * A catalog id, or `custom`.
 */
providerId: string, name: string, protocol: AiProtocol,
/**
 * Normalized: no trailing `/`; the version segment is part of it.
 */
baseUrl: string,
/**
 * Goes through the AI proxy when one is set; otherwise connects directly.
 */
useProxy: boolean,
/**
 * Names of custom HTTP headers whose values are kept in `SecretStore`.
 */
headerNames?: Array<string>,
/**
 * User-added custom models and per-model parameter overrides.
 */
models?: Array<AiModelConfig>, };

export type AiState = { connections: Array<AiConnectionState>, defaultModel: AiModelRef | null, translationModel: AiModelRef | null, route: ServiceRoute, proxyPasswordSet: boolean, };

export type SaveAiConnection = { id: string | null, providerId: string, name: string, protocol: AiProtocol, baseUrl: string, useProxy: boolean, apiKey: string | null, headers?: Array<AiHeaderInput>, verify: boolean, };

export type SavedAiConnection = { state: AiState,
/**
 * The saved connection, which is new when the request had no `id`.
 */
connectionId: string,
/**
 * The provider's models when `verify` was set and listing is supported.
 */
models: Array<AiModel> | null, };

export type SaveAiModel = { connectionId: string, model: AiModelConfig, };

export type RemoveAiModel = { connectionId: string, modelId: string, };

export type AiCatalogProvider = { id: string, name: string, protocol: AiProtocol, baseUrl: string, builtIn: boolean,
/**
 * Runs on this computer; no key needed.
 */
local?: boolean, };

export type AiCatalog = {
/**
 * Built-in providers first, then the rest by name. The frontend adds
 * "custom" itself.
 */
providers: Array<AiCatalogProvider>,
/**
 * When the models.dev data was last confirmed current (RFC 3339);
 * `None` without a cache.
 */
updatedAt: string | null,
/**
 * No cache, or one older than 24 hours.
 */
stale: boolean,
/**
 * A refresh was asked for and failed; the cache above is still in use.
 */
refreshError: ErrorCode | null, };

export type AiModelSource = "provider" | "catalog" | "local" | "custom";

export type AiModel = { reasoning?: ModelThinking, id: string, name: string, contextLength: number | null, outputLength: number | null,
/**
 * `None` when nobody says.
 */
toolCall: boolean | null,
/**
 * Custom sampling temperature override, when configured on the connection.
 */
temperature?: number,
/**
 * Custom `top_p` override, when configured on the connection.
 */
topP?: number,
/**
 * Display-only attribution reported by the list endpoint, never a route.
 */
ownedBy?: string, source: AiModelSource, };

export type AiTestResult = { latencyMs: number, };

export type AiProviderIcon = { mimeType: "image/svg+xml",
/**
 * Base64 of the SVG text.
 */
data: string, };

export type AssistantPurpose = "chat" | "summary";

export type AssistantMode = "direct" | "ask";

export type AssistantSendMode = "confirm" | "direct";

export type SummaryStyle = "brief" | "detailed" | "points";

export type SummaryLanguage = { "mode": "interface" } | { "mode": "original" } | { "mode": "fixed", code: string, };

export type EmailSummarySettings = {
/**
 * Summarize every email the user opens. Off by default: it sends each
 * opened message to the model.
 */
auto: boolean,
/**
 * Lowercased sender addresses whose mail is always summarized, whatever
 * `auto` says.
 */
senders: Array<string>,
/**
 * The style the panel last used.
 */
style: SummaryStyle,
/**
 * The language the panel last used.
 */
language: SummaryLanguage,
/**
 * The summary card shows only its first line.
 */
collapsed: boolean, };

export type ActionItemSettings = {
/**
 * Automatically extract events and tasks when L1 local rules hit. Off by default.
 */
autoExtract: boolean,
/**
 * User chose "Do not ask again" on the first-hit guidance banner.
 */
promptDismissed: boolean, };

export type AssistantSettings = { reasoning?: { [key in string]?: ThinkingLevel },
/**
 * Per-model thinking level for summaries, action items and compose assist.
 */
summaryReasoning?: { [key in string]?: ThinkingLevel },
/**
 * Off: no run starts, whatever asks for it.
 */
enabled: boolean,
/**
 * `None` follows `ai.defaultModel`.
 */
model: AiModelRef | null,
/**
 * Model for summaries, Now summary, action items and compose assist;
 * `None` follows `assistant.model`, else `ai.defaultModel`.
 */
summaryModel?: AiModelRef,
/**
 * The connection and base URL the user agreed to send mail content to.
 */
consented: AiConsent | null,
/**
 * Consent for `summary_model` when it uses a different connection from `model`.
 */
summaryConsented?: AiConsent,
/**
 * Account ids the assistant cannot see.
 */
excludedAccounts: Array<string>,
/**
 * Flags, archive and refresh.
 */
organize: AssistantMode,
/**
 * Changes to drafts the assistant created itself.
 */
aiDrafts: AssistantMode, send: AssistantSendMode,
/**
 * Appended to the system prompt, at most 2000 characters.
 */
instructions: string,
/**
 * Keep chat conversations on this device so they can be reopened.
 * Turning it off stops saving new turns; what is already saved stays
 * until the user deletes it.
 */
saveHistory: boolean,
/**
 * Let the assistant read a mail's HTML structure (headings, lists,
 * tables, links) instead of its plain text only. Off by default: it sends
 * far more of the message, including markup other people wrote.
 */
readHtml: boolean,
/**
 * Email summaries in the reader.
 */
summary: EmailSummarySettings,
/**
 * Calendar event and task extraction in the reader.
 */
actionItems: ActionItemSettings, };

export type ActionItemKind = "event" | "task";

export type ActionItemSource = "ics" | "rule" | "ai";

export type ActionItemStatus = "pending" | "added" | "dismissed";

export type DetectedActionItem = {
/**
 * Stable key used for persistence (`added`/`dismissed`) and deterministic ICS UIDs.
 */
id: string, kind: ActionItemKind, source: ActionItemSource, status: ActionItemStatus, title: string,
/**
 * RFC 3339 timestamp with offset, or `YYYY-MM-DD` when `all_day` is true.
 */
startAt: string | null,
/**
 * RFC 3339 timestamp with offset, or `YYYY-MM-DD` when `all_day` is true.
 */
endAt: string | null, allDay: boolean,
/**
 * Validated RFC 5545 RRULE value (L0 only).
 */
rrule: string | null,
/**
 * True when an L0 invitation carries `METHOD:CANCEL`.
 */
cancelled: boolean, location: string | null,
/**
 * Validated `http` or `https` URL.
 */
url: string | null, notes: string | null,
/**
 * Short excerpt from the email body for user verification.
 */
matchedText: string | null, };

export type ActionItemExportInput = { emailId: string, itemId: string, kind: ActionItemKind, title: string, startAt: string | null, endAt: string | null, allDay: boolean, rrule: string | null, location: string | null, url: string | null, notes: string | null, };

export type CachedEmailActionItems = { items: Array<DetectedActionItem>,
/**
 * RFC 3339 UTC with milliseconds.
 */
updatedAt: string, };

export type UiArea = "app" | "readingPane" | "summary" | "actionItems" | "verificationCode" | "translation" | "imageStatus" | "providerHelp" | "assistant" | "contactCard" | "contextInspector" | "e2eeSync" | "openPgp";

export type StartRun = { kind: RunKind, };

export type RunKind = { "type": "nowSummary", since: string | null, dayStarts?: Array<string>,
/**
 * Optional profile/account scope. Omitted or null includes all
 * assistant-visible accounts.
 */
accountIds?: Array<string> | null,
/**
 * Skip the cached answer and ask the model again (the refresh
 * button); the new answer replaces the cached one.
 */
fresh: boolean,
/**
 * What today is on the user's calendar, when it is something: the
 * interface works it out the same way as for the preset line. A closed
 * list, never free text, so it cannot carry anything into the prompt.
 */
occasion?: Occasion, } | { "type": "nowBriefing", since: string | null, dayStarts?: Array<string>,
/**
 * Optional profile/account scope. Omitted or null includes all
 * assistant-visible accounts.
 */
accountIds?: Array<string> | null,
/**
 * Skip the cached briefing and ask the model again.
 */
fresh: boolean, occasion?: Occasion, } | { "type": "chat", conversationId?: string, message: string,
/**
 * What the user is looking at as they write. The core reads it
 * itself, within the assistant's accounts, for this run only.
 */
context?: ChatContext,
/**
 * Answer the conversation's last user message again in place of its
 * last reply; `message` must be empty and `conversationId` set. Only
 * a reply whose tool calls all read (`Conflict` otherwise).
 */
regenerate?: boolean,
/**
 * Go on with the reply that was cut off (stopped, or at the output
 * limit); `message` must be empty and `conversationId` set. The
 * model is told to continue from where it stopped; no user message
 * is added.
 */
continuation?: boolean,
/**
 * Reword an earlier message: the `edit`-th user message of the
 * conversation (from 0) becomes `message`, and it and everything
 * after it are replaced. Needs `conversationId`; nothing after it
 * may have changed mail (`Conflict` otherwise).
 */
edit?: number,
/**
 * Client's IANA time zone (e.g. `Asia/Shanghai`), used so relative
 * date queries map to the user's local calendar day.
 */
timeZone?: string, } | { "type": "emailSummary", emailId: string, style?: SummaryStyle, language?: SummaryLanguage,
/**
 * Skip the cached summary and ask the model again; the new one
 * replaces it.
 */
fresh?: boolean, } | { "type": "composeAssist", draftId: string, task: ComposeTask, } | { "type": "extractActionItems", emailId: string, timeZone?: string, fresh?: boolean, };

export type ChatContext = { "type": "email", emailId: string, } | { "type": "emails", emailIds: Array<string>, } | { "type": "draft", draftId: string, };

export type ComposeTask = { "type": "draft", instruction: string, language?: string, } | { "type": "rewrite", text: string, style: RewriteStyle, } | { "type": "proofread", text: string, };

export type RewriteStyle = { "type": "polish" } | { "type": "formal" } | { "type": "friendly" } | { "type": "concise" } | { "type": "expand" } | { "type": "translate", code: string, } | { "type": "custom", instruction: string, };

export type ComposeAssistState = {
/**
 * The assistant is on and a model is usable.
 */
usable: boolean,
/**
 * The user agreed to send mail content to that model's connection.
 */
consented: boolean,
/**
 * The connection's name, for the consent question.
 */
service: string, };

export type Occasion = "newYear" | "springFestival" | "lantern" | "dragonBoat" | "qixi" | "midAutumn" | "xiaohan" | "dahan" | "lichun" | "yushui" | "jingzhe" | "chunfen" | "qingming" | "guyu" | "lixia" | "xiaoman" | "mangzhong" | "xiazhi" | "xiaoshu" | "dashu" | "liqiu" | "chushu" | "bailu" | "qiufen" | "hanlu" | "shuangjiang" | "lidong" | "xiaoxue" | "daxue" | "dongzhi";

export type RunKindTag = "nowSummary" | "nowBriefing" | "chat" | "emailSummary" | "composeAssist" | "extractActionItems";

export type CachedEmailSummary = { style: SummaryStyle,
/**
 * A translation target code, or `original` for the email's own language.
 */
language: string,
/**
 * Untrusted model output; shown as Markdown without raw HTML.
 */
text: string,
/**
 * RFC 3339 UTC with milliseconds.
 */
createdAt: string, };

export type RunState = "awaitingConsent" | "running" | "awaitingConfirmation" | "completed" | "failed" | "canceled";

export type FinishedReason = "stop" | "limit" | "length";

export type ToolStatus = "running" | "done" | "failed" | "denied";

export type ToolUndo = { "type": "archive", token: string, } | { "type": "setAside", token: string, } | { "type": "snooze", token: string, } | { "type": "watchReply", token: string, } | { "type": "remindersDismiss", snoozeToken: string | null, watchReplyToken: string | null, awaitingReplyEmailIds: Array<string>, } | { "type": "flags", restore: Array<FlagRestore>, } | { "type": "tags", restore: Array<TagRestore>, } | { "type": "actionItems", restore: Array<ActionItemStatusRestore>, } | { "type": "move", batchId: string | null, undoUntil: string | null, emailIds: Array<string>, sourceFolderId: string | null, };

export type FlagRestore = { emailId: string, isRead: boolean | null, isStarred: boolean | null, };

export type TagRestore = { undoVersion?: string, emailId: string, addTagIds: Array<string>, removeTagIds: Array<string>, };

export type ActionItemStatusRestore = { emailId: string, itemId: string, status: ActionItemStatus, };

export type ConfirmAction = "send" | "cancelSend" | "organize" | "aiDraft" | "userDraft" | "rule";

export type ConfirmWarning = "newRecipient" | "notInConversation" | "hasAttachments";

export type ConfirmAttachment = { fileName: string, size: number, };

export type OrganizeChange = { "type": "archive" } | { "type": "unarchive" } | { "type": "setAside" } | { "type": "unsetAside" } | { "type": "flags", isRead: boolean | null, isStarred: boolean | null, } | { "type": "tags", add: Array<string>, remove: Array<string>, } | { "type": "snooze",
/**
 * Normalized UTC RFC 3339 wake time, or `None` when unsnoozing.
 */
until: string | null, } | { "type": "watchReply",
/**
 * Normalized UTC RFC 3339 follow-up deadline, or `None` when canceling watch.
 */
dueAt: string | null, } | { "type": "dismissReminders" } | { "type": "actionItemStatus", status: ActionItemStatus, itemCount: number, } | { "type": "move", accountName?: string, accountAddress: string, sourceFolder: string, targetFolder: string, } | { "type": "saveToLocal", targetFolder: string, } | { "type": "createFolder", accountName?: string, accountAddress: string, parentFolder?: string, folderName: string, isLocal: boolean, } | { "type": "refresh" };

export type ConfirmDraftChange = { "type": "create" } | { "type": "update", fields: Array<string>, } | { "type": "delete" } | { "type": "attachmentAdded", fileName: string, } | { "type": "attachmentRemoved", fileName: string, };

export type ConfirmRuleChange = "create" | "update" | "delete" | "run";

export type ConfirmRuleWarning = "moveToTrash" | "muteNotification" | "skipInbox" | "globalAllAccounts" | "globalAffectsExcludedAccounts";

export type ConfirmRuleActions = { tagNames: Array<string>, newTagNames: Array<string>, skipInbox: boolean, folderName?: string, markRead: boolean, markStarred: boolean, muteNotification: boolean, moveToTrash: boolean, categoryId?: MailCategory, categoryName?: string, stopProcessing: boolean, };

export type ConfirmationDetails = { "type": "send", accountName: string, accountAddress: string, to: Array<MailAddress>, cc: Array<MailAddress>, bcc: Array<MailAddress>, subject: string,
/**
 * The first characters of the plain-text body.
 */
bodyPreview: string, attachments: Array<ConfirmAttachment>, warnings: Array<ConfirmWarning>, scheduledAt?: string, } | { "type": "outbox", retry: boolean, senderAddress: string, subject: string,
/**
 * The first few recipients; `recipientCount` counts all.
 */
recipients: Array<string>, recipientCount: number, } | { "type": "organize", change: OrganizeChange,
/**
 * Emails the call targets that exist and are in scope.
 */
count: number,
/**
 * Subjects of up to five of them.
 */
subjects: Array<string>, } | { "type": "draft", subject: string, origin: DraftOrigin, change: ConfirmDraftChange,
/**
 * Explicit `to` recipients supplied on `draft_create` or as overrides
 * on `draft_reply`.
 */
to?: Array<string>,
/**
 * Explicit `cc` recipients supplied on `draft_create` or as overrides
 * on `draft_reply`.
 */
cc?: Array<string>,
/**
 * Explicit `bcc` recipients supplied on `draft_create` or as overrides
 * on `draft_reply`.
 */
bcc?: Array<string>, } | { "type": "rule", change: ConfirmRuleChange, ruleName: string, scopeAccountName?: string, scopeAccountAddress?: string, matchMode?: MailRuleMatchMode, conditions: Array<MailRuleCondition>, actions: ConfirmRuleActions, previewMatched: number, previewActionable: number, previewCapped: boolean, previewSubjects: Array<string>, canRunNow: boolean, warnings: Array<ConfirmRuleWarning>, };

export type ConfirmationRequest = { action: ConfirmAction,
/**
 * The tool id, e.g. `outbox_send`.
 */
tool: string, details: ConfirmationDetails, };

export type AiMailRuleCurrentForm = { name: string, accountId: string | null, matchMode: MailRuleMatchMode, conditions: Array<MailRuleCondition>, tagIds: Array<string>, pendingNewTags: Array<string>, skipInbox: boolean, moveToFolderId: string | null, markRead: boolean, markStarred: boolean, muteNotification: boolean, moveToTrash: boolean, setCategory: MailCategory | null, stopProcessing: boolean, prefillSenderAddress?: string, prefillSenderName?: string, prefillSubject?: string, };

export type AiMailRuleDraftRequest = { instruction: string, current?: AiMailRuleCurrentForm, };

export type AiMailRuleGeneratedDraft = { name: string, accountId: string | null, matchMode: MailRuleMatchMode, conditions: Array<MailRuleCondition>, tagIds: Array<string>, newTagNames: Array<string>, skipInbox: boolean, moveToFolderId: string | null, markRead: boolean, markStarred: boolean, muteNotification: boolean, moveToTrash: boolean, setCategory: MailCategory | null, stopProcessing: boolean, };

export type AiMailRuleDraftResult = { needsConsent: boolean, draft: AiMailRuleGeneratedDraft | null, };

export type PendingConfirmation = { requestId: string, callId: string, request: ConfirmationRequest, };

export type ToolActivitySummary = { "type": "pending" } | { "type": "found", count: number, } | { "type": "read", emailIds: Array<string>, } | { "type": "changed", count: number, emailIds: Array<string>, undo: ToolUndo | null, } | { "type": "draft", draftId: string, subject: string, } | { "type": "outbox", outboxId: string, } | { "type": "done" } | { "type": "denied" } | { "type": "error", code: string, };

export type ToolActivity = { callId: string, name: string, status: ToolStatus, summary: ToolActivitySummary, };

export type RunReasoning = {
/**
 * The readable reasoning so far; empty when the server only sent
 * redacted thinking.
 */
text: string,
/**
 * RFC 3339 UTC with milliseconds.
 */
startedAt: string,
/**
 * `None` while it is still going.
 */
durationMs: number | null,
/**
 * Where in `text` of the snapshot it began, in UTF-16 code units.
 */
textOffset: number,
/**
 * How many of the run's `tools` began before it.
 */
toolsBefore: number, };

export type RunSnapshot = { runId: string, kind: RunKindTag, state: RunState,
/**
 * Everything the model has written so far.
 */
text: string, tools: Array<ToolActivity>,
/**
 * The model's thinking, in order.
 */
reasoning: Array<RunReasoning>,
/**
 * Whether this run may use tools. `false` for a chat on a model known to
 * lack tool calling (it can only answer from the conversation) and for
 * Now summaries; `true` for every other chat.
 */
toolsAvailable: boolean,
/**
 * `true` once earlier conversation context was automatically condensed
 * during this run to stay within the model's context window.
 */
compacted: boolean, error: ErrorCode | null, finishedReason: FinishedReason | null,
/**
 * When the run ended (`completed`, `failed` or `canceled`), RFC 3339 UTC
 * with milliseconds; `None` while it is going. A Now summary answered
 * from the cache carries the time its text was first generated.
 */
completedAt: string | null,
/**
 * The `seq` of the last event this snapshot includes; later events
 * continue from it.
 */
seq: number,
/**
 * Set for chats.
 */
conversationId: string | null,
/**
 * The question the run waits on; set exactly while `state` is
 * `awaitingConfirmation`.
 */
pending: PendingConfirmation | null, };

export type AssistantEvent = { runId: string,
/**
 * Increases by one per event of a run, starting at 1.
 */
seq: number, kind: AssistantEventKind, };

export type AssistantEventKind = { "type": "state", state: RunState, } | { "type": "text", delta: string, } | { "type": "reasoning", segment: number, delta: string, } | { "type": "reasoningEnd", segment: number, durationMs: number, } | { "type": "tool", callId: string, name: string, status: ToolStatus, summary: ToolActivitySummary, } | { "type": "confirm", requestId: string, callId: string, request: ConfirmationRequest, } | { "type": "compacted" } | { "type": "finished", reason: FinishedReason, } | { "type": "failed", code: ErrorCode, };

export type ConversationSummary = { id: string,
/**
 * The first user message, shortened.
 */
title: string,
/**
 * RFC 3339 UTC with milliseconds: when the last turn was saved.
 */
updatedAt: string,
/**
 * Messages the user sent.
 */
messageCount: number, };

export type ConversationList = {
/**
 * Newest first.
 */
items: Array<ConversationSummary>,
/**
 * Pass back as `cursor` for the next page; `None` at the end.
 */
nextCursor: string | null, };

export type TurnState = "completed" | "failed" | "canceled";

export type ConfirmOutcome = "approved" | "denied" | "expired";

export type ChatTurnTool = { callId: string, name: string, status: ToolStatus,
/**
 * Never carries undo data: `changed.undo` is always `null`.
 */
summary: ToolActivitySummary, textOffset: number, };

export type ChatTurnReasoning = {
/**
 * Empty when the server only sent redacted thinking.
 */
text: string, durationMs: number, textOffset: number,
/**
 * How many of the reply's `tools` began before it.
 */
toolsBefore: number, };

export type ChatTurnConfirmation = { callId: string, tool: string, action: ConfirmAction, outcome: ConfirmOutcome, textOffset: number, };

export type ChatTurn = { "role": "user", text: string,
/**
 * RFC 3339 UTC with milliseconds.
 */
at: string, } | { "role": "assistant", text: string, tools: Array<ChatTurnTool>, reasoning: Array<ChatTurnReasoning>, confirmations: Array<ChatTurnConfirmation>, state: TurnState,
/**
 * Set when `state` is `completed`.
 */
finishedReason: FinishedReason | null,
/**
 * Set when `state` is `failed`.
 */
error: ErrorCode | null,
/**
 * `true` when earlier context was automatically condensed on this turn.
 */
compacted: boolean, at: string, };

export type ConversationDetail = { id: string, title: string, createdAt: string, updatedAt: string, turns: Array<ChatTurn>, };

export type ConversationChange = "saved" | "deleted" | "cleared";

export type ConversationsChanged = { conversationId: string | null, change: ConversationChange, };

export type E2eeSyncCategories = { accounts: boolean,
/**
 * Saved contacts, contact groups, sender grouping rules, and suggestion suppressions.
 */
contacts: boolean,
/**
 * Explicitly opt-in: syncs non-OAuth passwords, API keys, and OpenPGP secret keys
 * as separate encrypted records.
 */
secrets: boolean, composeAssets: boolean, organize: boolean, preferences: boolean,
/**
 * OpenPGP public keys and per-sender encryption/signing defaults (secret keys
 * sync only when `secrets` is also enabled).
 */
openpgp: boolean,
/**
 * Explicitly opt-in: syncs global default network route and per-feature/account
 * proxy routes. Never syncs Sync & Backup's own transport route.
 */
networkRoutes: boolean,
/**
 * Explicitly opt-in: syncs global default and per-account background offline
 * download windows across devices. Defaults to off so smaller devices do not
 * inherit large-disk offline download policies automatically.
 */
offlineCache: boolean, };

export type E2eeBackendKind = "webdav" | "s3" | "githubGist" | "gitee" | "gitea" | "gitlab" | "cnb";

export type E2eeDocumentSource = "cloudSync" | "manualBackup" | "safetySnapshot";

export type E2eeBackendConfigInput = { "kind": "webdav", url: string, remotePath: string, username: string, password: SecretUpdate, allowInsecureHttp: boolean, trustedCertificate: string | null, } | { "kind": "s3", endpoint: string, region: string, bucket: string, prefix: string, accessKeyId: string, secretAccessKey: SecretUpdate, pathStyle: boolean, allowInsecureHttp: boolean, trustedCertificate: string | null, } | { "kind": "githubGist", gistId: string, filename: string, apiUrl: string, token: SecretUpdate, allowInsecureHttp: boolean, trustedCertificate: string | null, } | { "kind": "gitee", gistId: string, filename: string, apiUrl: string, token: SecretUpdate, allowInsecureHttp: boolean, trustedCertificate: string | null, } | { "kind": "gitea", serverUrl: string, repo: string, filePath: string, token: SecretUpdate, allowInsecureHttp: boolean, trustedCertificate: string | null, } | { "kind": "gitlab", serverUrl: string, repo: string, filePath: string, token: SecretUpdate, allowInsecureHttp: boolean, trustedCertificate: string | null, } | { "kind": "cnb", serverUrl: string, repo: string, filePath: string, token: SecretUpdate, allowInsecureHttp: boolean, trustedCertificate: string | null, };

export type E2eeBackendSummary = { "kind": "webdav", url: string, remotePath: string, username: string, credentialConfigured: boolean, allowInsecureHttp: boolean, trustedCertificate: string | null, } | { "kind": "s3", endpoint: string, region: string, bucket: string, prefix: string, accessKeyId: string, credentialConfigured: boolean, pathStyle: boolean, allowInsecureHttp: boolean, trustedCertificate: string | null, } | { "kind": "githubGist", gistId: string, filename: string, apiUrl: string, credentialConfigured: boolean, allowInsecureHttp: boolean, trustedCertificate: string | null, } | { "kind": "gitee", gistId: string, filename: string, apiUrl: string, credentialConfigured: boolean, allowInsecureHttp: boolean, trustedCertificate: string | null, } | { "kind": "gitea", serverUrl: string, repo: string, filePath: string, credentialConfigured: boolean, allowInsecureHttp: boolean, trustedCertificate: string | null, } | { "kind": "gitlab", serverUrl: string, repo: string, filePath: string, credentialConfigured: boolean, allowInsecureHttp: boolean, trustedCertificate: string | null, } | { "kind": "cnb", serverUrl: string, repo: string, filePath: string, credentialConfigured: boolean, allowInsecureHttp: boolean, trustedCertificate: string | null, };

export type E2eeSyncConfigInput = { backend: E2eeBackendConfigInput | null, categories: E2eeSyncCategories, autoSync: boolean, route: ServiceRoute, routePassword: SecretUpdate, };

export type E2eeConnectionTestInput = { backend: E2eeBackendConfigInput, route: ServiceRoute, routePassword: SecretUpdate, };

export type E2eeConnectionTestResult = { reachable: boolean, remoteVaultExists: boolean, remoteVaultId: string | null, remoteFormatVersion?: number, remoteAppVersion: string | null, remoteUpdatedAtMs?: number, remoteIncompatibleFormat: boolean, certificateRejected: CertificateDetails | null, error: AppError | null, };

export type E2eeMergeStrategy = "merge" | "preferRemote" | "preferLocal";

export type E2eeSetupOrUnlockRequest = { passphrase: string, recoveryKey?: string, confirmMerge: E2eeMergeStrategy | null, };

export type E2eeMergePreview = { vaultId: string, formatVersion: number, appVersion: string | null, sourceKind: E2eeDocumentSource | null, createdAtMs?: number, updatedAtMs: number, updatedByDevice: string, remoteAccountCount: number, remoteSignatureCount: number, remoteTemplateCount: number, remoteTagCount: number, remoteRuleCount: number, remoteContactCount: number, remoteOpenpgpKeyCount: number, hasRemotePreferences: boolean, hasRemoteSecrets: boolean, passthroughRecordCount: number, duplicateAccountEmails: Array<string>, staleDeviceWarning: boolean, };

export type E2eeSetupOrUnlockOutcome = { "state": "ready", status: E2eeSyncStatus, createdNewVault: boolean, recoveryKey?: E2eeRecoveryKey, } | { "state": "needsMergeConfirmation", preview: E2eeMergePreview, };

export type E2eeChangePassphraseRequest = { currentPassphrase?: string, newPassphrase: string, };

export type E2eeRecoveryKeyRequest = { passphrase: string, };

export type E2eeRecoveryKey = { words: Array<string>, };

export type E2eeResetPassphraseRequest = { recoveryKey: string, newPassphrase: string, };

export type E2eeSyncPhase = "unconfigured" | "locked" | "idle" | "debouncing" | "syncing" | "error";

export type E2eeSyncStatus = { phase: E2eeSyncPhase, autoSync: boolean, categories: E2eeSyncCategories, backend: E2eeBackendSummary | null, route: ServiceRoute, routePasswordConfigured: boolean, deviceId: string | null, vaultId: string | null, remoteAppVersion: string | null, remoteUpdatedByDevice: string | null, remoteUpdatedAtMs?: number, pendingChanges: number, lastSyncAt: string | null, lastError: AppError | null, accountsNeedingOauth: Array<string>,
/**
 * Account UUIDs corresponding to `accounts_needing_oauth` for unambiguous client matching.
 */
accountsNeedingOauthIds: Array<string>, accountsNeedingSecurityConfirmation: Array<string>, skippedAttachmentsCount: number, };

export type E2eeBackupExportRequest = { passphrase: string, includeSecrets: boolean, };

export type E2eePickedBackup = { backupToken: string, fileName: string, sizeBytes: number, };

export type E2eeBackupPreviewRequest = { backupToken: string,
/**
 * The sync passphrase of the archive, when the user still has it.
 */
passphrase?: string,
/**
 * The archive's recovery phrase; exactly one of the two unlocks it.
 */
recoveryKey?: string, };

export type E2eeBackupImportRequest = { backupToken: string, passphrase?: string, recoveryKey?: string, strategy: E2eeMergeStrategy, };

export type E2eeBackupImportOutcome = { appliedRecords: number, accountsNeedingOauth: Array<string>,
/**
 * Account UUIDs corresponding to `accounts_needing_oauth` for unambiguous client matching.
 */
accountsNeedingOauthIds: Array<string>, accountsNeedingSecurityConfirmation: Array<string>, };

export type E2eeSyncChanged = { status: E2eeSyncStatus, appliedRecords: number, settingsRevision?: number, };

export type DatabaseRepairReport = {
/**
 * Directory where the original database files were archived (empty when
 * the database was already healthy and no swap occurred).
 */
backupDir: string,
/**
 * Number of user/state rows copied during clean-room salvage (0 for Tier 1
 * in-place reindex or already-healthy checks).
 */
salvagedRows: number,
/**
 * Number of business tables that encountered mid-table corruption and fell
 * back to partial row salvage.
 */
skippedCorruptTables: number, };

export type McpActivityEntry = { timestamp: string, clientLabel: string | null, toolId: string, resourceCount: number, ok: boolean, errorCode?: string, };

export type SubscriptionState = "active" | "unsubscribed";

export type UnsubscribeMethod = "oneClickPost" | "mailtoDraft" | "manualMarked";

export type SubscriptionCapabilities = { oneClick: boolean, webUrl: string | null, webIsHttp: boolean, mailtoUrl: string | null, };

export type SubscriptionSummary = { accountId: string, senderAddress: string, senderName: string | null, totalCount: number, unreadCount: number, recent30dCount: number, latestReceivedAt: string | null, sampleEmailId: string | null, unsubscribeEmailId: string | null, capabilities: SubscriptionCapabilities, state: SubscriptionState, method: UnsubscribeMethod | null, unsubscribedAt: string | null,
/**
 * True when new mail arrived more than 48 hours after `unsubscribed_at`.
 */
resumedAfterUnsubscribe: boolean, isBlocked: boolean, };

export type ListSubscriptionsRequest = { accountId?: string, accountIds?: Array<string>, };

export type OneClickUnsubscribeRequest = { accountId: string, senderAddress: string, emailId?: string, };

export type OneClickUnsubscribeStatus = "completed" | "requiresBrowserFallback" | "failed";

export type UnsubscribeFailureKind = "notSupported" | "targetBlocked" | "dns" | "connect" | "proxy" | "tls" | "httpStatus" | "tooManyRedirects" | "timeout";

export type OneClickUnsubscribeOutcome = { status: OneClickUnsubscribeStatus, httpStatus: number | null, failure: UnsubscribeFailureKind | null, unsubscribedAt: string | null, };

export type SetSubscriptionStateRequest = { accountId: string, senderAddress: string, state: SubscriptionState, method?: UnsubscribeMethod, };

export type SubscriptionSenderTarget = { accountId: string, senderAddress: string, };

export type SubscriptionCleanupAction = "archive" | "trash";

export type CleanupSubscriptionsRequest = { targets: Array<SubscriptionSenderTarget>, action: SubscriptionCleanupAction, };

export type SubscriptionCleanupOutcome = { action: SubscriptionCleanupAction, changedCount: number, skippedNoTrashCount: number, archiveUndoToken: string | null, deletion: EmailDeletion | null, };
