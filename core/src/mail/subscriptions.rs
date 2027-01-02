//! DTOs for the aggregated Subscription Manager and RFC 8058 One-Click unsubscribe.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::EmailDeletion;

/// Persisted local unsubscribe state for a `(account_id, sender_address)` pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum SubscriptionState {
    Active,
    Unsubscribed,
}

/// Method recorded when a sender is marked unsubscribed locally.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum UnsubscribeMethod {
    OneClickPost,
    MailtoDraft,
    ManualMarked,
}

impl UnsubscribeMethod {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::OneClickPost => "one_click_post",
            Self::MailtoDraft => "mailto_draft",
            Self::ManualMarked => "manual_marked",
        }
    }

    pub fn from_db_str(raw: &str) -> Option<Self> {
        match raw {
            "one_click_post" => Some(Self::OneClickPost),
            "mailto_draft" => Some(Self::MailtoDraft),
            "manual_marked" => Some(Self::ManualMarked),
            _ => None,
        }
    }
}

/// Validated unsubscribe capabilities extracted from the sender's latest relevant message.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionCapabilities {
    pub one_click: bool,
    pub web_url: Option<String>,
    pub web_is_http: bool,
    pub mailto_url: Option<String>,
}

/// One aggregated `(account, sender)` subscription entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionSummary {
    pub account_id: String,
    pub sender_address: String,
    pub sender_name: Option<String>,
    #[ts(type = "number")]
    pub total_count: u32,
    #[ts(type = "number")]
    pub unread_count: u32,
    #[ts(type = "number")]
    pub recent_30d_count: u32,
    pub latest_received_at: Option<String>,
    pub sample_email_id: Option<String>,
    pub unsubscribe_email_id: Option<String>,
    pub capabilities: SubscriptionCapabilities,
    pub state: SubscriptionState,
    pub method: Option<UnsubscribeMethod>,
    pub unsubscribed_at: Option<String>,
    /// True when new mail arrived more than 48 hours after `unsubscribed_at`.
    pub resumed_after_unsubscribe: bool,
    pub is_blocked: bool,
}

/// Scope filter for listing aggregated subscriptions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ListSubscriptionsRequest {
    #[serde(default)]
    #[ts(optional)]
    pub account_id: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub account_ids: Option<Vec<String>>,
}

/// Request to execute an RFC 8058 One-Click HTTPS POST unsubscribe for a sender.
/// Deliberately takes no URL from IPC — the backend resolves and validates the
/// target exclusively from locally persisted message headers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OneClickUnsubscribeRequest {
    pub account_id: String,
    pub sender_address: String,
    #[serde(default)]
    #[ts(optional)]
    pub email_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum OneClickUnsubscribeStatus {
    Completed,
    RequiresBrowserFallback,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum UnsubscribeFailureKind {
    NotSupported,
    TargetBlocked,
    Dns,
    Connect,
    Proxy,
    Tls,
    HttpStatus,
    TooManyRedirects,
    Timeout,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OneClickUnsubscribeOutcome {
    pub status: OneClickUnsubscribeStatus,
    #[ts(type = "number | null")]
    pub http_status: Option<u16>,
    pub failure: Option<UnsubscribeFailureKind>,
    pub unsubscribed_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetSubscriptionStateRequest {
    pub account_id: String,
    pub sender_address: String,
    pub state: SubscriptionState,
    #[serde(default)]
    #[ts(optional)]
    pub method: Option<UnsubscribeMethod>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionSenderTarget {
    pub account_id: String,
    pub sender_address: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum SubscriptionCleanupAction {
    Archive,
    Trash,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CleanupSubscriptionsRequest {
    pub targets: Vec<SubscriptionSenderTarget>,
    pub action: SubscriptionCleanupAction,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionCleanupOutcome {
    pub action: SubscriptionCleanupAction,
    #[ts(type = "number")]
    pub changed_count: u32,
    #[ts(type = "number")]
    pub skipped_no_trash_count: u32,
    pub archive_undo_token: Option<String>,
    pub deletion: Option<EmailDeletion>,
}
