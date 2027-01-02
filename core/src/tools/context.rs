//! Who is calling a tool and what they may do. Hosts build a
//! [`RequestContext`]; tool input can never widen it.
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::Caller;

/// Which tool surface a principal sees.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Audience {
    BuiltinAgent,
    Mcp,
}

/// The authenticated party behind a call, decided by the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Principal {
    /// MailX's own agent loop.
    BuiltinAgent { run_id: String },
    /// A client of the local MCP server. `client_name` is self-reported and
    /// only for display and audit, never for authorization.
    LocalMcp {
        connection_id: String,
        client_name: Option<String>,
    },
}

impl Principal {
    pub fn audience(&self) -> Audience {
        match self {
            Self::BuiltinAgent { .. } => Audience::BuiltinAgent,
            Self::LocalMcp { .. } => Audience::Mcp,
        }
    }

    /// Stable label for logs.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::BuiltinAgent { .. } => "builtinAgent",
            Self::LocalMcp { .. } => "localMcp",
        }
    }

    /// Id of the run or connection, for logs.
    pub fn id(&self) -> &str {
        match self {
            Self::BuiltinAgent { run_id } => run_id,
            Self::LocalMcp { connection_id, .. } => connection_id,
        }
    }

    /// The send-path caller class. Tool grants authorize sending separately;
    /// neither principal is treated as an interactive composer.
    pub fn caller(&self) -> Caller {
        match self {
            Self::BuiltinAgent { .. } => Caller::Model,
            Self::LocalMcp { .. } => Caller::Mcp,
        }
    }
}

/// One capability a grant can hold. Strings match the MCP contract names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Action {
    #[serde(rename = "accounts:read")]
    AccountsRead,
    #[serde(rename = "mail:read")]
    MailRead,
    /// Opt-in permission to read sanitized HTML bodies via `mail_read`.
    #[serde(rename = "mail:readHtml")]
    MailReadHtml,
    #[serde(rename = "mail:organize")]
    MailOrganize,
    #[serde(rename = "mail:archive")]
    MailArchive,
    #[serde(rename = "mail:move")]
    MailMove,
    /// Move received mail into the account's Trash folder (never permanent delete).
    #[serde(rename = "mail:trash")]
    MailTrash,
    #[serde(rename = "mail:sync")]
    MailSync,
    #[serde(rename = "mail:send")]
    MailSend,
    #[serde(rename = "outbox:read")]
    OutboxRead,
    #[serde(rename = "outbox:write")]
    OutboxWrite,
    #[serde(rename = "files:read")]
    FilesRead,
    /// Export a received attachment to a host-managed directory.
    #[serde(rename = "files:write")]
    FilesWrite,
    #[serde(rename = "draft:create")]
    DraftCreate,
    /// Update or delete existing drafts.
    #[serde(rename = "draft:write")]
    DraftWrite,
}

/// Accounts a grant covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountScope {
    All,
    Only(Vec<String>),
}

