//! Optional adaptations for provider-specific message headers.
//!
//! The sync and storage paths consume this interface without knowing provider
//! names or private header fields. Implementations are selected from the actual
//! IMAP endpoint, never from an account label or sender address.

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum IdentityCapability {
    Gmail,
    EmailId,
}

/// Server metadata only. Never derived from mail headers or serialized to RPC.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum ProviderIdentity {
    Gmail(u64),
    EmailId(String),
}

/// A versioned interpretation of metadata returned by an IMAP endpoint.
pub(crate) trait ProviderCompatibility: Send + Sync {
    fn message_identity_capability(&self, capabilities: &[String]) -> Option<IdentityCapability> {
        let has = |atom: &str| capabilities.iter().any(|c| c.eq_ignore_ascii_case(atom));
        if self.uses_overlapping_label_folders() && has("X-GM-EXT-1") {
            Some(IdentityCapability::Gmail)
        } else if has("OBJECTID") {
            Some(IdentityCapability::EmailId)
        } else {
            None
        }
    }

    /// Changes whenever stored header metadata needs to be fetched again.
    fn policy_key(&self) -> &'static str;

    /// Additional, trusted header field names to request alongside RFC headers.
    fn extra_header_fields(&self) -> &'static [&'static str];

    /// An original Message-ID retained by the provider, without angle brackets.
    /// Implementations must reject ambiguous input and preserve case.
    fn original_message_id(&self, message: &mail_parser::Message<'_>) -> Option<String>;

    /// Whether issuing IMAP `DELETE` on a user folder preserves its messages
    /// elsewhere in the mailbox (for example Gmail labels kept in All Mail).
    fn folder_delete_preserves_messages(&self) -> bool {
        false
    }

    /// Whether a server folder name is a provider-managed namespace container
    /// or system subtree that must never be renamed, deleted, or accept child
    /// folders created by the user.
    fn is_protected_namespace_folder(&self, _remote_name: &str) -> bool {
        false
    }

    /// Whether folders on this server represent overlapping labels over a
    /// single underlying message store (where `\Seen`, `\Flagged`, and moving
    /// to Trash apply to the message across all label folders).
    fn uses_overlapping_label_folders(&self) -> bool {
        false
    }

    /// Whether archiving on the server should target the server's `\All` / `\AllMail`
    /// folder when no explicit `role = 'archive'` folder exists (for example Gmail,
    /// where moving out of `INBOX` into `[Gmail]/All Mail` removes the `\Inbox` label).
    fn uses_all_mail_for_archive(&self) -> bool {
        false
    }

    /// Whether `UID FETCH`, `UID STORE`, `UID EXPUNGE`, `UID COPY`, and
    /// `UID MOVE` honour comma-separated multi-range UID sets (`1:3,7:9`).
    /// Endpoints that silently ignore compound sets (`false`) receive one
    /// contiguous run (`start:end` or single `uid`) per command.
    fn supports_compound_uid_sets(&self) -> bool {
        true
    }
}

pub(crate) struct StandardCompatibility;

impl ProviderCompatibility for StandardCompatibility {
    fn policy_key(&self) -> &'static str {
        // v2: headers now include In-Reply-To and References for conversation
        // threading, so cached messages are fetched again once.
        "default:v2"
    }

    fn extra_header_fields(&self) -> &'static [&'static str] {
        &[]
    }

    fn original_message_id(&self, _message: &mail_parser::Message<'_>) -> Option<String> {
        None
    }
}
