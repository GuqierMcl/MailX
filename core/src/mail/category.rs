//! Mail category contracts (built-in `personal`, `notifications`, `newsletters`
//! plus user-defined custom categories), lightweight auto-classification rules,
//! and offline header heuristic classification.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Maximum total categories (built-ins + user-defined custom categories).
pub const MAX_MAIL_CATEGORIES: usize = 32;

/// Maximum UTF-8 character count of a custom category name after trimming.
pub const MAX_CATEGORY_NAME_CHARS: usize = 48;

/// Maximum UTF-8 character count of a category ID.
pub const MAX_CATEGORY_ID_CHARS: usize = 64;

/// Maximum number of messages updated in a single `emails_set_category` call.
pub const MAX_CATEGORY_BATCH: usize = 500;

/// Maximum senders/domains or subject keywords in one `CategoryAutoRule`.
pub const MAX_CATEGORY_AUTO_RULE_ITEMS: usize = 50;

/// Maximum account IDs scoped in one `CategoryAutoRule`.
pub const MAX_CATEGORY_AUTO_RULE_ACCOUNTS: usize = 25;

/// Maximum UTF-8 character count of a single auto-rule token.
pub const MAX_CATEGORY_AUTO_RULE_ITEM_CHARS: usize = 128;

/// Stable built-in category IDs.
pub const PERSONAL_CATEGORY_ID: &str = "personal";
pub const NOTIFICATIONS_CATEGORY_ID: &str = "notifications";
pub const NEWSLETTERS_CATEGORY_ID: &str = "newsletters";

/// Built-in and user-defined inbox category identifier (`"personal"`,
/// `"notifications"`, `"newsletters"`, or canonical UUID v4 string for custom
/// categories).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS)]
#[serde(transparent)]
#[ts(type = "\"personal\" | \"notifications\" | \"newsletters\" | (string & {})")]
pub struct MailCategory(pub String);

impl Default for MailCategory {
    fn default() -> Self {
        Self::personal()
    }
}

impl std::fmt::Display for MailCategory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for MailCategory {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl From<&str> for MailCategory {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for MailCategory {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl MailCategory {
    pub fn personal() -> Self {
        Self(PERSONAL_CATEGORY_ID.to_owned())
    }

    pub fn notifications() -> Self {
        Self(NOTIFICATIONS_CATEGORY_ID.to_owned())
    }

    pub fn newsletters() -> Self {
        Self(NEWSLETTERS_CATEGORY_ID.to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn as_db_str(&self) -> &str {
        &self.0
    }

    pub fn is_personal(&self) -> bool {
        self.0 == PERSONAL_CATEGORY_ID
    }

    pub fn is_notifications(&self) -> bool {
        self.0 == NOTIFICATIONS_CATEGORY_ID
    }

    pub fn is_newsletters(&self) -> bool {
        self.0 == NEWSLETTERS_CATEGORY_ID
    }

    pub fn is_builtin(&self) -> bool {
        matches!(
            self.0.as_str(),
            PERSONAL_CATEGORY_ID | NOTIFICATIONS_CATEGORY_ID | NEWSLETTERS_CATEGORY_ID
        )
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        let trimmed = value.trim();
        if trimmed.is_empty()
            || trimmed.len() > MAX_CATEGORY_ID_CHARS
            || trimmed.chars().any(char::is_control)
        {
            return None;
        }
        Some(Self(trimmed.to_owned()))
    }
}

/// Curated semantic icon keys rendered by the frontend for mail categories.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum CategoryIcon {
    #[default]
    User,
    Notification,
    News,
    Academic,
    Briefcase,
    Finance,
    Calendar,
    Code,
    Shopping,
    Travel,
    Heart,
    Shield,
    Document,
    Chat,
    Megaphone,
    Folder,
}

impl CategoryIcon {
    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Notification => "notification",
            Self::News => "news",
            Self::Academic => "academic",
            Self::Briefcase => "briefcase",
            Self::Finance => "finance",
            Self::Calendar => "calendar",
            Self::Code => "code",
            Self::Shopping => "shopping",
            Self::Travel => "travel",
            Self::Heart => "heart",
            Self::Shield => "shield",
            Self::Document => "document",
            Self::Chat => "chat",
            Self::Megaphone => "megaphone",
            Self::Folder => "folder",
        }
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "user" => Some(Self::User),
            "notification" => Some(Self::Notification),
            "news" => Some(Self::News),
            "academic" => Some(Self::Academic),
            "briefcase" => Some(Self::Briefcase),
            "finance" => Some(Self::Finance),
            "calendar" => Some(Self::Calendar),
            "code" => Some(Self::Code),
            "shopping" => Some(Self::Shopping),
            "travel" => Some(Self::Travel),
            "heart" => Some(Self::Heart),
            "shield" => Some(Self::Shield),
            "document" => Some(Self::Document),
            "chat" => Some(Self::Chat),
            "megaphone" => Some(Self::Megaphone),
            "folder" => Some(Self::Folder),
            _ => None,
        }
    }
}

/// Lightweight deterministic auto-classification conditions attached to a category.
///
/// Semantics:
/// - `account_ids` (when non-empty) scopes matching to those accounts.
/// - Within the scope, if `senders_and_domains` and/or `subject_keywords` are
///   non-empty, a message matches when ANY sender/domain OR ANY subject keyword
///   matches.
/// - If both `senders_and_domains` and `subject_keywords` are empty and
///   `account_ids` is non-empty, all inbox messages of those accounts match.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CategoryAutoRule {
    #[serde(default)]
    pub senders_and_domains: Vec<String>,
    #[serde(default)]
    pub subject_keywords: Vec<String>,
    #[serde(default)]
    pub account_ids: Vec<String>,
}

