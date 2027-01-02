//! Application preferences stored as `settings.json` in the data directory.
//!
//! The file is meant to be readable and hand-editable, so it is pretty-printed
//! JSON. Every field has a default; an unreadable or newer-version file is moved
//! aside to `settings.json.bak` instead of being overwritten in place. Settings
//! never hold secrets and do not depend on account storage being open.

use crate::SupportedLocale;
use crate::accounts::types::ProxyKind;
use crate::ai::AiSettings;
use crate::ai::settings::repair_ai;
use crate::error::{AppError, ErrorCode};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use ts_rs::TS;
use uuid::Uuid;

mod account_groups;
mod assistant;
mod now;
mod profiles;
mod sidebar;
pub use account_groups::{
    AccountGroup, MAX_ACCOUNT_GROUP_NAME_CHARS, MAX_ACCOUNT_GROUPS, MAX_ACCOUNT_TREE_ORDER,
};
use account_groups::{
    deserialize_account_groups, deserialize_account_groups_patch, deserialize_account_tree_order,
    deserialize_account_tree_order_patch, normalize_account_groups, normalize_account_tree_order,
    sanitize_account_groups, sanitize_account_tree_order,
};
pub use assistant::{
    ActionItemSettings, AssistantMode, AssistantSendMode, AssistantSettings, EmailSummarySettings,
    MAX_INSTRUCTIONS_CHARS, MAX_SUMMARY_SENDERS, SummaryLanguage, SummaryStyle,
};
use assistant::{canonical_address, repair_assistant};

use now::repair_now;
pub use now::{NowAmbientMode, NowArrangement, NowSettings};
pub use profiles::{MailProfile, ProfilesSettings, ProfilesSettingsPatch};
pub use sidebar::SidebarSettings;
use sidebar::repair_sidebar;

pub const SETTINGS_FILE_NAME: &str = "settings.json";
const BACKUP_FILE_NAME: &str = "settings.json.bak";
const CURRENT_VERSION: u32 = 1;
// Twenty AI connections with long addresses alone can pass 64 KiB.
const MAX_FILE_BYTES: u64 = 256 * 1024;

pub const NAV_WIDTH_MIN: u32 = 220;
pub const NAV_WIDTH_MAX: u32 = 420;
const NAV_WIDTH_DEFAULT: u32 = 256;

pub const LIST_WIDTH_MIN: u32 = 300;
pub const LIST_WIDTH_MAX: u32 = 2000;
const LIST_WIDTH_DEFAULT: u32 = 420;

pub const ASSISTANT_WIDTH_MIN: u32 = 320;
pub const ASSISTANT_WIDTH_MAX: u32 = 560;
const ASSISTANT_WIDTH_DEFAULT: u32 = 380;

pub const CONTACTS_LIST_WIDTH_MIN: u32 = 260;
pub const CONTACTS_LIST_WIDTH_MAX: u32 = 800;
const CONTACTS_LIST_WIDTH_DEFAULT: u32 = 320;

pub const INTERFACE_FONT_SIZE_MIN: u32 = 14;
pub const INTERFACE_FONT_SIZE_MAX: u32 = 20;
pub const INTERFACE_FONT_SIZE_DEFAULT: u32 = 16;

pub const MAIL_FONT_SIZE_MIN: u32 = 12;
pub const MAIL_FONT_SIZE_MAX: u32 = 20;
pub const MAIL_FONT_SIZE_DEFAULT: u32 = 14;

const MAX_FONT_FAMILIES: usize = 16;
const MAX_FONT_FAMILY_CHARS: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

/// Which brand tile variant MailX displays on supported app, window, tray and brand surfaces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AppIcon {
    /// Dark graphite plate with light origami M ribbon (the bundled default).
    #[default]
    Dark,
    /// Light porcelain plate with dark origami M ribbon.
    Light,
    /// Retained until field validation or recovery runs.
    #[doc(hidden)]
    #[ts(skip)]
    #[serde(skip_serializing)]
    Invalid,
}

impl<'de> Deserialize<'de> for AppIcon {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::String(value) if value == "dark" => Self::Dark,
            serde_json::Value::String(value) if value == "light" => Self::Light,
            _ => Self::Invalid,
        })
    }
}

/// Interactive motion level for the navigation sidebar and folded icon rail.
/// Expand/collapse disclosure transitions stay active unless the OS requests
/// reduced motion.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum SidebarMotion {
    /// Hover icon gestures, cursor lighting, and sliding selection highlight.
    #[default]
    Full,
    /// Sliding selection highlight only; no hover icon gestures or cursor lighting.
    Selection,
    /// Neither hover gestures nor sliding selection (expand/collapse transitions remain).
    Off,
    /// Retained until field validation or recovery runs.
    #[doc(hidden)]
    #[ts(skip)]
    #[serde(skip_serializing)]
    Invalid,
}

impl<'de> Deserialize<'de> for SidebarMotion {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::String(value) if value == "full" => Self::Full,
            serde_json::Value::String(value) if value == "selection" => Self::Selection,
            serde_json::Value::String(value) if value == "off" => Self::Off,
            _ => Self::Invalid,
        })
    }
}

/// How nested folders are drawn in the navigation sidebar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum SidebarFolderStyle {
    /// Vertical guide lines, with the disclosure arrow at the end of the row.
    #[default]
    Standard,
    /// No guide lines, tighter indentation, and the arrow before the folder icon.
    Compact,
    /// Retained until field validation or recovery runs.
    #[doc(hidden)]
    #[ts(skip)]
    #[serde(skip_serializing)]
    Invalid,
}

impl<'de> Deserialize<'de> for SidebarFolderStyle {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::String(value) if value == "standard" => Self::Standard,
            serde_json::Value::String(value) if value == "compact" => Self::Compact,
            _ => Self::Invalid,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AttachmentDisplay {
    #[default]
    Full,
    Compact,
    Hover,
}

/// Where the attachment list sits inside an open message card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AttachmentPosition {
    /// Below the message body.
    #[default]
    Bottom,
    /// Directly below the card header, above the message body.
    Top,
    /// Retained until field validation or recovery runs.
    #[doc(hidden)]
    #[ts(skip)]
    #[serde(skip_serializing)]
    Invalid,
}

impl<'de> Deserialize<'de> for AttachmentPosition {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::String(value) if value == "bottom" => Self::Bottom,
            serde_json::Value::String(value) if value == "top" => Self::Top,
            _ => Self::Invalid,
        })
    }
}

/// How tightly rows are spaced in message, draft and outbox lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ListDensity {
    Compact,
    #[default]
    Default,
    Comfortable,
}

/// How many lines of body preview each message list row shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum PreviewLines {
    None,
    #[default]
    One,
    Two,
    Three,
}

/// How a message row names the mailbox it belongs to in views spanning accounts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum MailboxLabel {
    /// The account's display name after the sender, paired with a colored vertical bar.
    #[default]
    Name,
    /// A vertical color bar on the leading edge of the row.
    Bar,
    /// A small account badge on the sender avatar.
    Icon,
}

/// How user mail tags are drawn on message rows in mail lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum TagIndicatorStyle {
    /// Tinted micro-pill with colored dot and tag name (+N overflow).
    #[default]
    DotAndName,
    /// Compact row of colored dots only (full names on hover tooltip).
    DotOnly,
    /// Hidden in mail lists; shown only inside the reading pane.
    Hidden,
    /// Retained until field validation or recovery runs.
    #[doc(hidden)]
    #[ts(skip)]
    #[serde(skip_serializing)]
    Invalid,
}

impl<'de> Deserialize<'de> for TagIndicatorStyle {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::String(value) if value == "dotAndName" => Self::DotAndName,
            serde_json::Value::String(value) if value == "dotOnly" => Self::DotOnly,
            serde_json::Value::String(value) if value == "hidden" => Self::Hidden,
            _ => Self::Invalid,
        })
    }
}

/// How message bodies follow the app's color mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum MailTheme {
    /// Adapt message bodies to dark mode when the app is dark.
    #[default]
    Follow,
    /// Always show message bodies on a white page.
    Light,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum WeekStartsOn {
    Sunday,
    #[default]
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
}

/// Where conversation grouping applies across the mail list and reading pane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ConversationMode {
    /// Mail list shows individual messages; reader opens conversations by default.
    ReaderOnly,
    /// Both the mail list and the reading pane collapse messages into conversations.
    #[default]
    ListAndReader,
    /// Conversations disabled: mail list is flat and reader defaults to single-message view.
    Off,
    /// Retained until field validation or recovery runs.
    #[doc(hidden)]
    #[ts(skip)]
    #[serde(skip_serializing)]
    Invalid,
}

impl<'de> Deserialize<'de> for ConversationMode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::String(value) if value == "readerOnly" => Self::ReaderOnly,
            serde_json::Value::String(value) if value == "listAndReader" => Self::ListAndReader,
            serde_json::Value::String(value) if value == "off" => Self::Off,
            _ => Self::Invalid,
        })
    }
}

/// Where trailing quoted replies are folded behind a host toggle in received mail.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum QuoteFoldMode {
    /// Fold trailing quoted replies in both single-message and conversation views.
    #[default]
    Always,
    /// Fold trailing quoted replies only in conversation view; keep single-message view expanded.
    ConversationOnly,
    /// Always display quoted replies expanded by default.
    Never,
    /// Retained until field validation or recovery runs.
    #[doc(hidden)]
    #[ts(skip)]
    #[serde(skip_serializing)]
    Invalid,
}

impl QuoteFoldMode {
    /// Whether trailing quoted replies should be folded in the current reader view.
    pub const fn should_fold(self, in_conversation: bool) -> bool {
        match self {
            Self::Always | Self::Invalid => true,
            Self::ConversationOnly => in_conversation,
            Self::Never => false,
        }
    }
}

impl<'de> Deserialize<'de> for QuoteFoldMode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::Bool(true) => Self::Always,
            serde_json::Value::Bool(false) => Self::Never,
            serde_json::Value::String(value) if value == "always" => Self::Always,
            serde_json::Value::String(value) if value == "conversationOnly" => {
                Self::ConversationOnly
            }
            serde_json::Value::String(value) if value == "never" => Self::Never,
            _ => Self::Invalid,
        })
    }
}

/// How conversation threading treats a reply whose normalized base subject changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum SubjectChangeThreading {
    /// Keep replies in the same conversation via References / In-Reply-To even when subject changes.
    #[default]
    Keep,
    /// Split a reply into a new conversation when its normalized base subject differs.
    Split,
    /// Retained until field validation or recovery runs.
    #[doc(hidden)]
    #[ts(skip)]
    #[serde(skip_serializing)]
    Invalid,
}

impl SubjectChangeThreading {
    pub(crate) fn as_db_str(self) -> &'static str {
        match self {
            Self::Split => "split",
            Self::Keep | Self::Invalid => "keep",
        }
    }

    pub(crate) fn from_db_str(value: &str) -> Self {
        match value {
            "split" => Self::Split,
            _ => Self::Keep,
        }
    }
}

impl<'de> Deserialize<'de> for SubjectChangeThreading {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::String(value) if value == "keep" => Self::Keep,
            serde_json::Value::String(value) if value == "split" => Self::Split,
            _ => Self::Invalid,
        })
    }
}

/// How deleting a conversation outside Sent handles Sent messages in that thread.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ConversationDeleteSentPolicy {
    /// Ask with an option to include Sent messages (default).
    #[default]
    Ask,
    /// Only delete non-Sent messages and keep Sent messages untouched.
    KeepSent,
    /// Delete Sent messages in the conversation as well.
    IncludeSent,
    /// Retained until field validation or recovery runs.
    #[doc(hidden)]
    #[ts(skip)]
    #[serde(skip_serializing)]
    Invalid,
}

impl<'de> Deserialize<'de> for ConversationDeleteSentPolicy {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::String(value) if value == "ask" => Self::Ask,
            serde_json::Value::String(value) if value == "keepSent" => Self::KeepSent,
            serde_json::Value::String(value) if value == "includeSent" => Self::IncludeSent,
            _ => Self::Invalid,
        })
    }
}

/// Which end of a conversation the newest message sits at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ThreadOrder {
    /// Oldest first, newest at the bottom; the usual email reading order.
    #[default]
    OldestFirst,
    /// Newest first, at the top.
    NewestFirst,
    /// Retained until field validation or recovery runs.
    #[doc(hidden)]
    #[ts(skip)]
    #[serde(skip_serializing)]
    Invalid,
}

impl<'de> Deserialize<'de> for ThreadOrder {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::String(value) if value == "oldestFirst" => Self::OldestFirst,
            serde_json::Value::String(value) if value == "newestFirst" => Self::NewestFirst,
            _ => Self::Invalid,
        })
    }
}

/// Which messages open expanded by default when entering a conversation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ThreadExpand {
    /// Expand every card in short (<= 10) threads; latest + unread in long threads.
    #[default]
    All,
    /// Expand unread messages, or only the latest/entry message when all are read.
    UnreadAndLatest,
    /// Retained until field validation or recovery runs.
    #[doc(hidden)]
    #[ts(skip)]
    #[serde(skip_serializing)]
    Invalid,
}

impl<'de> Deserialize<'de> for ThreadExpand {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::String(value) if value == "all" => Self::All,
            serde_json::Value::String(value) if value == "unreadAndLatest" => Self::UnreadAndLatest,
            _ => Self::Invalid,
        })
    }
}

/// Empty strings mean "use the built-in default".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct AppearanceSettings {
    pub theme: ThemeMode,
    pub app_icon: AppIcon,
    pub window_translucency: bool,
    /// `""` or a lowercase `#rrggbb` color.
    pub accent_color: String,
    /// `""` or comma-separated font families, tried in order.
    pub interface_font: String,
    /// `""` or comma-separated font families for message bodies, tried in order.
    pub mail_font: String,
    pub mail_theme: MailTheme,
    /// Root interface font size in CSS pixels, `14..=20`.
    pub interface_font_size: u32,
    /// Base message body font size in CSS pixels, `12..=20`.
    pub mail_font_size: u32,
    pub attachment_display: AttachmentDisplay,
    /// Where the attachment list sits inside an open message card.
    pub attachment_position: AttachmentPosition,
    pub list_density: ListDensity,
    /// Draw subtle horizontal dividers between rows in message, draft and outbox lists.
    pub list_dividers: bool,
    /// Show the check that marks a message whose complete original is on this device.
    pub show_offline_marker: bool,
    pub preview_lines: PreviewLines,
    pub mailbox_label: MailboxLabel,
    /// How user mail tags appear on message rows in mail lists.
    #[serde(default)]
    pub tag_indicator: TagIndicatorStyle,
    /// Where conversation grouping applies across the list and reading pane.
    #[serde(default)]
    #[ts(as = "Option<ConversationMode>", optional)]
    pub conversation_mode: ConversationMode,
    /// Which end of a conversation shows the newest message.
    pub thread_order: ThreadOrder,
    /// Which messages open expanded by default when entering a conversation.
    pub thread_expand: ThreadExpand,
    /// Collapse long runs of middle collapsed messages in long conversations.
    pub collapse_long_threads: bool,
    /// Where trailing quoted messages in received replies are folded behind a toggle.
    #[serde(default)]
    pub fold_quoted_replies: QuoteFoldMode,
    pub group_by_date: bool,
    pub week_starts_on: WeekStartsOn,
    /// Interactive motion level for the sidebar and folded icon rail.
    pub sidebar_motion: SidebarMotion,
    /// How nested folders are drawn in the sidebar.
    pub sidebar_folder_style: SidebarFolderStyle,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::default(),
            app_icon: AppIcon::default(),
            window_translucency: true,
            accent_color: String::new(),
            interface_font: String::new(),
            mail_font: String::new(),
            mail_theme: MailTheme::default(),
            interface_font_size: INTERFACE_FONT_SIZE_DEFAULT,
            mail_font_size: MAIL_FONT_SIZE_DEFAULT,
            attachment_display: AttachmentDisplay::default(),
            attachment_position: AttachmentPosition::default(),
            list_density: ListDensity::default(),
            list_dividers: false,
            show_offline_marker: true,
            preview_lines: PreviewLines::default(),
            mailbox_label: MailboxLabel::default(),
            tag_indicator: TagIndicatorStyle::default(),
            conversation_mode: ConversationMode::default(),
            thread_order: ThreadOrder::default(),
            thread_expand: ThreadExpand::default(),
            collapse_long_threads: true,
            fold_quoted_replies: QuoteFoldMode::default(),
            group_by_date: true,
            week_starts_on: WeekStartsOn::default(),
            sidebar_motion: SidebarMotion::default(),
            sidebar_folder_style: SidebarFolderStyle::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum RemoteImagePolicy {
    #[default]
    Ask,
    Automatic,
    Never,
}

pub const MAX_TRUSTED_IMAGE_SENDERS: usize = 500;
pub const MAX_TRUSTED_IMAGE_DOMAINS: usize = 500;
const MAX_DOMAIN_CHARS: usize = 253;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct SecuritySettings {
    pub remote_images: RemoteImagePolicy,
    /// Look sender avatars up on Gravatar (which learns a hash of each sender
    /// address) and DuckDuckGo / Google (which learn non-personal sender domains).
    /// On by default; can be turned off in Privacy & Security settings.
    pub sender_avatars: bool,
    /// Lowercased exact sender addresses whose remote images load without asking
    /// when `remote_images` is `Ask`.
    #[serde(default)]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub trusted_image_senders: Vec<String>,
    /// Lowercased sender domains (without leading `@`) whose remote images load
    /// without asking when `remote_images` is `Ask`.
    #[serde(default)]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub trusted_image_domains: Vec<String>,
}

impl Default for SecuritySettings {
    fn default() -> Self {
        Self {
            remote_images: RemoteImagePolicy::default(),
            sender_avatars: true,
            trusted_image_senders: Vec::new(),
            trusted_image_domains: Vec::new(),
        }
    }
}

fn canonical_domain(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let candidate = trimmed.strip_prefix('@').unwrap_or(trimmed);
    if candidate.is_empty()
        || candidate.len() > MAX_DOMAIN_CHARS
        || candidate.starts_with('.')
        || candidate.ends_with('.')
        || candidate.contains("..")
        || candidate.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c, '@' | '/' | '\\' | ':' | '[' | ']' | '?' | '#')
        })
    {
        return None;
    }
    let url::Host::Domain(domain) = url::Host::parse(candidate).ok()? else {
        return None;
    };
    if domain.is_empty()
        || domain.len() > MAX_DOMAIN_CHARS
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
        || !domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return None;
    }
    Some(domain)
}