impl AccountScope {
    pub fn permits(&self, account_id: &str) -> bool {
        match self {
            Self::All => true,
            Self::Only(ids) => ids.iter().any(|id| id == account_id),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub accounts: AccountScope,
    pub actions: BTreeSet<Action>,
}

impl Grant {
    pub fn new(accounts: AccountScope, actions: impl IntoIterator<Item = Action>) -> Self {
        Self {
            accounts,
            actions: actions.into_iter().collect(),
        }
    }

    /// Local MCP grant for all supported tools in every account.
    /// Deleting received mail is not a tool capability.
    pub fn mcp_default() -> Self {
        Self::new(
            AccountScope::All,
            [
                Action::AccountsRead,
                Action::MailRead,
                Action::MailOrganize,
                Action::MailArchive,
                Action::MailMove,
                Action::MailSync,
                Action::MailSend,
                Action::OutboxRead,
                Action::OutboxWrite,
                Action::FilesRead,
                Action::FilesWrite,
                Action::DraftCreate,
                Action::DraftWrite,
            ],
        )
    }

    /// Local MCP grant parameterized by whether moving mail to Trash is allowed.
    pub fn mcp_for(allow_trash: bool) -> Self {
        Self::mcp_with(allow_trash, false)
    }

    /// Local MCP grant parameterized by opt-in elevated capabilities (`allow_trash`
    /// and `read_html`).
    pub fn mcp_with(allow_trash: bool, read_html: bool) -> Self {
        let mut grant = Self::mcp_default();
        if allow_trash {
            grant.actions.insert(Action::MailTrash);
        }
        if read_html {
            grant.actions.insert(Action::MailReadHtml);
        }
        grant
    }

    /// Hosted Remote MCP grant for `mailx-server`: permits mail, draft, and outbox
    /// operations within the tenant's isolated store (and `mail:trash` / `mail:readHtml`
    /// only when explicitly enabled in user settings) while strictly forbidding host
    /// filesystem reads (`files:read`) and exports (`files:write`).
    pub fn remote_mcp_for(allow_trash: bool) -> Self {
        Self::remote_mcp_with(allow_trash, false)
    }

    pub fn remote_mcp_with(allow_trash: bool, read_html: bool) -> Self {
        Self::new(
            AccountScope::All,
            Self::mcp_with(allow_trash, read_html)
                .actions
                .into_iter()
                .filter(|action| !matches!(action, Action::FilesRead | Action::FilesWrite)),
        )
    }

    pub fn remote_mcp_default() -> Self {
        Self::remote_mcp_for(false)
    }

    pub fn with_accounts(mut self, accounts: AccountScope) -> Self {
        self.accounts = accounts;
        self
    }

    pub fn allows(&self, action: Action) -> bool {
        self.actions.contains(&action)
    }
}

/// Computes the effective MCP [`AccountScope`] given `excluded_accounts`.
///
/// When `excluded_accounts` is empty, returns [`AccountScope::All`]. Otherwise
/// queries the read pool for current account identities and permits all
/// accounts not listed in `excluded_accounts` (newly added accounts are
/// accessible by default unless excluded). Fails closed (`AccountScope::Only`
/// with an empty list) if reading accounts fails so a transient storage error
/// can never widen access past configured exclusions.
pub fn resolve_mcp_account_scope(
    core: &crate::MailxCore,
    excluded_accounts: &[String],
) -> AccountScope {
    if excluded_accounts.is_empty() {
        return AccountScope::All;
    }
    let excluded: std::collections::HashSet<&str> =
        excluded_accounts.iter().map(String::as_str).collect();
    match core.account_identities() {
        Ok(identities) => AccountScope::Only(
            identities
                .into_iter()
                .map(|account| account.id)
                .filter(|id| !excluded.contains(id.as_str()))
                .collect(),
        ),
        Err(_) => AccountScope::Only(Vec::new()),
    }
}

/// Snapshot pinned when the built-in assistant pauses on a confirmation card
/// so approval executes against the exact items/revision the user reviewed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PinnedApproval {
    ArchiveCategory {
        email_ids: Vec<String>,
        capped: bool,
    },
    TemplateFromDraft {
        draft_id: String,
        revision: u32,
    },
}

/// Everything a host decides about one call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestContext {
    pub principal: Principal,
    pub grant: Grant,
    /// Correlates log lines; hosts pass their transport's request id.
    pub request_id: String,
    pub(crate) pinned_approval: Option<PinnedApproval>,
}

impl RequestContext {
    pub fn new(principal: Principal, grant: Grant, request_id: impl Into<String>) -> Self {
        Self {
            principal,
            grant,
            request_id: request_id.into(),
            pinned_approval: None,
        }
    }

    pub(crate) fn with_pinned_approval(mut self, pinned: Option<PinnedApproval>) -> Self {
        self.pinned_approval = pinned;
        self
    }
}
