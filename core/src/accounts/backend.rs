//! Backend identity and capability declarations shared across storage, sync and app layers.

use std::fmt;

/// Domain-level mail backend kind.
///
/// Persisted in `accounts.protocol_kind` (with `accounts.mail_backend` as legacy fallback)
/// and validated strictly in Rust rather than locked behind a SQLite `CHECK` enum.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MailBackend {
    ImapSmtp,
    Ews,
    Pop3,
    Graph,
    Local,
}

/// How the local database relates to remote server state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OwnershipMode {
    /// Local rows mirror remote server folders and deletions.
    Mirror,
    /// Mail is pulled from a remote server and owned locally once fetched.
    PullAndOwn,
    /// Mail exists only on this device with no remote server counterpart.
    LocalOnly,
}

/// Static capability profile for a [`MailBackend`].
///
/// Account-specific nuances (such as whether a POP3 account configured optional SMTP
/// or opted into server deletion) refine these defaults at the account boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackendCapabilities {
    pub ownership_mode: OwnershipMode,
    pub supports_sync: bool,
    pub supports_backfill: bool,
    pub supports_send: bool,
    pub supports_sent_copy_append: bool,
    pub supports_server_folders: bool,
    pub supports_flag_writeback: bool,
    pub supports_server_move: bool,
    pub supports_server_delete: bool,
    pub supports_on_demand_body: bool,
    pub single_session_only: bool,
}

impl MailBackend {
    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::ImapSmtp => "imapSmtp",
            Self::Ews => "ews",
            Self::Pop3 => "pop3",
            Self::Graph => "graph",
            Self::Local => "local",
        }
    }

    /// Value written to the legacy `accounts.mail_backend` column, whose SQLite
    /// `CHECK` constraint only accepts `'imapSmtp'` and `'ews'`. New backends
    /// store `'imapSmtp'` as a legacy placeholder while writing their authoritative
    /// kind to `accounts.protocol_kind`.
    pub const fn legacy_db_str(self) -> &'static str {
        match self {
            Self::Ews => "ews",
            Self::ImapSmtp | Self::Pop3 | Self::Graph | Self::Local => "imapSmtp",
        }
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "imapSmtp" => Some(Self::ImapSmtp),
            "ews" => Some(Self::Ews),
            "pop3" => Some(Self::Pop3),
            "graph" => Some(Self::Graph),
            "local" => Some(Self::Local),
            _ => None,
        }
    }

    /// Resolves the effective backend from `COALESCE(protocol_kind, mail_backend)`.
    pub fn resolve_db(protocol_kind: Option<&str>, legacy_mail_backend: &str) -> Option<Self> {
        match protocol_kind {
            Some(kind) => Self::from_db_str(kind),
            None => Self::from_db_str(legacy_mail_backend),
        }
    }

    pub const fn capabilities(self) -> BackendCapabilities {
        BackendCapabilities::for_backend(self)
    }
}

impl fmt::Display for MailBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_db_str())
    }
}

impl BackendCapabilities {
    pub const fn for_backend(backend: MailBackend) -> Self {
        match backend {
            MailBackend::ImapSmtp => Self {
                ownership_mode: OwnershipMode::Mirror,
                supports_sync: true,
                supports_backfill: true,
                supports_send: true,
                supports_sent_copy_append: true,
                supports_server_folders: true,
                supports_flag_writeback: true,
                supports_server_move: true,
                supports_server_delete: true,
                supports_on_demand_body: true,
                single_session_only: false,
            },
            MailBackend::Ews => Self {
                ownership_mode: OwnershipMode::Mirror,
                supports_sync: true,
                supports_backfill: true,
                supports_send: true,
                supports_sent_copy_append: false,
                supports_server_folders: true,
                supports_flag_writeback: true,
                supports_server_move: false,
                supports_server_delete: true,
                supports_on_demand_body: true,
                single_session_only: false,
            },
            MailBackend::Pop3 => Self {
                ownership_mode: OwnershipMode::PullAndOwn,
                supports_sync: true,
                supports_backfill: false,
                supports_send: false,
                supports_sent_copy_append: false,
                supports_server_folders: false,
                supports_flag_writeback: false,
                supports_server_move: false,
                supports_server_delete: false,
                supports_on_demand_body: false,
                single_session_only: true,
            },
            MailBackend::Graph => Self {
                ownership_mode: OwnershipMode::Mirror,
                supports_sync: true,
                supports_backfill: true,
                supports_send: true,
                supports_sent_copy_append: false,
                supports_server_folders: true,
                supports_flag_writeback: true,
                supports_server_move: true,
                supports_server_delete: true,
                supports_on_demand_body: true,
                single_session_only: false,
            },
            MailBackend::Local => Self {
                ownership_mode: OwnershipMode::LocalOnly,
                supports_sync: false,
                supports_backfill: false,
                supports_send: false,
                supports_sent_copy_append: false,
                supports_server_folders: false,
                supports_flag_writeback: false,
                supports_server_move: false,
                supports_server_delete: false,
                supports_on_demand_body: false,
                single_session_only: false,
            },
        }
    }

    /// Builds POP3 capabilities with explicit per-account SMTP and server-delete policy.
    pub const fn for_pop3(has_smtp: bool, allows_server_delete: bool) -> Self {
        Self::for_backend(MailBackend::Pop3)
            .with_pop3_account_policy(has_smtp, allows_server_delete)
    }