fn canonical_trusted_image_sender(raw: &str) -> Option<String> {
    let address = canonical_address(raw)?;
    let (local, raw_domain) = address.split_once('@')?;
    let domain = canonical_domain(raw_domain)?;
    let normalized = format!("{local}@{domain}");
    (normalized.chars().count() <= 320).then_some(normalized)
}

impl SecuritySettings {
    fn normalized_trusted_senders(&self) -> Option<Vec<String>> {
        let mut senders = Vec::with_capacity(self.trusted_image_senders.len());
        for sender in &self.trusted_image_senders {
            senders.push(canonical_trusted_image_sender(sender)?);
        }
        senders.sort();
        senders.dedup();
        (senders.len() <= MAX_TRUSTED_IMAGE_SENDERS).then_some(senders)
    }

    fn normalized_trusted_domains(&self) -> Option<Vec<String>> {
        let mut domains = Vec::with_capacity(self.trusted_image_domains.len());
        for domain in &self.trusted_image_domains {
            domains.push(canonical_domain(domain)?);
        }
        domains.sort();
        domains.dedup();
        (domains.len() <= MAX_TRUSTED_IMAGE_DOMAINS).then_some(domains)
    }

    fn sanitized_trusted_senders(&self) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut senders: Vec<String> = self
            .trusted_image_senders
            .iter()
            .filter_map(|sender| canonical_trusted_image_sender(sender))
            .filter(|sender| seen.insert(sender.clone()))
            .take(MAX_TRUSTED_IMAGE_SENDERS)
            .collect();
        senders.sort();
        senders
    }

    fn sanitized_trusted_domains(&self) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut domains: Vec<String> = self
            .trusted_image_domains
            .iter()
            .filter_map(|domain| canonical_domain(domain))
            .filter(|domain| seen.insert(domain.clone()))
            .take(MAX_TRUSTED_IMAGE_DOMAINS)
            .collect();
        domains.sort();
        domains
    }

    pub(crate) fn normalized(self) -> Result<Self, AppError> {
        let trusted_image_senders = self
            .normalized_trusted_senders()
            .ok_or_else(|| AppError::validation("security.trustedImageSenders"))?;
        let trusted_image_domains = self
            .normalized_trusted_domains()
            .ok_or_else(|| AppError::validation("security.trustedImageDomains"))?;
        Ok(Self {
            trusted_image_senders,
            trusted_image_domains,
            ..self
        })
    }

    pub(crate) fn sanitized(self) -> Self {
        let trusted_image_senders = self.sanitized_trusted_senders();
        let trusted_image_domains = self.sanitized_trusted_domains();
        Self {
            trusted_image_senders,
            trusted_image_domains,
            ..self
        }
    }

    /// Returns `true` when transitioning from `self` to `next` narrows remote-image
    /// loading permissions and therefore must revoke active remote-image document grants.
    pub fn remote_images_restricted_by(&self, next: &Self) -> bool {
        if self.remote_images == RemoteImagePolicy::Automatic
            && next.remote_images != RemoteImagePolicy::Automatic
        {
            return true;
        }
        if self.remote_images != RemoteImagePolicy::Never
            && next.remote_images == RemoteImagePolicy::Never
        {
            return true;
        }
        self.remote_images == RemoteImagePolicy::Ask
            && next.remote_images == RemoteImagePolicy::Ask
            && (self
                .trusted_image_senders
                .iter()
                .any(|sender| !next.trusted_image_senders.contains(sender))
                || self
                    .trusted_image_domains
                    .iter()
                    .any(|domain| !next.trusted_image_domains.contains(domain)))
    }
}

fn repair_security(value: &mut serde_json::Value) {
    let Some(section) = value.as_object_mut() else {
        return;
    };
    section.retain(|key, v| match key.as_str() {
        "remoteImages" => serde_json::from_value::<RemoteImagePolicy>(v.clone()).is_ok(),
        "senderAvatars" => v.is_boolean(),
        "trustedImageSenders" | "trustedImageDomains" => v
            .as_array()
            .is_some_and(|a| a.iter().all(serde_json::Value::is_string)),
        _ => true,
    });
}

/// Scope of desktop new-mail notifications.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum NotificationScope {
    #[default]
    All,
    MainList,
    PriorityOnly,
}

/// Quick-action buttons offered on single-message Windows notifications.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum NotificationAction {
    Star,
    Read,
    Archive,
    Delete,
}

impl NotificationAction {
    pub const DEFAULT_ACTIONS: [Self; 3] = [Self::Star, Self::Read, Self::Archive];
    pub const ALL: [Self; 4] = [Self::Star, Self::Read, Self::Archive, Self::Delete];
}

fn default_setting_true() -> bool {
    true
}

fn default_notification_actions() -> Vec<NotificationAction> {
    NotificationAction::DEFAULT_ACTIONS.to_vec()
}

/// The sound of a new-mail notification.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum NotificationSound {
    /// Whatever the system plays for notifications.
    #[default]
    System,
    /// Two short rising notes.
    Chime,
    /// A single soft bell tone.
    Ding,
    /// A quick rising drop.
    Droplet,
    /// Two rising pops.
    Bubble,
    /// Two warm wooden notes.
    Marimba,
    /// A fast rising arpeggio.
    Sparkle,
    /// Two soft low taps.
    Knock,
    /// A major chord ringing out.
    Chord,
    None,
}

const MAX_MUTED_ACCOUNTS: usize = 256;
pub const MAX_MUTED_SENDERS: usize = 500;
const MAX_ACCOUNT_ID_CHARS: usize = 128;
pub(crate) const MAX_ACCOUNT_ORDER: usize = 256;

/// New-mail notifications. Every host applies `enabled`, `muted_accounts`,
/// `muted_senders` and `show_preview` the same way (see `NewMail::for_delivery`);
/// the sound and focus rules only mean something where there is a screen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct NotificationSettings {
    pub enabled: bool,
    /// Include sender and subject. Off, a notification only says how many.
    pub show_preview: bool,
    /// Also notify while the MailX window is in front.
    pub when_focused: bool,
    pub sound: NotificationSound,
    /// Accounts whose new mail never notifies.
    pub muted_accounts: Vec<String>,
    /// Lowercased sender addresses whose new mail never notifies.
    pub muted_senders: Vec<String>,
    /// Flash the tray icon when new mail arrives while the MailX window is
    /// not in front, until the window is opened. Only hosts with a tray that
    /// can flash use it (Windows).
    pub tray_flash: bool,
    /// Only notify for mail from priority senders (still subject to account and
    /// sender mute rules).
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub priority_only: bool,
    /// Scope of new-mail notifications (`all`, `mainList`, `priorityOnly`).
    #[serde(default)]
    #[ts(as = "Option<NotificationScope>", optional)]
    pub scope: NotificationScope,
    /// Quick-action buttons shown on single-message Windows notifications
    /// (and previewed on test notifications). Defaults to star, read, archive.
    #[serde(default = "default_notification_actions")]
    #[ts(as = "Option<Vec<NotificationAction>>", optional)]
    pub actions: Vec<NotificationAction>,
    /// System/browser notifications when user-scheduled reminders (snooze,
    /// watch-for-reply, etc.) become due. Independent of passive new-mail mutes
    /// and foreground suppression.
    #[serde(default = "default_setting_true")]
    #[ts(as = "Option<bool>", optional)]
    pub reminders_enabled: bool,
    /// Persistent top-center in-app reminder banner when reminders become due.
    #[serde(default = "default_setting_true")]
    #[ts(as = "Option<bool>", optional)]
    pub reminders_in_app_banner: bool,
    /// Flash the Windows tray icon when reminders become due while MailX is not focused.
    #[serde(default = "default_setting_true")]
    #[ts(as = "Option<bool>", optional)]
    pub reminders_tray_flash: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            show_preview: true,
            when_focused: false,
            sound: NotificationSound::default(),
            muted_accounts: Vec::new(),
            muted_senders: Vec::new(),
            tray_flash: false,
            priority_only: false,
            scope: NotificationScope::default(),
            actions: default_notification_actions(),
            reminders_enabled: true,
            reminders_in_app_banner: true,
            reminders_tray_flash: true,
        }
    }
}

impl NotificationSettings {
    /// Resolves the effective notification scope while honoring legacy
    /// `priorityOnly: true` configurations when `scope` is absent.
    pub fn effective_scope(&self) -> NotificationScope {
        if self.scope != NotificationScope::All {
            self.scope
        } else if self.priority_only {
            NotificationScope::PriorityOnly
        } else {
            NotificationScope::All
        }
    }

    fn normalized_muted(&self) -> Option<Vec<String>> {
        normalize_account_ids(&self.muted_accounts)
    }

    fn normalized_muted_senders(&self) -> Option<Vec<String>> {
        let mut senders = Vec::with_capacity(self.muted_senders.len());
        for sender in &self.muted_senders {
            senders.push(canonical_address(sender)?);
        }
        senders.sort();
        senders.dedup();
        (senders.len() <= MAX_MUTED_SENDERS).then_some(senders)
    }

    fn sanitized_muted_senders(&self) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut senders: Vec<String> = self
            .muted_senders
            .iter()
            .filter_map(|sender| canonical_address(sender))
            .filter(|sender| seen.insert(sender.clone()))
            .take(MAX_MUTED_SENDERS)
            .collect();
        senders.sort();
        senders
    }

    /// Deduplicates configured notification actions in canonical order.
    pub fn normalized_actions(&self) -> Vec<NotificationAction> {
        NotificationAction::ALL
            .into_iter()
            .filter(|action| self.actions.contains(action))
            .collect()
    }

    /// Whether new mail from `address` is muted.
    pub fn is_sender_muted(&self, address: &str) -> bool {
        let target = address.trim().to_lowercase();
        !target.is_empty()
            && self
                .muted_senders
                .iter()
                .any(|muted| muted.trim().to_lowercase() == target)
    }
}

/// Drops notification fields of the wrong type, so a hand-edited file loses
/// only that field.
fn repair_notifications(value: &mut serde_json::Value) {
    let Some(section) = value.as_object_mut() else {
        return;
    };
    section.retain(|key, v| match key.as_str() {
        "enabled"
        | "showPreview"
        | "whenFocused"
        | "trayFlash"
        | "priorityOnly"
        | "remindersEnabled"
        | "remindersInAppBanner"
        | "remindersTrayFlash" => v.is_boolean(),
        "sound" => serde_json::from_value::<NotificationSound>(v.clone()).is_ok(),
        "scope" => serde_json::from_value::<NotificationScope>(v.clone()).is_ok(),
        "actions" => v.as_array().is_some_and(|a| {
            a.iter()
                .all(|item| serde_json::from_value::<NotificationAction>(item.clone()).is_ok())
        }),
        "mutedAccounts" | "mutedSenders" => v
            .as_array()
            .is_some_and(|a| a.iter().all(serde_json::Value::is_string)),
        _ => true,
    });
    // Upgrade legacy settings files that persisted `priorityOnly: true` before `scope` existed.
    if !section.contains_key("scope")
        && section
            .get("priorityOnly")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    {
        section.insert("scope".into(), serde_json::json!("priorityOnly"));
    }
}

/// Sorted, unique, bounded account ids; `None` for input that is not. Ids of
/// accounts that no longer exist are kept and simply match nothing.
fn normalize_account_ids(accounts: &[String]) -> Option<Vec<String>> {
    let mut ids: Vec<String> = accounts.iter().map(|id| id.trim().to_owned()).collect();
    if ids.iter().any(|id| {
        id.is_empty()
            || id.chars().count() > MAX_ACCOUNT_ID_CHARS
            || id.chars().any(char::is_control)
    }) {
        return None;
    }
    ids.sort();
    ids.dedup();
    (ids.len() <= MAX_MUTED_ACCOUNTS).then_some(ids)
}

/// The unread number on the app icon: the unified inbox's unread count, the
/// one the sidebar shows, over the accounts not excluded here. Stored on
/// every platform; each host decides whether it can show a badge.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct BadgeSettings {
    pub enabled: bool,
    /// Accounts whose unread mail is left out of the number.
    pub excluded_accounts: Vec<String>,
    /// Include unacknowledged due reminders (awakened read snoozes and overdue
    /// watch-for-reply messages) in the app badge count.
    #[serde(default = "default_setting_true")]
    #[ts(as = "Option<bool>", optional)]
    pub include_reminders: bool,
}

impl Default for BadgeSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            excluded_accounts: Vec::new(),
            include_reminders: true,
        }
    }
}

impl BadgeSettings {
    fn normalized_excluded(&self) -> Option<Vec<String>> {
        normalize_account_ids(&self.excluded_accounts)
    }
}

/// Drops badge fields of the wrong type, so a hand-edited file loses only
/// that field.
fn repair_badge(value: &mut serde_json::Value) {
    let Some(section) = value.as_object_mut() else {
        return;
    };
    section.retain(|key, v| match key.as_str() {
        "enabled" | "includeReminders" => v.is_boolean(),
        "excludedAccounts" => v
            .as_array()
            .is_some_and(|a| a.iter().all(serde_json::Value::is_string)),
        _ => true,
    });
}

/// How the message list and reader share the workbench.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ReadingMode {
    #[default]
    Split,
    Single,
    /// Retained until field validation or recovery runs.
    #[doc(hidden)]
    #[ts(skip)]
    #[serde(skip_serializing)]
    Invalid,
}

impl<'de> Deserialize<'de> for ReadingMode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::String(value) if value == "split" => Self::Split,
            serde_json::Value::String(value) if value == "single" => Self::Single,
            _ => Self::Invalid,
        })
    }
}

fn deserialize_reading_mode_patch<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ReadingMode>, D::Error> {
    ReadingMode::deserialize(deserializer).map(Some)
}

/// Window layout and account display preferences.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct LayoutSettings {
    /// Width of the navigation sidebar, `220..=420`.
    pub nav_width: u32,
    /// The navigation sidebar is folded to its icon rail. A narrow window may
    /// show the rail on its own without changing this.
    pub nav_collapsed: bool,
    /// Width of the message list beside the reader, `300..=2000`, applied when
    /// the window opens. In a window that is too narrow for it, list and reader
    /// shrink together, each down to its own minimum.
    pub list_width: u32,
    /// The reader beside the message list is folded away. Like the sidebar's
    /// rail, this survives a restart: the window comes back as it was left.
    pub reader_collapsed: bool,
    /// Whether to show the list and reader side by side or one at a time.
    pub reading_mode: ReadingMode,
    /// Width of the assistant's own island beside the mail, `320..=560`.
    pub assistant_width: u32,
    /// Width of the contacts list pane beside the contact detail pane, `260..=800`.
    pub contacts_list_width: u32,
    /// Whether the reader's email context & participants inspector is open.
    pub context_inspector_open: bool,
    /// Display order only; unknown account ids are ignored by the UI.
    #[serde(deserialize_with = "deserialize_account_order")]
    pub account_order: Vec<String>,
    /// Custom collapsible account groups in the Mailboxes sidebar section.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_account_groups"
    )]
    #[ts(as = "Option<Vec<AccountGroup>>", optional)]
    pub account_groups: Vec<AccountGroup>,
    /// Top-level interleaved order of `group:<uuid>` and ungrouped `account:<uuid>` tokens.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_account_tree_order"
    )]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub account_tree_order: Vec<String>,
    /// User placement and ordering of top-level sidebar views.
    pub sidebar: SidebarSettings,
}

impl Default for LayoutSettings {
    fn default() -> Self {
        Self {
            nav_width: NAV_WIDTH_DEFAULT,
            nav_collapsed: false,
            list_width: LIST_WIDTH_DEFAULT,
            reader_collapsed: false,
            reading_mode: ReadingMode::default(),
            assistant_width: ASSISTANT_WIDTH_DEFAULT,
            contacts_list_width: CONTACTS_LIST_WIDTH_DEFAULT,
            context_inspector_open: false,
            account_order: Vec::new(),
            account_groups: Vec::new(),
            account_tree_order: Vec::new(),
            sidebar: SidebarSettings::default(),
        }
    }
}

impl LayoutSettings {
    fn normalized_order(&self) -> Option<Vec<String>> {
        if self.account_order.len() > MAX_ACCOUNT_ORDER {
            return None;
        }
        let mut seen = std::collections::HashSet::new();
        let mut order = Vec::with_capacity(self.account_order.len());
        for id in &self.account_order {
            let id = Uuid::parse_str(id.trim()).ok()?.to_string();
            if seen.insert(id.clone()) {
                order.push(id);
            }
        }
        Some(order)
    }

    pub(crate) fn normalized_account_groups(&self) -> Option<Vec<AccountGroup>> {
        normalize_account_groups(&self.account_groups)
    }

    pub(crate) fn normalized_account_tree_order(
        &self,
        groups: &[AccountGroup],
    ) -> Option<Vec<String>> {
        normalize_account_tree_order(&self.account_tree_order, groups)
    }

    pub(crate) fn sanitized_account_groups(&self) -> Vec<AccountGroup> {
        sanitize_account_groups(&self.account_groups)
    }

    pub(crate) fn sanitized_account_tree_order(&self, groups: &[AccountGroup]) -> Vec<String> {
        sanitize_account_tree_order(&self.account_tree_order, groups)
    }
}

// Route malformed values through field validation; file loading then
// recovers just this preference instead of discarding all other settings.
fn deserialize_account_order<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<String>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_else(|_| vec![String::new()]))
}

fn deserialize_order_patch<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<String>>, D::Error> {
    deserialize_account_order(deserializer).map(Some)
}

/// Layout fields merge under the settings-store lock. Omitted fields preserve
/// concurrent edits from the other layout controls and windows.
#[derive(Clone, Debug, Default, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LayoutSettingsPatch {
    #[ts(optional)]
    pub nav_width: Option<u32>,
    #[ts(optional)]
    pub nav_collapsed: Option<bool>,
    #[ts(optional)]
    pub list_width: Option<u32>,
    #[ts(optional)]
    pub reader_collapsed: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_reading_mode_patch")]
    #[ts(optional)]
    pub reading_mode: Option<ReadingMode>,
    #[ts(optional)]
    pub assistant_width: Option<u32>,
    #[ts(optional)]
    pub contacts_list_width: Option<u32>,
    #[ts(optional)]
    pub context_inspector_open: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_order_patch")]
    #[ts(optional)]
    pub account_order: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_account_groups_patch")]
    #[ts(optional)]
    pub account_groups: Option<Vec<AccountGroup>>,
    #[serde(default, deserialize_with = "deserialize_account_tree_order_patch")]
    #[ts(optional)]
    pub account_tree_order: Option<Vec<String>>,
    #[ts(optional)]
    pub sidebar: Option<SidebarSettings>,
}

