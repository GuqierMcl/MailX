//! Public wire contract. Input secrets cannot be serialized back to clients.
use crate::accounts::backend::{BackendCapabilities, MailBackend};
use crate::secrets::SecretValue;
use crate::settings::{OfflineWindow, SyncInterval, SyncWindow};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum TlsMode {
    Implicit,
    StartTls,
    /// No encryption: credentials and mail cross the network in the clear.
    /// Only ever an explicit per-protocol choice; never a fallback.
    #[serde(rename = "none")]
    Plaintext,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectionConfig {
    pub host: String,
    pub port: u16,
    pub tls: TlsMode,
    pub username: String,
    /// SHA-256 (64 lower-case hex characters) of a server certificate the
    /// user chose to trust although the system refuses it. Only that exact
    /// certificate is accepted; absent means system verification only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub trusted_certificate: Option<String>,
}

impl ConnectionConfig {
    /// The trusted certificate, if one is stored and valid for this mode.
    pub(crate) fn certificate_pin(&self) -> Option<crate::net::CertificatePin> {
        if self.tls == TlsMode::Plaintext {
            return None;
        }
        self.trusted_certificate
            .as_deref()
            .and_then(crate::net::CertificatePin::parse)
    }
}

/// A self-hosted Exchange endpoint. Authentication is NTLMv2, normally over
/// verified HTTPS. An `http` URL is an explicit, confirmed choice of no
/// encryption; it is never discovered or used as a fallback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EwsConnectionConfig {
    pub url: String,
    pub username: String,
    /// SHA-256 (64 lower-case hex characters) of a server certificate the
    /// user chose to trust although the system refuses it. HTTPS only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub trusted_certificate: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub enum EwsBackend {
    #[serde(rename = "ews")]
    Ews,
}

/// What a POP3 account leaves on the server after its mail has been fetched.
///
/// A server that cannot report stable UIDLs (`UIDL`) makes deleting unsafe to
/// confirm: session message numbers move as soon as anything is removed. MailX
/// still lets the user choose a deleting policy there, because the server is
/// theirs, but the settings screen warns about the consequences first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum LeaveOnServerPolicy {
    /// The default. The server keeps every message; deleting locally never
    /// deletes it there.
    #[default]
    KeepForever,
    /// Delete each message from the server once it has been stored locally.
    DeleteAfterFetch,
    /// Delete it once it has been on the server for `leave_on_server_days`.
    DeleteAfterDays,
}

impl LeaveOnServerPolicy {
    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::KeepForever => "keepForever",
            Self::DeleteAfterFetch => "deleteAfterFetch",
            Self::DeleteAfterDays => "deleteAfterDays",
        }
    }

    pub(crate) fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "keepForever" => Some(Self::KeepForever),
            "deleteAfterFetch" => Some(Self::DeleteAfterFetch),
            "deleteAfterDays" => Some(Self::DeleteAfterDays),
            _ => None,
        }
    }

    /// Whether this policy ever asks the server to delete a message.
    pub const fn deletes_on_server(self) -> bool {
        !matches!(self, Self::KeepForever)
    }
}

/// A POP3 receive endpoint. The optional outgoing server is a separate
/// `ConnectionConfig` on [`MailConnection::Pop3`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pop3Connection {
    pub host: String,
    pub port: u16,
    pub tls: TlsMode,
    pub username: String,
    /// SHA-256 (64 lower-case hex characters) of a server certificate the
    /// user chose to trust although the system refuses it. Only that exact
    /// certificate is accepted; absent means system verification only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub trusted_certificate: Option<String>,
    /// What happens to the server's copy after a message is stored locally.
    #[serde(default)]
    pub leave_on_server: LeaveOnServerPolicy,
    /// Days the server keeps a message under [`LeaveOnServerPolicy::DeleteAfterDays`].
    /// Required by that policy and absent for every other one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub leave_on_server_days: Option<u16>,
    /// Delete the server's copy when the user deletes the local one.
    #[serde(default)]
    pub delete_on_server_when_deleted_locally: bool,
    /// Mark the mail that was already on the server as read once, on the round
    /// that completes this account's first full sync. Mail that arrives later
    /// keeps whatever state the server gave it. Off unless the user asks.
    #[serde(default)]
    pub mark_history_read_on_first_sync: bool,
    /// When the first complete sync finished, and therefore when the one-time
    /// option above stopped applying. Part of the account's sync history, not
    /// a setting: written by the round and ignored on input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub initial_sync_completed_at: Option<String>,
    /// What the last CAPA probe said about `UIDL`. A probe result, not a
    /// setting: written by the sync round and ignored on input. Absent means
    /// not probed yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub supports_uidl: Option<bool>,
    /// What the last CAPA probe said about `TOP`. Same rules as `supports_uidl`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub supports_top: Option<bool>,
}