    /// Refines POP3 capabilities with per-account SMTP configuration and server-delete policy.
    pub const fn with_pop3_account_policy(
        mut self,
        has_smtp: bool,
        allows_server_delete: bool,
    ) -> Self {
        debug_assert!(matches!(self.ownership_mode, OwnershipMode::PullAndOwn));
        self.supports_send = has_smtp;
        self.supports_server_delete = allows_server_delete;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_db_strings_round_trip_and_reject_unknown() {
        for (backend, raw) in [
            (MailBackend::ImapSmtp, "imapSmtp"),
            (MailBackend::Ews, "ews"),
            (MailBackend::Pop3, "pop3"),
            (MailBackend::Graph, "graph"),
            (MailBackend::Local, "local"),
        ] {
            assert_eq!(backend.as_db_str(), raw);
            assert_eq!(backend.to_string(), raw);
            assert_eq!(MailBackend::from_db_str(raw), Some(backend));
        }
        assert_eq!(MailBackend::from_db_str(""), None);
        assert_eq!(MailBackend::from_db_str("imap"), None);
    }

    #[test]
    fn resolve_db_prefers_protocol_kind_over_legacy_column() {
        assert_eq!(
            MailBackend::resolve_db(None, "imapSmtp"),
            Some(MailBackend::ImapSmtp)
        );
        assert_eq!(MailBackend::resolve_db(None, "ews"), Some(MailBackend::Ews));
        assert_eq!(
            MailBackend::resolve_db(Some("local"), "imapSmtp"),
            Some(MailBackend::Local)
        );
        assert_eq!(
            MailBackend::resolve_db(Some("pop3"), "imapSmtp"),
            Some(MailBackend::Pop3)
        );
        assert_eq!(
            MailBackend::resolve_db(Some("graph"), "imapSmtp"),
            Some(MailBackend::Graph)
        );
        assert_eq!(MailBackend::resolve_db(Some("unknown"), "imapSmtp"), None);
    }

    #[test]
    fn capability_matrix_matches_local_first_model() {
        let imap = MailBackend::ImapSmtp.capabilities();
        assert_eq!(imap.ownership_mode, OwnershipMode::Mirror);
        assert!(imap.supports_sync);
        assert!(imap.supports_backfill);
        assert!(imap.supports_send);
        assert!(imap.supports_sent_copy_append);
        assert!(imap.supports_server_folders);
        assert!(imap.supports_flag_writeback);
        assert!(imap.supports_server_move);
        assert!(imap.supports_server_delete);
        assert!(imap.supports_on_demand_body);
        assert!(!imap.single_session_only);

        let ews = MailBackend::Ews.capabilities();
        assert_eq!(ews.ownership_mode, OwnershipMode::Mirror);
        assert!(ews.supports_sync);
        assert!(ews.supports_backfill);
        assert!(ews.supports_send);
        assert!(!ews.supports_sent_copy_append);
        assert!(ews.supports_server_folders);
        assert!(ews.supports_flag_writeback);
        assert!(!ews.supports_server_move);
        assert!(ews.supports_server_delete);
        assert!(ews.supports_on_demand_body);
        assert!(!ews.single_session_only);

        let graph = MailBackend::Graph.capabilities();
        assert_eq!(graph.ownership_mode, OwnershipMode::Mirror);
        assert!(graph.supports_sync);
        assert!(graph.supports_backfill);
        assert!(graph.supports_send);
        assert!(!graph.supports_sent_copy_append);
        assert!(graph.supports_server_folders);
        assert!(graph.supports_flag_writeback);
        assert!(graph.supports_server_move);
        assert!(graph.supports_server_delete);
        assert!(graph.supports_on_demand_body);
        assert!(!graph.single_session_only);

        let pop3 = MailBackend::Pop3.capabilities();
        assert_eq!(pop3.ownership_mode, OwnershipMode::PullAndOwn);
        assert!(pop3.supports_sync);
        assert!(!pop3.supports_backfill);
        assert!(!pop3.supports_send);
        assert!(!pop3.supports_sent_copy_append);
        assert!(!pop3.supports_server_folders);
        assert!(!pop3.supports_flag_writeback);
        assert!(!pop3.supports_server_move);
        assert!(!pop3.supports_server_delete);
        assert!(!pop3.supports_on_demand_body);
        assert!(pop3.single_session_only);

        let pop3_receive_only = BackendCapabilities::for_pop3(false, true);
        assert!(!pop3_receive_only.supports_send);
        assert!(pop3_receive_only.supports_server_delete);

        let pop3_with_smtp = pop3.with_pop3_account_policy(true, false);
        assert!(pop3_with_smtp.supports_send);
        assert!(!pop3_with_smtp.supports_sent_copy_append);
        assert!(!pop3_with_smtp.supports_server_delete);

        let local = MailBackend::Local.capabilities();
        assert_eq!(local.ownership_mode, OwnershipMode::LocalOnly);
        assert!(!local.supports_sync);
        assert!(!local.supports_backfill);
        assert!(!local.supports_send);
        assert!(!local.supports_sent_copy_append);
        assert!(!local.supports_server_folders);
        assert!(!local.supports_flag_writeback);
        assert!(!local.supports_server_move);
        assert!(!local.supports_server_delete);
        assert!(!local.supports_on_demand_body);
        assert!(!local.single_session_only);
    }
}