impl LayoutSettingsPatch {
    fn merge(self, current: &LayoutSettings) -> LayoutSettings {
        LayoutSettings {
            nav_width: self.nav_width.unwrap_or(current.nav_width),
            nav_collapsed: self.nav_collapsed.unwrap_or(current.nav_collapsed),
            list_width: self.list_width.unwrap_or(current.list_width),
            reader_collapsed: self.reader_collapsed.unwrap_or(current.reader_collapsed),
            reading_mode: self.reading_mode.unwrap_or(current.reading_mode),
            assistant_width: self.assistant_width.unwrap_or(current.assistant_width),
            contacts_list_width: self
                .contacts_list_width
                .unwrap_or(current.contacts_list_width),
            context_inspector_open: self
                .context_inspector_open
                .unwrap_or(current.context_inspector_open),
            account_order: self
                .account_order
                .unwrap_or_else(|| current.account_order.clone()),
            account_groups: self
                .account_groups
                .unwrap_or_else(|| current.account_groups.clone()),
            account_tree_order: self
                .account_tree_order
                .unwrap_or_else(|| current.account_tree_order.clone()),
            sidebar: self.sidebar.unwrap_or_else(|| current.sidebar.clone()),
        }
    }
}

impl From<LayoutSettings> for LayoutSettingsPatch {
    fn from(settings: LayoutSettings) -> Self {
        Self {
            nav_width: Some(settings.nav_width),
            nav_collapsed: Some(settings.nav_collapsed),
            list_width: Some(settings.list_width),
            reader_collapsed: Some(settings.reader_collapsed),
            reading_mode: Some(settings.reading_mode),
            assistant_width: Some(settings.assistant_width),
            contacts_list_width: Some(settings.contacts_list_width),
            context_inspector_open: Some(settings.context_inspector_open),
            account_order: Some(settings.account_order),
            account_groups: Some(settings.account_groups),
            account_tree_order: Some(settings.account_tree_order),
            sidebar: Some(settings.sidebar),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum TranslationProviderId {
    Deepl,
    Microsoft,
    Google,
    /// The channel Edge's built-in translator uses; no key.
    MicrosoftFree,
    /// The channel Google's web translate widget uses; no key.
    GoogleFree,
    /// A model from the AI settings; the key and route are the AI connection's.
    Ai,
}

impl TranslationProviderId {
    pub const ALL: [Self; 6] = [
        Self::Deepl,
        Self::Microsoft,
        Self::Google,
        Self::MicrosoftFree,
        Self::GoogleFree,
        Self::Ai,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Deepl => "deepl",
            Self::Microsoft => "microsoft",
            Self::Google => "google",
            Self::MicrosoftFree => "microsoftFree",
            Self::GoogleFree => "googleFree",
            Self::Ai => "ai",
        }
    }

    /// The two browser-channel services work without a key, and `ai` uses the
    /// key of its AI connection.
    pub fn needs_key(self) -> bool {
        !matches!(self, Self::MicrosoftFree | Self::GoogleFree | Self::Ai)
    }
}

/// SecretStore key for the global custom proxy password.
pub const NETWORK_PROXY_PASSWORD_SECRET: &str = "mailx/network/proxy-password";

/// Global default outbound route for mail accounts, translation, AI, and
/// E2EE sync when set to inherit the application default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum DefaultNetworkRoute {
    /// Follow the operating system's static proxy configuration and bypass rules.
    #[default]
    System,
    /// Connect directly via raw TCP, ignoring OS static proxy settings.
    Direct,
    /// Route traffic through a manually configured SOCKS5 or HTTP CONNECT proxy.
    Custom {
        proxy_kind: ProxyKind,
        host: String,
        port: u16,
        #[serde(default)]
        username: String,
        #[serde(default)]
        image_proxy_dns: bool,
    },
}

impl DefaultNetworkRoute {
    pub(crate) fn validate(&self, field: &str) -> Result<(), AppError> {
        if let Self::Custom {
            host,
            port,
            username,
            ..
        } = self
        {
            let bad_host = host.is_empty()
                || host.chars().count() > MAX_PROXY_HOST_CHARS
                || host.chars().any(|c| c.is_whitespace() || c.is_control());
            if bad_host {
                return Err(AppError::validation(&format!("{field}.host")));
            }
            if *port == 0 {
                return Err(AppError::validation(&format!("{field}.port")));
            }
            if !valid_proxy_username(username) {
                return Err(AppError::validation(&format!("{field}.username")));
            }
        }
        Ok(())
    }

    pub(crate) fn sanitized(mut self) -> Self {
        if let Self::Custom { username, .. } = &mut self
            && !valid_proxy_username(username)
        {
            username.clear();
        }
        if self.validate("network.route").is_ok() {
            self
        } else {
            Self::System
        }
    }

    pub(crate) fn needs_password(&self) -> bool {
        matches!(self, Self::Custom { username, .. } if !username.is_empty())
    }

    pub(crate) fn net_route(
        &self,
        password: Option<crate::secrets::SecretValue>,
        for_images: bool,
    ) -> crate::net::NetRoute {
        match self {
            Self::System => crate::net::NetRoute::system(for_images),
            Self::Direct => crate::net::NetRoute::default(),
            Self::Custom {
                proxy_kind,
                host,
                port,
                username,
                image_proxy_dns,
            } => crate::net::NetRoute {
                proxy: Some(crate::net::ProxyRoute {
                    kind: *proxy_kind,
                    host: host.clone(),
                    port: *port,
                    auth: (!username.is_empty()).then(|| {
                        (
                            username.clone(),
                            password
                                .unwrap_or_else(|| crate::secrets::SecretValue::new(String::new())),
                        )
                    }),
                }),
                image_proxy_dns: for_images && *image_proxy_dns,
                ..crate::net::NetRoute::default()
            },
        }
    }
}

/// Application-wide network routing preferences.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct NetworkSettings {
    pub route: DefaultNetworkRoute,
}

impl NetworkSettings {
    pub(crate) fn normalized(self) -> Result<Self, AppError> {
        self.route.validate("network.route")?;
        Ok(self)
    }

    pub(crate) fn sanitized(self) -> Self {
        Self {
            route: self.route.sanitized(),
        }
    }
}

fn repair_network(value: &mut serde_json::Value) {
    let Some(section) = value.as_object_mut() else {
        return;
    };
    if let Some(route) = section.get_mut("route").and_then(|v| v.as_object_mut()) {
        if route.get("username").is_some_and(|v| !v.is_string()) {
            route.remove("username");
        }
        if route.get("imageProxyDns").is_some_and(|v| !v.is_boolean()) {
            route.remove("imageProxyDns");
        }
    }
    section.retain(|key, v| match key.as_str() {
        "route" => serde_json::from_value::<DefaultNetworkRoute>(v.clone()).is_ok(),
        _ => true,
    });
}

/// How requests to a third-party service (translation, AI, sync) reach it.
/// The mail accounts' own proxies are never used. The proxy password is a
/// secret kept outside the settings; an empty `username` means no sign-in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ServiceRoute {
    /// Follow `AppSettings.network.route`.
    #[default]
    Inherit,
    Direct,
    Proxy {
        proxy_kind: ProxyKind,
        host: String,
        port: u16,
        #[serde(default)]
        username: String,
    },
}

impl ServiceRoute {
    /// Validates a hand- or client-supplied route. `field` is the settings path
    /// of the route, used in the error (`translation.route`).
    pub(crate) fn validate(&self, field: &str) -> Result<(), AppError> {
        if let Self::Proxy {
            host,
            port,
            username,
            ..
        } = self
        {
            let bad_host = host.is_empty()
                || host.chars().count() > MAX_PROXY_HOST_CHARS
                || host.chars().any(|c| c.is_whitespace() || c.is_control());
            if bad_host {
                return Err(AppError::validation(&format!("{field}.host")));
            }
            if *port == 0 {
                return Err(AppError::validation(&format!("{field}.port")));
            }
            if !valid_proxy_username(username) {
                return Err(AppError::validation(&format!("{field}.username")));
            }
        }
        Ok(())
    }

    /// Hand-edited files fall back per field: a bad username is dropped alone
    /// (the proxy stays, so traffic never silently falls back to a direct
    /// connection); a route that is still invalid becomes `Direct`.
    pub(crate) fn sanitized(mut self) -> Self {
        if let Self::Proxy { username, .. } = &mut self
            && !valid_proxy_username(username)
        {
            username.clear();
        }
        if self.validate("route").is_ok() {
            self
        } else {
            Self::Inherit
        }
    }

    /// Signing in needs a username.
    pub(crate) fn needs_password(&self) -> bool {
        matches!(self, Self::Proxy { username, .. } if !username.is_empty())
    }

    /// The route a request takes. When `Self::Inherit`, resolves via the
    /// application's global `default_route` and optional `default_password`.
    pub(crate) fn net_route_with_default(
        &self,
        own_password: Option<crate::secrets::SecretValue>,
        default_route: &DefaultNetworkRoute,
        default_password: Option<crate::secrets::SecretValue>,
    ) -> crate::net::NetRoute {
        match self {
            Self::Inherit => default_route.net_route(default_password, false),
            Self::Direct => crate::net::NetRoute::default(),
            Self::Proxy {
                proxy_kind,
                host,
                port,
                username,
            } => crate::net::NetRoute {
                proxy: Some(crate::net::ProxyRoute {
                    kind: *proxy_kind,
                    host: host.clone(),
                    port: *port,
                    auth: (!username.is_empty()).then(|| {
                        (
                            username.clone(),
                            own_password
                                .unwrap_or_else(|| crate::secrets::SecretValue::new(String::new())),
                        )
                    }),
                }),
                image_proxy_dns: false,
                ..crate::net::NetRoute::default()
            },
        }
    }
}

/// The AI connection the user agreed to send mail text to: its id and its
/// normalized base URL. Changing either needs a new agreement; the model and
/// the key may change freely.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AiConsent {
    pub connection_id: String,
    pub base_url: String,
}

impl AiConsent {
    /// Canonical form, or `None` for an id that is not a UUID or a URL the AI
    /// layer would not accept.
    pub(crate) fn normalized(self) -> Option<Self> {
        uuid::Uuid::parse_str(&self.connection_id).ok()?;
        Some(Self {
            base_url: crate::ai::validation::normalize_base_url(&self.base_url)?,
            ..self
        })
    }
}

const MAX_LANGUAGE_RULES: usize = 64;
const MAX_PROXY_HOST_CHARS: usize = 255;
const MAX_MICROSOFT_REGION_CHARS: usize = 40;

/// How the original and translated text are arranged when comparison mode is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum TranslationComparisonLayout {
    /// Show each translated segment directly below its original segment.
    #[default]
    Inline,
    /// Show the full translated document above the full original document.
    Stacked,
}

/// Visual treatment applied to translated text while comparison mode is active.
/// Single-view (in-place) translations never apply these styles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum TranslationComparisonStyle {
    /// Quiet accent vertical rail along the left edge of translated blocks.
    #[default]
    Quote,
    /// Soft static 1px dashed underline (non-interactive, distinct from action-item chips).
    Dashed,
    /// Subtle translucent accent background tint.
    Tint,
    /// Clean spacing and subtle contrast difference with no lines or tint.
    Plain,
}

impl TranslationComparisonStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Quote => "quote",
            Self::Dashed => "dashed",
            Self::Tint => "tint",
            Self::Plain => "plain",
        }
    }

    pub fn from_query(value: &str) -> Option<Self> {
        match value {
            "quote" => Some(Self::Quote),
            "dashed" => Some(Self::Dashed),
            "tint" => Some(Self::Tint),
            "plain" => Some(Self::Plain),
            _ => None,
        }
    }
}

/// Mail translation through a third-party service. `consented_provider` is the
/// service the user agreed to send mail text to; changing the provider
/// invalidates the consent until the user agrees again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct TranslationSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reasoning: Option<std::collections::BTreeMap<String, crate::ai::ThinkingLevel>>,
    /// `None` means the user turned translation off; a missing field is the default.
    pub provider: Option<TranslationProviderId>,
    /// Azure resource region; `""` for a global resource.
    pub microsoft_region: String,
    pub route: ServiceRoute,
    /// `"auto"` (follow the UI language) or one of `translate::languages::TARGETS`.
    pub target_language: String,
    /// Offer to translate when a mail is in another language.
    pub suggest: bool,
    /// Base language codes that never get the offer.
    pub never_suggest: Vec<String>,
    /// Base language codes translated without asking.
    pub always_translate: Vec<String>,
    /// Translate folded quoted text too.
    pub include_quotes: bool,
    /// Arrangement used when the reader opens original-vs-translation comparison.
    pub comparison_layout: TranslationComparisonLayout,
    /// Visual style applied to translated text while comparison mode is active.
    pub comparison_style: TranslationComparisonStyle,
    pub consented_provider: Option<TranslationProviderId>,
    /// With `consented_provider = ai`: which connection the agreement covers.
    pub consented_ai: Option<AiConsent>,
}

impl Default for TranslationSettings {
    fn default() -> Self {
        Self {
            reasoning: None,
            provider: Some(TranslationProviderId::MicrosoftFree),
            microsoft_region: String::new(),
            route: ServiceRoute::Inherit,
            target_language: "auto".into(),
            suggest: true,
            never_suggest: Vec::new(),
            always_translate: Vec::new(),
            include_quotes: false,
            comparison_layout: TranslationComparisonLayout::Inline,
            comparison_style: TranslationComparisonStyle::Quote,
            consented_provider: None,
            consented_ai: None,
        }
    }
}

/// Same rule as a mail account's proxy username; empty means no sign-in.
fn valid_proxy_username(username: &str) -> bool {
    username.is_empty()
        || crate::accounts::valid_text(username, crate::accounts::MAX_PROXY_USERNAME_BYTES)
}

fn normalize_language_codes(codes: &[String]) -> Option<Vec<String>> {
    if codes.len() > MAX_LANGUAGE_RULES {
        return None;
    }
    let mut out: Vec<String> = codes.to_vec();
    if out
        .iter()
        .any(|code| !(2..=3).contains(&code.len()) || !code.bytes().all(|b| b.is_ascii_lowercase()))
    {
        return None;
    }
    out.sort();
    out.dedup();
    Some(out)
}

impl TranslationSettings {
    /// Validates client input and returns its canonical form.
    pub fn normalized(self) -> Result<Self, AppError> {
        if self.target_language != "auto"
            && !crate::translate::languages::is_target(&self.target_language)
        {
            return Err(AppError::validation("translation.targetLanguage"));
        }
        let never_suggest = normalize_language_codes(&self.never_suggest)
            .ok_or_else(|| AppError::validation("translation.neverSuggest"))?;
        let always_translate = normalize_language_codes(&self.always_translate)
            .ok_or_else(|| AppError::validation("translation.alwaysTranslate"))?;
        if never_suggest
            .iter()
            .any(|code| always_translate.contains(code))
        {
            return Err(AppError::validation("translation.alwaysTranslate"));
        }
        let region = &self.microsoft_region;
        if region.len() > MAX_MICROSOFT_REGION_CHARS
            || !region
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(AppError::validation("translation.microsoftRegion"));
        }
        self.route.validate("translation.route")?;
        let consented_ai = match self.consented_ai {
            Some(consent) => Some(
                consent
                    .normalized()
                    .ok_or_else(|| AppError::validation("translation.consentedAi"))?,
            ),
            None => None,
        };
        Ok(Self {
            never_suggest,
            always_translate,
            consented_ai,
            ..self
        })
    }

    /// Hand-edited files fall back per field.
    fn sanitized(self) -> Self {
        let defaults = Self::default();
        let mut never_suggest = normalize_language_codes(&self.never_suggest).unwrap_or_default();
        let always_translate = normalize_language_codes(&self.always_translate).unwrap_or_default();
        never_suggest.retain(|code| !always_translate.contains(code));
        let route = self.route.clone().sanitized();
        let valid_region = Self {
            microsoft_region: self.microsoft_region.clone(),
            ..defaults.clone()
        }
        .normalized()
        .is_ok();
        let valid_target = self.target_language == "auto"
            || crate::translate::languages::is_target(&self.target_language);
        Self {
            reasoning: self.reasoning,
            provider: self.provider,
            microsoft_region: if valid_region {
                self.microsoft_region
            } else {
                defaults.microsoft_region
            },
            route,
            target_language: if valid_target {
                self.target_language
            } else {
                defaults.target_language
            },
            suggest: self.suggest,
            never_suggest,
            always_translate,
            include_quotes: self.include_quotes,
            comparison_layout: self.comparison_layout,
            comparison_style: self.comparison_style,
            consented_provider: self.consented_provider,
            consented_ai: self.consented_ai.and_then(AiConsent::normalized),
        }
    }
}

/// Drops translation fields of the wrong type or with unknown values, so a
/// hand-edited file loses only that field instead of the whole file.
fn repair_translation(value: &mut serde_json::Value) {
    let Some(section) = value.as_object_mut() else {
        return;
    };
    let is_provider = |v: &serde_json::Value| {
        v.is_null() || serde_json::from_value::<TranslationProviderId>(v.clone()).is_ok()
    };
    let is_codes = |v: &serde_json::Value| {
        v.as_array()
            .is_some_and(|a| a.iter().all(serde_json::Value::is_string))
    };
    // A username of the wrong type loses only itself, not the proxy.
    if let Some(route) = section.get_mut("route").and_then(|v| v.as_object_mut())
        && route.get("username").is_some_and(|v| !v.is_string())
    {
        route.remove("username");
    }
    section.retain(|key, v| match key.as_str() {
        "reasoning" => serde_json::from_value::<
            std::collections::BTreeMap<String, crate::ai::ThinkingLevel>,
        >(v.clone())
        .is_ok(),
        "provider" | "consentedProvider" => is_provider(v),
        "consentedAi" => v.is_null() || serde_json::from_value::<AiConsent>(v.clone()).is_ok(),
        "route" => serde_json::from_value::<ServiceRoute>(v.clone()).is_ok(),
        "microsoftRegion" | "targetLanguage" => v.is_string(),
        "suggest" | "includeQuotes" => v.is_boolean(),
        "neverSuggest" | "alwaysTranslate" => is_codes(v),
        "comparisonLayout" => {
            serde_json::from_value::<TranslationComparisonLayout>(v.clone()).is_ok()
        }
        "comparisonStyle" => {
            serde_json::from_value::<TranslationComparisonStyle>(v.clone()).is_ok()
        }
        _ => true,
    });
}