impl CategoryAutoRule {
    pub fn is_empty(&self) -> bool {
        self.senders_and_domains.is_empty()
            && self.subject_keywords.is_empty()
            && self.account_ids.is_empty()
    }

    pub fn matches(&self, account_id: &str, from_address: &str, subject: &str) -> bool {
        if self.is_empty() {
            return false;
        }
        if !self.account_ids.is_empty() && !self.account_ids.iter().any(|id| id == account_id) {
            return false;
        }
        if self.senders_and_domains.is_empty() && self.subject_keywords.is_empty() {
            return !self.account_ids.is_empty();
        }
        let sender_lower = from_address.trim().to_ascii_lowercase();
        let sender_domain = sender_lower.rsplit_once('@').map(|(_, d)| d).unwrap_or("");
        for entry in &self.senders_and_domains {
            let token = entry.trim().to_ascii_lowercase();
            if token.is_empty() {
                continue;
            }
            if let Some(domain_pat) = token.strip_prefix('@') {
                if !domain_pat.is_empty()
                    && (sender_domain == domain_pat
                        || sender_domain
                            .strip_suffix(domain_pat)
                            .is_some_and(|prefix| prefix.ends_with('.')))
                {
                    return true;
                }
            } else if token.contains('@') {
                if sender_lower == token {
                    return true;
                }
            } else if !sender_domain.is_empty()
                && (sender_domain == token
                    || sender_domain
                        .strip_suffix(token.as_str())
                        .is_some_and(|prefix| prefix.ends_with('.')))
            {
                return true;
            }
        }
        if !self.subject_keywords.is_empty() {
            let subject_lower = subject.to_lowercase();
            for kw in &self.subject_keywords {
                let needle = kw.trim();
                if !needle.is_empty() && subject_lower.contains(&needle.to_lowercase()) {
                    return true;
                }
            }
        }
        false
    }
}

/// Full definition and live inbox counts for one built-in or user-defined mail category.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MailCategoryDef {
    pub id: MailCategory,
    pub is_builtin: bool,
    /// Custom display name; empty string for built-in categories means use the localized default name.
    pub name: String,
    pub icon: CategoryIcon,
    pub color: String,
    #[ts(type = "number")]
    pub sort_order: i32,
    pub enabled: bool,
    pub fold_in_focused: bool,
    pub mute_notifications: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub auto_rule: Option<CategoryAutoRule>,
    #[ts(type = "number")]
    pub inbox_unread_count: u32,
    #[ts(type = "number")]
    pub inbox_total_count: u32,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListMailCategoriesRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub account_ids: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateMailCategoryRequest {
    pub name: String,
    pub icon: CategoryIcon,
    pub color: String,
    #[serde(default)]
    #[ts(optional)]
    pub fold_in_focused: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub mute_notifications: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub auto_rule: Option<CategoryAutoRule>,
    #[serde(default)]
    #[ts(optional)]
    pub apply_to_existing: Option<bool>,
}

