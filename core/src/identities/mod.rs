//! Sending addresses of an account: its primary address and the aliases the
//! user added (docs/architecture/identities.md).
mod pick;

pub(crate) use pick::{delivery_addresses, is_own, pick, sender_identity, without_tag};

use crate::{ConnectionConfig, CredentialTrust, SecretUpdate};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::AccountTemplateMode;
use crate::drafts::types::DraftKind;

/// Most aliases one account can have.
pub const MAX_IDENTITIES_PER_ACCOUNT: usize = 100;

/// A sender seen in the account's synced Sent mail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct IdentitySuggestion {
    pub account_id: String,
    pub address: String,
    pub count: u32,
    pub last_sent_at: String,
}

pub(crate) fn valid_sender_address(address: &str) -> bool {
    !address.starts_with("*@") && crate::drafts::validate::valid_address(address)
}

/// Which signature a new draft from this address starts with.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum IdentitySignature {
    /// Whatever the account's signature setting gives.
    #[default]
    FollowAccount,
    /// No signature.
    None,
    /// This saved signature.
    Specific {
        #[serde(rename = "signatureId")]
        signature_id: String,
    },
}

/// How an alias selects its signature for replies and forwards.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum IdentityReplySignature {
    /// Automatic default (no stored override): when the alias overrides its
    /// new-mail signature, replies follow that override; otherwise replies
    /// follow the account's reply/forward signature.
    #[default]
    Auto,
    /// Explicitly follow the account's reply/forward signature even when the
    /// alias overrides its new-mail signature.
    FollowAccount,
    /// Explicitly match this alias's effective new-mail signature.
    SameAsNew,
    /// No signature on replies and forwards.
    None,
    /// This saved signature on replies and forwards.
    Specific {
        #[serde(rename = "signatureId")]
        signature_id: String,
    },
}

/// A template an alias uses for one kind of draft (sending.md section
/// 17.10). Kinds it does not set follow the account's setting; reply-all
/// follows the alias's reply when it has one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct IdentityTemplateDefault {
    pub kind: DraftKind,
    pub selection: AccountTemplateMode,
}

/// One address an account can send from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SenderIdentity {
    /// `null` for the account's primary address, which has no row of its own.
    pub id: Option<String>,
    pub account_id: String,
    pub address: String,
    /// The name recipients see. `null` on an alias uses the account's sender
    /// name; on the primary address it is the account's sender name itself.
    pub sender_name: Option<String>,
    /// Written as `Reply-To` when set.
    pub reply_to: Option<String>,
    pub bcc: Vec<String>,
    pub is_wildcard: bool,
    /// Always `followAccount` on the primary address.
    pub signature: IdentitySignature,
    /// Reply/forward signature override; always `auto` on the primary address.
    #[serde(default)]
    pub reply_signature: IdentityReplySignature,
    /// Per-kind template overrides; empty on the primary address, which
    /// follows the account.
    pub template: Vec<IdentityTemplateDefault>,
    /// Left out of the composer's list (still used for replies).
    pub hidden: bool,
    pub is_primary: bool,
    /// The address new mail from this account starts with.
    pub is_default: bool,
    /// The alias's own outgoing server. Primary addresses always use the account connection.
    pub smtp: Option<IdentitySmtpSummary>,
    /// Local folder ID for the server's sent copy. Null uses the default.
    pub sent_folder: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct IdentitySmtpSummary {
    #[serde(flatten)]
    pub connection: ConnectionConfig,
    pub password_configured: bool,
    pub trust: CredentialTrust,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveIdentitySmtpRequest {
    pub account_id: String,
    pub identity_id: String,
    pub smtp: ConnectionConfig,
    pub password: SecretUpdate,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IdentitySmtpTarget {
    pub account_id: String,
    pub identity_id: String,
}

impl SenderIdentity {
    pub(crate) fn concrete_address(&self, candidate: &str) -> String {
        if self.is_wildcard {
            candidate.trim().to_owned()
        } else {
            self.address.clone()
        }
    }
}

/// Adds an alias (no `id`) or changes one.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveIdentityRequest {
    pub account_id: String,
    #[serde(default, deserialize_with = "crate::drafts::types::present")]
    #[ts(optional)]
    pub sent_folder: Option<Option<String>>,
    #[serde(default)]
    #[ts(optional)]
    pub id: Option<String>,
    pub address: String,
    #[serde(default)]
    #[ts(optional)]
    pub sender_name: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub reply_to: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub bcc: Option<Vec<String>>,
    #[serde(default)]
    #[ts(optional)]
    pub signature: Option<IdentitySignature>,
    /// Omit to keep the stored reply/forward signature override.
    #[serde(default)]
    #[ts(optional)]
    pub reply_signature: Option<IdentityReplySignature>,
    /// Omit to keep the overrides, or use an empty list to follow the account.
    #[serde(default)]
    #[ts(optional)]
    pub template: Option<Vec<IdentityTemplateDefault>>,
    #[serde(default)]
    #[ts(optional)]
    pub hidden: Option<bool>,
}

/// Updates the settings attached to the account's primary sending address.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavePrimaryIdentityRequest {
    pub account_id: String,
    #[serde(default, deserialize_with = "crate::drafts::types::present")]
    #[ts(optional)]
    pub sent_folder: Option<Option<String>>,
    /// Omit to keep the address, or use `null` to clear it.
    #[serde(default, deserialize_with = "crate::drafts::types::present")]
    #[ts(optional)]
    pub reply_to: Option<Option<String>>,
    /// Omit to keep the list, or use an empty list to clear it.
    #[serde(default)]
    #[ts(optional)]
    pub bcc: Option<Vec<String>>,
}

/// Makes an alias the account's default address; `null` makes it the primary.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetDefaultIdentityRequest {
    pub account_id: String,
    pub identity_id: Option<String>,
}

/// What the `From` (and `Reply-To`) of a message are built from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedSender {
    pub address: String,
    pub name: Option<String>,
    pub reply_to: Option<String>,
    pub bcc: Vec<String>,
    pub is_wildcard: bool,
}