/// Seconds a sent message waits in the queue where it can still be undone.
pub const UNDO_SEND_SECONDS: [u32; 6] = [0, 5, 10, 20, 30, 60];

/// Writing and sending mail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct ComposeSettings {
    /// Account used for new mail outside any account's folders; `""` for none.
    /// It is not checked against the accounts here: a missing account falls
    /// back to the first one when a draft is created.
    pub default_account_id: String,
    /// One of 0 (send at once), 5, 10, 20, 30 or 60.
    #[ts(type = "number")]
    pub undo_send_seconds: u32,
    /// Where new mail, replies and continued drafts open. Files written
    /// before the setting existed open a composer window.
    pub open_mode: ComposeOpenMode,
    /// Automatically add newly messaged UI recipients to the default local
    /// contact book once the undo-send window completes. Off by default.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub auto_save_contacts: bool,
    /// True once the user dismissed the in-composer reminder to enable
    /// `auto_save_contacts`.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub auto_save_contacts_prompt_dismissed: bool,
    /// Fold the sender and recipient rows into one summary line while the
    /// cursor is in the body (sending.md section 17.2). On by default; turning
    /// it off keeps the full header expanded while writing.
    #[ts(as = "Option<bool>", optional)]
    pub collapse_header: bool,
    /// Automatically insert a short light-blue horizontal divider above visual
    /// signatures when creating or switching a draft's signature. On by default.
    #[ts(as = "Option<bool>", optional)]
    pub signature_divider: bool,
}

impl Default for ComposeSettings {
    fn default() -> Self {
        Self {
            default_account_id: String::new(),
            undo_send_seconds: 0,
            open_mode: ComposeOpenMode::default(),
            auto_save_contacts: false,
            auto_save_contacts_prompt_dismissed: false,
            collapse_header: true,
            signature_divider: true,
        }
    }
}

/// Where the composer opens (sending.md section 17.7).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ComposeOpenMode {
    /// A composer window of its own.
    #[default]
    Window,
    /// A draggable, minimizable floating card inside the main window.
    Floating,
    /// In the main window's reading pane.
    Inline,
    /// Any other stored or submitted value, kept only until validation:
    /// client input with it is rejected as `compose.openMode` and a stored
    /// file falls back to `Window`. Never written or exported.
    #[doc(hidden)]
    #[ts(skip)]
    #[serde(skip_serializing)]
    Invalid,
}

impl<'de> Deserialize<'de> for ComposeOpenMode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Unknown values stay in the field-validation path, so IPC reports
        // `compose.openMode` and a hand-edited file loses only this field.
        Ok(match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::String(value) if value == "window" => Self::Window,
            serde_json::Value::String(value) if value == "floating" => Self::Floating,
            serde_json::Value::String(value) if value == "inline" => Self::Inline,
            _ => Self::Invalid,
        })
    }
}

pub const DEFAULT_MCP_MAX_CONNECTIONS: u32 = 32;
pub const MIN_MCP_MAX_CONNECTIONS: u32 = 4;
pub const MAX_MCP_MAX_CONNECTIONS: u32 = 64;
const MAX_MCP_EXCLUDED_ACCOUNTS: usize = 128;

const fn default_mcp_max_connections() -> u32 {
    DEFAULT_MCP_MAX_CONNECTIONS
}

/// Local MCP access for other programs on this computer. Only the host's
/// dedicated commands change it, so a generic settings save can never open or
/// close the endpoint or alter MCP scope without host coordination.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct McpSettings {
    /// Off until the user turns it on.
    pub enabled: bool,
    /// Lets connected MCP clients move mail to Trash (never permanent delete).
    /// Off until the user explicitly turns it on in Settings.
    pub allow_trash: bool,
    /// Lets connected MCP clients request sanitized HTML bodies via
    /// `mailx_mail_read` (`includeHtml: true`). Off until explicitly confirmed.
    pub read_html: bool,
    /// Maximum simultaneous authenticated local MCP sessions (4..=64, default 32).
    #[serde(default = "default_mcp_max_connections")]
    pub max_connections: u32,
    /// Account IDs excluded from MCP access. Newly added accounts not listed
    /// here remain accessible by default.
    #[serde(default)]
    pub excluded_accounts: Vec<String>,
}

impl Default for McpSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            allow_trash: false,
            read_html: false,
            max_connections: DEFAULT_MCP_MAX_CONNECTIONS,
            excluded_accounts: Vec::new(),
        }
    }
}

impl McpSettings {
    fn sanitized(self) -> Self {
        let max_connections = if self.max_connections == 0 {
            DEFAULT_MCP_MAX_CONNECTIONS
        } else {
            self.max_connections
                .clamp(MIN_MCP_MAX_CONNECTIONS, MAX_MCP_MAX_CONNECTIONS)
        };
        let mut seen = std::collections::HashSet::new();
        let mut excluded_accounts = Vec::new();
        for raw in self.excluded_accounts {
            let trimmed = raw.trim();
            if trimmed.is_empty()
                || trimmed.chars().count() > MAX_ACCOUNT_ID_CHARS
                || trimmed.chars().any(char::is_control)
            {
                continue;
            }
            if seen.insert(trimmed.to_owned()) {
                excluded_accounts.push(trimmed.to_owned());
                if excluded_accounts.len() >= MAX_MCP_EXCLUDED_ACCOUNTS {
                    break;
                }
            }
        }
        Self {
            enabled: self.enabled,
            allow_trash: self.allow_trash,
            read_html: self.read_html,
            max_connections,
            excluded_accounts,
        }
    }

    fn normalized(self) -> Result<Self, AppError> {
        if !(MIN_MCP_MAX_CONNECTIONS..=MAX_MCP_MAX_CONNECTIONS).contains(&self.max_connections) {
            return Err(AppError::validation("mcp.maxConnections"));
        }
        let mut seen = std::collections::HashSet::new();
        let mut excluded_accounts = Vec::new();
        if self.excluded_accounts.len() > MAX_MCP_EXCLUDED_ACCOUNTS {
            return Err(AppError::validation("mcp.excludedAccounts"));
        }
        for raw in self.excluded_accounts {
            let trimmed = raw.trim();
            if trimmed.is_empty()
                || trimmed.chars().count() > MAX_ACCOUNT_ID_CHARS
                || trimmed.chars().any(char::is_control)
            {
                return Err(AppError::validation("mcp.excludedAccounts"));
            }
            if seen.insert(trimmed.to_owned()) {
                excluded_accounts.push(trimmed.to_owned());
            }
        }
        Ok(Self {
            enabled: self.enabled,
            allow_trash: self.allow_trash,
            read_html: self.read_html,
            max_connections: self.max_connections,
            excluded_accounts,
        })
    }
}

impl ComposeSettings {
    /// Trimmed account id; `None` for input that is not one.
    fn normalized_account(&self) -> Option<String> {
        let id = self.default_account_id.trim();
        (id.chars().count() <= MAX_ACCOUNT_ID_CHARS && !id.chars().any(char::is_control))
            .then(|| id.to_owned())
    }
}

/// What closing the main window does on platforms with a notification area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum CloseBehavior {
    #[default]
    Ask,
    Background,
    Quit,
}

/// Preferred host for desktop update checks and downloads; the other acts as fallback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum UpdateSource {
    #[default]
    Github,
    Cnb,
}

/// The view the main window opens with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum StartupView {
    Inbox,
    #[default]
    Now,
}

/// Language preference is validated on input; a string lets field validation
/// report `general.language` rather than a generic deserialization error.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct GeneralSettings {
    #[ts(type = "LanguagePreference")]
    #[serde(deserialize_with = "deserialize_language")]
    pub language: String,
    /// Download new versions automatically and install on a normal application
    /// exit. Update checks always run; the desktop never restarts by itself.
    pub auto_update: bool,
    /// Preferred host for desktop update checks and downloads (`github` by
    /// default, or `cnb` mirror); the other source acts as fallback.
    pub update_source: UpdateSource,
    /// Ask until the user chooses whether closing should keep MailX running.
    /// The desktop host applies platform and tray availability constraints.
    pub close_behavior: CloseBehavior,
    /// Destroy the main window WebView when closing to background (or during
    /// silent login startup) to release UI memory; keep only the Rust core.
    pub release_ui_in_background: bool,
    /// Linux 桌面端启动时选择兼容渲染路径，仅保存在本机。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub linux_graphics_compatibility: bool,
    /// Optional macOS menu bar shortcut.
    pub show_menu_bar_icon: bool,
    /// Show the configured unread badge count next to the macOS menu bar icon even while the Dock icon remains visible.
    pub show_menu_bar_unread_count: bool,
    pub hide_dock_in_background: bool,
    /// Hide the main window only on a registered desktop login launch. The
    /// desktop host still requires an available Dock/tray recovery entry.
    pub silent_start: bool,
    /// Single-key mail shortcuts in the main window (`j`, `e`, `s`, ...).
    /// Modifier shortcuts such as Cmd/Ctrl+N stay on regardless.
    pub single_key_shortcuts: bool,
    /// The view shown when the main window starts: the Now page (the default,
    /// also for files written before the setting existed) or the unified inbox
    /// (now-page.md section 2).
    pub startup_view: StartupView,
    /// Host-chosen default folder for saving attachments. Ignored by general
    /// settings patches and only updated through the native folder picker.
    pub download_directory: Option<String>,
    /// Prompt with the system save dialog before saving an attachment. When
    /// false and `download_directory` is set, attachments save directly there.
    pub ask_download_location: bool,
}

/// How often MailX checks each account for new mail and flag updates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum SyncInterval {
    Seconds30,
    #[default]
    Minute1,
    Minutes3,
    Minutes5,
    Minutes15,
    Manual,
    /// Retained until validation or sanitization runs.
    #[doc(hidden)]
    #[ts(skip)]
    #[serde(skip_serializing)]
    Invalid,
}

impl SyncInterval {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Seconds30 => "seconds30",
            Self::Minute1 | Self::Invalid => "minute1",
            Self::Minutes3 => "minutes3",
            Self::Minutes5 => "minutes5",
            Self::Minutes15 => "minutes15",
            Self::Manual => "manual",
        }
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "seconds30" => Some(Self::Seconds30),
            "minute1" => Some(Self::Minute1),
            "minutes3" => Some(Self::Minutes3),
            "minutes5" => Some(Self::Minutes5),
            "minutes15" => Some(Self::Minutes15),
            "manual" => Some(Self::Manual),
            _ => None,
        }
    }

    pub fn is_manual(self) -> bool {
        matches!(self, Self::Manual)
    }

    pub fn poll_duration(self) -> Option<std::time::Duration> {
        use std::time::Duration;
        match self {
            Self::Seconds30 => Some(Duration::from_secs(30)),
            Self::Minute1 | Self::Invalid => Some(Duration::from_secs(60)),
            Self::Minutes3 => Some(Duration::from_secs(3 * 60)),
            Self::Minutes5 => Some(Duration::from_secs(5 * 60)),
            Self::Minutes15 => Some(Duration::from_secs(15 * 60)),
            Self::Manual => None,
        }
    }
}

impl<'de> Deserialize<'de> for SyncInterval {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::String(value) if value == "seconds30" => Self::Seconds30,
            serde_json::Value::String(value) if value == "minute1" => Self::Minute1,
            serde_json::Value::String(value) if value == "minutes3" => Self::Minutes3,
            serde_json::Value::String(value) if value == "minutes5" => Self::Minutes5,
            serde_json::Value::String(value) if value == "minutes15" => Self::Minutes15,
            serde_json::Value::String(value) if value == "manual" => Self::Manual,
            _ => Self::Invalid,
        })
    }
}

/// How far back in time each account's folders are synchronized.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum SyncWindow {
    #[default]
    Days30,
    Days90,
    Year1,
    All,
    /// Retained until validation or sanitization runs.
    #[doc(hidden)]
    #[ts(skip)]
    #[serde(skip_serializing)]
    Invalid,
}

impl SyncWindow {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Days30 | Self::Invalid => "days30",
            Self::Days90 => "days90",
            Self::Year1 => "year1",
            Self::All => "all",
        }
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "days30" => Some(Self::Days30),
            "days90" => Some(Self::Days90),
            "year1" => Some(Self::Year1),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    pub fn target_date(self, today: chrono::NaiveDate) -> Option<chrono::NaiveDate> {
        match self {
            Self::Days30 | Self::Invalid => Some(today - chrono::Duration::days(30)),
            Self::Days90 => Some(today - chrono::Duration::days(90)),
            Self::Year1 => Some(today - chrono::Duration::days(365)),
            Self::All => None,
        }
    }
}

impl<'de> Deserialize<'de> for SyncWindow {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::String(value) if value == "days30" => Self::Days30,
            serde_json::Value::String(value) if value == "days90" => Self::Days90,
            serde_json::Value::String(value) if value == "year1" => Self::Year1,
            serde_json::Value::String(value) if value == "all" => Self::All,
            _ => Self::Invalid,
        })
    }
}

/// Global background full-message offline download window across regular remote folders.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum OfflineWindow {
    #[default]
    Off,
    Days7,
    Days30,
    Days90,
    Year1,
    All,
    #[serde(skip)]
    #[ts(skip)]
    Invalid,
}

impl OfflineWindow {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Off | Self::Invalid => "off",
            Self::Days7 => "days7",
            Self::Days30 => "days30",
            Self::Days90 => "days90",
            Self::Year1 => "year1",
            Self::All => "all",
        }
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "off" => Some(Self::Off),
            "days7" => Some(Self::Days7),
            "days30" => Some(Self::Days30),
            "days90" => Some(Self::Days90),
            "year1" => Some(Self::Year1),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    pub fn is_enabled(self) -> bool {
        !matches!(self, Self::Off | Self::Invalid)
    }

    /// Returns `None` when disabled, `Some(None)` for `All`, or `Some(Some(utc_rfc3339_millis))`.
    pub fn cutoff_rfc3339(self, now: chrono::DateTime<chrono::Utc>) -> Option<Option<String>> {
        let days = match self {
            Self::Off | Self::Invalid => return None,
            Self::Days7 => 7,
            Self::Days30 => 30,
            Self::Days90 => 90,
            Self::Year1 => 365,
            Self::All => return Some(None),
        };
        Some(Some(
            (now - chrono::Duration::days(days))
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        ))
    }

    pub fn exceeds_sync_window(self, sync: SyncWindow) -> bool {
        let offline_rank = match self {
            Self::Off | Self::Invalid => return false,
            Self::Days7 => 1,
            Self::Days30 => 2,
            Self::Days90 => 3,
            Self::Year1 => 4,
            Self::All => 5,
        };
        let sync_rank = match sync {
            SyncWindow::Days30 | SyncWindow::Invalid => 2,
            SyncWindow::Days90 => 3,
            SyncWindow::Year1 => 4,
            SyncWindow::All => 5,
        };
        offline_rank > sync_rank
    }
}

impl<'de> Deserialize<'de> for OfflineWindow {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::String(value) if value == "off" => Self::Off,
            serde_json::Value::String(value) if value == "days7" => Self::Days7,
            serde_json::Value::String(value) if value == "days30" => Self::Days30,
            serde_json::Value::String(value) if value == "days90" => Self::Days90,
            serde_json::Value::String(value) if value == "year1" => Self::Year1,
            serde_json::Value::String(value) if value == "all" => Self::All,
            _ => Self::Invalid,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum SwipeAction {
    None,
    Read,
    Archive,
    Snooze,
    SetAside,
    Delete,
    Star,
    Summary,
    AiTranslate,
}

/// Inbox list presentation mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum InboxView {
    /// Fold secondary categories into summary rows beneath main-list mail.
    #[default]
    Focused,
    /// Show a horizontal category tab bar at the top of Inbox for direct bucket switching.
    Split,
    /// Show every inbox message in a single chronological list.
    Simple,
}

/// How archiving an inbox message behaves by default or for a specific account.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ArchiveMode {
    /// Hide from Inbox on this device only (`message_archives`); never moves mail on the server.
    #[default]
    Local,
    /// Move out of `INBOX` into the account's server Archive folder (or Gmail `All Mail`)
    /// when available, falling back to `Local` for accounts without a server archive folder.
    Server,
    #[serde(skip)]
    #[ts(skip)]
    Invalid,
}

impl<'de> Deserialize<'de> for ArchiveMode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::String(value) => match value.as_str() {
                "local" => Self::Local,
                "server" => Self::Server,
                _ => Self::Invalid,
            },
            _ => Self::Invalid,
        })
    }
}

/// Live archive-mode policy shared between `MailxCore` and `AccountService`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ArchivePolicy {
    pub default_mode: ArchiveMode,
    pub account_modes: std::collections::BTreeMap<String, ArchiveMode>,
}

impl ArchivePolicy {
    pub(crate) fn from_parts(
        default_mode: ArchiveMode,
        account_modes: std::collections::BTreeMap<String, ArchiveMode>,
    ) -> Self {
        let mut normalized = std::collections::BTreeMap::new();
        for (key, mode) in account_modes {
            if let Ok(uuid) = Uuid::parse_str(key.trim()) {
                let effective = match mode {
                    ArchiveMode::Server => ArchiveMode::Server,
                    ArchiveMode::Local | ArchiveMode::Invalid => ArchiveMode::Local,
                };
                normalized.insert(uuid.to_string(), effective);
            }
        }
        Self {
            default_mode: match default_mode {
                ArchiveMode::Server => ArchiveMode::Server,
                ArchiveMode::Local | ArchiveMode::Invalid => ArchiveMode::Local,
            },
            account_modes: normalized,
        }
    }

    pub(crate) fn from_mail_settings(mail: &MailSettings) -> Self {
        Self::from_parts(mail.archive_mode, mail.account_archive_modes.clone())
    }

    pub(crate) fn mode_for(&self, account_id: &str) -> ArchiveMode {
        let key = Uuid::parse_str(account_id.trim())
            .map(|u| u.to_string())
            .unwrap_or_else(|_| account_id.trim().to_ascii_lowercase());
        match self
            .account_modes
            .get(&key)
            .copied()
            .unwrap_or(self.default_mode)
        {
            ArchiveMode::Server => ArchiveMode::Server,
            ArchiveMode::Local | ArchiveMode::Invalid => ArchiveMode::Local,
        }
    }
}