impl Pop3Connection {
    pub(crate) fn certificate_pin(&self) -> Option<crate::net::CertificatePin> {
        if self.tls == TlsMode::Plaintext {
            return None;
        }
        self.trusted_certificate
            .as_deref()
            .and_then(crate::net::CertificatePin::parse)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub enum Pop3Backend {
    #[serde(rename = "pop3")]
    Pop3,
}

/// Microsoft Graph REST API (HTTPS + OAuth2) has no synthetic mail ports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub enum GraphBackend {
    #[serde(rename = "graph")]
    Graph,
}

/// The local container has no server, credentials or proxy of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub enum LocalBackend {
    #[serde(rename = "local")]
    Local,
}

/// The legacy IMAP/SMTP wire shape stays unchanged, including in recovery
/// journals. Exchange and Microsoft Graph have explicit discriminators and no
/// synthetic mail ports.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(untagged, deny_unknown_fields)]
pub enum MailConnection {
    Ews {
        backend: EwsBackend,
        ews: EwsConnectionConfig,
    },
    Graph {
        backend: GraphBackend,
    },
    Local {
        backend: LocalBackend,
    },
    Pop3 {
        backend: Pop3Backend,
        pop3: Pop3Connection,
        /// POP3 accounts may send through an optional SMTP server. Without one
        /// the account is receive-only and the outbox never starts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        smtp: Option<ConnectionConfig>,
    },
    ImapSmtp {
        imap: ConnectionConfig,
        smtp: ConnectionConfig,
    },
}

impl MailConnection {
    pub fn imap(&self) -> Result<&ConnectionConfig, crate::AppError> {
        self.imap_smtp()
            .map(|(imap, _)| imap)
            .ok_or_else(|| crate::AppError::new(crate::ErrorCode::Unsupported))
    }

    pub fn smtp(&self) -> Result<&ConnectionConfig, crate::AppError> {
        match self {
            Self::ImapSmtp { smtp, .. } => Ok(smtp),
            Self::Pop3 { smtp, .. } => smtp
                .as_ref()
                .ok_or_else(|| crate::AppError::new(crate::ErrorCode::Unsupported)),
            Self::Ews { .. } | Self::Graph { .. } | Self::Local { .. } => {
                Err(crate::AppError::new(crate::ErrorCode::Unsupported))
            }
        }
    }

    pub fn imap_smtp_mut(&mut self) -> Option<(&mut ConnectionConfig, &mut ConnectionConfig)> {
        match self {
            Self::ImapSmtp { imap, smtp } => Some((imap, smtp)),
            Self::Ews { .. } | Self::Graph { .. } | Self::Local { .. } | Self::Pop3 { .. } => None,
        }
    }

    pub fn imap_smtp(&self) -> Option<(&ConnectionConfig, &ConnectionConfig)> {
        match self {
            Self::ImapSmtp { imap, smtp } => Some((imap, smtp)),
            Self::Ews { .. } | Self::Graph { .. } | Self::Local { .. } | Self::Pop3 { .. } => None,
        }
    }

    pub fn ews(&self) -> Option<&EwsConnectionConfig> {
        match self {
            Self::Ews { ews, .. } => Some(ews),
            Self::ImapSmtp { .. } | Self::Graph { .. } | Self::Local { .. } | Self::Pop3 { .. } => {
                None
            }
        }
    }

    pub fn pop3(&self) -> Option<&Pop3Connection> {
        match self {
            Self::Pop3 { pop3, .. } => Some(pop3),
            Self::Ews { .. } | Self::Graph { .. } | Self::Local { .. } | Self::ImapSmtp { .. } => {
                None
            }
        }
    }

