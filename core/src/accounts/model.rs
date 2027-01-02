use super::types::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TrustEndpoint {
    pub protocol: String,
    pub host: String,
    pub port: u16,
    pub tls: Option<TlsMode>,
    pub username: String,
    /// Only HTTPS mail protocols use a path; absent in historical journals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}
impl TrustEndpoint {
    pub fn mail(protocol: &str, connection: &ConnectionConfig) -> Self {
        Self {
            protocol: protocol.into(),
            host: connection.host.clone(),
            port: connection.port,
            tls: Some(connection.tls),
            username: connection.username.clone(),
            path: None,
        }
    }

    pub fn ews(config: &EwsConnectionConfig) -> Result<Self, crate::AppError> {
        let url =
            url::Url::parse(&config.url).map_err(|_| crate::AppError::validation("ews.url"))?;
        Ok(Self {
            protocol: "ewsNtlm".into(),
            host: url.host_str().unwrap_or_default().to_owned(),
            port: url.port_or_known_default().unwrap_or(443),
            // Plain HTTP is a different recipient for the password.
            tls: Some(if url.scheme() == "https" {
                TlsMode::Implicit
            } else {
                TlsMode::Plaintext
            }),
            username: config.username.clone(),
            path: Some(url.path().to_owned()),
        })
    }

    /// A POP3 endpoint is a separate credential recipient from the account's
    /// optional SMTP server, even when host and username happen to match.
    pub fn pop3(config: &Pop3Connection) -> Self {
        Self {
            protocol: "pop3".into(),
            host: config.host.clone(),
            port: config.port,
            tls: Some(config.tls),
            username: config.username.clone(),
            path: None,
        }
    }

    /// A Microsoft Graph HTTPS endpoint bound to a specific mailbox address.
    pub fn graph(base_url: &url::Url, mailbox: &str) -> Self {
        Self {
            protocol: "graph".into(),
            host: base_url.host_str().unwrap_or_default().to_ascii_lowercase(),
            port: base_url.port_or_known_default().unwrap_or(443),
            tls: Some(if base_url.scheme() == "https" {
                TlsMode::Implicit
            } else {
                TlsMode::Plaintext
            }),
            username: mailbox.to_owned(),
            path: Some(base_url.path().trim_end_matches('/').to_owned()),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct AuthRecord {
    pub id: String,
    pub generation: u32,
    pub secret_ref: String,
    pub trusted_endpoints: Vec<TrustEndpoint>,
    #[serde(default)]
    pub oauth: Option<crate::auth::GrantBinding>,
}
impl AuthRecord {
    pub fn summary(&self, endpoint: &TrustEndpoint) -> AuthenticationSummary {
        AuthenticationSummary {
            id: self.id.clone(),
            generation: self.generation,
            password_configured: true,
            trust: self.trust(endpoint),
        }
    }
    /// The same facts in the per-protocol shape the OAuth and POP3 summaries
    /// use, so one account may describe different protocol credentials.
    pub fn protocol_summary(&self, endpoint: &TrustEndpoint) -> ProtocolAuthenticationSummary {
        ProtocolAuthenticationSummary {
            id: self.id.clone(),
            generation: self.generation,
            credential_configured: true,
            trust: self.trust(endpoint),
        }
    }
    pub fn trust(&self, endpoint: &TrustEndpoint) -> CredentialTrust {
        if self.trusted_endpoints.contains(endpoint) {
            CredentialTrust::Trusted
        } else {
            CredentialTrust::NeedsConfirmation
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ProxySecret {
    pub secret_ref: String,
    pub generation: u32,
    pub trusted_endpoint: TrustEndpoint,
}

/// Non-sensitive durable intent, sufficient to finish a local commit after a crash.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Snapshot {
    pub account: Account,
    pub profiles: Vec<AuthRecord>,
    pub proxy_secret: Option<ProxySecret>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph_base_url: Option<String>,
    #[serde(default)]
    pub local_folder_source_policy: LocalFolderSourcePolicy,
    #[serde(default)]
    pub confirm_authoritative_destroy: bool,
    /// Recheck the same decision if a source change is replayed after a crash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_confirmation: Option<String>,
}
impl Snapshot {
    pub fn refs(&self) -> Vec<String> {
        self.profiles
            .iter()
            .map(|p| p.secret_ref.clone())
            .chain(self.proxy_secret.iter().map(|p| p.secret_ref.clone()))
            .collect()
    }
    pub fn profile(&self, id: &str) -> Option<&AuthRecord> {
        self.profiles.iter().find(|profile| profile.id == id)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct AliasSmtpSnapshot {
    pub account_id: String,
    pub identity_id: String,
    pub smtp: ConnectionConfig,
    pub profile: AuthRecord,
}

// Existing on-disk journal rows contain an unwrapped account snapshot.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum CredentialSnapshot {
    Account(Box<Snapshot>),
    Alias(Box<AliasSmtpSnapshot>),
}

impl From<Snapshot> for CredentialSnapshot {
    fn from(value: Snapshot) -> Self {
        Self::Account(Box::new(value))
    }
}

impl CredentialSnapshot {
    pub fn account_id(&self) -> &str {
        match self {
            Self::Account(s) => &s.account.id,
            Self::Alias(s) => &s.account_id,
        }
    }

    pub fn refs(&self) -> Vec<String> {
        match self {
            Self::Account(s) => s.refs(),
            Self::Alias(s) => vec![s.profile.secret_ref.clone()],
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Journal {
    pub id: String,
    pub expected_revision: Option<u32>,
    pub snapshot: CredentialSnapshot,
    pub new_refs: Vec<String>,
    pub retired_refs: Vec<String>,
    pub create_request: Option<(String, String)>,
    pub applied: bool,
}