const MAX_ACCOUNT_ARCHIVE_MODES: usize = 128;

/// Allowed delays (in seconds) before automatically marking an opened unread
/// message as read when `MailSettings::auto_mark_as_read` is enabled.
pub const AUTO_MARK_AS_READ_DELAY_SECONDS: [u32; 5] = [0, 1, 2, 3, 5];

/// Optional mail-workflow enhancements, independent of notification delivery.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct MailSettings {
    /// Background full-message offline download window across regular remote folders.
    #[serde(default)]
    #[ts(as = "Option<OfflineWindow>", optional)]
    pub offline_window: OfflineWindow,
    /// Copy newly arrived, unambiguous verification codes to the system clipboard.
    /// Independent of notification delivery; never cleans up the email.
    pub auto_copy_verification_codes: bool,
    /// After a dedicated verification-code copy succeeds, mark that email as read.
    pub mark_verification_mail_read_after_copy: bool,
    /// After a dedicated verification-code copy succeeds, move that email to
    /// the account's Trash. Never authorizes a permanent deletion.
    pub trash_verification_mail_after_copy: bool,
    /// Global default synchronization history depth; individual accounts may override.
    pub sync_window: SyncWindow,
    /// Global default mail check frequency; individual accounts may override.
    #[serde(default)]
    #[ts(as = "Option<SyncInterval>", optional)]
    pub sync_interval: SyncInterval,
    /// Highlight detected dates and high-signal action phrases in the reader body.
    pub detect_action_items: bool,
    /// Show the reply / reply all / forward strip at the bottom of a message card in the reader.
    pub quick_reply_bar: bool,
    /// Action for a left swipe on a message in the mail list. Defaults to archive.
    pub swipe_left: SwipeAction,
    /// Action for a right swipe on a message in the mail list. Defaults to toggling read status.
    pub swipe_right: SwipeAction,
    /// Automatically mark unread messages as read when opened in the reader.
    pub auto_mark_as_read: bool,
    /// Seconds to wait after opening an unread message before automatically marking
    /// it as read (`0`, `1`, `2`, `3`, or `5`), when `auto_mark_as_read` is enabled.
    #[serde(default)]
    #[ts(as = "Option<u32>", optional)]
    pub auto_mark_as_read_delay_seconds: u32,
    /// Automatically mark unread messages as read when archived locally or moved to Trash.
    pub mark_read_on_archive_or_delete: bool,
    /// Global default archive behavior (`local` for zero-surprise upgrade compatibility;
    /// `server` to move mail into the account's server Archive folder / Gmail All Mail).
    #[serde(default)]
    #[ts(as = "Option<ArchiveMode>", optional)]
    pub archive_mode: ArchiveMode,
    /// Per-account archive mode overrides keyed by canonical lowercase account UUID.
    /// Accounts omitted from this map inherit `archive_mode`.
    #[serde(default)]
    #[ts(
        as = "Option<std::collections::BTreeMap<String, ArchiveMode>>",
        optional
    )]
    pub account_archive_modes: std::collections::BTreeMap<String, ArchiveMode>,
    /// Inbox list presentation mode (`focused`, `simple`).
    #[serde(default)]
    #[ts(as = "Option<InboxView>", optional)]
    pub inbox_view: InboxView,
    /// How conversation threading handles replies whose normalized base subject changed.
    #[serde(default)]
    #[ts(as = "Option<SubjectChangeThreading>", optional)]
    pub subject_change_threading: SubjectChangeThreading,
    /// How deleting a conversation outside Sent handles Sent messages in that thread.
    #[serde(default)]
    #[ts(as = "Option<ConversationDeleteSentPolicy>", optional)]
    pub conversation_delete_sent: ConversationDeleteSentPolicy,
    /// Exclude folded non-main-list categories from Inbox folder unread counts and badge.
    #[ts(as = "Option<bool>", optional)]
    pub unread_counts_main_list_only: bool,
    /// Resurface overdue Watch-for-Reply sent messages at the top of Inbox.
    #[serde(default = "default_setting_true")]
    #[ts(as = "Option<bool>", optional)]
    pub resurface_overdue_watch_in_inbox: bool,
    /// Automatically collapse messages from any non-exempt sender with two or
    /// more matching messages into one row in Inbox and custom folders.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub auto_group_senders: bool,
}

impl Default for MailSettings {
    fn default() -> Self {
        Self {
            offline_window: OfflineWindow::default(),
            auto_copy_verification_codes: false,
            mark_verification_mail_read_after_copy: false,
            trash_verification_mail_after_copy: false,
            sync_window: SyncWindow::default(),
            sync_interval: SyncInterval::default(),
            detect_action_items: true,
            quick_reply_bar: true,
            swipe_left: SwipeAction::Archive,
            swipe_right: SwipeAction::Read,
            auto_mark_as_read: true,
            auto_mark_as_read_delay_seconds: 0,
            mark_read_on_archive_or_delete: false,
            archive_mode: ArchiveMode::default(),
            account_archive_modes: std::collections::BTreeMap::new(),
            inbox_view: InboxView::default(),
            subject_change_threading: SubjectChangeThreading::default(),
            conversation_delete_sent: ConversationDeleteSentPolicy::default(),
            unread_counts_main_list_only: false,
            resurface_overdue_watch_in_inbox: true,
            auto_group_senders: false,
        }
    }
}

impl MailSettings {
    /// Returns the effective archive mode for `account_id`, falling back to `archive_mode`.
    pub fn effective_archive_mode(&self, account_id: &str) -> ArchiveMode {
        ArchivePolicy::from_mail_settings(self).mode_for(account_id)
    }

    fn normalized_account_archive_modes(
        &self,
    ) -> Option<std::collections::BTreeMap<String, ArchiveMode>> {
        if self.account_archive_modes.len() > MAX_ACCOUNT_ARCHIVE_MODES {
            return None;
        }
        let mut normalized = std::collections::BTreeMap::new();
        for (raw_key, &mode) in &self.account_archive_modes {
            if mode == ArchiveMode::Invalid {
                return None;
            }
            let uuid = Uuid::parse_str(raw_key.trim()).ok()?;
            let key = uuid.to_string();
            if normalized.insert(key, mode).is_some() {
                return None;
            }
        }
        Some(normalized)
    }

    fn sanitized_account_archive_modes(&self) -> std::collections::BTreeMap<String, ArchiveMode> {
        let mut sanitized = std::collections::BTreeMap::new();
        for (raw_key, &mode) in &self.account_archive_modes {
            if sanitized.len() >= MAX_ACCOUNT_ARCHIVE_MODES {
                break;
            }
            if mode == ArchiveMode::Invalid {
                continue;
            }
            if let Ok(uuid) = Uuid::parse_str(raw_key.trim()) {
                sanitized.entry(uuid.to_string()).or_insert(mode);
            }
        }
        sanitized
    }
}

fn deserialize_language<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    // Keep malformed values in the normal field-validation path so IPC gets a
    // useful field name without echoing any of the original input.
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value.as_str().unwrap_or_default().to_owned())
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            language: "system".into(),
            auto_update: true,
            update_source: UpdateSource::Github,
            close_behavior: CloseBehavior::Ask,
            release_ui_in_background: false,
            linux_graphics_compatibility: false,
            show_menu_bar_icon: true,
            show_menu_bar_unread_count: true,
            hide_dock_in_background: false,
            silent_start: false,
            single_key_shortcuts: true,
            startup_view: StartupView::Now,
            download_directory: None,
            ask_download_location: true,
        }
    }
}

fn normalize_download_directory(value: Option<String>) -> Option<String> {
    let path = value?;
    if path.trim().is_empty() || path.contains('\0') {
        return None;
    }
    if !Path::new(&path).is_absolute() {
        return None;
    }
    Some(path)
}

pub(crate) fn valid_language(value: &str) -> bool {
    matches!(value, "system" | "zh-CN" | "en" | "zh-TW" | "ja")
}

/// Section updates merge under the store lock so simultaneous saves cannot
/// overwrite another settings page with a stale frontend snapshot.
#[derive(Clone, Debug, Default, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsPatch {
    #[ts(optional)]
    pub general: Option<GeneralSettings>,
    #[ts(optional)]
    pub mail: Option<MailSettings>,
    #[ts(optional)]
    pub appearance: Option<AppearanceSettings>,
    #[ts(optional)]
    pub security: Option<SecuritySettings>,
    #[ts(optional)]
    pub layout: Option<LayoutSettingsPatch>,
    #[ts(optional)]
    pub notifications: Option<NotificationSettings>,
    #[ts(optional)]
    pub badge: Option<BadgeSettings>,
    #[ts(optional)]
    pub compose: Option<ComposeSettings>,
    #[ts(optional)]
    pub translation: Option<TranslationSettings>,
    #[ts(optional)]
    pub assistant: Option<AssistantSettings>,
    #[ts(optional)]
    pub now: Option<NowSettings>,
    #[ts(optional)]
    pub profiles: Option<ProfilesSettingsPatch>,
    #[ts(optional)]
    pub network: Option<NetworkSettings>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub general: GeneralSettings,
    pub network: NetworkSettings,
    pub mail: MailSettings,
    pub appearance: AppearanceSettings,
    pub security: SecuritySettings,
    pub layout: LayoutSettings,
    pub notifications: NotificationSettings,
    pub badge: BadgeSettings,
    pub compose: ComposeSettings,
    pub mcp: McpSettings,
    pub translation: TranslationSettings,
    pub assistant: AssistantSettings,
    pub now: NowSettings,
    pub profiles: ProfilesSettings,
    /// Only the AI commands change it; `SettingsPatch` has no such field. The
    /// interface reads it through `ai_state`, so it is not part of the
    /// generated settings type.
    #[ts(skip)]
    pub ai: AiSettings,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SettingsSnapshot {
    pub settings: AppSettings,
    /// False until a settings file exists on disk.
    pub stored: bool,
    /// The previous file could not be used and was moved to `settings.json.bak`.
    pub recovered: bool,
    pub effective_locale: SupportedLocale,
    /// Monotonic within this settings-store lifetime; never persisted.
    #[ts(type = "number")]
    pub revision: u64,
}

/// Result of cleaning up preference references to a deleted account.
#[derive(Clone, Debug)]
pub struct RemovedAccountPreferences {
    pub snapshot: SettingsSnapshot,
    pub profiles_changed: bool,
    pub archive_modes_changed: bool,
    pub account_order_changed: bool,
    pub account_groups_changed: bool,
}

#[derive(Clone, Copy, Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SettingsChanged {
    #[ts(type = "number")]
    pub revision: u64,
}

#[derive(Serialize, Deserialize)]
struct SettingsFile {
    version: u32,
    #[serde(default)]
    settings: AppSettings,
}

#[derive(Serialize)]
struct SettingsFileRef<'a> {
    version: u32,
    settings: &'a AppSettings,
}

impl AppSettings {
    /// Validates client input and returns its canonical form.
    pub fn normalized(self) -> Result<Self, AppError> {
        if !valid_language(&self.general.language) {
            return Err(AppError::validation("general.language"));
        }
        if self.mail.sync_window == SyncWindow::Invalid {
            return Err(AppError::validation("mail.syncWindow"));
        }
        if self.mail.sync_interval == SyncInterval::Invalid {
            return Err(AppError::validation("mail.syncInterval"));
        }
        if self.mail.offline_window == OfflineWindow::Invalid {
            return Err(AppError::validation("mail.offlineWindow"));
        }
        if self.mail.subject_change_threading == SubjectChangeThreading::Invalid {
            return Err(AppError::validation("mail.subjectChangeThreading"));
        }
        if self.mail.conversation_delete_sent == ConversationDeleteSentPolicy::Invalid {
            return Err(AppError::validation("mail.conversationDeleteSent"));
        }
        if !AUTO_MARK_AS_READ_DELAY_SECONDS.contains(&self.mail.auto_mark_as_read_delay_seconds) {
            return Err(AppError::validation("mail.autoMarkAsReadDelaySeconds"));
        }
        if self.mail.archive_mode == ArchiveMode::Invalid {
            return Err(AppError::validation("mail.archiveMode"));
        }
        let account_archive_modes = self
            .mail
            .normalized_account_archive_modes()
            .ok_or_else(|| AppError::validation("mail.accountArchiveModes"))?;
        let mail = MailSettings {
            account_archive_modes,
            ..self.mail
        };
        let appearance = self.appearance;
        if !(INTERFACE_FONT_SIZE_MIN..=INTERFACE_FONT_SIZE_MAX)
            .contains(&appearance.interface_font_size)
        {
            return Err(AppError::validation("appearance.interfaceFontSize"));
        }
        if !(MAIL_FONT_SIZE_MIN..=MAIL_FONT_SIZE_MAX).contains(&appearance.mail_font_size) {
            return Err(AppError::validation("appearance.mailFontSize"));
        }
        if appearance.attachment_position == AttachmentPosition::Invalid {
            return Err(AppError::validation("appearance.attachmentPosition"));
        }
        if appearance.app_icon == AppIcon::Invalid {
            return Err(AppError::validation("appearance.appIcon"));
        }
        if appearance.conversation_mode == ConversationMode::Invalid {
            return Err(AppError::validation("appearance.conversationMode"));
        }
        if appearance.thread_order == ThreadOrder::Invalid {
            return Err(AppError::validation("appearance.threadOrder"));
        }
        if appearance.thread_expand == ThreadExpand::Invalid {
            return Err(AppError::validation("appearance.threadExpand"));
        }
        if appearance.fold_quoted_replies == QuoteFoldMode::Invalid {
            return Err(AppError::validation("appearance.foldQuotedReplies"));
        }
        if appearance.sidebar_motion == SidebarMotion::Invalid {
            return Err(AppError::validation("appearance.sidebarMotion"));
        }
        if appearance.sidebar_folder_style == SidebarFolderStyle::Invalid {
            return Err(AppError::validation("appearance.sidebarFolderStyle"));
        }
        if appearance.tag_indicator == TagIndicatorStyle::Invalid {
            return Err(AppError::validation("appearance.tagIndicator"));
        }
        if !(NAV_WIDTH_MIN..=NAV_WIDTH_MAX).contains(&self.layout.nav_width) {
            return Err(AppError::validation("layout.navWidth"));
        }
        if !(LIST_WIDTH_MIN..=LIST_WIDTH_MAX).contains(&self.layout.list_width) {
            return Err(AppError::validation("layout.listWidth"));
        }
        if self.layout.reading_mode == ReadingMode::Invalid {
            return Err(AppError::validation("layout.readingMode"));
        }
        if !(ASSISTANT_WIDTH_MIN..=ASSISTANT_WIDTH_MAX).contains(&self.layout.assistant_width) {
            return Err(AppError::validation("layout.assistantWidth"));
        }
        if !(CONTACTS_LIST_WIDTH_MIN..=CONTACTS_LIST_WIDTH_MAX)
            .contains(&self.layout.contacts_list_width)
        {
            return Err(AppError::validation("layout.contactsListWidth"));
        }
        let account_order = self
            .layout
            .normalized_order()
            .ok_or_else(|| AppError::validation("layout.accountOrder"))?;
        let account_groups = self
            .layout
            .normalized_account_groups()
            .ok_or_else(|| AppError::validation("layout.accountGroups"))?;
        let account_tree_order = self
            .layout
            .normalized_account_tree_order(&account_groups)
            .ok_or_else(|| AppError::validation("layout.accountTreeOrder"))?;
        let layout = LayoutSettings {
            account_order,
            account_groups,
            account_tree_order,
            sidebar: self.layout.sidebar.normalized(),
            ..self.layout
        };
        let scope = self.notifications.scope;
        let notifications = NotificationSettings {
            muted_accounts: self
                .notifications
                .normalized_muted()
                .ok_or_else(|| AppError::validation("notifications.mutedAccounts"))?,
            muted_senders: self
                .notifications
                .normalized_muted_senders()
                .ok_or_else(|| AppError::validation("notifications.mutedSenders"))?,
            scope,
            priority_only: scope == NotificationScope::PriorityOnly,
            actions: self.notifications.normalized_actions(),
            ..self.notifications
        };
        let badge = BadgeSettings {
            excluded_accounts: self
                .badge
                .normalized_excluded()
                .ok_or_else(|| AppError::validation("badge.excludedAccounts"))?,
            ..self.badge
        };
        if !UNDO_SEND_SECONDS.contains(&self.compose.undo_send_seconds) {
            return Err(AppError::validation("compose.undoSendSeconds"));
        }
        if self.compose.open_mode == ComposeOpenMode::Invalid {
            return Err(AppError::validation("compose.openMode"));
        }
        let compose = ComposeSettings {
            default_account_id: self
                .compose
                .normalized_account()
                .ok_or_else(|| AppError::validation("compose.defaultAccountId"))?,
            ..self.compose
        };
        Ok(Self {
            general: self.general,
            network: self.network.normalized()?,
            mail,
            security: self.security.normalized()?,
            layout,
            notifications,
            badge,
            compose,
            mcp: self.mcp.normalized()?,
            now: self.now.normalized(),
            profiles: self.profiles.normalized()?,
            translation: self.translation.normalized()?,
            assistant: self.assistant.normalized()?,
            ai: self.ai.normalized()?,
            appearance: AppearanceSettings {
                accent_color: normalize_accent_color(&appearance.accent_color)
                    .ok_or_else(|| AppError::validation("appearance.accentColor"))?,
                interface_font: normalize_font_families(&appearance.interface_font)
                    .ok_or_else(|| AppError::validation("appearance.interfaceFont"))?,
                mail_font: normalize_font_families(&appearance.mail_font)
                    .ok_or_else(|| AppError::validation("appearance.mailFont"))?,
                ..appearance
            },
        })
    }