fn present_auto_rule<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<CategoryAutoRule>>, D::Error> {
    Option::<CategoryAutoRule>::deserialize(deserializer).map(Some)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateMailCategoryRequest {
    pub id: MailCategory,
    #[serde(default)]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub icon: Option<CategoryIcon>,
    #[serde(default)]
    #[ts(optional)]
    pub color: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub enabled: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub fold_in_focused: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub mute_notifications: Option<bool>,
    /// `None` leaves `auto_rule` unchanged; `Some(None)` clears it; `Some(Some(rule))` replaces it.
    #[serde(
        default,
        deserialize_with = "present_auto_rule",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    pub auto_rule: Option<Option<CategoryAutoRule>>,
    #[serde(default)]
    #[ts(optional)]
    pub apply_to_existing: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReorderMailCategoriesRequest {
    pub category_ids: Vec<MailCategory>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetEmailsCategoryRequest {
    pub email_ids: Vec<String>,
    /// `Some(id)` sets a per-message manual override; `None` clears the manual override (restore auto).
    #[serde(default)]
    pub category: Option<MailCategory>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PreviousEmailCategoryOverride {
    #[serde(default)]
    #[ts(optional)]
    pub undo_version: Option<String>,
    pub email_id: String,
    pub category: Option<MailCategory>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetEmailsCategoryOutcome {
    #[ts(type = "number")]
    pub processed_count: u32,
    #[ts(type = "number")]
    pub changed_count: u32,
    pub previous_overrides: Vec<PreviousEmailCategoryOverride>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestoreEmailsCategoryRequest {
    pub entries: Vec<PreviousEmailCategoryOverride>,
}

/// Folded inbox row representing unread/total counts and recent senders of one
/// folded category (`notifications`, `newsletters`, or any custom folded category).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CategoryGroup {
    pub category: MailCategory,
    #[ts(type = "number")]
    pub total: u32,
    #[ts(type = "number")]
    pub unread: u32,
    /// Display names (or addresses when unnamed) of up to three most recent distinct senders.
    pub senders: Vec<String>,
}

/// Unread counts of legacy built-in folded inbox categories (`notifications` / `newsletters`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CategoryUnreadCounts {
    #[ts(type = "number")]
    pub notifications: u32,
    #[ts(type = "number")]
    pub newsletters: u32,
}

/// Dynamic unread count for one folded inbox category (built-in or custom).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CategoryUnreadItem {
    pub category: MailCategory,
    #[ts(type = "number")]
    pub unread: u32,
}

/// Scope for archiving all visible inbox mail matching a category in one undoable batch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveInboxCategoryRequest {
    pub category: MailCategory,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account_id: Option<String>,
    /// Omit for all accounts. An empty list matches no accounts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub account_ids: Option<Vec<String>>,
    /// When true, archive only folded items (excluding main-list passthrough items).
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub focused_only: bool,
}

/// Header inputs used for offline category detection.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ClassificationInput<'a> {
    pub from_address: &'a str,
    pub from_name: Option<&'a str>,
    pub subject: &'a str,
    pub list_unsubscribe: Option<&'a str>,
    pub list_id: Option<&'a str>,
    pub precedence: Option<&'a str>,
    pub auto_submitted: Option<&'a str>,
    pub auto_response_suppress: Option<&'a str>,
    pub in_reply_to_present: bool,
}

const NEWSLETTER_LOCAL_TOKENS: &[&str] = &[
    "newsletter",
    "newsletters",
    "digest",
    "weekly",
    "monthly",
    "marketing",
    "promo",
    "promotions",
    "editorial",
    "bulletin",
    "campaign",
];

const NEWSLETTER_DOMAINS: &[&str] = &[
    "substack.com",
    "beehiiv.com",
    "mail.beehiiv.com",
    "buttondown.email",
    "convertkit.com",
    "ck.page",
    "ghost.io",
];

const NEWSLETTER_SUBJECT_TERMS: &[&str] = &[
    "newsletter",
    "weekly digest",
    "daily digest",
    "周刊",
    "月刊",
    "新闻通讯",
];

/// Sending subdomains that bulk mail infrastructure uses instead of the
/// organization's own mailbox domain (`message.example.com`, `news.example.com`).
/// Only labels in front of the registrable domain are matched, so a mailbox at
/// `news.example` or `message.com` is unaffected.
const NEWSLETTER_SUBDOMAINS: &[&str] = &[
    "bulk",
    "campaign",
    "campaigns",
    "digest",
    "edm",
    "mailing",
    "marketing",
    "news",
    "newsletter",
    "newsletters",
    "promo",
    "promos",
    "promotions",
];

const NOTIFICATION_SUBDOMAINS: &[&str] = &[
    "alert",
    "alerts",
    "automated",
    "bill",
    "bills",
    "billing",
    "bounce",
    "bounces",
    "ebill",
    "epaper",
    "estatement",
    "invoice",
    "invoices",
    "mailer",
    "mailout",
    "message",
    "messages",
    "mta",
    "notice",
    "notices",
    "notification",
    "notifications",
    "notify",
    "receipt",
    "receipts",
    "sender",
    "statement",
    "statements",
];

const NOTIFICATION_LOCAL_TOKENS: &[&str] = &[
    "noreply",
    "donotreply",
    "notification",
    "notifications",
    "notify",
    "alert",
    "alerts",
    "security",
    "billing",
    "receipt",
    "receipts",
    "invoice",
    "invoices",
    "verify",
    "verification",
    "auth",
    "builds",
    "ci",
    "bot",
    "dependabot",
    "status",
    "daemon",
    "automated",
    "system",
    "bounce",
    "bounces",
    "postmaster",
    "mailer-daemon",
];

fn split_address(address: &str) -> (String, String) {
    let trimmed = address.trim().to_ascii_lowercase();
    match trimmed.rsplit_once('@') {
        Some((local, domain)) => (local.to_owned(), domain.to_owned()),
        None => (trimmed, String::new()),
    }
}

fn has_local_token(local: &str, tokens: &[&str]) -> bool {
    if tokens.contains(&local) {
        return true;
    }
    local
        .split(['.', '-', '_', '+'])
        .filter(|part| !part.is_empty())
        .any(|part| tokens.contains(&part))
}

fn has_automated_local_address(local: &str) -> bool {
    local == "no-reply"
        || local == "do-not-reply"
        || local.contains("noreply")
        || local.contains("no-reply")
        || local.contains("donotreply")
        || local.contains("do-not-reply")
        || local == "mailer-daemon"
        || has_local_token(local, NOTIFICATION_LOCAL_TOKENS)
}

fn is_newsletter_domain(domain: &str) -> bool {
    !domain.is_empty()
        && NEWSLETTER_DOMAINS.iter().any(|candidate| {
            domain == *candidate
                || domain
                    .strip_suffix(candidate)
                    .is_some_and(|prefix| prefix.ends_with('.'))
        })
}

/// Second-level labels that make `example.com.cn` rather than `com.cn` the
/// registrable name. A heuristic in place of the public suffix list, in line
/// with the avatar lookup in `app::avatars`: a two-letter ccTLD below one of
/// these keeps three labels (e.g. `.co.uk`, `.com.cn`, `.com.au`).
const COMPOUND_SECOND_LEVELS: &[&str] =
    &["com", "net", "org", "edu", "gov", "ac", "co", "ne", "or"];

/// The labels in front of the registrable (eTLD+1) domain: `message` for
/// `message.example.com` or `message.example.co.uk`, none for a mailbox on the
/// registrable domain itself (`news.com.cn`, `billing.co.uk`).
fn sender_subdomain_labels(domain: &str) -> impl Iterator<Item = &str> {
    let labels: Vec<&str> = domain
        .split('.')
        .filter(|label| !label.is_empty())
        .collect();
    let compound = labels.len() >= 3
        && labels[labels.len() - 1].len() == 2
        && COMPOUND_SECOND_LEVELS.contains(&labels[labels.len() - 2]);
    let keep = if compound { 3 } else { 2 };
    let subdomain_len = labels.len().saturating_sub(keep);
    labels.into_iter().take(subdomain_len)
}

/// A label in front of the registrable domain names a bulk sending host
/// (`message.example.com`, `notify.example.co.uk`) rather than a mailbox.
fn has_bulk_sender_subdomain(domain: &str, tokens: &[&str]) -> bool {
    sender_subdomain_labels(domain).any(|label| {
        // `e-bill` and `ebill` name the same kind of sending host.
        tokens.contains(&label)
            || (label.contains('-') && tokens.contains(&label.replace('-', "").as_str()))
    })
}

fn non_empty_header(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

fn is_auto_submitted_notification(value: Option<&str>) -> bool {
    let Some(raw) = non_empty_header(value) else {
        return false;
    };
    let lower = raw.to_ascii_lowercase();
    let token = lower.split([';', ' ']).next().unwrap_or("").trim();
    !token.is_empty() && token != "no"
}

fn is_auto_response_suppress_notification(value: Option<&str>, in_reply_to_present: bool) -> bool {
    if in_reply_to_present {
        return false;
    }
    let Some(raw) = non_empty_header(value) else {
        return false;
    };
    let lower = raw.to_ascii_lowercase();
    lower != "none" && lower.split(',').any(|part| part.trim() == "all")
}

fn has_bulk_precedence(value: Option<&str>) -> bool {
    let Some(raw) = non_empty_header(value) else {
        return false;
    };
    let lower = raw.to_ascii_lowercase();
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|token| matches!(token, "bulk" | "list" | "junk"))
}

/// Classifies a message offline from its metadata headers and verification-code subject signal.
///
/// Returns `(detected_category, is_code_candidate)`.
pub(crate) fn classify_message(input: ClassificationInput<'_>) -> (MailCategory, bool) {
    let (local, domain) = split_address(input.from_address);
    let subject_lower = input.subject.to_ascii_lowercase();
    let from_name_lower = input
        .from_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_ascii_lowercase);

    let has_newsletter_subject = NEWSLETTER_SUBJECT_TERMS
        .iter()
        .any(|term| subject_lower.contains(term) || input.subject.contains(term));
    // A reply from a bulk sending subdomain is a person answering, not a new
    // broadcast: the subdomain alone does not file it into a folded category.
    let bulk_newsletter_subdomain =
        !input.in_reply_to_present && has_bulk_sender_subdomain(&domain, NEWSLETTER_SUBDOMAINS);
    let bulk_notification_subdomain =
        !input.in_reply_to_present && has_bulk_sender_subdomain(&domain, NOTIFICATION_SUBDOMAINS);

    // Explicit verification-code phrases ("verification code", "login code", "otp", "验证码", ...)
    // always classify as Notifications with the short-window main-list passthrough flag, unless
    // the subject is explicitly a newsletter digest/issue discussing those topics.
    if !has_newsletter_subject
        && crate::mail::verification_code::has_explicit_code_keyword(input.subject)
    {
        return (MailCategory::notifications(), true);
    }

    let has_explicit_newsletter_signal = has_local_token(&local, NEWSLETTER_LOCAL_TOKENS)
        || local.contains("newsletter")
        || is_newsletter_domain(&domain)
        || bulk_newsletter_subdomain
        || has_newsletter_subject
        || from_name_lower
            .as_deref()
            .is_some_and(|name| name.contains("newsletter") || name.contains("digest"));

    // Evaluate automated / transactional notification signals before generic List-Unsubscribe /
    // List-Id headers so services like `notifications@github.com` or `noreply@linear.app`
    // stay in Notifications instead of being misfiled as Newsletters.
    if !has_explicit_newsletter_signal
        && (has_automated_local_address(&local)
            || is_auto_submitted_notification(input.auto_submitted)
            || is_auto_response_suppress_notification(
                input.auto_response_suppress,
                input.in_reply_to_present,
            )
            || bulk_notification_subdomain)
    {
        let is_code_candidate = crate::mail::verification_code::is_candidate_subject(input.subject);
        return (MailCategory::notifications(), is_code_candidate);
    }

    if has_explicit_newsletter_signal
        || non_empty_header(input.list_unsubscribe).is_some()
        || non_empty_header(input.list_id).is_some()
        || has_bulk_precedence(input.precedence)
    {
        return (MailCategory::newsletters(), false);
    }

    (MailCategory::personal(), false)
}