    pub fn is_ews(&self) -> bool {
        self.backend() == MailBackend::Ews
    }

    pub fn is_graph(&self) -> bool {
        self.backend() == MailBackend::Graph
    }

    pub fn backend(&self) -> MailBackend {
        match self {
            Self::Ews { .. } => MailBackend::Ews,
            Self::Graph { .. } => MailBackend::Graph,
            Self::Local { .. } => MailBackend::Local,
            Self::Pop3 { .. } => MailBackend::Pop3,
            Self::ImapSmtp { .. } => MailBackend::ImapSmtp,
        }
    }

    pub fn capabilities(&self) -> BackendCapabilities {
        self.backend().capabilities()
    }
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum SecretUpdate {
    Keep,
    Replace {
        #[ts(type = "string")]
        value: SecretValue,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AuthenticationMode {
    Shared,
    Separate,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(
    tag = "mode",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PasswordAuthenticationInput {
    Shared {
        password: SecretUpdate,
    },
    Separate {
        imap_password: SecretUpdate,
        smtp_password: SecretUpdate,
    },
    /// POP3 credentials, plus the optional outgoing server's password. Both
    /// are `none`-able at the connection level: no SMTP server means no
    /// `smtp_password`.
    Pop3 {
        password: SecretUpdate,
        #[serde(default)]
        smtp_password: Option<SecretUpdate>,
    },
}

/// How an OAuth2 account renews expired or revoked credentials.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum OAuthReauthorizationMode {
    /// Interactive browser (or device-code / mobile) OAuth authorization flow.
    #[default]
    Browser,
    /// In-place replacement of an imported OAuth refresh token (`Client ID` + `Refresh Token`).
    ImportedToken,
}

/// Cloud environment for Microsoft 365 (`microsoft-work`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub enum MicrosoftCloud {
    /// Global Microsoft 365 / Entra ID (`login.microsoftonline.com` + `graph.microsoft.com`).
    #[default]
    #[serde(rename = "global")]
    Global,
    /// Microsoft 365 operated by 21Vianet in China (`login.partner.microsoftonline.cn` + `microsoftgraph.chinacloudapi.cn`).
    #[serde(rename = "china21Vianet")]
    China21Vianet,
}

fn default_oauth_capability_true() -> bool {
    true
}

/// Sanitized OAuth identity metadata. Only backend-verified authorization
/// establishes these values; public configuration input is never proof of identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OAuth2Configuration {
    pub provider_id: String,
    pub issuer: String,
    pub client_registration_id: String,
    /// Non-secret OAuth client ID for providers that use a user-supplied client
    /// (Gmail BYO OAuth or Microsoft imported OAuth token). Never contains a client secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub custom_client_id: Option<String>,
    pub authorization_subject: Option<String>,
    pub target_mailbox_resource: Option<String>,
    /// How this OAuth account should reauthorize when its grant expires or is revoked.
    #[serde(default)]
    #[ts(as = "Option<OAuthReauthorizationMode>", optional)]
    pub reauthorization: OAuthReauthorizationMode,
    /// Whether the OAuth grant includes sending permission (`Mail.Send` / `SMTP.Send`).
    #[serde(default = "default_oauth_capability_true")]
    #[ts(as = "Option<bool>", optional)]
    pub can_send: bool,
    /// Whether the OAuth grant includes remote mailbox mutation permission (`Mail.ReadWrite` / IMAP).
    #[serde(default = "default_oauth_capability_true")]
    #[ts(as = "Option<bool>", optional)]
    pub can_write: bool,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AuthenticationInput {
    Password {
        #[serde(flatten)]
        credentials: PasswordAuthenticationInput,
    },
    #[serde(rename = "oauth2")]
    OAuth2 { configuration: OAuth2Configuration },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ProxyKind {
    Socks5,
    HttpConnect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum DnsPolicy {
    Proxy,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProxyAuthenticationInput {
    pub username: String,
    pub password: SecretUpdate,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RouteInput {
    Direct,
    Inherit,
    Custom {
        proxy_kind: ProxyKind,
        host: String,
        port: u16,
        dns: DnsPolicy,
        /// HTTPS images may delegate target DNS to this configured proxy.
        #[serde(default)]
        image_proxy_dns: bool,
        /// Explicit grant for the endpoint supplied in this request. Never persisted.
        #[serde(default)]
        confirm_image_proxy_dns: bool,
        authentication: Option<ProxyAuthenticationInput>,
    },
}

/// How the account appears in MailX. Changing it never touches a connection.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountProfileInput {
    pub display_name: String,
    /// `#rrggbb`, or `null` for the neutral default.
    pub color: Option<String>,
    /// The name recipients see in `From`; `null` or empty sends with the bare
    /// address. Unlike `displayName` it is never shown only to the user.
    #[serde(default)]
    pub sender_name: Option<String>,
    /// Prefer known provider artwork when available; omitted defaults to true.
    #[serde(default = "default_use_provider_icon")]
    pub use_provider_icon: bool,
    /// Optional per-account override of the global history sync window.
    #[serde(default)]
    pub sync_window: Option<SyncWindow>,
    /// Optional per-account override of the global mail sync interval.
    #[serde(default)]
    pub sync_interval: Option<SyncInterval>,
    /// Optional per-account override of the global offline download window.
    #[serde(default)]
    pub offline_window: Option<OfflineWindow>,
}

fn default_use_provider_icon() -> bool {
    true
}

/// How MailX reaches the mailbox: identity, servers, credentials and route.
#[derive(Clone, Debug, Deserialize, TS)]
// The flattened connection rejects unknown remaining fields. Combining an
// outer deny_unknown_fields with an untagged flatten rejects legacy endpoints.
#[serde(rename_all = "camelCase")]
pub struct ConnectionInput {
    pub email_address: String,
    pub provider_id: Option<String>,
    #[serde(flatten)]
    pub connection: MailConnection,
    pub authentication: AuthenticationInput,
    pub route: RouteInput,
}

/// A new account: its profile and its connection in one request.
#[derive(Clone, Debug, Deserialize, TS)]
// The flattened connection rejects unknown remaining fields. Combining an
// outer deny_unknown_fields with an untagged flatten rejects legacy endpoints.
#[serde(rename_all = "camelCase")]
pub struct AccountConfigInput {
    pub display_name: String,
    /// `#rrggbb`; omitted or `null` for the neutral default.
    #[serde(default)]
    pub color: Option<String>,
    /// The name recipients see in `From`; omitted, `null` or empty for none.
    #[serde(default)]
    pub sender_name: Option<String>,
    /// Prefer known provider artwork when available; omitted defaults to true.
    #[serde(default = "default_use_provider_icon")]
    pub use_provider_icon: bool,
    /// Optional per-account override of the global history sync window.
    #[serde(default)]
    pub sync_window: Option<SyncWindow>,
    /// Optional per-account override of the global mail sync interval.
    #[serde(default)]
    pub sync_interval: Option<SyncInterval>,
    /// Optional per-account override of the global offline download window.
    #[serde(default)]
    pub offline_window: Option<OfflineWindow>,
    pub email_address: String,
    pub provider_id: Option<String>,
    #[serde(flatten)]
    pub connection: MailConnection,
    pub authentication: AuthenticationInput,
    pub route: RouteInput,
}

impl AccountConfigInput {
    pub(crate) fn split(self) -> (AccountProfileInput, ConnectionInput) {
        (
            AccountProfileInput {
                display_name: self.display_name,
                color: self.color,
                sender_name: self.sender_name,
                use_provider_icon: self.use_provider_icon,
                sync_window: self.sync_window,
                sync_interval: self.sync_interval,
                offline_window: self.offline_window,
            },
            ConnectionInput {
                email_address: self.email_address,
                provider_id: self.provider_id,
                connection: self.connection,
                authentication: self.authentication,
                route: self.route,
            },
        )
    }
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateAccountRequest {
    pub request_id: String,
    pub config: AccountConfigInput,
}

/// How `origin = 'local'` folders of an account are handled when editing its
/// connection changes `mailbox_source_id`.
///
/// `Reject` is the default: the change is refused unless the caller confirms
/// that this device's only copies may be discarded. Once confirmed it drops the
/// old source's folders and mail — including its remote cache, which no longer
/// belongs to any server this account can reach.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum LocalFolderSourcePolicy {
    #[default]
    Reject,
    MigrateLocalFolders,
}

/// Replaces the connection. Advances `revision` and restarts sync.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateConnectionRequest {
    pub account_id: String,
    #[ts(type = "number")]
    pub expected_revision: u32,
    pub connection: ConnectionInput,
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub confirm_authoritative_destroy: bool,
    #[serde(default)]
    #[ts(as = "Option<LocalFolderSourcePolicy>", optional)]
    pub local_folder_source_policy: LocalFolderSourcePolicy,
}

/// Removes only the account's local data; never deletes mail on its server.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoveAccountRequest {
    pub account_id: String,
    #[ts(type = "number")]
    pub expected_revision: u32,
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub confirm_authoritative_destroy: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AccountRemoval {
    pub account_id: String,
    /// Includes every deleted local draft so hosts can retire its editor.
    pub draft_ids: Vec<String>,
    /// Local removal committed; host-owned credentials will be retried later.
    pub credentials_pending: bool,
}

/// Replaces the profile. Leaves `revision` and any running sync untouched;
/// the last write wins.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateProfileRequest {
    pub account_id: String,
    pub profile: AccountProfileInput,
}

/// Replaces only the network route of an existing non-local account without
/// modifying mail credentials or server endpoints. Advances `revision` and
/// `route_revision`, and works uniformly for OAuth2, IMAP/SMTP, POP3 and EWS.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateAccountRouteRequest {
    pub account_id: String,
    #[ts(type = "number")]
    pub expected_revision: u32,
    pub route: RouteInput,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum CredentialTrust {
    Trusted,
    NeedsConfirmation,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AuthenticationSummary {
    pub id: String,
    #[ts(type = "number")]
    pub generation: u32,
    pub password_configured: bool,
    pub trust: CredentialTrust,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PasswordAuthenticationSummary {
    pub mode: AuthenticationMode,
    pub imap: AuthenticationSummary,
    pub smtp: AuthenticationSummary,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EwsAuthenticationSummary {
    pub credential: AuthenticationSummary,
}

/// POP3 always authenticates with a password. The optional SMTP summary is
/// present only when the account also sends through a server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pop3AuthenticationSummary {
    pub pop3: ProtocolAuthenticationSummary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub smtp: Option<ProtocolAuthenticationSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolAuthenticationSummary {
    pub id: String,
    #[ts(type = "number")]
    pub generation: u32,
    pub credential_configured: bool,
    pub trust: CredentialTrust,
}

impl ProtocolAuthenticationSummary {
    /// The local container stores no credentials; this keeps the shared summary shape.
    pub(crate) fn local() -> Self {
        Self {
            id: String::new(),
            generation: 0,
            credential_configured: false,
            trust: CredentialTrust::Trusted,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum OAuthAuthenticationState {
    Connected,
    NeedsReauthorization,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OAuthAuthenticationSummary {
    pub configuration: OAuth2Configuration,
    pub state: OAuthAuthenticationState,
    pub imap: ProtocolAuthenticationSummary,
    pub smtp: ProtocolAuthenticationSummary,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AccountAuthenticationSummary {
    Password(PasswordAuthenticationSummary),
    #[serde(rename = "oauth2")]
    OAuth2(OAuthAuthenticationSummary),
    #[serde(rename = "ewsNtlm")]
    EwsNtlm(EwsAuthenticationSummary),
    #[serde(rename = "pop3")]
    Pop3(Pop3AuthenticationSummary),
    #[serde(rename = "local")]
    Local,
}

impl<'de> Deserialize<'de> for AccountAuthenticationSummary {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "camelCase")]
        enum Tagged {
            Password(PasswordAuthenticationSummary),
            #[serde(rename = "oauth2")]
            OAuth2(OAuthAuthenticationSummary),
            #[serde(rename = "ewsNtlm")]
            EwsNtlm(EwsAuthenticationSummary),
            Pop3(Pop3AuthenticationSummary),
            Local,
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Compatible {
            Tagged(Tagged),
            Legacy(PasswordAuthenticationSummary),
        }
        match Compatible::deserialize(deserializer)? {
            Compatible::Tagged(Tagged::Password(value)) | Compatible::Legacy(value) => {
                Ok(Self::Password(value))
            }
            Compatible::Tagged(Tagged::OAuth2(value)) => Ok(Self::OAuth2(value)),
            Compatible::Tagged(Tagged::EwsNtlm(value)) => Ok(Self::EwsNtlm(value)),
            Compatible::Tagged(Tagged::Pop3(value)) => Ok(Self::Pop3(value)),
            Compatible::Tagged(Tagged::Local) => Ok(Self::Local),
        }
    }
}

impl AccountAuthenticationSummary {
    pub fn is_oauth(&self) -> bool {
        matches!(self, Self::OAuth2(_))
    }
    pub fn password(&self) -> Option<&PasswordAuthenticationSummary> {
        match self {
            Self::Password(value) => Some(value),
            Self::OAuth2(_) | Self::EwsNtlm(_) | Self::Pop3(_) | Self::Local => None,
        }
    }
    pub fn receive(&self) -> ProtocolAuthenticationSummary {
        match self {
            Self::Password(value) => ProtocolAuthenticationSummary::from(&value.imap),
            Self::OAuth2(value) => value.imap.clone(),
            Self::EwsNtlm(value) => ProtocolAuthenticationSummary::from(&value.credential),
            Self::Pop3(value) => value.pop3.clone(),
            Self::Local => ProtocolAuthenticationSummary::local(),
        }
    }
    pub fn submit(&self) -> ProtocolAuthenticationSummary {
        match self {
            Self::Password(value) => ProtocolAuthenticationSummary::from(&value.smtp),
            Self::OAuth2(value) => value.smtp.clone(),
            Self::EwsNtlm(value) => ProtocolAuthenticationSummary::from(&value.credential),
            Self::Pop3(value) => value
                .smtp
                .clone()
                .unwrap_or_else(ProtocolAuthenticationSummary::local),
            Self::Local => ProtocolAuthenticationSummary::local(),
        }
    }
}
impl From<&AuthenticationSummary> for ProtocolAuthenticationSummary {
    fn from(value: &AuthenticationSummary) -> Self {
        Self {
            id: value.id.clone(),
            generation: value.generation,
            credential_configured: value.password_configured,
            trust: value.trust,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProxyAuthenticationSummary {
    pub username: String,
    pub password_configured: bool,
    pub trust: CredentialTrust,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum RouteConfig {
    Direct,
    Inherit,
    Custom {
        proxy_kind: ProxyKind,
        host: String,
        port: u16,
        dns: DnsPolicy,
        /// Defaults closed when reading snapshots written before this policy existed.
        #[serde(default)]
        image_proxy_dns: bool,
        authentication: Option<ProxyAuthenticationSummary>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionStatus {
    Unverified,
}

/// Local account labels without connection or credential information.
pub(crate) struct AccountIdentity {
    pub id: String,
    pub display_name: String,
    pub email_address: String,
    pub can_send: bool,
}

/// Optional per-account custom icon overriding the default provider logo / initial.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AccountIcon {
    /// A curated built-in semantic vector icon identifier (e.g. `"briefcase"`).
    Preset { id: String },
    /// A short user-chosen emoji grapheme (e.g. `"💼"`).
    Emoji { value: String },
    /// A user-uploaded normalized image stored in `BlobStore` (fetched via `accounts_get_icon`).
    #[serde(rename_all = "camelCase")]
    Custom { hash: String, mime_type: String },
}

/// Payload for setting or clearing an account's custom icon.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AccountIconInput {
    /// Use a curated built-in semantic icon identifier.
    Preset { id: String },
    /// Use a short emoji string.
    Emoji { value: String },
    /// Upload a new custom image (base64-encoded PNG/JPEG/WebP/GIF/BMP/ICO/SVG).
    #[serde(rename_all = "camelCase")]
    Upload { data_base64: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetAccountIconRequest {
    pub account_id: String,
    /// `null` clears the custom icon and restores the default provider logo / initial.
    pub icon: Option<AccountIconInput>,
}

/// Normalized custom icon bytes returned by `accounts_get_icon`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AccountCustomIconData {
    pub hash: String,
    pub mime_type: String,
    /// Base64-encoded image bytes (`image/png` or sanitized `image/svg+xml`).
    pub data: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    /// Version of the connection settings. Profile changes do not advance it.
    #[ts(type = "number")]
    pub revision: u32,
    pub display_name: String,
    /// `#rrggbb`, or `null` for the neutral default. Defaulted so credential
    /// journals written before colors existed still load.
    #[serde(default)]
    pub color: Option<String>,
    /// The name recipients see in `From`, or `null` to send the bare address.
    #[serde(default)]
    pub sender_name: Option<String>,
    /// Appearance only. Defaults to true for credential journals from older builds.
    #[serde(default = "default_use_provider_icon")]
    pub use_provider_icon: bool,
    /// Optional custom icon overriding the default provider logo / initial.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub icon: Option<AccountIcon>,
    /// Optional per-account override of the global history sync window.
    #[serde(default)]
    pub sync_window: Option<SyncWindow>,
    /// Optional per-account override of the global mail sync interval.
    #[serde(default)]
    pub sync_interval: Option<SyncInterval>,
    /// Optional per-account override of the global offline download window.
    #[serde(default)]
    pub offline_window: Option<OfflineWindow>,
    pub email_address: String,
    pub provider_id: Option<String>,
    pub mailbox_source_id: String,
    #[serde(flatten)]
    pub connection: MailConnection,
    pub authentication: AccountAuthenticationSummary,
    pub route: RouteConfig,
    #[ts(type = "number")]
    pub route_revision: u32,
    /// The initial application default is direct at revision 1.
    #[ts(type = "number | null")]
    pub default_route_revision: Option<u32>,
    pub connection_status: ConnectionStatus,
    pub created_at: String,
    pub updated_at: String,
}

impl Account {
    /// Whether this account has a sending server and granted sending permission.
    /// Receive-only POP3 accounts and receive-only OAuth tokens never start the outbox.
    pub fn can_send(&self) -> bool {
        if let AccountAuthenticationSummary::OAuth2(auth) = &self.authentication
            && !auth.configuration.can_send
        {
            return false;
        }
        match &self.connection {
            MailConnection::ImapSmtp { .. }
            | MailConnection::Ews { .. }
            | MailConnection::Graph { .. } => true,
            MailConnection::Pop3 { smtp, .. } => smtp.is_some(),
            MailConnection::Local { .. } => false,
        }
    }
}

#[cfg(test)]
mod authentication_contract_tests {
    use super::*;
    #[test]
    fn legacy_password_summary_reads_and_new_summary_is_tagged() {
        let legacy = serde_json::json!({"mode":"shared", "imap":{"id":"a","generation":1,"passwordConfigured":true,"trust":"trusted"}, "smtp":{"id":"a","generation":1,"passwordConfigured":true,"trust":"trusted"}});
        let summary: AccountAuthenticationSummary = serde_json::from_value(legacy.clone()).unwrap();
        assert!(!summary.is_oauth());
        assert_eq!(serde_json::to_value(summary).unwrap()["kind"], "password");
        let mut unknown = legacy;
        unknown["kind"] = serde_json::json!("unknown");
        assert!(serde_json::from_value::<AccountAuthenticationSummary>(unknown).is_err());
    }
    #[test]
    fn oauth_summary_exposes_no_password_or_tokens() {
        let endpoint = ProtocolAuthenticationSummary {
            id: "opaque-id".into(),
            generation: 1,
            credential_configured: true,
            trust: CredentialTrust::Trusted,
        };
        let summary = AccountAuthenticationSummary::OAuth2(OAuthAuthenticationSummary {
            configuration: OAuth2Configuration {
                provider_id: "reviewed-provider".into(),
                issuer: "https://issuer.example".into(),
                client_registration_id: "registration".into(),
                custom_client_id: None,
                authorization_subject: Some("subject".into()),
                target_mailbox_resource: None,
                reauthorization: OAuthReauthorizationMode::Browser,
                can_send: true,
                can_write: true,
            },
            state: OAuthAuthenticationState::Connected,
            imap: endpoint.clone(),
            smtp: endpoint,
        });
        let json = serde_json::to_string(&summary).unwrap();
        assert!(!json.contains("password"));
        assert!(!json.contains("token"));
        assert_eq!(
            serde_json::from_str::<AccountAuthenticationSummary>(&json).unwrap(),
            summary
        );
    }
}