    /// Hand-edited files fall back per field instead of discarding everything.
    fn sanitized(self) -> Self {
        let defaults = AppearanceSettings::default();
        let appearance = self.appearance;
        let scope = self.notifications.scope;
        let notifications = NotificationSettings {
            muted_accounts: self.notifications.normalized_muted().unwrap_or_default(),
            muted_senders: self.notifications.sanitized_muted_senders(),
            scope,
            priority_only: scope == NotificationScope::PriorityOnly,
            actions: self.notifications.normalized_actions(),
            ..self.notifications
        };
        let badge = BadgeSettings {
            excluded_accounts: self.badge.normalized_excluded().unwrap_or_default(),
            ..self.badge
        };
        let compose = ComposeSettings {
            default_account_id: self.compose.normalized_account().unwrap_or_default(),
            undo_send_seconds: if UNDO_SEND_SECONDS.contains(&self.compose.undo_send_seconds) {
                self.compose.undo_send_seconds
            } else {
                0
            },
            open_mode: match self.compose.open_mode {
                ComposeOpenMode::Invalid => ComposeOpenMode::Window,
                mode => mode,
            },
            auto_save_contacts: self.compose.auto_save_contacts,
            auto_save_contacts_prompt_dismissed: self.compose.auto_save_contacts_prompt_dismissed,
            collapse_header: self.compose.collapse_header,
            signature_divider: self.compose.signature_divider,
        };
        Self {
            network: self.network.sanitized(),
            mail: MailSettings {
                sync_window: match self.mail.sync_window {
                    SyncWindow::Invalid => SyncWindow::Days30,
                    window => window,
                },
                sync_interval: match self.mail.sync_interval {
                    SyncInterval::Invalid => SyncInterval::Minute1,
                    interval => interval,
                },
                offline_window: match self.mail.offline_window {
                    OfflineWindow::Invalid => OfflineWindow::Off,
                    window => window,
                },
                subject_change_threading: match self.mail.subject_change_threading {
                    SubjectChangeThreading::Invalid => SubjectChangeThreading::default(),
                    policy => policy,
                },
                conversation_delete_sent: match self.mail.conversation_delete_sent {
                    ConversationDeleteSentPolicy::Invalid => {
                        ConversationDeleteSentPolicy::default()
                    }
                    policy => policy,
                },
                auto_mark_as_read_delay_seconds: if AUTO_MARK_AS_READ_DELAY_SECONDS
                    .contains(&self.mail.auto_mark_as_read_delay_seconds)
                {
                    self.mail.auto_mark_as_read_delay_seconds
                } else {
                    0
                },
                archive_mode: match self.mail.archive_mode {
                    ArchiveMode::Invalid => ArchiveMode::default(),
                    mode => mode,
                },
                account_archive_modes: self.mail.sanitized_account_archive_modes(),
                ..self.mail
            },
            general: if valid_language(&self.general.language) {
                GeneralSettings {
                    download_directory: normalize_download_directory(
                        self.general.download_directory,
                    ),
                    ..self.general
                }
            } else {
                GeneralSettings {
                    language: GeneralSettings::default().language,
                    download_directory: normalize_download_directory(
                        self.general.download_directory,
                    ),
                    ..self.general
                }
            },
            security: self.security.sanitized(),
            notifications,
            badge,
            compose,
            mcp: self.mcp.sanitized(),
            now: self.now.normalized(),
            profiles: self.profiles.normalized().unwrap_or_default(),
            translation: self.translation.sanitized(),
            assistant: self.assistant.sanitized(),
            ai: self.ai.sanitized(),
            layout: {
                let account_groups = self.layout.sanitized_account_groups();
                let account_tree_order = self.layout.sanitized_account_tree_order(&account_groups);
                LayoutSettings {
                    nav_width: self.layout.nav_width.clamp(NAV_WIDTH_MIN, NAV_WIDTH_MAX),
                    nav_collapsed: self.layout.nav_collapsed,
                    list_width: self.layout.list_width.clamp(LIST_WIDTH_MIN, LIST_WIDTH_MAX),
                    reader_collapsed: self.layout.reader_collapsed,
                    reading_mode: match self.layout.reading_mode {
                        ReadingMode::Invalid => ReadingMode::default(),
                        mode => mode,
                    },
                    assistant_width: self
                        .layout
                        .assistant_width
                        .clamp(ASSISTANT_WIDTH_MIN, ASSISTANT_WIDTH_MAX),
                    contacts_list_width: self
                        .layout
                        .contacts_list_width
                        .clamp(CONTACTS_LIST_WIDTH_MIN, CONTACTS_LIST_WIDTH_MAX),
                    context_inspector_open: self.layout.context_inspector_open,
                    account_order: self.layout.normalized_order().unwrap_or_default(),
                    account_groups,
                    account_tree_order,
                    sidebar: self.layout.sidebar.normalized(),
                }
            },
            appearance: AppearanceSettings {
                accent_color: normalize_accent_color(&appearance.accent_color)
                    .unwrap_or(defaults.accent_color),
                interface_font: normalize_font_families(&appearance.interface_font)
                    .unwrap_or(defaults.interface_font),
                mail_font: normalize_font_families(&appearance.mail_font)
                    .unwrap_or(defaults.mail_font),
                interface_font_size: appearance
                    .interface_font_size
                    .clamp(INTERFACE_FONT_SIZE_MIN, INTERFACE_FONT_SIZE_MAX),
                mail_font_size: appearance
                    .mail_font_size
                    .clamp(MAIL_FONT_SIZE_MIN, MAIL_FONT_SIZE_MAX),
                attachment_position: match appearance.attachment_position {
                    AttachmentPosition::Invalid => AttachmentPosition::default(),
                    position => position,
                },
                app_icon: match appearance.app_icon {
                    AppIcon::Invalid => AppIcon::default(),
                    icon => icon,
                },
                conversation_mode: match appearance.conversation_mode {
                    ConversationMode::Invalid => ConversationMode::default(),
                    mode => mode,
                },
                thread_order: match appearance.thread_order {
                    ThreadOrder::Invalid => ThreadOrder::default(),
                    order => order,
                },
                thread_expand: match appearance.thread_expand {
                    ThreadExpand::Invalid => ThreadExpand::default(),
                    expand => expand,
                },
                fold_quoted_replies: match appearance.fold_quoted_replies {
                    QuoteFoldMode::Invalid => QuoteFoldMode::default(),
                    mode => mode,
                },
                sidebar_motion: match appearance.sidebar_motion {
                    SidebarMotion::Invalid => SidebarMotion::default(),
                    motion => motion,
                },
                sidebar_folder_style: match appearance.sidebar_folder_style {
                    SidebarFolderStyle::Invalid => SidebarFolderStyle::default(),
                    style => style,
                },
                tag_indicator: match appearance.tag_indicator {
                    TagIndicatorStyle::Invalid => TagIndicatorStyle::default(),
                    indicator => indicator,
                },
                ..appearance
            },
        }
    }
}

fn normalize_accent_color(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return Some(String::new());
    }
    let hex = value.strip_prefix('#')?;
    (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| format!("#{}", hex.to_ascii_lowercase()))
}

/// Splits on commas, trims and unquotes each family, and drops empty entries.
/// Characters that could escape a quoted CSS family name are rejected.
fn normalize_font_families(value: &str) -> Option<String> {
    let mut families = Vec::new();
    for raw in value.split(',') {
        let mut family = raw.trim();
        for quote in ['"', '\''] {
            if let Some(inner) = family
                .strip_prefix(quote)
                .and_then(|rest| rest.strip_suffix(quote))
            {
                family = inner.trim();
                break;
            }
        }
        if family.is_empty() {
            continue;
        }
        let unsafe_char = |c: char| c.is_control() || "\"'\\;{}()<>".contains(c);
        if family.chars().count() > MAX_FONT_FAMILY_CHARS || family.chars().any(unsafe_char) {
            return None;
        }
        families.push(family);
    }
    (families.len() <= MAX_FONT_FAMILIES).then(|| families.join(", "))
}

const DEFAULT_MAIL_FONTS: &str = "-apple-system, BlinkMacSystemFont, \"Segoe UI\", \"PingFang SC\", \"Hiragino Sans GB\", \"Microsoft YaHei UI\", \"Microsoft YaHei\", \"Noto Sans CJK SC\", \"Noto Sans SC\", Roboto, \"Helvetica Neue\", Arial, sans-serif";
const GENERIC_FAMILIES: &[&str] = &[
    "serif",
    "sans-serif",
    "monospace",
    "cursive",
    "fantasy",
    "system-ui",
    "math",
    "emoji",
    "fangsong",
    "ui-serif",
    "ui-sans-serif",
    "ui-monospace",
    "ui-rounded",
];

/// Pill-like toggle for a folded quote (`render::fold_quotes`). The marker is
/// hidden for WebKit/Blink and Gecko; hover and keyboard focus are visible.
const QUOTE_FOLD_CSS: &str = concat!(
    "details.mailx-quote{margin:12px 0 0}",
    "details.mailx-quote>summary{display:inline-block;list-style:none;cursor:pointer;user-select:none;",
    "padding:0 12px;border-radius:999px;background:#eceff1;color:#5f6368;font-size:12px;line-height:22px}",
    "details.mailx-quote>summary::-webkit-details-marker{display:none}",
    "details.mailx-quote>summary::before{content:\"\\00b7\\00b7\\00b7  \"}",
    "details.mailx-quote>summary:hover{background:#dde1e4;color:#3c4043}",
    "details.mailx-quote>summary:focus-visible{outline:2px solid #1a73e8;outline-offset:2px}",
    "details.mailx-quote[open]>summary{margin-bottom:12px}",
);

/// Layout-preserving placeholders for locally blocked remote images
/// (`render::bind_resources` / `bind_resources_with_prefix` / `bind_numbered_resources`)
/// and for embedded images that are too large to show.
/// Uses translucent neutral surfaces so both light mode and `DARK_BODY_CSS`
/// inversion remain subtle and readable.
const BLOCKED_IMAGE_CSS: &str = concat!(
    ".mailx-blocked-pixel{display:none!important}",
    ".mailx-blocked-spacer{display:inline-block!important;box-sizing:border-box!important;pointer-events:none!important}",
    ".mailx-blocked-spacer.mailx-blocked-spacer--block{display:block!important}",
    ".mailx-blocked-image{display:inline-flex!important;align-items:center!important;justify-content:center!important;gap:6px!important;",
    "box-sizing:border-box!important;max-width:100%;max-block-size:360px;min-width:0;min-height:0;",
    "padding:4px 10px!important;vertical-align:middle;overflow:hidden!important;border-radius:8px;",
    "background-color:rgba(100,116,139,0.08)!important;border:1px dashed rgba(100,116,139,0.28)!important;",
    "color:#64748b!important;font-family:-apple-system,BlinkMacSystemFont,\"Segoe UI\",system-ui,sans-serif!important;",
    "font-size:12px!important;line-height:1.35!important;font-weight:400!important;font-style:normal!important;letter-spacing:normal!important;",
    "text-decoration:none!important;text-transform:none!important;text-indent:0!important;white-space:normal!important;user-select:none!important}",
    ".mailx-blocked-image.mailx-blocked-image--block{display:flex!important}",
    ".mailx-blocked-image.mailx-blocked-image--unsized{min-width:56px;min-height:36px;padding:8px 12px!important}",
    ".mailx-blocked-image.mailx-blocked-image--tall{flex-direction:column!important;gap:6px!important;padding:12px 16px!important;text-align:center!important}",
    ".mailx-blocked-image.mailx-blocked-image--compact{min-width:0;min-height:0;padding:2px!important;gap:0!important;border-radius:6px}",
    ".mailx-blocked-image.mailx-blocked-image--tiny{padding:0!important;border-radius:3px}",
    ".mailx-blocked-image>.mailx-blocked-image__icon{display:inline-block!important;flex:0 0 auto!important;width:16px!important;height:16px!important;",
    "max-width:100%!important;max-block-size:100%!important;opacity:0.8!important;background-color:currentColor!important;",
    "-webkit-mask:url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' fill='none' stroke='%23000' stroke-width='1.8' stroke-linecap='round' stroke-linejoin='round'%3E%3Cline x1='2' y1='2' x2='22' y2='22'/%3E%3Cpath d='M10.41 10.41a2 2 0 1 1-2.83-2.83'/%3E%3Cline x1='13.5' y1='13.5' x2='6' y2='21'/%3E%3Cline x1='18' y1='12' x2='21' y2='15'/%3E%3Cpath d='M3.59 3.59A1.99 1.99 0 0 0 3 5v14a2 2 0 0 0 2 2h14c.55 0 1.05-.22 1.41-.59'/%3E%3Cpath d='M21 15V5a2 2 0 0 0-2-2H9'/%3E%3C/svg%3E\") no-repeat center/contain!important;",
    "mask:url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' fill='none' stroke='%23000' stroke-width='1.8' stroke-linecap='round' stroke-linejoin='round'%3E%3Cline x1='2' y1='2' x2='22' y2='22'/%3E%3Cpath d='M10.41 10.41a2 2 0 1 1-2.83-2.83'/%3E%3Cline x1='13.5' y1='13.5' x2='6' y2='21'/%3E%3Cline x1='18' y1='12' x2='21' y2='15'/%3E%3Cpath d='M3.59 3.59A1.99 1.99 0 0 0 3 5v14a2 2 0 0 0 2 2h14c.55 0 1.05-.22 1.41-.59'/%3E%3Cpath d='M21 15V5a2 2 0 0 0-2-2H9'/%3E%3C/svg%3E\") no-repeat center/contain!important}",
    ".mailx-blocked-image--tall>.mailx-blocked-image__icon{width:20px!important;height:20px!important}",
    ".mailx-blocked-image--compact>.mailx-blocked-image__icon{width:14px!important;height:14px!important}",
    ".mailx-blocked-image--tiny>.mailx-blocked-image__icon{width:10px!important;height:10px!important}",
    ".mailx-blocked-image>.mailx-blocked-image__alt{display:-webkit-box!important;-webkit-box-orient:vertical!important;-webkit-line-clamp:1!important;",
    "min-width:0!important;max-width:100%!important;overflow:hidden!important;text-overflow:ellipsis!important;overflow-wrap:break-word!important;",
    "color:inherit!important;font-size:12px!important;line-height:16px!important;text-decoration:none!important}",
    ".mailx-blocked-image--tall>.mailx-blocked-image__alt,.mailx-blocked-image--unsized>.mailx-blocked-image__alt{-webkit-line-clamp:2!important}",
    // Embedded images too large to show (`BodySource::explain_oversized_images`)
    // say why, so their text takes as many lines as there is room for, and may
    // be a button that saves the file.
    ".mailx-oversized-image>.mailx-blocked-image__alt{display:block!important;max-block-size:100%!important}",
    ".mailx-oversized-image__save{display:inline-block!important;max-width:100%!important;color:inherit!important;font-size:12px!important;",
    "line-height:16px!important;font-weight:500!important;text-decoration:underline!important;text-underline-offset:2px!important}",
    ".mailx-oversized-image[role=button]{cursor:pointer!important}",
    ".mailx-oversized-image[role=button]:hover{background-color:rgba(100,116,139,0.16)!important}",
    ".mailx-oversized-image[role=button]:focus-visible{outline:2px solid #1a73e8!important;outline-offset:2px!important}",
);

/// Base style for the message document: only what the message itself does not
/// specify. Family names were validated by `normalized`, so quoting is safe.
pub fn mail_body_css(appearance: &AppearanceSettings) -> String {
    let families: Vec<&str> = appearance
        .mail_font
        .split(',')
        .map(str::trim)
        .filter(|family| !family.is_empty() && !family.chars().any(|c| "\"'\\;{}()<>".contains(c)))
        .collect();
    let mut font = if families.is_empty() {
        DEFAULT_MAIL_FONTS.to_owned()
    } else {
        let mut css: Vec<String> = families
            .iter()
            .map(|family| {
                if GENERIC_FAMILIES.contains(&family.to_ascii_lowercase().as_str()) {
                    (*family).to_owned()
                } else {
                    format!("\"{family}\"")
                }
            })
            .collect();
        if !families
            .iter()
            .any(|family| GENERIC_FAMILIES.contains(&family.to_ascii_lowercase().as_str()))
        {
            css.push("sans-serif".into());
        }
        css.join(", ")
    };
    font.insert_str(0, "font-family:");
    let size = appearance
        .mail_font_size
        .clamp(MAIL_FONT_SIZE_MIN, MAIL_FONT_SIZE_MAX);
    let accent = normalize_accent_color(&appearance.accent_color)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "#2563eb".to_owned());
    format!(
        "html{{background:white;color:black;-webkit-font-smoothing:antialiased;-moz-osx-font-smoothing:grayscale}}body{{margin:0;{font};font-size:{size}px;line-height:1.5}}.mailx-page{{display:flow-root;box-sizing:border-box;min-height:100vh;padding:16px;overflow-wrap:break-word}}.mailx-body{{display:flow-root;box-sizing:border-box;min-height:100vh;margin:-16px;padding:16px}}img{{max-width:100%;height:auto}}img.mailx-zoomable{{cursor:zoom-in}}.mailx-detected-action{{color:inherit;text-decoration:underline dashed 1.5px;text-decoration-color:{accent};text-underline-offset:3px;background-color:color-mix(in srgb,{accent} 7%,transparent);padding:0 2px;border-radius:3px;cursor:pointer}}.mailx-detected-action:hover,.mailx-detected-action:focus-visible{{text-decoration-style:solid;background-color:color-mix(in srgb,{accent} 15%,transparent);outline:none}}.mailx-tr{{display:block;margin:0.35em 0 0.2em}}.mailx-tr--quote{{border-left:2px solid color-mix(in srgb,{accent} 55%,transparent);padding-left:8px}}.mailx-tr--dashed{{text-decoration:underline dashed 1px;text-decoration-color:color-mix(in srgb,{accent} 45%,currentColor 15%);text-underline-offset:3px}}.mailx-tr--dashed a{{text-decoration:underline solid}}.mailx-tr--tint{{background-color:color-mix(in srgb,{accent} 7%,transparent);border-radius:4px;padding:3px 8px}}.mailx-tr--plain{{opacity:0.86}}{QUOTE_FOLD_CSS}{BLOCKED_IMAGE_CSS}"
    )
}

struct State {
    settings: AppSettings,
    stored: bool,
    recovered: bool,
    revision: u64,
}

impl State {
    fn snapshot(&self, system_locale: SupportedLocale) -> SettingsSnapshot {
        SettingsSnapshot {
            settings: self.settings.clone(),
            stored: self.stored,
            recovered: self.recovered,
            effective_locale: SupportedLocale::resolve(
                &self.settings.general.language,
                system_locale,
            ),
            revision: self.revision,
        }
    }
}

pub struct SettingsStore {
    directory: PathBuf,
    state: Mutex<State>,
    system_locale: SupportedLocale,
}

fn storage_error() -> AppError {
    AppError::new(ErrorCode::StorageUnavailable)
}

impl SettingsStore {
    /// 图形运行时初始化前只读配置，文件修复与备份仍由正式打开流程负责。
    pub fn startup_general(data_directory: &Path) -> Option<GeneralSettings> {
        let path = data_directory.join(SETTINGS_FILE_NAME);
        let metadata = fs::symlink_metadata(&path).ok()?;
        read_file(&path, &metadata).map(|settings| settings.general)
    }