/// Best-effort fallback category for a sender address when no cached message row exists yet.
pub(crate) fn classify_sender_hint(address: &str) -> MailCategory {
    let (category, _) = classify_message(ClassificationInput {
        from_address: address,
        ..Default::default()
    });
    category
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verification_codes_classify_as_notifications_with_candidate_flag() {
        for (from, subject) in [
            ("auth@service.example", "Your verification code is 492817"),
            ("noreply@substack.com", "Login code: 839201"),
            ("security@bank.example", "您的登录验证码为 618204"),
        ] {
            let (category, is_code) = classify_message(ClassificationInput {
                from_address: from,
                subject,
                ..Default::default()
            });
            assert_eq!(category, MailCategory::notifications(), "{subject}");
            assert!(is_code, "{subject}");
        }
    }

    #[test]
    fn transactional_and_service_notifications_beat_list_headers() {
        let (github, code_github) = classify_message(ClassificationInput {
            from_address: "notifications@github.com",
            from_name: Some("GitHub"),
            subject: "[MailX] Fix inbox layout (#420)",
            list_id: Some("GuqierMcl/MailX <MailX.GuqierMcl.github.com>"),
            list_unsubscribe: Some("<https://github.com/notifications/unsubscribe/...>"),
            ..Default::default()
        });
        assert_eq!(github, MailCategory::notifications());
        assert!(!code_github);

        for (from, auto_submitted, suppress) in [
            ("no-reply@linear.app", None, None),
            ("billing@vercel.com", None, None),
            ("receipts+123@stripe.com", None, None),
            ("team@acme.example", Some("auto-generated"), None),
            ("alerts@acme.example", None, Some("All")),
        ] {
            let (cat, _) = classify_message(ClassificationInput {
                from_address: from,
                subject: "Account update",
                auto_submitted,
                auto_response_suppress: suppress,
                ..Default::default()
            });
            assert_eq!(cat, MailCategory::notifications(), "{from}");
        }
    }

    #[test]
    fn bulk_sending_subdomains_classify_without_any_header_signal() {
        for (from, expected) in [
            ("contact@message.example.com", MailCategory::notifications()),
            ("service@notify.example.com", MailCategory::notifications()),
            ("alerts@alerts.example.co.uk", MailCategory::notifications()),
            ("hello@mailer.example.com", MailCategory::notifications()),
            ("post@bounce.example.com", MailCategory::notifications()),
            (
                "service@ebill.example.com.cn",
                MailCategory::notifications(),
            ),
            ("service@e-bill.example.com", MailCategory::notifications()),
            (
                "billing@statement.example.com",
                MailCategory::notifications(),
            ),
            ("notice@bill.example.com", MailCategory::notifications()),
            ("editor@news.example.com", MailCategory::newsletters()),
            ("editor@marketing.example.com", MailCategory::newsletters()),
            ("editor@edm.example.com", MailCategory::newsletters()),
            ("noreply@news.example.com", MailCategory::newsletters()),
        ] {
            let (category, is_code) = classify_message(ClassificationInput {
                from_address: from,
                subject: "Monthly statement notice",
                ..Default::default()
            });
            assert_eq!(category, expected, "{from}");
            assert!(!is_code, "{from}");
        }

        for from in [
            "alice@example.com",
            "alice@news.example",
            "alice@message.com",
            "partner@submessages.example.com",
            "alice@ebill.example",
            "alice@auto.company.com",
            "alice@news.com.cn",
            "hr@auto.com.cn",
            "sales@billing.co.uk",
            "contact@alerts.com.cn",
            "alice@hr.auto.com.cn",
            "bob@eng.news.com.au",
            "service@news.com.au",
        ] {
            let (category, _) = classify_message(ClassificationInput {
                from_address: from,
                subject: "Monthly statement notice",
                ..Default::default()
            });
            assert_eq!(category, MailCategory::personal(), "{from}");
        }
    }

    #[test]
    fn bulk_subdomains_keep_notifications_out_of_newsletters_and_honour_replies() {
        for from in ["security@news.com.au", "alerts@news.com.cn"] {
            let (category, is_code) = classify_message(ClassificationInput {
                from_address: from,
                subject: "请登录",
                ..Default::default()
            });
            assert_eq!(category, MailCategory::notifications(), "{from}");
            assert!(is_code, "{from}");
        }

        let (category, _) = classify_message(ClassificationInput {
            from_address: "editor@promos.example.com",
            subject: "",
            ..Default::default()
        });
        assert_eq!(category, MailCategory::newsletters());

        for from in ["contact@message.example.com", "editor@news.example.com"] {
            let (reply, _) = classify_message(ClassificationInput {
                from_address: from,
                subject: "Monthly statement notice",
                in_reply_to_present: true,
                ..Default::default()
            });
            assert_eq!(reply, MailCategory::personal(), "{from}");
            let (fresh, _) = classify_message(ClassificationInput {
                from_address: from,
                subject: "Monthly statement notice",
                ..Default::default()
            });
            assert_ne!(fresh, MailCategory::personal(), "{from}");
        }
    }

    #[test]
    fn explicit_and_mailing_list_newsletters_classify_as_newsletters() {
        for input in [
            ClassificationInput {
                from_address: "newsletter@pragmatic.example",
                subject: "Issue #84",
                ..Default::default()
            },
            ClassificationInput {
                from_address: "writer@news.substack.com",
                subject: "Rust Async Patterns",
                list_unsubscribe: Some("<https://substack.com/unsubscribe>"),
                ..Default::default()
            },
            ClassificationInput {
                from_address: "alice@custom.example",
                subject: "Monthly Notes",
                list_unsubscribe: Some("<mailto:unsubscribe@custom.example>"),
                ..Default::default()
            },
            ClassificationInput {
                from_address: "editor@tech.example",
                subject: "前端架构周刊第 42 期",
                precedence: Some("bulk"),
                ..Default::default()
            },
        ] {
            let (cat, is_code) = classify_message(input);
            assert_eq!(cat, MailCategory::newsletters(), "{}", input.from_address);
            assert!(!is_code);
        }
    }

    #[test]
    fn human_mail_and_outlook_non_suppressed_replies_stay_personal() {
        let (plain, _) = classify_message(ClassificationInput {
            from_address: "alice@studio.example",
            from_name: Some("Alice"),
            subject: "Re: Coffee tomorrow?",
            auto_submitted: Some("no"),
            ..Default::default()
        });
        assert_eq!(plain, MailCategory::personal());

        let (outlook_reply, _) = classify_message(ClassificationInput {
            from_address: "bob@corp.example",
            subject: "Re: Quarterly review",
            auto_response_suppress: Some("DR, OOF, AutoReply"),
            in_reply_to_present: true,
            ..Default::default()
        });
        assert_eq!(outlook_reply, MailCategory::personal());

        for subject in ["Can you verify the Q3 numbers?", "登录页改版方案"] {
            let (cat, is_code) = classify_message(ClassificationInput {
                from_address: "alice@company.com",
                from_name: Some("Alice"),
                subject,
                ..Default::default()
            });
            assert_eq!(cat, MailCategory::personal(), "{subject}");
            assert!(!is_code, "{subject}");
        }

        for subject in ["Weekly Digest: Passkey Login", "Weekly Digest: OTP Guide"] {
            let (cat, is_code) = classify_message(ClassificationInput {
                from_address: "writer@substack.com",
                subject,
                ..Default::default()
            });
            assert_eq!(cat, MailCategory::newsletters(), "{subject}");
            assert!(!is_code, "{subject}");
        }

        let (auto_code_cat, auto_is_code) = classify_message(ClassificationInput {
            from_address: "noreply@github.com",
            subject: "Please verify your sign-in",
            ..Default::default()
        });
        assert_eq!(auto_code_cat, MailCategory::notifications());
        assert!(auto_is_code);
    }

    #[test]
    fn category_auto_rule_matches_domains_senders_keywords_and_accounts() {
        let rule = CategoryAutoRule {
            senders_and_domains: vec!["@acm.org".into(), "chair@conf.example".into()],
            subject_keywords: vec!["Call for Papers".into(), "论文投稿".into()],
            account_ids: vec!["acc-1".into()],
        };
        assert!(rule.matches("acc-1", "dl@acm.org", "Receipt"));
        assert!(rule.matches("acc-1", "news@dl.acm.org", "Digest"));
        assert!(rule.matches("acc-1", "chair@conf.example", "Hello"));
        assert!(rule.matches("acc-1", "random@uni.edu", "ICSE 2027 call for papers"));
        assert!(rule.matches("acc-1", "random@uni.edu", "您的论文投稿已受理"));
        assert!(!rule.matches("acc-2", "dl@acm.org", "Call for Papers"));
        assert!(!rule.matches("acc-1", "fakeacm.org@evil.test", "Hello"));

        let account_only = CategoryAutoRule {
            senders_and_domains: vec![],
            subject_keywords: vec![],
            account_ids: vec!["acc-school".into()],
        };
        assert!(account_only.matches("acc-school", "anyone@anywhere.test", "Anything"));
        assert!(!account_only.matches("acc-work", "anyone@anywhere.test", "Anything"));
    }
}