    /// Loads settings without creating the directory or file. Only I/O errors
    /// other than a missing file fail; unusable content is moved aside.
    pub fn open(data_directory: &Path) -> Result<Self, AppError> {
        Self::open_with_locale(data_directory, SupportedLocale::En)
    }

    /// Hosts resolve the system language once; the core never calls platform APIs.
    pub fn open_with_locale(
        data_directory: &Path,
        system_locale: SupportedLocale,
    ) -> Result<Self, AppError> {
        let path = data_directory.join(SETTINGS_FILE_NAME);
        let state = match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => State {
                settings: AppSettings::default(),
                stored: false,
                recovered: false,
                revision: 0,
            },
            Err(_) => return Err(storage_error()),
            Ok(metadata) => match read_file(&path, &metadata) {
                Some(settings) => State {
                    settings,
                    stored: true,
                    recovered: false,
                    revision: 0,
                },
                None => {
                    fs::rename(&path, data_directory.join(BACKUP_FILE_NAME))
                        .map_err(|_| storage_error())?;
                    State {
                        settings: AppSettings::default(),
                        stored: false,
                        recovered: true,
                        revision: 0,
                    }
                }
            },
        };
        Ok(Self {
            directory: data_directory.to_owned(),
            state: Mutex::new(state),
            system_locale,
        })
    }

    pub fn get(&self) -> Result<SettingsSnapshot, AppError> {
        Ok(self
            .state
            .lock()
            .map_err(|_| storage_error())?
            .snapshot(self.system_locale))
    }

    pub fn patch(&self, patch: SettingsPatch) -> Result<SettingsSnapshot, AppError> {
        Ok(self.patch_with_previous_security(patch)?.1)
    }

    /// Atomically applies `patch` under the store lock and returns both the prior
    /// [`SecuritySettings`] and the newly persisted [`SettingsSnapshot`].
    pub fn patch_with_previous_security(
        &self,
        patch: SettingsPatch,
    ) -> Result<(SecuritySettings, SettingsSnapshot), AppError> {
        let (security, _, snapshot) = self.patch_with_previous_security_and_mail(patch)?;
        Ok((security, snapshot))
    }

    /// Atomically applies `patch` under the store lock and returns the prior
    /// [`SecuritySettings`], prior [`MailSettings`], and the newly persisted
    /// [`SettingsSnapshot`].
    pub fn patch_with_previous_security_and_mail(
        &self,
        patch: SettingsPatch,
    ) -> Result<(SecuritySettings, MailSettings, SettingsSnapshot), AppError> {
        let (previous, snapshot) = self.patch_with_previous_settings(patch)?;
        Ok((previous.security, previous.mail, snapshot))
    }

    pub fn patch_with_previous_settings(
        &self,
        patch: SettingsPatch,
    ) -> Result<(AppSettings, SettingsSnapshot), AppError> {
        let mut state = self.state.lock().map_err(|_| storage_error())?;
        let previous = state.settings.clone();
        let settings = AppSettings {
            general: match patch.general {
                // Only the host's native folder picker may change the download
                // directory; whatever a patch carries for it is ignored.
                Some(general) => GeneralSettings {
                    download_directory: state.settings.general.download_directory.clone(),
                    ..general
                },
                None => state.settings.general.clone(),
            },
            network: patch
                .network
                .unwrap_or_else(|| state.settings.network.clone()),
            mail: patch.mail.unwrap_or_else(|| state.settings.mail.clone()),
            appearance: patch
                .appearance
                .unwrap_or_else(|| state.settings.appearance.clone()),
            security: patch
                .security
                .unwrap_or_else(|| state.settings.security.clone()),
            layout: patch
                .layout
                .map(|layout| layout.merge(&state.settings.layout))
                .unwrap_or_else(|| state.settings.layout.clone()),
            notifications: patch
                .notifications
                .unwrap_or_else(|| state.settings.notifications.clone()),
            badge: patch.badge.unwrap_or_else(|| state.settings.badge.clone()),
            compose: patch
                .compose
                .unwrap_or_else(|| state.settings.compose.clone()),
            mcp: state.settings.mcp.clone(),
            translation: patch
                .translation
                .unwrap_or_else(|| state.settings.translation.clone()),
            assistant: match patch.assistant {
                // The consent is granted and revoked only by the assistant's
                // own commands; whatever a patch carries for it is ignored.
                Some(assistant) => AssistantSettings {
                    consented: state.settings.assistant.consented.clone(),
                    summary_consented: state.settings.assistant.summary_consented.clone(),
                    ..assistant
                },
                None => state.settings.assistant.clone(),
            },
            now: patch.now.unwrap_or_else(|| state.settings.now.clone()),
            profiles: match patch.profiles {
                Some(profiles) => profiles.merge(&state.settings.profiles)?,
                None => state.settings.profiles.clone(),
            },
            ai: state.settings.ai.clone(),
        }
        .normalized()?;
        write_file(&self.directory, &settings)?;
        *state = State {
            revision: state.revision.saturating_add(1),
            settings,
            stored: true,
            recovered: false,
        };
        Ok((previous, state.snapshot(self.system_locale)))
    }

    /// Removes a deleted account from profiles and clears that sender default.
    pub fn remove_account_from_profiles(
        &self,
        account_id: &str,
    ) -> Result<Option<SettingsSnapshot>, AppError> {
        let account_id =
            Uuid::parse_str(account_id).map_err(|_| AppError::validation("accountId"))?;
        let mut state = self.state.lock().map_err(|_| storage_error())?;
        let mut settings = state.settings.clone();
        let removed_profile = settings.profiles.remove_account(account_id);
        let removed_archive = settings
            .mail
            .account_archive_modes
            .remove(&account_id.to_string())
            .is_some();
        if !removed_profile && !removed_archive {
            return Ok(None);
        }
        write_file(&self.directory, &settings)?;
        *state = State {
            revision: state.revision.saturating_add(1),
            settings,
            stored: true,
            recovered: false,
        };
        Ok(Some(state.snapshot(self.system_locale)))
    }

    /// Removes a deleted account from profiles, `mail.account_archive_modes`,
    /// `layout.account_order`, `layout.account_groups`, and
    /// `layout.account_tree_order` under one lock.
    pub fn remove_account_references(
        &self,
        account_id: &str,
    ) -> Result<Option<RemovedAccountPreferences>, AppError> {
        let account_uuid =
            Uuid::parse_str(account_id).map_err(|_| AppError::validation("accountId"))?;
        let canonical = account_uuid.to_string();
        let tree_token = format!("account:{canonical}");
        let mut state = self.state.lock().map_err(|_| storage_error())?;
        let mut settings = state.settings.clone();
        let profiles_changed = settings.profiles.remove_account(account_uuid);
        let archive_modes_changed = settings
            .mail
            .account_archive_modes
            .remove(&canonical)
            .is_some();
        let prev_order_len = settings.layout.account_order.len();
        settings
            .layout
            .account_order
            .retain(|id| !id.eq_ignore_ascii_case(&canonical));
        let account_order_changed = settings.layout.account_order.len() != prev_order_len;
        let mut account_groups_changed = false;
        for group in &mut settings.layout.account_groups {
            let prev_len = group.account_ids.len();
            group.account_ids.retain(|id| *id != account_uuid);
            account_groups_changed |= group.account_ids.len() != prev_len;
        }
        let prev_tree_len = settings.layout.account_tree_order.len();
        settings
            .layout
            .account_tree_order
            .retain(|token| !token.eq_ignore_ascii_case(&tree_token));
        account_groups_changed |= settings.layout.account_tree_order.len() != prev_tree_len;
        if !profiles_changed
            && !archive_modes_changed
            && !account_order_changed
            && !account_groups_changed
        {
            return Ok(None);
        }
        write_file(&self.directory, &settings)?;
        *state = State {
            revision: state.revision.saturating_add(1),
            settings,
            stored: true,
            recovered: false,
        };
        Ok(Some(RemovedAccountPreferences {
            snapshot: state.snapshot(self.system_locale),
            profiles_changed,
            archive_modes_changed,
            account_order_changed,
            account_groups_changed,
        }))
    }

    /// Remembers the native close prompt's choice without replacing a general
    /// settings section captured before another window's settings edit.
    pub fn set_close_behavior(
        &self,
        close_behavior: CloseBehavior,
    ) -> Result<SettingsSnapshot, AppError> {
        let mut state = self.state.lock().map_err(|_| storage_error())?;
        let mut settings = state.settings.clone();
        settings.general.close_behavior = close_behavior;
        write_file(&self.directory, &settings)?;
        *state = State {
            revision: state.revision.saturating_add(1),
            settings,
            stored: true,
            recovered: false,
        };
        Ok(state.snapshot(self.system_locale))
    }

    /// Sets or clears the host-selected default attachment download folder.
    /// This is the only writer of `general.download_directory`; `patch` and
    /// `update` keep the stored value.
    pub fn set_download_directory(
        &self,
        directory: Option<String>,
    ) -> Result<SettingsSnapshot, AppError> {
        let normalized = match directory {
            Some(raw) => Some(
                normalize_download_directory(Some(raw))
                    .ok_or_else(|| AppError::validation("general.downloadDirectory"))?,
            ),
            None => None,
        };
        let mut state = self.state.lock().map_err(|_| storage_error())?;
        let mut settings = state.settings.clone();
        let had_directory = settings.general.download_directory.is_some();
        match normalized {
            Some(dir) => {
                settings.general.download_directory = Some(dir);
                if !had_directory {
                    settings.general.ask_download_location = false;
                }
            }
            None => {
                settings.general.download_directory = None;
                settings.general.ask_download_location = true;
            }
        }
        write_file(&self.directory, &settings)?;
        *state = State {
            revision: state.revision.saturating_add(1),
            settings,
            stored: true,
            recovered: false,
        };
        Ok(state.snapshot(self.system_locale))
    }

    /// Turns local MCP access on or off. This is the only writer of
    /// `mcp.enabled`; `patch` and `update` keep the stored value. Every change
    /// also clears `mcp.allowTrash` and `mcp.readHtml`: turning MCP off revokes
    /// elevated permissions at once, and turning it on starts from a clean
    /// state so the user has to confirm them again (a leftover flag in a
    /// hand-edited file never becomes live without that confirmation).
    pub fn set_mcp_enabled(&self, enabled: bool) -> Result<SettingsSnapshot, AppError> {
        let mut state = self.state.lock().map_err(|_| storage_error())?;
        let mut settings = state.settings.clone();
        settings.mcp.enabled = enabled;
        settings.mcp.allow_trash = false;
        settings.mcp.read_html = false;
        write_file(&self.directory, &settings)?;
        *state = State {
            revision: state.revision.saturating_add(1),
            settings,
            stored: true,
            recovered: false,
        };
        Ok(state.snapshot(self.system_locale))
    }

    /// Turns MCP Trash access on or off. Only the host's dedicated command
    /// changes it; `patch` and `update` keep the stored value. Enabling
    /// requires `mcp.enabled` to be on; disabling is always permitted.
    pub fn set_mcp_allow_trash(&self, allow_trash: bool) -> Result<SettingsSnapshot, AppError> {
        let mut state = self.state.lock().map_err(|_| storage_error())?;
        let mut settings = state.settings.clone();
        if allow_trash && !settings.mcp.enabled {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        settings.mcp.allow_trash = allow_trash;
        write_file(&self.directory, &settings)?;
        *state = State {
            revision: state.revision.saturating_add(1),
            settings,
            stored: true,
            recovered: false,
        };
        Ok(state.snapshot(self.system_locale))
    }

    /// Turns MCP opt-in HTML body reading (`mail_read` with `includeHtml: true`)
    /// on or off. Only the host's dedicated command changes it; `patch` and
    /// `update` keep the stored value. Enabling requires `mcp.enabled` to be on;
    /// disabling is always permitted.
    pub fn set_mcp_read_html(&self, read_html: bool) -> Result<SettingsSnapshot, AppError> {
        let mut state = self.state.lock().map_err(|_| storage_error())?;
        let mut settings = state.settings.clone();
        if read_html && !settings.mcp.enabled {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        settings.mcp.read_html = read_html;
        write_file(&self.directory, &settings)?;
        *state = State {
            revision: state.revision.saturating_add(1),
            settings,
            stored: true,
            recovered: false,
        };
        Ok(state.snapshot(self.system_locale))
    }

    /// Updates the maximum simultaneous authenticated local MCP sessions
    /// (`4..=64`). Preserved across `set_mcp_enabled` toggles; `patch` and
    /// `update` keep the stored value.
    pub fn set_mcp_max_connections(
        &self,
        max_connections: u32,
    ) -> Result<SettingsSnapshot, AppError> {
        if !(MIN_MCP_MAX_CONNECTIONS..=MAX_MCP_MAX_CONNECTIONS).contains(&max_connections) {
            return Err(AppError::validation("mcp.maxConnections"));
        }
        let mut state = self.state.lock().map_err(|_| storage_error())?;
        let mut settings = state.settings.clone();
        settings.mcp.max_connections = max_connections;
        write_file(&self.directory, &settings)?;
        *state = State {
            revision: state.revision.saturating_add(1),
            settings,
            stored: true,
            recovered: false,
        };
        Ok(state.snapshot(self.system_locale))
    }

    /// Updates the list of account IDs excluded from MCP access. Preserved
    /// across `set_mcp_enabled` toggles; `patch` and `update` keep the stored
    /// value.
    pub fn set_mcp_excluded_accounts(
        &self,
        excluded_accounts: Vec<String>,
    ) -> Result<SettingsSnapshot, AppError> {
        if excluded_accounts.len() > MAX_MCP_EXCLUDED_ACCOUNTS {
            return Err(AppError::validation("mcp.excludedAccounts"));
        }
        let mut seen = std::collections::HashSet::new();
        let mut normalized = Vec::with_capacity(excluded_accounts.len());
        for raw in excluded_accounts {
            let trimmed = raw.trim();
            if trimmed.is_empty()
                || trimmed.chars().count() > MAX_ACCOUNT_ID_CHARS
                || trimmed.chars().any(char::is_control)
            {
                return Err(AppError::validation("mcp.excludedAccounts"));
            }
            if seen.insert(trimmed.to_owned()) {
                normalized.push(trimmed.to_owned());
            }
        }
        let mut state = self.state.lock().map_err(|_| storage_error())?;
        let mut settings = state.settings.clone();
        settings.mcp.excluded_accounts = normalized;
        write_file(&self.directory, &settings)?;
        *state = State {
            revision: state.revision.saturating_add(1),
            settings,
            stored: true,
            recovered: false,
        };
        Ok(state.snapshot(self.system_locale))
    }

    /// Changes only the `ai` section, under the store lock, so it merges with
    /// concurrent edits elsewhere. The result is validated before anything is
    /// written; on error nothing changes.
    pub fn update_ai<R>(
        &self,
        change: impl FnOnce(&mut AiSettings) -> Result<R, AppError>,
    ) -> Result<R, AppError> {
        let mut state = self.state.lock().map_err(|_| storage_error())?;
        let mut ai = state.settings.ai.clone();
        let result = change(&mut ai)?;
        let settings = AppSettings {
            ai,
            ..state.settings.clone()
        }
        .normalized()?;
        write_file(&self.directory, &settings)?;
        *state = State {
            revision: state.revision.saturating_add(1),
            settings,
            stored: true,
            recovered: false,
        };
        Ok(result)
    }

    /// Changes `ai` and `assistant` together under the store lock so active
    /// model snapshots stay consistent with connection/model edits in one write.
    pub fn update_ai_and_assistant<R>(
        &self,
        change: impl FnOnce(&mut AiSettings, &mut AssistantSettings) -> Result<R, AppError>,
    ) -> Result<R, AppError> {
        let mut state = self.state.lock().map_err(|_| storage_error())?;
        let mut ai = state.settings.ai.clone();
        let mut assistant = state.settings.assistant.clone();
        let result = change(&mut ai, &mut assistant)?;
        let settings = AppSettings {
            ai,
            assistant,
            ..state.settings.clone()
        }
        .normalized()?;
        write_file(&self.directory, &settings)?;
        *state = State {
            revision: state.revision.saturating_add(1),
            settings,
            stored: true,
            recovered: false,
        };
        Ok(result)
    }
}

/// Applies synced preference mutations onto `current` while preserving every
/// device-local field (window geometry, desktop lifecycle toggles, MCP, OS
/// notification delivery, and optionally network routes / offline window), then
/// validates via [`AppSettings::normalized`].
pub(crate) fn merge_synced_settings(
    current: &AppSettings,
    sync_network_routes: bool,
    synced_offline_window: Option<OfflineWindow>,
    mutate: impl FnOnce(&mut AppSettings),
) -> Result<AppSettings, AppError> {
    let mut next = current.clone();
    let local_download_dir = current.general.download_directory.clone();
    let local_auto_update = current.general.auto_update;
    let local_update_source = current.general.update_source;
    let local_close_behavior = current.general.close_behavior;
    let local_release_ui = current.general.release_ui_in_background;
    let local_menu_bar_icon = current.general.show_menu_bar_icon;
    let local_menu_bar_unread = current.general.show_menu_bar_unread_count;
    let local_hide_dock = current.general.hide_dock_in_background;
    let local_silent_start = current.general.silent_start;
    let local_layout = current.layout.clone();
    let local_mcp = current.mcp.clone();
    let local_notifications = current.notifications.clone();
    let local_badge_enabled = current.badge.enabled;
    let local_network = current.network.clone();
    let local_translation_route = current.translation.route.clone();
    let local_ai_route = current.ai.route.clone();
    let local_offline_window = current.mail.offline_window;

    mutate(&mut next);

    next.general.download_directory = local_download_dir;
    next.general.auto_update = local_auto_update;
    next.general.update_source = local_update_source;
    next.general.close_behavior = local_close_behavior;
    next.general.release_ui_in_background = local_release_ui;
    next.general.linux_graphics_compatibility = current.general.linux_graphics_compatibility;
    next.general.show_menu_bar_icon = local_menu_bar_icon;
    next.general.show_menu_bar_unread_count = local_menu_bar_unread;
    next.general.hide_dock_in_background = local_hide_dock;
    next.general.silent_start = local_silent_start;
    // Preserve device-local window/panel geometry and temporary section collapse,
    // while keeping synced `account_order` and sidebar customization from `mutate`.
    next.layout.nav_width = local_layout.nav_width;
    next.layout.nav_collapsed = local_layout.nav_collapsed;
    next.layout.list_width = local_layout.list_width;
    next.layout.reader_collapsed = local_layout.reader_collapsed;
    next.layout.reading_mode = local_layout.reading_mode;
    next.layout.assistant_width = local_layout.assistant_width;
    next.layout.contacts_list_width = local_layout.contacts_list_width;
    next.layout.context_inspector_open = local_layout.context_inspector_open;
    next.layout.sidebar.collapsed_sections = local_layout.sidebar.collapsed_sections;
    next.mcp = local_mcp;
    // Preserve device-local OS notification delivery toggles, sound, and tray flash,
    // while keeping synced mute lists and notification scope from `mutate`.
    next.notifications.enabled = local_notifications.enabled;
    next.notifications.show_preview = local_notifications.show_preview;
    next.notifications.when_focused = local_notifications.when_focused;
    next.notifications.sound = local_notifications.sound;
    next.notifications.tray_flash = local_notifications.tray_flash;
    next.notifications.actions = local_notifications.actions;
    next.notifications.reminders_enabled = local_notifications.reminders_enabled;
    next.notifications.reminders_in_app_banner = local_notifications.reminders_in_app_banner;
    next.notifications.reminders_tray_flash = local_notifications.reminders_tray_flash;
    // Preserve device-local badge master switch while keeping synced account exclusions.
    next.badge.enabled = local_badge_enabled;
    next.mail.offline_window = synced_offline_window.unwrap_or(local_offline_window);
    if !sync_network_routes {
        next.network = local_network;
        next.translation.route = local_translation_route;
        next.ai.route = local_ai_route;
    }

    next.normalized()
}

impl SettingsStore {
    pub(crate) fn apply_synced_settings(
        &self,
        sync_network_routes: bool,
        synced_offline_window: Option<OfflineWindow>,
        mutate: impl FnOnce(&mut AppSettings),
    ) -> Result<SettingsSnapshot, AppError> {
        let mut state = self.state.lock().map_err(|_| storage_error())?;
        let normalized = merge_synced_settings(
            &state.settings,
            sync_network_routes,
            synced_offline_window,
            mutate,
        )?;
        write_file(&self.directory, &normalized)?;
        *state = State {
            revision: state.revision.saturating_add(1),
            settings: normalized,
            stored: true,
            recovered: false,
        };
        Ok(state.snapshot(self.system_locale))
    }

    /// Changes only the `assistant` section under the store lock; used by the
    /// assistant service to record or revoke consent without replacing a
    /// section captured earlier by another settings edit.
    pub fn update_assistant<R>(
        &self,
        change: impl FnOnce(&mut AssistantSettings) -> Result<R, AppError>,
    ) -> Result<R, AppError> {
        let mut state = self.state.lock().map_err(|_| storage_error())?;
        let mut assistant = state.settings.assistant.clone();
        let result = change(&mut assistant)?;
        let settings = AppSettings {
            assistant,
            ..state.settings.clone()
        }
        .normalized()?;
        write_file(&self.directory, &settings)?;
        *state = State {
            revision: state.revision.saturating_add(1),
            settings,
            stored: true,
            recovered: false,
        };
        Ok(result)
    }

    /// Replaces all settings except `mcp`, `ai` and the assistant's consent.
    /// The file is written atomically
    /// before the in-memory copy changes, so a failed write leaves both untouched.
    pub fn update(&self, settings: AppSettings) -> Result<SettingsSnapshot, AppError> {
        let mut state = self.state.lock().map_err(|_| storage_error())?;
        let settings = AppSettings {
            general: GeneralSettings {
                download_directory: state.settings.general.download_directory.clone(),
                ..settings.general
            },
            mcp: state.settings.mcp.clone(),
            ai: state.settings.ai.clone(),
            assistant: AssistantSettings {
                consented: state.settings.assistant.consented.clone(),
                summary_consented: state.settings.assistant.summary_consented.clone(),
                ..settings.assistant.clone()
            },
            ..settings
        }
        .normalized()?;
        write_file(&self.directory, &settings)?;
        *state = State {
            revision: state.revision.saturating_add(1),
            settings,
            stored: true,
            recovered: false,
        };
        Ok(state.snapshot(self.system_locale))
    }
}

fn read_file(path: &Path, metadata: &fs::Metadata) -> Option<AppSettings> {
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    let mut json: serde_json::Value = serde_json::from_str(&text).ok()?;
    if let Some(file) = json.as_object_mut()
        && !file.contains_key("settings")
    {
        file.insert("settings".into(), serde_json::json!({}));
    }
    // Existing settings files predate language selection. Preserve their UI
    // language; invalid language fields recover independently of other settings.
    if let Some(settings) = json
        .get_mut("settings")
        .and_then(serde_json::Value::as_object_mut)
    {
        let pre_network = !settings.contains_key("network");
        if let Some(network) = settings.get_mut("network") {
            if network.is_object() {
                repair_network(network);
            } else {
                settings.remove("network");
            }
        }
        if pre_network {
            // Upgrade pre-network settings files so services that never set a
            // custom proxy follow the new application default route (`system`).
            for section_key in ["translation", "ai"] {
                if let Some(route) = settings
                    .get_mut(section_key)
                    .and_then(serde_json::Value::as_object_mut)
                    .and_then(|s| s.get_mut("route"))
                    .and_then(serde_json::Value::as_object_mut)
                    && route.get("kind").and_then(serde_json::Value::as_str) == Some("direct")
                {
                    route.insert("kind".into(), serde_json::json!("inherit"));
                }
            }
        }
        if let Some(appearance) = settings
            .get_mut("appearance")
            .and_then(serde_json::Value::as_object_mut)
        {
            // Earlier settings stored a single `fontSize` preset (`small` / `default` / `large`).
            // Migrate it to the exact pixel sizes those presets rendered before separating UI and mail sizes.
            let legacy_font_size = appearance.remove("fontSize");
            if let Some((legacy_ui, legacy_mail)) = legacy_font_size
                .as_ref()
                .and_then(serde_json::Value::as_str)
                .and_then(|preset| match preset {
                    "small" => Some((15_u64, 13_u64)),
                    "default" => Some((16, 14)),
                    "large" => Some((17, 16)),
                    _ => None,
                })
            {
                if !appearance.contains_key("interfaceFontSize") {
                    appearance.insert("interfaceFontSize".into(), legacy_ui.into());
                }
                if !appearance.contains_key("mailFontSize") {
                    appearance.insert("mailFontSize".into(), legacy_mail.into());
                }
            }
            for key in ["interfaceFontSize", "mailFontSize"] {
                if appearance
                    .get(key)
                    .is_some_and(|v| v.as_u64().and_then(|n| u32::try_from(n).ok()).is_none())
                {
                    appearance.remove(key);
                }
            }
            if appearance
                .get("attachmentDisplay")
                .is_some_and(|v| serde_json::from_value::<AttachmentDisplay>(v.clone()).is_err())
            {
                appearance.remove("attachmentDisplay");
            }
            if appearance
                .get("listDensity")
                .is_some_and(|value| serde_json::from_value::<ListDensity>(value.clone()).is_err())
            {
                appearance.remove("listDensity");
            }
            for key in [
                "windowTranslucency",
                "listDividers",
                "showOfflineMarker",
                "collapseLongThreads",
            ] {
                if appearance.get(key).is_some_and(|value| !value.is_boolean()) {
                    appearance.remove(key);
                }
            }
            if appearance.get("foldQuotedReplies").is_some_and(|value| {
                matches!(
                    serde_json::from_value::<QuoteFoldMode>(value.clone()),
                    Ok(QuoteFoldMode::Invalid) | Err(_)
                )
            }) {
                appearance.remove("foldQuotedReplies");
            }
            if appearance
                .get("groupByDate")
                .is_some_and(|value| !value.is_boolean())
            {
                appearance.remove("groupByDate");
            }
            if appearance
                .get("weekStartsOn")
                .is_some_and(|value| serde_json::from_value::<WeekStartsOn>(value.clone()).is_err())
            {
                appearance.remove("weekStartsOn");
            }
            if appearance.get("conversationMode").is_some_and(|value| {
                matches!(
                    serde_json::from_value::<ConversationMode>(value.clone()),
                    Ok(ConversationMode::Invalid) | Err(_)
                )
            }) {
                appearance.remove("conversationMode");
            }
        }
        if let Some(mail) = settings.get_mut("mail") {
            if let Some(mail) = mail.as_object_mut() {
                for key in [
                    "autoCopyVerificationCodes",
                    "markVerificationMailReadAfterCopy",
                    "trashVerificationMailAfterCopy",
                    "autoMarkAsRead",
                    "markReadOnArchiveOrDelete",
                    "unreadCountsMainListOnly",
                    "resurfaceOverdueWatchInInbox",
                    "autoGroupSenders",
                ] {
                    if mail.get(key).is_some_and(|value| !value.is_boolean()) {
                        mail.remove(key);
                    }
                }
                if mail
                    .get("autoMarkAsReadDelaySeconds")
                    .is_some_and(|v| v.as_u64().and_then(|n| u32::try_from(n).ok()).is_none())
                {
                    mail.remove("autoMarkAsReadDelaySeconds");
                }
                let legacy_prefetch = mail
                    .get("prefetchInboxBodies")
                    .and_then(serde_json::Value::as_bool);
                mail.remove("prefetchInboxBodies");
                if mail.get("offlineWindow").is_some_and(|value| {
                    matches!(
                        serde_json::from_value::<OfflineWindow>(value.clone()),
                        Ok(OfflineWindow::Invalid) | Err(_)
                    )
                }) {
                    mail.remove("offlineWindow");
                }
                // Migrate legacy `prefetchInboxBodies: true` when `offlineWindow` is absent.
                if !mail.contains_key("offlineWindow") && legacy_prefetch == Some(true) {
                    mail.insert("offlineWindow".into(), serde_json::json!("days30"));
                }
                if mail.get("inboxView").is_some_and(|value| {
                    serde_json::from_value::<InboxView>(value.clone()).is_err()
                }) {
                    mail.remove("inboxView");
                }
                // Migrate legacy settings files that persisted `focusedInbox: false` before `inboxView` existed.
                if !mail.contains_key("inboxView")
                    && mail
                        .get("focusedInbox")
                        .and_then(serde_json::Value::as_bool)
                        == Some(false)
                {
                    mail.insert("inboxView".into(), serde_json::json!("simple"));
                }
                mail.remove("focusedInbox");
                for key in ["swipeLeft", "swipeRight"] {
                    if mail.get(key).is_some_and(|value| {
                        serde_json::from_value::<SwipeAction>(value.clone()).is_err()
                    }) {
                        mail.remove(key);
                    }
                }
                if mail.get("syncWindow").is_some_and(|value| {
                    matches!(
                        serde_json::from_value::<SyncWindow>(value.clone()),
                        Ok(SyncWindow::Invalid) | Err(_)
                    )
                }) {
                    mail.remove("syncWindow");
                }
                if mail.get("subjectChangeThreading").is_some_and(|value| {
                    matches!(
                        serde_json::from_value::<SubjectChangeThreading>(value.clone()),
                        Ok(SubjectChangeThreading::Invalid) | Err(_)
                    )
                }) {
                    mail.remove("subjectChangeThreading");
                }
                if mail.get("conversationDeleteSent").is_some_and(|value| {
                    matches!(
                        serde_json::from_value::<ConversationDeleteSentPolicy>(value.clone()),
                        Ok(ConversationDeleteSentPolicy::Invalid) | Err(_)
                    )
                }) {
                    mail.remove("conversationDeleteSent");
                }
                if mail.get("syncInterval").is_some_and(|value| {
                    matches!(
                        serde_json::from_value::<SyncInterval>(value.clone()),
                        Ok(SyncInterval::Invalid) | Err(_)
                    )
                }) {
                    mail.remove("syncInterval");
                }
                if mail.get("archiveMode").is_some_and(|value| {
                    matches!(
                        serde_json::from_value::<ArchiveMode>(value.clone()),
                        Ok(ArchiveMode::Invalid) | Err(_)
                    )
                }) {
                    mail.remove("archiveMode");
                }
                if let Some(modes_val) = mail.get_mut("accountArchiveModes") {
                    if let Some(modes_obj) = modes_val.as_object_mut() {
                        let mut kept = 0usize;
                        modes_obj.retain(|k, v| {
                            if kept >= MAX_ACCOUNT_ARCHIVE_MODES {
                                return false;
                            }
                            let valid = Uuid::parse_str(k.trim()).is_ok()
                                && matches!(
                                    serde_json::from_value::<ArchiveMode>(v.clone()),
                                    Ok(ArchiveMode::Local | ArchiveMode::Server)
                                );
                            if valid {
                                kept += 1;
                            }
                            valid
                        });
                    } else {
                        mail.remove("accountArchiveModes");
                    }
                }
            } else {
                settings.remove("mail");
            }
        }
        if let Some(compose) = settings.get_mut("compose") {
            if let Some(compose) = compose.as_object_mut() {
                for key in [
                    "autoSaveContacts",
                    "autoSaveContactsPromptDismissed",
                    "collapseHeader",
                    "signatureDivider",
                ] {
                    if compose.get(key).is_some_and(|value| !value.is_boolean()) {
                        compose.remove(key);
                    }
                }
            } else {
                settings.remove("compose");
            }
        }
        if let Some(security) = settings.get_mut("security") {
            if security.is_object() {
                repair_security(security);
            } else {
                settings.remove("security");
            }
        }
        if let Some(translation) = settings.get_mut("translation") {
            if translation.is_object() {
                repair_translation(translation);
            } else {
                settings.remove("translation");
            }
        }
        if let Some(notifications) = settings.get_mut("notifications") {
            if notifications.is_object() {
                repair_notifications(notifications);
            } else {
                settings.remove("notifications");
            }
        }
        if let Some(badge) = settings.get_mut("badge") {
            if badge.is_object() {
                repair_badge(badge);
            } else {
                settings.remove("badge");
            }
        }
        if let Some(layout) = settings.get_mut("layout")
            && let Some(layout) = layout.as_object_mut()
            && let Some(sidebar) = layout.get_mut("sidebar")
        {
            if sidebar.is_object() {
                repair_sidebar(sidebar);
            } else {
                layout.remove("sidebar");
            }
        }
        if let Some(now) = settings.get_mut("now") {
            if now.is_object() {
                repair_now(now);
            } else {
                settings.remove("now");
            }
        }
        if settings.get("profiles").is_some_and(|profiles| {
            serde_json::from_value::<ProfilesSettings>(profiles.clone()).is_err()
        }) {
            settings.remove("profiles");
        }
        if let Some(assistant) = settings.get_mut("assistant") {
            if assistant.is_object() {
                repair_assistant(assistant);
            } else {
                settings.remove("assistant");
            }
        }
        if let Some(ai) = settings.get_mut("ai") {
            if ai.is_object() {
                repair_ai(ai);
            } else {
                settings.remove("ai");
            }
        }
        match settings.get_mut("general") {
            None => {
                settings.insert("general".into(), serde_json::json!({"language": "zh-CN"}));
            }
            Some(general) => {
                let language = general.get("language").and_then(serde_json::Value::as_str);
                let value = match language {
                    None if general.is_object() && general.get("language").is_none() => "zh-CN",
                    Some(value) if valid_language(value) => value,
                    _ => "system",
                }
                .to_owned();
                // Only the language is normalized; other fields keep their
                // stored value and fall back to their own default if invalid.
                if !general.is_object() {
                    *general = serde_json::json!({});
                }
                if let Some(general) = general.as_object_mut() {
                    general.insert("language".into(), value.into());
                    // The old switch controlled checks. Preserve an explicit opt-out
                    // as manual downloads while checks become unconditional.
                    let legacy_auto_update = general.remove("autoCheckUpdates");
                    if !general.contains_key("autoUpdate")
                        && let Some(value) = legacy_auto_update
                    {
                        general.insert("autoUpdate".into(), value);
                    }
                    for key in [
                        "autoUpdate",
                        "releaseUiInBackground",
                        "linuxGraphicsCompatibility",
                        "showMenuBarIcon",
                        "showMenuBarUnreadCount",
                        "hideDockInBackground",
                        "silentStart",
                        "singleKeyShortcuts",
                        "askDownloadLocation",
                    ] {
                        if general.get(key).is_some_and(|value| !value.is_boolean()) {
                            general.remove(key);
                        }
                    }
                    if general
                        .get("downloadDirectory")
                        .is_some_and(|value| !value.is_null() && !value.is_string())
                    {
                        general.remove("downloadDirectory");
                    }
                    if general.get("closeBehavior").is_some_and(|value| {
                        serde_json::from_value::<CloseBehavior>(value.clone()).is_err()
                    }) {
                        general.remove("closeBehavior");
                    }
                    if general.get("startupView").is_some_and(|value| {
                        serde_json::from_value::<StartupView>(value.clone()).is_err()
                    }) {
                        general.remove("startupView");
                    }
                    if general.get("updateSource").is_some_and(|value| {
                        serde_json::from_value::<UpdateSource>(value.clone()).is_err()
                    }) {
                        general.remove("updateSource");
                    }
                }
            }
        }
    }
    let file: SettingsFile = serde_json::from_value(json).ok()?;
    (file.version == CURRENT_VERSION).then(|| file.settings.sanitized())
}

fn write_file(directory: &Path, settings: &AppSettings) -> Result<(), AppError> {
    fs::create_dir_all(directory).map_err(|_| storage_error())?;
    let mut text = serde_json::to_string_pretty(&SettingsFileRef {
        version: CURRENT_VERSION,
        settings,
    })
    .map_err(|_| AppError::new(ErrorCode::Internal))?;
    text.push('\n');
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err(storage_error());
    }
    let temporary = directory.join(format!(".{SETTINGS_FILE_NAME}.{}.tmp", Uuid::new_v4()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|_| storage_error())?;
        file.write_all(text.as_bytes())
            .map_err(|_| storage_error())?;
        file.sync_all().map_err(|_| storage_error())?;
        drop(file);
        fs::rename(&temporary, directory.join(SETTINGS_FILE_NAME)).map_err(|_| storage_error())?;
        sync_directory(directory);
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Best effort: the rename is already durable on most filesystems.
fn sync_directory(directory: &Path) {
    if cfg!(unix) {
        let _ = File::open(directory).and_then(|directory| directory.sync_all());
    }
}

#[cfg(test)]
mod tests;
