//! Layer 1 entity collection, encryption, preview, and topological `RemoteApply`.
//!
//! Enforces:
//! - Separation of non-sensitive config records and `secret_*` records.
//! - OAuth `refresh_token` / `access_token` are NEVER collected or applied.
//! - `MailBackend::Local` accounts are NEVER collected or applied.
//! - Duplicate-account reconciliation on first merge (`email + backend + host`).
//! - Topological application order with `e2ee_sync_pending` fallback for missing parents.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::accounts::AccountService;
use crate::accounts::types::{MailConnection, RouteConfig};
use crate::ai::AiSettings;
use crate::error::{AppError, ErrorCode};
use crate::secrets::{SecretStore, SecretValue};
use crate::settings::{
    AccountGroup, AppIcon, AppSettings, AppearanceSettings, ArchiveMode, AssistantMode,
    AssistantSendMode, AssistantSettings, AttachmentDisplay, AttachmentPosition, CloseBehavior,
    ComposeOpenMode, ComposeSettings, ConversationDeleteSentPolicy, ConversationMode,
    GeneralSettings, InboxView, LayoutSettings, ListDensity, MailProfile, MailSettings, MailTheme,
    MailboxLabel, NETWORK_PROXY_PASSWORD_SECRET, NetworkSettings, NotificationScope,
    NowAmbientMode, NowArrangement, NowSettings, OfflineWindow, PreviewLines, ProfilesSettings,
    QuoteFoldMode, RemoteImagePolicy, SecuritySettings, ServiceRoute, SettingsStore,
    SidebarFolderStyle, SidebarMotion, SidebarSettings, StartupView, SubjectChangeThreading,
    SummaryLanguage, SummaryStyle, SwipeAction, SyncInterval, SyncWindow, TagIndicatorStyle,
    ThemeMode, ThreadExpand, ThreadOrder, TranslationComparisonLayout, TranslationComparisonStyle,
    TranslationProviderId, TranslationSettings, UpdateSource, WeekStartsOn,
};
use crate::storage::bodies::StoredBlob;
use crate::storage::e2ee_sync::{
    E2eeSyncRecordRow, SyncedAccountPayload, SyncedContactAggregationPayload,
    SyncedContactGroupPayload, SyncedContactPayload, SyncedContactSuppressionPayload,
    SyncedFolderPrefPayload, SyncedFolderRoleOverridePayload, SyncedIdentityDismissalPayload,
    SyncedIdentityPayload, SyncedMailRulePayload, SyncedMailTagPayload, SyncedMessageTagPayload,
    SyncedOpenPgpKeyPayload, SyncedOpenPgpSecretPayload, SyncedOpenPgpSenderKeyPayload,
    SyncedSenderRulePayload, SyncedSentFolderTargetPayload, SyncedSignatureBindingPayload,
    SyncedSignaturePayload, SyncedTemplateBindingPayload, SyncedTemplatePayload, account_dedup_key,
    account_secret_refs_from_snapshot,
};

fn is_valid_hmac_hex(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_hmac_record_kind(kind: &str) -> bool {
    matches!(
        kind,
        record_kinds::SENDER_RULE
            | record_kinds::IDENTITY_DISMISSAL
            | record_kinds::MESSAGE_TAG
            | record_kinds::FOLDER_PREF
            | record_kinds::CONTACT_AGGREGATION
            | record_kinds::CONTACT_SUPPRESSION
            | record_kinds::OPENPGP_SENDER_KEY
    )
}

fn is_legacy_placeholder_key(key: &str) -> bool {
    matches!(
        key,
        "signature:batch"
            | "signature:default"
            | "template:batch"
            | "template_binding:default"
            | "template_binding:account"
    )
}

use super::crypto::{
    VaultDek, decrypt_record, derive_meta_key, encrypt_record, hmac_record_id, sha256_hex,
};
use super::hlc::HlcTimestamp;
use super::model::{
    E2eeMergePreview, E2eeSyncCategories, StoredAccountGroupsProjection, StoredAiOpaqueProjection,
    StoredProfilesProjection, SyncDocument, SyncRecordEnvelope, record_kinds,
};

pub const CURRENT_SCHEMA_VERSION: u16 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncedPrefOfflinePayload {
    #[serde(default)]
    offline_window: OfflineWindow,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncedAccountOfflinePayload {
    #[serde(default)]
    offline_window: Option<OfflineWindow>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SyncedAccountOrderPayload {
    account_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum SyncedPinnedItem {
    Tag {
        id: String,
    },
    Folder {
        account_id: String,
        remote_name: String,
    },
}

fn deserialize_pinned_items_lossy<'de, D>(
    deserializer: D,
) -> Result<Vec<SyncedPinnedItem>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw_items = Vec::<serde_json::Value>::deserialize(deserializer)?;
    let mut out = Vec::with_capacity(raw_items.len());
    for item in raw_items {
        if let Ok(parsed) = serde_json::from_value::<SyncedPinnedItem>(item) {
            out.push(parsed);
        }
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum SyncedArchivedAnchor {
    Start,
    AfterFolder { remote_name: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncedArchivedPlacement {
    account_id: String,
    anchor: SyncedArchivedAnchor,
}

fn deserialize_archived_placements_lossy<'de, D>(
    deserializer: D,
) -> Result<Vec<SyncedArchivedPlacement>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw_items = Vec::<serde_json::Value>::deserialize(deserializer)?;
    let mut out = Vec::with_capacity(raw_items.len());
    for item in raw_items {
        if let Ok(parsed) = serde_json::from_value::<SyncedArchivedPlacement>(item) {
            out.push(parsed);
        }
    }
    Ok(out)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SyncedSidebarPayload {
    header: Vec<String>,
    main: Vec<String>,
    more: Vec<String>,
    hidden: Vec<String>,
    sections: Vec<String>,
    hide_tags_section: bool,
    pinned_tag_ids: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_pinned_items_lossy")]
    pinned_items: Vec<SyncedPinnedItem>,
    #[serde(default, deserialize_with = "deserialize_archived_placements_lossy")]
    archived_placements: Vec<SyncedArchivedPlacement>,
}

/// Returns the complete set of top-level JSON keys owned by this build for a
/// singleton preference record kind, including optional `skip_serializing_if`
/// keys and wire compatibility mirrors. Never derived from a single instance's
/// emitted JSON, so default/omitted owned fields are never misclassified as opaque.
fn owned_pref_keys(kind: &str) -> Option<HashSet<String>> {
    let (sample, extra): (serde_json::Value, &[&str]) = match kind {
        record_kinds::PREF_GENERAL => (
            serde_json::to_value(GeneralSettings::default()).ok()?,
            &["linuxGraphicsCompatibility", "downloadDirectory"],
        ),
        record_kinds::PREF_APPEARANCE => (
            serde_json::to_value(AppearanceSettings::default()).ok()?,
            &["quoteFoldMode", "windowTranslucency"],
        ),
        record_kinds::PREF_MAIL => (serde_json::to_value(MailSettings::default()).ok()?, &[]),
        record_kinds::PREF_SECURITY => {
            (serde_json::to_value(SecuritySettings::default()).ok()?, &[])
        }
        record_kinds::PREF_COMPOSE => (serde_json::to_value(ComposeSettings::default()).ok()?, &[]),
        record_kinds::PREF_TRANSLATION => (
            serde_json::to_value(TranslationSettings::default()).ok()?,
            &["reasoning"],
        ),
        record_kinds::PREF_ASSISTANT => (
            serde_json::to_value(AssistantSettings::default()).ok()?,
            &[
                "reasoning",
                "summaryReasoning",
                "summaryModel",
                "summaryConsented",
            ],
        ),
        record_kinds::PREF_NOW => (
            serde_json::to_value(NowSettings::default()).ok()?,
            &["ambientMode", "ambientScene"],
        ),
        record_kinds::PREF_AI => (serde_json::to_value(AiSettings::default()).ok()?, &[]),
        record_kinds::PREF_NETWORK => (serde_json::to_value(NetworkSettings::default()).ok()?, &[]),
        record_kinds::PREF_OFFLINE => (
            serde_json::to_value(SyncedPrefOfflinePayload {
                offline_window: OfflineWindow::Off,
            })
            .ok()?,
            &[],
        ),
        record_kinds::ACCOUNT_ORDER => (
            serde_json::to_value(SyncedAccountOrderPayload::default()).ok()?,
            &[],
        ),
        record_kinds::PREF_SIDEBAR => (
            serde_json::to_value(SyncedSidebarPayload::default()).ok()?,
            &[],
        ),
        record_kinds::PREF_ALERT_RULES => (
            serde_json::to_value(SyncedAlertRulesPayload::default()).ok()?,
            &[],
        ),
        _ => return None,
    };
    let mut keys: HashSet<String> = sample.as_object()?.keys().cloned().collect();
    for k in extra {
        keys.insert((*k).to_owned());
    }
    Some(keys)
}

fn extract_pref_opaque_fields(
    kind: &str,
    raw_obj: &serde_json::Map<String, serde_json::Value>,
) -> Option<serde_json::Value> {
    let owned = owned_pref_keys(kind)?;
    let mut unknown = serde_json::Map::new();
    for (k, v) in raw_obj {
        if !owned.contains(k) {
            unknown.insert(k.clone(), v.clone());
        }
    }
    if unknown.is_empty() {
        None
    } else {
        Some(serde_json::Value::Object(unknown))
    }
}

fn append_pref_opaque_fields(
    kind: &str,
    base_bytes: &mut Vec<u8>,
    opaque: Option<&serde_json::Value>,
) -> Result<(), AppError> {
    let Some(opaque_map) = opaque.and_then(serde_json::Value::as_object) else {
        return Ok(());
    };
    let owned = owned_pref_keys(kind).unwrap_or_default();
    let extra: Vec<(&String, &serde_json::Value)> = opaque_map
        .iter()
        .filter(|(k, _)| !owned.contains(*k))
        .collect();
    if extra.is_empty() {
        return Ok(());
    }
    if base_bytes.last() != Some(&b'}') {
        return Err(AppError::new(ErrorCode::Internal));
    }
    let existing_keys: HashSet<String> = serde_json::from_slice::<serde_json::Value>(base_bytes)
        .ok()
        .and_then(|v| v.as_object().map(|m| m.keys().cloned().collect()))
        .unwrap_or_default();
    let filtered: Vec<(&String, &serde_json::Value)> = extra
        .into_iter()
        .filter(|(k, _)| !existing_keys.contains(*k))
        .collect();
    if filtered.is_empty() {
        return Ok(());
    }
    base_bytes.pop();
    let mut need_comma = base_bytes.iter().skip(1).any(|b| !b.is_ascii_whitespace());
    for (k, v) in filtered {
        if need_comma {
            base_bytes.push(b',');
        }
        need_comma = true;
        serde_json::to_writer(&mut *base_bytes, k)
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        base_bytes.push(b':');
        serde_json::to_writer(&mut *base_bytes, v)
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
    }
    base_bytes.push(b'}');
    Ok(())
}

struct WireQuoteFoldMode(QuoteFoldMode);

impl Serialize for WireQuoteFoldMode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // Always emit a boolean on `foldQuotedReplies` so released `mobile-v0.1.0-beta.1`
        // (`fold_quoted_replies: bool`) deserializes all 3 modes without failing sync.
        serializer.serialize_bool(!matches!(self.0, QuoteFoldMode::Never))
    }
}

/// Struct-field-order wire projection for `AppearanceSettings`, matching the exact
/// field declaration order of `AppearanceSettings` in `v0.10.0` while keeping
/// `foldQuotedReplies` strictly boolean on the wire:
/// - `Always` (`true` + `quoteFoldMode: "always"`), `ConversationOnly` (`true` +
///   `quoteFoldMode: "conversationOnly"`), and `Never` (`false`, no `quoteFoldMode`)
///   all decode cleanly on `mobile-v0.1.0-beta.1`, `desktop v0.10.0`, and `v0.10.1+`.
/// - Emitting `quoteFoldMode: "always"` for `Always` lets `v0.10.1+` peers distinguish
///   an explicit `ConversationOnly -> Always` change from a legacy `mobile-v0.1.0-beta.1`
///   `{ foldQuotedReplies: true }` write (which omits `quoteFoldMode`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SyncedAppearanceWire<'a> {
    theme: ThemeMode,
    app_icon: AppIcon,
    window_translucency: bool,
    accent_color: &'a str,
    interface_font: &'a str,
    mail_font: &'a str,
    mail_theme: MailTheme,
    interface_font_size: u32,
    mail_font_size: u32,
    attachment_display: AttachmentDisplay,
    attachment_position: AttachmentPosition,
    list_density: ListDensity,
    list_dividers: bool,
    show_offline_marker: bool,
    preview_lines: PreviewLines,
    mailbox_label: MailboxLabel,
    tag_indicator: TagIndicatorStyle,
    conversation_mode: ConversationMode,
    thread_order: ThreadOrder,
    thread_expand: ThreadExpand,
    collapse_long_threads: bool,
    fold_quoted_replies: WireQuoteFoldMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    quote_fold_mode: Option<&'static str>,
    group_by_date: bool,
    week_starts_on: WeekStartsOn,
    sidebar_motion: SidebarMotion,
    sidebar_folder_style: SidebarFolderStyle,
}

impl<'a> From<&'a AppearanceSettings> for SyncedAppearanceWire<'a> {
    fn from(a: &'a AppearanceSettings) -> Self {
        Self {
            theme: a.theme,
            app_icon: a.app_icon,
            window_translucency: a.window_translucency,
            accent_color: &a.accent_color,
            interface_font: &a.interface_font,
            mail_font: &a.mail_font,
            mail_theme: a.mail_theme,
            interface_font_size: a.interface_font_size,
            mail_font_size: a.mail_font_size,
            attachment_display: a.attachment_display,
            attachment_position: a.attachment_position,
            list_density: a.list_density,
            list_dividers: a.list_dividers,
            show_offline_marker: a.show_offline_marker,
            preview_lines: a.preview_lines,
            mailbox_label: a.mailbox_label,
            tag_indicator: a.tag_indicator,
            conversation_mode: a.conversation_mode,
            thread_order: a.thread_order,
            thread_expand: a.thread_expand,
            collapse_long_threads: a.collapse_long_threads,
            fold_quoted_replies: WireQuoteFoldMode(a.fold_quoted_replies),
            quote_fold_mode: match a.fold_quoted_replies {
                QuoteFoldMode::Always | QuoteFoldMode::Invalid => Some("always"),
                QuoteFoldMode::ConversationOnly => Some("conversationOnly"),
                QuoteFoldMode::Never => None,
            },
            group_by_date: a.group_by_date,
            week_starts_on: a.week_starts_on,
            sidebar_motion: a.sidebar_motion,
            sidebar_folder_style: a.sidebar_folder_style,
        }
    }
}

fn encode_synced_appearance_bytes(appearance: &AppearanceSettings) -> Result<Vec<u8>, AppError> {
    serde_json::to_vec(&SyncedAppearanceWire::from(appearance))
        .map_err(|_| AppError::new(ErrorCode::Internal))
}

fn parse_quote_fold_mode_str(raw: &str, fallback: QuoteFoldMode) -> QuoteFoldMode {
    match raw {
        "always" => QuoteFoldMode::Always,
        "conversationOnly" => QuoteFoldMode::ConversationOnly,
        "never" => QuoteFoldMode::Never,
        // Forward-compat: unknown future string enum variants fall back to local
        // value instead of failing closed and pausing all sync.
        _ => match fallback {
            QuoteFoldMode::Invalid => QuoteFoldMode::Always,
            valid => valid,
        },
    }
}

/// Replaces an unrecognized **string** value for a known enum field with the
/// local setting's valid serialized fallback so newer MailX builds adding new
/// enum variants never trigger `SyncCorruptData` on older peers.
///
/// Non-string values (e.g. numbers, arrays, objects, booleans) are deliberately
/// left untouched so corrupt / wrong-typed wire payloads still fail closed.
fn sanitize_enum_str<T>(
    obj: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    fallback: &T,
    is_valid: impl Fn(&T) -> bool,
    default_valid: T,
) where
    T: Serialize + serde::de::DeserializeOwned,
{
    let Some(val) = obj.get(key) else {
        return;
    };
    if !val.is_string() {
        return;
    }
    let ok = serde_json::from_value::<T>(val.clone())
        .map(|parsed| is_valid(&parsed))
        .unwrap_or(false);
    if !ok {
        let replacement = if is_valid(fallback) {
            serde_json::to_value(fallback)
        } else {
            serde_json::to_value(&default_valid)
        };
        if let Ok(fb) = replacement {
            obj.insert(key.to_owned(), fb);
        }
    }
}

fn sanitize_optional_enum_str<T>(
    obj: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    fallback: &Option<T>,
) where
    T: Serialize + serde::de::DeserializeOwned,
{
    let Some(val) = obj.get(key) else {
        return;
    };
    if !val.is_string() {
        return;
    }
    if serde_json::from_value::<T>(val.clone()).is_err()
        && let Ok(fb) = serde_json::to_value(fallback)
    {
        obj.insert(key.to_owned(), fb);
    }
}

fn sanitize_unknown_pref_enum_strings(
    kind: &str,
    obj: &mut serde_json::Map<String, serde_json::Value>,
    current: &AppSettings,
) {
    match kind {
        record_kinds::PREF_GENERAL => {
            if let Some(serde_json::Value::String(lang)) = obj.get("language")
                && !crate::settings::valid_language(lang)
            {
                let fb = if crate::settings::valid_language(&current.general.language) {
                    current.general.language.clone()
                } else {
                    "system".to_owned()
                };
                obj.insert("language".to_owned(), serde_json::Value::String(fb));
            }
            sanitize_enum_str(
                obj,
                "updateSource",
                &current.general.update_source,
                |_| true,
                UpdateSource::default(),
            );
            sanitize_enum_str(
                obj,
                "closeBehavior",
                &current.general.close_behavior,
                |_| true,
                CloseBehavior::default(),
            );
            sanitize_enum_str(
                obj,
                "startupView",
                &current.general.startup_view,
                |_| true,
                StartupView::default(),
            );
        }
        record_kinds::PREF_APPEARANCE => {
            let a = &current.appearance;
            sanitize_enum_str(obj, "theme", &a.theme, |_| true, ThemeMode::default());
            sanitize_enum_str(
                obj,
                "appIcon",
                &a.app_icon,
                |v| *v != AppIcon::Invalid,
                AppIcon::default(),
            );
            sanitize_enum_str(
                obj,
                "mailTheme",
                &a.mail_theme,
                |_| true,
                MailTheme::default(),
            );
            sanitize_enum_str(
                obj,
                "attachmentDisplay",
                &a.attachment_display,
                |_| true,
                AttachmentDisplay::default(),
            );
            sanitize_enum_str(
                obj,
                "attachmentPosition",
                &a.attachment_position,
                |v| *v != AttachmentPosition::Invalid,
                AttachmentPosition::default(),
            );
            sanitize_enum_str(
                obj,
                "listDensity",
                &a.list_density,
                |_| true,
                ListDensity::default(),
            );
            sanitize_enum_str(
                obj,
                "previewLines",
                &a.preview_lines,
                |_| true,
                PreviewLines::default(),
            );
            sanitize_enum_str(
                obj,
                "mailboxLabel",
                &a.mailbox_label,
                |_| true,
                MailboxLabel::default(),
            );
            sanitize_enum_str(
                obj,
                "tagIndicator",
                &a.tag_indicator,
                |v| *v != TagIndicatorStyle::Invalid,
                TagIndicatorStyle::default(),
            );
            sanitize_enum_str(
                obj,
                "conversationMode",
                &a.conversation_mode,
                |v| *v != ConversationMode::Invalid,
                ConversationMode::default(),
            );
            sanitize_enum_str(
                obj,
                "threadOrder",
                &a.thread_order,
                |v| *v != ThreadOrder::Invalid,
                ThreadOrder::default(),
            );
            sanitize_enum_str(
                obj,
                "threadExpand",
                &a.thread_expand,
                |v| *v != ThreadExpand::Invalid,
                ThreadExpand::default(),
            );
            sanitize_enum_str(
                obj,
                "weekStartsOn",
                &a.week_starts_on,
                |_| true,
                WeekStartsOn::default(),
            );
            sanitize_enum_str(
                obj,
                "sidebarMotion",
                &a.sidebar_motion,
                |v| *v != SidebarMotion::Invalid,
                SidebarMotion::default(),
            );
            sanitize_enum_str(
                obj,
                "sidebarFolderStyle",
                &a.sidebar_folder_style,
                |v| *v != SidebarFolderStyle::Invalid,
                SidebarFolderStyle::default(),
            );
        }
        record_kinds::PREF_MAIL => {
            let m = &current.mail;
            sanitize_enum_str(
                obj,
                "offlineWindow",
                &m.offline_window,
                |v| *v != OfflineWindow::Invalid,
                OfflineWindow::default(),
            );
            sanitize_enum_str(
                obj,
                "syncWindow",
                &m.sync_window,
                |v| *v != SyncWindow::Invalid,
                SyncWindow::default(),
            );
            sanitize_enum_str(
                obj,
                "syncInterval",
                &m.sync_interval,
                |v| *v != SyncInterval::Invalid,
                SyncInterval::default(),
            );
            sanitize_enum_str(
                obj,
                "swipeLeft",
                &m.swipe_left,
                |_| true,
                SwipeAction::Archive,
            );
            sanitize_enum_str(
                obj,
                "swipeRight",
                &m.swipe_right,
                |_| true,
                SwipeAction::Read,
            );
            sanitize_enum_str(
                obj,
                "inboxView",
                &m.inbox_view,
                |_| true,
                InboxView::default(),
            );
            sanitize_enum_str(
                obj,
                "subjectChangeThreading",
                &m.subject_change_threading,
                |v| *v != SubjectChangeThreading::Invalid,
                SubjectChangeThreading::default(),
            );
            sanitize_enum_str(
                obj,
                "conversationDeleteSent",
                &m.conversation_delete_sent,
                |v| *v != ConversationDeleteSentPolicy::Invalid,
                ConversationDeleteSentPolicy::default(),
            );
            sanitize_enum_str(
                obj,
                "archiveMode",
                &m.archive_mode,
                |v| *v != ArchiveMode::Invalid,
                ArchiveMode::default(),
            );
            if let Some(modes_val) = obj.get_mut("accountArchiveModes") {
                if let Some(modes_obj) = modes_val.as_object_mut() {
                    let mut sanitized = serde_json::Map::new();
                    for (raw_key, val) in modes_obj.iter() {
                        if sanitized.len() >= 128 {
                            break;
                        }
                        if let Ok(uuid) = Uuid::parse_str(raw_key.trim())
                            && matches!(
                                serde_json::from_value::<ArchiveMode>(val.clone()),
                                Ok(ArchiveMode::Local | ArchiveMode::Server)
                            )
                        {
                            sanitized
                                .entry(uuid.to_string())
                                .or_insert_with(|| val.clone());
                        }
                    }
                    *modes_obj = sanitized;
                } else {
                    *modes_val = serde_json::json!({});
                }
            }
            if let Some(secs) = obj
                .get("autoMarkAsReadDelaySeconds")
                .and_then(serde_json::Value::as_u64)
                && (1..=60).contains(&secs)
                && !crate::settings::AUTO_MARK_AS_READ_DELAY_SECONDS.contains(&(secs as u32))
            {
                obj.insert(
                    "autoMarkAsReadDelaySeconds".to_owned(),
                    serde_json::Value::from(m.auto_mark_as_read_delay_seconds),
                );
            }
        }
        record_kinds::PREF_SECURITY => {
            sanitize_enum_str(
                obj,
                "remoteImages",
                &current.security.remote_images,
                |_| true,
                RemoteImagePolicy::default(),
            );
        }
        record_kinds::PREF_COMPOSE => {
            sanitize_enum_str(
                obj,
                "openMode",
                &current.compose.open_mode,
                |v| *v != ComposeOpenMode::Invalid,
                ComposeOpenMode::default(),
            );
            if let Some(secs) = obj
                .get("undoSendSeconds")
                .and_then(serde_json::Value::as_u64)
                && (1..=300).contains(&secs)
                && !crate::settings::UNDO_SEND_SECONDS.contains(&(secs as u32))
            {
                obj.insert(
                    "undoSendSeconds".to_owned(),
                    serde_json::Value::from(current.compose.undo_send_seconds),
                );
            }
        }
        record_kinds::PREF_NOW => {
            sanitize_enum_str(
                obj,
                "arrangement",
                &current.now.arrangement,
                |_| true,
                NowArrangement::default(),
            );
            sanitize_enum_str(
                obj,
                "ambientMode",
                &current.now.ambient_mode,
                |_| true,
                NowAmbientMode::default(),
            );
        }
        record_kinds::PREF_ALERT_RULES => {
            sanitize_enum_str(
                obj,
                "notificationScope",
                &current.notifications.scope,
                |_| true,
                NotificationScope::default(),
            );
        }
        record_kinds::PREF_OFFLINE => {
            sanitize_enum_str(
                obj,
                "offlineWindow",
                &current.mail.offline_window,
                |v| *v != OfflineWindow::Invalid,
                OfflineWindow::default(),
            );
        }
        record_kinds::PREF_TRANSLATION => {
            let t = &current.translation;
            sanitize_thinking_level_map(obj, "reasoning");
            sanitize_service_route(obj, "route", &t.route);
            sanitize_optional_enum_str::<TranslationProviderId>(obj, "provider", &t.provider);
            sanitize_optional_enum_str::<TranslationProviderId>(
                obj,
                "consentedProvider",
                &t.consented_provider,
            );
            if let Some(code) = obj
                .get("targetLanguage")
                .and_then(serde_json::Value::as_str)
                && !code.is_empty()
                && code.len() <= 32
                && !code.chars().any(char::is_control)
                && code != "auto"
                && !crate::translate::languages::is_target(code)
            {
                obj.insert(
                    "targetLanguage".to_owned(),
                    serde_json::Value::String(t.target_language.clone()),
                );
            }
            sanitize_enum_str(
                obj,
                "comparisonLayout",
                &t.comparison_layout,
                |_| true,
                TranslationComparisonLayout::default(),
            );
            sanitize_enum_str(
                obj,
                "comparisonStyle",
                &t.comparison_style,
                |_| true,
                TranslationComparisonStyle::default(),
            );
        }
        record_kinds::PREF_ASSISTANT => {
            let a = &current.assistant;
            sanitize_thinking_level_map(obj, "reasoning");
            sanitize_thinking_level_map(obj, "summaryReasoning");
            if let Some(v) = obj.get_mut("model") {
                sanitize_ai_model_ref(v);
            }
            if let Some(v) = obj.get_mut("summaryModel") {
                sanitize_ai_model_ref(v);
            }
            sanitize_enum_str(
                obj,
                "organize",
                &a.organize,
                |_| true,
                AssistantMode::default(),
            );
            sanitize_enum_str(
                obj,
                "aiDrafts",
                &a.ai_drafts,
                |_| true,
                AssistantMode::default(),
            );
            sanitize_enum_str(obj, "send", &a.send, |_| true, AssistantSendMode::default());
            if let Some(summary) = obj
                .get_mut("summary")
                .and_then(serde_json::Value::as_object_mut)
            {
                sanitize_enum_str(
                    summary,
                    "style",
                    &a.summary.style,
                    |_| true,
                    SummaryStyle::default(),
                );
                if let Some(lang) = summary.get("language")
                    && let Some(mode) = lang.as_object().and_then(|m| m.get("mode"))
                    && mode.is_string()
                {
                    let needs_fallback =
                        match serde_json::from_value::<SummaryLanguage>(lang.clone()) {
                            Err(_) => true,
                            Ok(SummaryLanguage::Fixed { code }) => {
                                !code.is_empty()
                                    && code.len() <= 32
                                    && !code.chars().any(char::is_control)
                                    && !crate::translate::languages::is_target(&code)
                            }
                            Ok(SummaryLanguage::Interface | SummaryLanguage::Original) => false,
                        };
                    if needs_fallback && let Ok(fb) = serde_json::to_value(&a.summary.language) {
                        summary.insert("language".to_owned(), fb);
                    }
                }
            }
        }
        record_kinds::PREF_AI => {
            sanitize_service_route(obj, "route", &current.ai.route);
            if let Some(v) = obj.get_mut("defaultModel") {
                sanitize_ai_model_ref(v);
            }
            if let Some(v) = obj.get_mut("translationModel") {
                sanitize_ai_model_ref(v);
            }
            let mut dropped_conn_ids: HashSet<String> = HashSet::new();
            if let Some(conns) = obj
                .get_mut("connections")
                .and_then(serde_json::Value::as_array_mut)
            {
                conns.retain_mut(|entry| {
                    let Some(conn_obj) = entry.as_object_mut() else {
                        return true;
                    };
                    if let Some(models) = conn_obj
                        .get_mut("models")
                        .and_then(serde_json::Value::as_array_mut)
                    {
                        for m in models.iter_mut() {
                            if let Some(m_obj) = m.as_object_mut() {
                                sanitize_ai_thinking_override(m_obj);
                            }
                        }
                    }
                    if is_valid_unknown_protocol_ai_connection(conn_obj) {
                        if let Some(cid) = conn_obj.get("id").and_then(serde_json::Value::as_str) {
                            dropped_conn_ids.insert(cid.to_owned());
                        }
                        return false;
                    }
                    true
                });
            }
            if !dropped_conn_ids.is_empty() {
                for mkey in ["defaultModel", "translationModel"] {
                    if obj
                        .get(mkey)
                        .and_then(serde_json::Value::as_object)
                        .and_then(|m| m.get("connectionId"))
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(|cid| dropped_conn_ids.contains(cid))
                    {
                        obj.insert(mkey.to_owned(), serde_json::Value::Null);
                    }
                }
            }
        }
        record_kinds::PREF_NETWORK => {
            sanitize_default_network_route(obj, "route", &current.network.route);
        }
        _ => {}
    }
}

fn sanitize_thinking_level_map(obj: &mut serde_json::Map<String, serde_json::Value>, key: &str) {
    let Some(map) = obj.get_mut(key).and_then(serde_json::Value::as_object_mut) else {
        return;
    };
    for val in map.values_mut() {
        let is_enum_like = val.is_string() || val.as_object().is_some_and(|m| m.len() == 1);
        if is_enum_like && serde_json::from_value::<crate::ai::ThinkingLevel>(val.clone()).is_err()
        {
            *val = serde_json::Value::String("default".to_owned());
        }
    }
}

fn sanitize_ai_model_ref(val: &mut serde_json::Value) {
    let Some(efforts) = val
        .as_object_mut()
        .and_then(|m| m.get_mut("reasoning"))
        .and_then(serde_json::Value::as_object_mut)
        .and_then(|r| r.get_mut("capabilities"))
        .and_then(serde_json::Value::as_object_mut)
        .and_then(|c| c.get_mut("efforts"))
        .and_then(serde_json::Value::as_array_mut)
    else {
        return;
    };
    efforts.retain(|item| {
        !item.is_string()
            || serde_json::from_value::<crate::ai::ThinkingLevel>(item.clone()).is_ok()
    });
}

fn sanitize_ai_thinking_override(model_obj: &mut serde_json::Map<String, serde_json::Value>) {
    let mut remove_thinking = false;
    if let Some(t_obj) = model_obj
        .get_mut("thinking")
        .and_then(serde_json::Value::as_object_mut)
        && let Some(mode) = t_obj.get("mode").and_then(serde_json::Value::as_str)
    {
        match mode {
            "unsupported" | "toggle" | "budget" => {}
            "effort" => {
                if let Some(levels) = t_obj
                    .get_mut("levels")
                    .and_then(serde_json::Value::as_array_mut)
                {
                    levels.retain(|item| {
                        !item.is_string()
                            || serde_json::from_value::<crate::ai::ThinkingLevel>(item.clone())
                                .is_ok_and(|lvl| {
                                    !matches!(
                                        lvl,
                                        crate::ai::ThinkingLevel::Default
                                            | crate::ai::ThinkingLevel::Enabled
                                            | crate::ai::ThinkingLevel::Budget(_)
                                    )
                                })
                    });
                }
            }
            _ => {
                remove_thinking = true;
            }
        }
    }
    if remove_thinking {
        model_obj.remove("thinking");
    }
}

fn sanitize_service_route(
    obj: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    fallback: &ServiceRoute,
) {
    let Some(r) = obj.get(key).and_then(serde_json::Value::as_object) else {
        return;
    };
    let Some(kind_str) = r.get("kind").and_then(serde_json::Value::as_str) else {
        return;
    };
    let unknown_kind = !matches!(kind_str, "inherit" | "direct" | "proxy");
    let unknown_proxy_kind = kind_str == "proxy"
        && r.get("proxyKind").is_some_and(|pk| {
            pk.is_string()
                && serde_json::from_value::<crate::accounts::types::ProxyKind>(pk.clone()).is_err()
        });
    if (unknown_kind || unknown_proxy_kind)
        && let Ok(fb) = serde_json::to_value(fallback)
    {
        obj.insert(key.to_owned(), fb);
    }
}

fn sanitize_default_network_route(
    obj: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    fallback: &crate::settings::DefaultNetworkRoute,
) {
    let Some(r) = obj.get(key).and_then(serde_json::Value::as_object) else {
        return;
    };
    let Some(kind_str) = r.get("kind").and_then(serde_json::Value::as_str) else {
        return;
    };
    let unknown_kind = !matches!(kind_str, "system" | "direct" | "custom");
    let unknown_proxy_kind = kind_str == "custom"
        && r.get("proxyKind").is_some_and(|pk| {
            pk.is_string()
                && serde_json::from_value::<crate::accounts::types::ProxyKind>(pk.clone()).is_err()
        });
    if (unknown_kind || unknown_proxy_kind)
        && let Ok(fb) = serde_json::to_value(fallback)
    {
        obj.insert(key.to_owned(), fb);
    }
}

/// Decodes `PREF_APPEARANCE` from any supported client generation (`mobile-v0.1.0-beta.1`,
/// `v0.10.0`, or `v0.10.1+`), preserving newer local fields when an older writer omits them,
/// falling back unrecognized future string enum values to local values, and extracting
/// unknown future top-level keys into the opaque map.
fn decode_synced_appearance(
    bytes: &[u8],
    current_settings: &AppSettings,
) -> Result<(AppearanceSettings, Option<serde_json::Value>), AppError> {
    let current_local = &current_settings.appearance;
    let raw_val: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
    let Some(map) = raw_val.as_object() else {
        return Err(AppError::new(ErrorCode::SyncCorruptData));
    };
    if let Some(raw_fqr) = map.get("foldQuotedReplies")
        && !raw_fqr.is_boolean()
        && !raw_fqr.is_string()
    {
        return Err(AppError::new(ErrorCode::SyncCorruptData));
    }
    let resolved_mode = match (map.get("foldQuotedReplies"), map.get("quoteFoldMode")) {
        // Explicit boolean `false` from any generation always means `Never` (even if an
        // older client carried forward a stale `quoteFoldMode` key).
        (Some(serde_json::Value::Bool(false)), _) => QuoteFoldMode::Never,
        (_, Some(serde_json::Value::String(mode_str))) => {
            parse_quote_fold_mode_str(mode_str, current_local.fold_quoted_replies)
        }
        (_, Some(_)) => return Err(AppError::new(ErrorCode::SyncCorruptData)),
        // Legacy boolean `true` without `quoteFoldMode` (e.g. `mobile-v0.1.0-beta.1`):
        // preserve `ConversationOnly` if the local device already chose it.
        (Some(serde_json::Value::Bool(true)), None) => {
            if current_local.fold_quoted_replies == QuoteFoldMode::ConversationOnly {
                QuoteFoldMode::ConversationOnly
            } else {
                QuoteFoldMode::Always
            }
        }
        // Desktop `v0.10.0` / hybrid `v0.10.1+` string wire format.
        (Some(serde_json::Value::String(mode_str)), None) => {
            parse_quote_fold_mode_str(mode_str, current_local.fold_quoted_replies)
        }
        (Some(_), None) => return Err(AppError::new(ErrorCode::SyncCorruptData)),
        (None, None) => QuoteFoldMode::Always,
    };
    let mut normalized_val = raw_val.clone();
    if let Some(obj) = normalized_val.as_object_mut() {
        obj.insert(
            "foldQuotedReplies".to_owned(),
            serde_json::Value::Bool(true),
        );
        sanitize_unknown_pref_enum_strings(record_kinds::PREF_APPEARANCE, obj, current_settings);
    }
    let mut parsed: AppearanceSettings = serde_json::from_value(normalized_val)
        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
    parsed.fold_quoted_replies = resolved_mode;
    if !map.contains_key("windowTranslucency") {
        parsed.window_translucency = current_local.window_translucency;
    }
    let opaque = extract_pref_opaque_fields(record_kinds::PREF_APPEARANCE, map);
    Ok((parsed, opaque))
}

fn decode_synced_now(
    bytes: &[u8],
    current_settings: &AppSettings,
) -> Result<(NowSettings, Option<serde_json::Value>), AppError> {
    let current_local = &current_settings.now;
    let raw_val: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
    let Some(map) = raw_val.as_object() else {
        return Err(AppError::new(ErrorCode::SyncCorruptData));
    };
    let mut normalized_val = raw_val.clone();
    if let Some(obj) = normalized_val.as_object_mut() {
        sanitize_unknown_pref_enum_strings(record_kinds::PREF_NOW, obj, current_settings);
    }
    let mut parsed: NowSettings = serde_json::from_value(normalized_val)
        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
    // Older pre-ambient writers (e.g. `mobile-v0.1.0-beta.1`) omit `ambientMode` entirely;
    // keep the local device's ambient backdrop settings intact instead of resetting to default.
    if !map.contains_key("ambientMode") {
        parsed.ambient_mode = current_local.ambient_mode;
        parsed.ambient_scene = current_local.ambient_scene.clone();
    }
    let opaque = extract_pref_opaque_fields(record_kinds::PREF_NOW, map);
    Ok((parsed, opaque))
}

fn decode_synced_sidebar(
    bytes: &[u8],
    current_settings: &AppSettings,
) -> Result<(SyncedSidebarPayload, bool, Option<serde_json::Value>), AppError> {
    let raw_val: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
    let Some(map) = raw_val.as_object() else {
        return Err(AppError::new(ErrorCode::SyncCorruptData));
    };
    let has_archived_placements = map.contains_key("archivedPlacements");
    let (parsed, opaque) = decode_generic_pref::<SyncedSidebarPayload>(
        record_kinds::PREF_SIDEBAR,
        bytes,
        current_settings,
    )?;
    Ok((parsed, has_archived_placements, opaque))
}

fn is_valid_unknown_protocol_ai_connection(
    conn_obj: &serde_json::Map<String, serde_json::Value>,
) -> bool {
    let has_unknown_proto_str = conn_obj.get("protocol").is_some_and(|p| {
        p.is_string() && serde_json::from_value::<crate::ai::AiProtocol>(p.clone()).is_err()
    });
    if !has_unknown_proto_str {
        return false;
    }
    let id_ok = conn_obj
        .get("id")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|s| Uuid::parse_str(s).is_ok());
    let name_ok = conn_obj
        .get("name")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|s| !s.trim().is_empty() && !s.chars().any(char::is_control));
    let url_ok = conn_obj
        .get("baseUrl")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|u| crate::ai::validation::normalize_base_url(u).is_some());
    let proxy_ok = conn_obj
        .get("useProxy")
        .is_some_and(serde_json::Value::is_boolean);
    id_ok && name_ok && url_ok && proxy_ok
}

fn decode_synced_ai(
    bytes: &[u8],
    current_settings: &AppSettings,
) -> Result<
    (
        AiSettings,
        Option<serde_json::Value>,
        Option<StoredAiOpaqueProjection>,
    ),
    AppError,
> {
    let raw_val: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
    let Some(map) = raw_val.as_object() else {
        return Err(AppError::new(ErrorCode::SyncCorruptData));
    };

    let mut opaque_conns: Vec<serde_json::Value> = Vec::new();
    let mut opaque_conn_ids: HashSet<String> = HashSet::new();
    if let Some(conns) = map.get("connections").and_then(serde_json::Value::as_array) {
        for entry in conns {
            if let Some(conn_obj) = entry.as_object()
                && is_valid_unknown_protocol_ai_connection(conn_obj)
                && let Some(cid) = conn_obj.get("id").and_then(serde_json::Value::as_str)
                && opaque_conn_ids.insert(cid.to_owned())
            {
                opaque_conns.push(entry.clone());
            }
        }
    }
    let extract_opaque_model = |key: &str| -> Option<serde_json::Value> {
        let val = map.get(key)?;
        let m_obj = val.as_object()?;
        let cid = m_obj.get("connectionId")?.as_str()?;
        let model_id_ok = m_obj
            .get("modelId")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        let name_ok = m_obj
            .get("name")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        (opaque_conn_ids.contains(cid) && model_id_ok && name_ok).then(|| val.clone())
    };
    let ai_opaque = StoredAiOpaqueProjection {
        connections: opaque_conns,
        default_model: extract_opaque_model("defaultModel"),
        translation_model: extract_opaque_model("translationModel"),
    };
    let ai_opaque_opt = (!ai_opaque.is_empty()).then_some(ai_opaque);

    let mut normalized_val = raw_val.clone();
    if let Some(obj) = normalized_val.as_object_mut() {
        sanitize_unknown_pref_enum_strings(record_kinds::PREF_AI, obj, current_settings);
    }
    let parsed: AiSettings = serde_json::from_value(normalized_val)
        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
    let opaque = extract_pref_opaque_fields(record_kinds::PREF_AI, map);
    Ok((parsed, opaque, ai_opaque_opt))
}

fn decode_generic_pref<T: serde::de::DeserializeOwned>(
    kind: &str,
    bytes: &[u8],
    current_settings: &AppSettings,
) -> Result<(T, Option<serde_json::Value>), AppError> {
    let raw_val: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
    let Some(map) = raw_val.as_object() else {
        return Err(AppError::new(ErrorCode::SyncCorruptData));
    };
    let mut normalized_val = raw_val.clone();
    if let Some(obj) = normalized_val.as_object_mut() {
        sanitize_unknown_pref_enum_strings(kind, obj, current_settings);
    }
    let parsed: T = serde_json::from_value(normalized_val)
        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
    let opaque = extract_pref_opaque_fields(kind, map);
    Ok((parsed, opaque))
}

fn compute_remotely_tombstoned_accounts(
    existing_rows: &HashMap<String, E2eeSyncRecordRow>,
    account_aliases: &BTreeMap<String, String>,
    pending_rebound_accounts: &BTreeSet<String>,
) -> HashSet<String> {
    let mut tombstoned: HashSet<String> = existing_rows
        .values()
        .filter(|r| r.kind == record_kinds::ACCOUNT && r.deleted && !r.dirty)
        .map(|r| r.record_id.clone())
        .collect();
    // If a local account was remotely tombstoned under its own UUID and later rebound
    // via `account_aliases` to a newly re-added remote vault account UUID that has NOT
    // yet been applied locally, suppress both IDs during collection so the re-added
    // remote account wins cleanly instead of being overwritten by a fresh local HLC.
    for (local_id, vault_id) in account_aliases {
        let local_key = format!("{}:{local_id}", record_kinds::ACCOUNT);
        let vault_key = format!("{}:{vault_id}", record_kinds::ACCOUNT);
        let local_tombstoned = existing_rows
            .get(&local_key)
            .is_some_and(|r| r.deleted && !r.dirty);
        let vault_live = existing_rows.get(&vault_key).is_some_and(|r| !r.deleted);
        if (local_tombstoned || pending_rebound_accounts.contains(vault_id)) && !vault_live {
            tombstoned.insert(local_id.clone());
            tombstoned.insert(vault_id.clone());
        }
    }
    tombstoned
}

#[derive(Serialize)]
#[serde(untagged)]
enum WireAiItem<'a, T> {
    Known(&'a T),
    Opaque(&'a serde_json::Value),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SyncedAiWire<'a> {
    connections: Vec<WireAiItem<'a, crate::ai::AiConnection>>,
    default_model: Option<WireAiItem<'a, crate::ai::AiModelRef>>,
    translation_model: Option<WireAiItem<'a, crate::ai::AiModelRef>>,
    route: &'a ServiceRoute,
}

/// Single canonical projection for every JSON-object preference singleton.
///
/// Called by BOTH `collect_local_records` and `apply_remote_winners_inner` (post-apply
/// `payload_hash` computation) so local tracking hashes always match the next collection
/// byte-for-byte with zero spurious HLC ticks.
#[allow(clippy::too_many_arguments)]
fn project_pref_record_bytes(
    kind: &str,
    s: &AppSettings,
    storage: &crate::storage::Storage,
    categories: &E2eeSyncCategories,
    account_aliases: &BTreeMap<String, String>,
    remotely_tombstoned_accounts: &HashSet<String>,
    opaque: Option<&serde_json::Value>,
    ai_opaque: Option<&StoredAiOpaqueProjection>,
) -> Result<Vec<u8>, AppError> {
    let map_account_id = |local_id: &str| -> String {
        account_aliases
            .get(local_id)
            .cloned()
            .unwrap_or_else(|| local_id.to_owned())
    };
    let is_remote_account = |id: &str| {
        !storage
            .account_backend(id)
            .ok()
            .is_some_and(|b| b.backend == crate::accounts::backend::MailBackend::Local)
    };

    let mut bytes = match kind {
        record_kinds::PREF_NETWORK => {
            serde_json::to_vec(&s.network).map_err(|_| AppError::new(ErrorCode::Internal))?
        }
        record_kinds::PREF_OFFLINE => serde_json::to_vec(&SyncedPrefOfflinePayload {
            offline_window: match s.mail.offline_window {
                OfflineWindow::Invalid => OfflineWindow::Off,
                valid => valid,
            },
        })
        .map_err(|_| AppError::new(ErrorCode::Internal))?,
        record_kinds::PREF_GENERAL => {
            let mut general = s.general.clone();
            // Normalize strictly device-local desktop lifecycle fields so local
            // toggles never produce phantom `PREF_GENERAL` dirty diffs.
            general.download_directory = None;
            general.auto_update = true;
            general.update_source = UpdateSource::Github;
            general.close_behavior = CloseBehavior::Ask;
            general.release_ui_in_background = false;
            general.linux_graphics_compatibility = false;
            general.show_menu_bar_icon = true;
            general.show_menu_bar_unread_count = true;
            general.hide_dock_in_background = false;
            general.silent_start = false;
            serde_json::to_vec(&general).map_err(|_| AppError::new(ErrorCode::Internal))?
        }
        record_kinds::PREF_APPEARANCE => encode_synced_appearance_bytes(&s.appearance)?,
        record_kinds::PREF_MAIL => {
            let mut mail_for_sync = s.mail.clone();
            mail_for_sync.offline_window = OfflineWindow::Off;
            let mut mapped_archive_modes = BTreeMap::new();
            for (acct_id, mode) in &s.mail.account_archive_modes {
                if !is_remote_account(acct_id) {
                    continue;
                }
                let mapped = map_account_id(acct_id);
                if remotely_tombstoned_accounts.contains(&mapped) {
                    continue;
                }
                mapped_archive_modes.insert(mapped, *mode);
            }
            mail_for_sync.account_archive_modes = mapped_archive_modes;
            serde_json::to_vec(&mail_for_sync).map_err(|_| AppError::new(ErrorCode::Internal))?
        }
        record_kinds::PREF_SECURITY => {
            serde_json::to_vec(&s.security).map_err(|_| AppError::new(ErrorCode::Internal))?
        }
        record_kinds::PREF_COMPOSE => {
            let mut compose = s.compose.clone();
            if !compose.default_account_id.is_empty() {
                compose.default_account_id = map_account_id(&compose.default_account_id);
            }
            serde_json::to_vec(&compose).map_err(|_| AppError::new(ErrorCode::Internal))?
        }
        record_kinds::PREF_TRANSLATION => {
            let mut translation = s.translation.clone();
            if !categories.network_routes {
                translation.route = ServiceRoute::Inherit;
            }
            serde_json::to_vec(&translation).map_err(|_| AppError::new(ErrorCode::Internal))?
        }
        record_kinds::PREF_ASSISTANT => {
            let mut assistant = s.assistant.clone();
            assistant.excluded_accounts = assistant
                .excluded_accounts
                .into_iter()
                .map(|id| map_account_id(&id))
                .collect();
            serde_json::to_vec(&assistant).map_err(|_| AppError::new(ErrorCode::Internal))?
        }
        record_kinds::PREF_NOW => {
            serde_json::to_vec(&s.now).map_err(|_| AppError::new(ErrorCode::Internal))?
        }
        record_kinds::PREF_AI => {
            let mut ai = s.ai.clone();
            if !categories.network_routes {
                ai.route = ServiceRoute::Inherit;
            }
            if let Some(proj) = ai_opaque.filter(|p| !p.is_empty()) {
                let known_ids: HashSet<&str> =
                    ai.connections.iter().map(|c| c.id.as_str()).collect();
                let mut active_opaque_ids: HashSet<&str> = HashSet::new();
                let mut wire_conns: Vec<WireAiItem<'_, crate::ai::AiConnection>> =
                    ai.connections.iter().map(WireAiItem::Known).collect();
                for raw_conn in &proj.connections {
                    if let Some(cid) = raw_conn
                        .as_object()
                        .and_then(|o| o.get("id"))
                        .and_then(serde_json::Value::as_str)
                        && !known_ids.contains(cid)
                        && active_opaque_ids.insert(cid)
                    {
                        wire_conns.push(WireAiItem::Opaque(raw_conn));
                    }
                }
                let default_model = if let Some(dm) = ai.default_model.as_ref() {
                    Some(WireAiItem::Known(dm))
                } else {
                    proj.default_model
                        .as_ref()
                        .filter(|v| {
                            v.as_object()
                                .and_then(|m| m.get("connectionId"))
                                .and_then(serde_json::Value::as_str)
                                .is_some_and(|cid| active_opaque_ids.contains(cid))
                        })
                        .map(WireAiItem::Opaque)
                };
                let translation_model = if let Some(tm) = ai.translation_model.as_ref() {
                    Some(WireAiItem::Known(tm))
                } else {
                    proj.translation_model
                        .as_ref()
                        .filter(|v| {
                            v.as_object()
                                .and_then(|m| m.get("connectionId"))
                                .and_then(serde_json::Value::as_str)
                                .is_some_and(|cid| active_opaque_ids.contains(cid))
                        })
                        .map(WireAiItem::Opaque)
                };
                let wire = SyncedAiWire {
                    connections: wire_conns,
                    default_model,
                    translation_model,
                    route: &ai.route,
                };
                serde_json::to_vec(&wire).map_err(|_| AppError::new(ErrorCode::Internal))?
            } else {
                serde_json::to_vec(&ai).map_err(|_| AppError::new(ErrorCode::Internal))?
            }
        }
        record_kinds::ACCOUNT_ORDER => {
            let mut mapped_order = Vec::new();
            let mut seen_order = HashSet::new();
            for id in &s.layout.account_order {
                if !is_remote_account(id) {
                    continue;
                }
                let mapped = map_account_id(id);
                if remotely_tombstoned_accounts.contains(&mapped) {
                    continue;
                }
                if seen_order.insert(mapped.clone()) {
                    mapped_order.push(mapped);
                }
            }
            serde_json::to_vec(&SyncedAccountOrderPayload {
                account_ids: mapped_order,
            })
            .map_err(|_| AppError::new(ErrorCode::Internal))?
        }
        record_kinds::PREF_SIDEBAR => {
            let mut pinned_items = Vec::new();
            for token in &s.layout.sidebar.pinned_order {
                if let Some(tag_id) = token.strip_prefix("tag:") {
                    pinned_items.push(SyncedPinnedItem::Tag {
                        id: tag_id.to_owned(),
                    });
                } else if let Some(folder_id) = token.strip_prefix("folder:")
                    && let Ok(Some((acct_id, remote_name))) = storage.remote_folder_by_id(folder_id)
                {
                    let mapped = map_account_id(&acct_id);
                    if !remotely_tombstoned_accounts.contains(&mapped) {
                        pinned_items.push(SyncedPinnedItem::Folder {
                            account_id: mapped,
                            remote_name,
                        });
                    }
                }
            }
            let mut archived_by_account: BTreeMap<String, SyncedArchivedAnchor> = BTreeMap::new();
            for (acct_id, anchor) in &s.layout.sidebar.archived_placement {
                if !is_remote_account(acct_id) {
                    continue;
                }
                let mapped = map_account_id(acct_id);
                if remotely_tombstoned_accounts.contains(&mapped) {
                    continue;
                }
                if anchor == "__start__" {
                    archived_by_account.insert(mapped, SyncedArchivedAnchor::Start);
                } else if let Ok(Some((folder_acct_id, remote_name))) =
                    storage.remote_folder_by_id(anchor)
                    && folder_acct_id == *acct_id
                {
                    archived_by_account
                        .insert(mapped, SyncedArchivedAnchor::AfterFolder { remote_name });
                }
            }
            let archived_placements: Vec<SyncedArchivedPlacement> = archived_by_account
                .into_iter()
                .map(|(account_id, anchor)| SyncedArchivedPlacement { account_id, anchor })
                .collect();
            let sidebar_payload = SyncedSidebarPayload {
                header: s.layout.sidebar.header.clone(),
                main: s.layout.sidebar.main.clone(),
                more: s.layout.sidebar.more.clone(),
                hidden: s.layout.sidebar.hidden.clone(),
                sections: s.layout.sidebar.sections.clone(),
                hide_tags_section: s.layout.sidebar.hide_tags_section,
                pinned_tag_ids: s.layout.sidebar.pinned_tag_ids.clone(),
                pinned_items,
                archived_placements,
            };
            serde_json::to_vec(&sidebar_payload).map_err(|_| AppError::new(ErrorCode::Internal))?
        }
        record_kinds::PREF_ALERT_RULES => {
            let mut muted_accounts: Vec<String> = s
                .notifications
                .muted_accounts
                .iter()
                .filter(|id| is_remote_account(id))
                .map(|id| map_account_id(id))
                .filter(|id| !remotely_tombstoned_accounts.contains(id))
                .collect();
            muted_accounts.sort();
            muted_accounts.dedup();
            let mut badge_excluded_accounts: Vec<String> = s
                .badge
                .excluded_accounts
                .iter()
                .filter(|id| is_remote_account(id))
                .map(|id| map_account_id(id))
                .filter(|id| !remotely_tombstoned_accounts.contains(id))
                .collect();
            badge_excluded_accounts.sort();
            badge_excluded_accounts.dedup();
            let alert_rules = SyncedAlertRulesPayload {
                muted_accounts,
                muted_senders: s.notifications.muted_senders.clone(),
                notification_scope: s.notifications.effective_scope(),
                badge_excluded_accounts,
                badge_include_reminders: s.badge.include_reminders,
            };
            serde_json::to_vec(&alert_rules).map_err(|_| AppError::new(ErrorCode::Internal))?
        }
        _ => return Err(AppError::new(ErrorCode::Internal)),
    };

    append_pref_opaque_fields(kind, &mut bytes, opaque)?;
    Ok(bytes)
}

/// Validates wire syntax, cryptographic payloads, storage domain invariants,
/// and scratch `AppSettings` normalization for every decrypted non-deleted
/// record BEFORE any BlobStore, SQLite, SettingsStore, or SecretStore mutation
/// occurs (Fail-Closed).
fn prevalidate_wire_payloads(
    decrypted: &[(String, SyncRecordEnvelope, Zeroizing<Vec<u8>>)],
    categories: &E2eeSyncCategories,
    current_settings: &AppSettings,
    storage: &crate::storage::Storage,
    account_id_remap: &HashMap<String, String>,
    remote_has_pref_offline: bool,
) -> Result<(), AppError> {
    let mut pref_general: Option<GeneralSettings> = None;
    let mut pref_appearance: Option<AppearanceSettings> = None;
    let mut pref_mail: Option<MailSettings> = None;
    let mut pref_security: Option<SecuritySettings> = None;
    let mut pref_compose: Option<ComposeSettings> = None;
    let mut pref_translation: Option<TranslationSettings> = None;
    let mut pref_assistant: Option<AssistantSettings> = None;
    let mut pref_now: Option<NowSettings> = None;
    let mut pref_ai: Option<AiSettings> = None;
    let mut pref_network: Option<NetworkSettings> = None;
    let mut pref_offline: Option<OfflineWindow> = None;
    let mut pref_account_order: Option<SyncedAccountOrderPayload> = None;
    let mut pref_alert_rules: Option<SyncedAlertRulesPayload> = None;

    for (_key, env, plain) in decrypted {
        if env.deleted {
            continue;
        }
        match env.kind.as_str() {
            record_kinds::ACCOUNT => {
                serde_json::from_slice::<SyncedAccountPayload>(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
            }
            record_kinds::SENDER_IDENTITY => {
                serde_json::from_slice::<SyncedIdentityPayload>(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
            }
            record_kinds::IDENTITY_DISMISSAL => {
                serde_json::from_slice::<SyncedIdentityDismissalPayload>(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
            }
            record_kinds::SIGNATURE => {
                serde_json::from_slice::<SyncedSignaturePayload>(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
            }
            record_kinds::SIGNATURE_BINDING => {
                let p: SyncedSignatureBindingPayload = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                if !matches!(p.scope.as_str(), "account" | "identity") {
                    return Err(AppError::new(ErrorCode::SyncCorruptData));
                }
            }
            record_kinds::SIGNATURE_REPLY_BINDING => {
                let p: SyncedSignatureBindingPayload = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                let valid = match p.scope.as_str() {
                    "global" => matches!(
                        (p.mode.as_str(), p.signature_id.is_some()),
                        ("none", false) | ("specific", true)
                    ),
                    "account" => matches!(
                        (p.mode.as_str(), p.signature_id.is_some()),
                        ("followGlobal" | "sameAsNew" | "none", false) | ("specific", true)
                    ),
                    "identity" => matches!(
                        (p.mode.as_str(), p.signature_id.is_some()),
                        ("followAccount" | "sameAsNew" | "none", false) | ("specific", true)
                    ),
                    _ => false,
                };
                if !valid {
                    return Err(AppError::new(ErrorCode::SyncCorruptData));
                }
            }
            record_kinds::TEMPLATE => {
                serde_json::from_slice::<SyncedTemplatePayload>(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
            }
            record_kinds::TEMPLATE_BINDING => {
                let p: SyncedTemplateBindingPayload = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                let valid = match p.scope.as_str() {
                    "default" => true,
                    "account" | "identity" => p.target_id.is_some(),
                    _ => false,
                };
                if !valid {
                    return Err(AppError::new(ErrorCode::SyncCorruptData));
                }
            }
            record_kinds::MAIL_CATEGORY => {
                let p: crate::storage::categories::SyncedMailCategoryPayload =
                    serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                crate::storage::categories::validate_synced_mail_category(&p)?;
            }
            record_kinds::MAIL_TAG => {
                let p: SyncedMailTagPayload = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                let name = p.name.trim();
                let color = p.color.trim().to_ascii_lowercase();
                let valid_uuid = Uuid::parse_str(&p.id).is_ok() && p.id.len() == 36;
                let valid_name = !name.is_empty() && name.chars().count() <= 64 && name.len() <= 64;
                let valid_color = color.len() == 7
                    && color.starts_with('#')
                    && color[1..]
                        .bytes()
                        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
                if !valid_uuid || !valid_name || !valid_color {
                    return Err(AppError::new(ErrorCode::SyncCorruptData));
                }
            }
            record_kinds::MESSAGE_TAG => {
                serde_json::from_slice::<SyncedMessageTagPayload>(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
            }
            record_kinds::SENDER_RULE => {
                let p: SyncedSenderRulePayload = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                let addr = p.address.trim();
                if addr.is_empty() || (p.is_priority && p.is_blocked) {
                    return Err(AppError::new(ErrorCode::SyncCorruptData));
                }
            }
            record_kinds::MAIL_RULE => {
                let p: SyncedMailRulePayload = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                crate::storage::rules::validate_synced_mail_rule(&p)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                if let Some(acct_id) = p.account_id.as_deref() {
                    let target_acct = account_id_remap
                        .get(acct_id)
                        .map(String::as_str)
                        .unwrap_or(acct_id);
                    if storage
                        .account_backend(target_acct)
                        .ok()
                        .is_some_and(|b| b.backend == crate::accounts::backend::MailBackend::Local)
                    {
                        return Err(AppError::new(ErrorCode::SyncCorruptData));
                    }
                }
            }
            record_kinds::CONTACT_GROUP => {
                let p: SyncedContactGroupPayload = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                let name = p.name.trim();
                if p.id.trim().is_empty()
                    || name.is_empty()
                    || name.chars().count() > crate::contacts::MAX_CONTACT_GROUP_NAME_CHARS
                    || name.chars().any(char::is_control)
                {
                    return Err(AppError::new(ErrorCode::SyncCorruptData));
                }
            }
            record_kinds::CONTACT => {
                let p: SyncedContactPayload = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                let display_name = p.display_name.trim();
                if p.id.trim().is_empty()
                    || display_name.is_empty()
                    || display_name.chars().count()
                        > crate::contacts::MAX_CONTACT_DISPLAY_NAME_CHARS
                    || display_name.chars().any(char::is_control)
                    || p.emails.is_empty()
                    || p.emails.len() > crate::contacts::MAX_CONTACT_EMAILS
                {
                    return Err(AppError::new(ErrorCode::SyncCorruptData));
                }
                let check_field = |raw: &str, max: usize, allow_newlines: bool| -> bool {
                    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
                    let trimmed = normalized.trim();
                    let invalid = if allow_newlines {
                        trimmed
                            .chars()
                            .any(|c| c.is_control() && c != '\n' && c != '\t')
                    } else {
                        trimmed.chars().any(char::is_control)
                    };
                    trimmed.chars().count() <= max && !invalid
                };
                if !check_field(&p.company, crate::contacts::MAX_CONTACT_FIELD_CHARS, false)
                    || !check_field(&p.title, crate::contacts::MAX_CONTACT_FIELD_CHARS, false)
                    || !check_field(&p.phone, crate::contacts::MAX_CONTACT_FIELD_CHARS, false)
                    || !check_field(&p.notes, crate::contacts::MAX_CONTACT_NOTES_CHARS, true)
                {
                    return Err(AppError::new(ErrorCode::SyncCorruptData));
                }
                if let Some(extra) = p.vcard_extra.as_deref().filter(|v| !v.trim().is_empty())
                    && (extra.len() > crate::contacts::MAX_VCARD_EXTRA_BYTES
                        || serde_json::from_str::<Vec<String>>(extra).is_err())
                {
                    return Err(AppError::new(ErrorCode::SyncCorruptData));
                }
                for email in &p.emails {
                    if crate::accounts::contacts::normalize_exact_sender_address(
                        &email.address,
                        "emails",
                    )
                    .is_err()
                    {
                        return Err(AppError::new(ErrorCode::SyncCorruptData));
                    }
                }
            }
            record_kinds::SENT_FOLDER_TARGET => {
                let p: SyncedSentFolderTargetPayload = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                if !matches!(p.scope.as_str(), "account" | "identity") {
                    return Err(AppError::new(ErrorCode::SyncCorruptData));
                }
            }
            record_kinds::FOLDER_ROLE_OVERRIDE => {
                let p: SyncedFolderRoleOverridePayload = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                if !matches!(
                    p.role.as_str(),
                    "sent" | "drafts" | "archive" | "junk" | "trash"
                ) {
                    return Err(AppError::new(ErrorCode::SyncCorruptData));
                }
            }
            record_kinds::FOLDER_PREF => {
                serde_json::from_slice::<SyncedFolderPrefPayload>(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
            }
            record_kinds::CONTACT_AGGREGATION => {
                let p: SyncedContactAggregationPayload = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                let address = p.address.trim().to_ascii_lowercase();
                if address.is_empty() || !address.contains('@') {
                    return Err(AppError::new(ErrorCode::SyncCorruptData));
                }
                if !p.exempt
                    && !p.sender_name_key.is_empty()
                    && p.sender_name.as_deref().is_none_or(str::is_empty)
                {
                    return Err(AppError::new(ErrorCode::SyncCorruptData));
                }
            }
            record_kinds::CONTACT_SUPPRESSION => {
                let p: SyncedContactSuppressionPayload = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                let normalized = p.address.trim().to_ascii_lowercase();
                if !normalized
                    .split_once('@')
                    .is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty())
                {
                    return Err(AppError::new(ErrorCode::SyncCorruptData));
                }
            }
            record_kinds::OPENPGP_KEY => {
                let payload: SyncedOpenPgpKeyPayload = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                if payload.fingerprint != env.id {
                    return Err(AppError::new(ErrorCode::SyncCorruptData));
                }
                let raw = B64
                    .decode(&payload.public_key_b64)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                let parsed = crate::openpgp::public_from_bytes(&raw)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                let cleaned = crate::openpgp::clean(parsed)
                    .ok_or_else(|| AppError::new(ErrorCode::SyncCorruptData))?;
                if crate::openpgp::fingerprint_hex(&cleaned) != payload.fingerprint {
                    return Err(AppError::new(ErrorCode::SyncCorruptData));
                }
            }
            record_kinds::SECRET_OPENPGP if categories.openpgp && categories.secrets => {
                let payload: SyncedOpenPgpSecretPayload = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                if payload.fingerprint != env.id {
                    return Err(AppError::new(ErrorCode::SyncCorruptData));
                }
                let raw = Zeroizing::new(
                    B64.decode(&payload.secret_key_b64)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?,
                );
                crate::openpgp::validate_synced_secret(&raw, &payload.fingerprint)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
            }
            record_kinds::OPENPGP_SENDER_KEY => {
                let p: SyncedOpenPgpSenderKeyPayload = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                crate::openpgp::normalize_fingerprint(&p.fingerprint, "fingerprint")
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
            }
            record_kinds::ACCOUNT_ORDER => {
                let (parsed, _) = decode_generic_pref::<SyncedAccountOrderPayload>(
                    &env.kind,
                    plain,
                    current_settings,
                )?;
                pref_account_order = Some(parsed);
            }
            record_kinds::PREF_SIDEBAR => {
                decode_synced_sidebar(plain, current_settings)?;
            }
            record_kinds::PREF_ALERT_RULES => {
                let (parsed, _) = decode_generic_pref::<SyncedAlertRulesPayload>(
                    &env.kind,
                    plain,
                    current_settings,
                )?;
                pref_alert_rules = Some(parsed);
            }
            record_kinds::PREF_GENERAL => {
                let (parsed, _) =
                    decode_generic_pref::<GeneralSettings>(&env.kind, plain, current_settings)?;
                pref_general = Some(parsed);
            }
            record_kinds::PREF_APPEARANCE => {
                let (parsed, _) = decode_synced_appearance(plain, current_settings)?;
                pref_appearance = Some(parsed);
            }
            record_kinds::PREF_MAIL => {
                let (parsed, _) =
                    decode_generic_pref::<MailSettings>(&env.kind, plain, current_settings)?;
                pref_mail = Some(parsed);
            }
            record_kinds::PREF_SECURITY => {
                let (parsed, _) =
                    decode_generic_pref::<SecuritySettings>(&env.kind, plain, current_settings)?;
                pref_security = Some(parsed);
            }
            record_kinds::PREF_COMPOSE => {
                let (parsed, _) =
                    decode_generic_pref::<ComposeSettings>(&env.kind, plain, current_settings)?;
                pref_compose = Some(parsed);
            }
            record_kinds::PREF_TRANSLATION => {
                let (parsed, _) =
                    decode_generic_pref::<TranslationSettings>(&env.kind, plain, current_settings)?;
                pref_translation = Some(parsed);
            }
            record_kinds::PREF_ASSISTANT => {
                let (parsed, _) =
                    decode_generic_pref::<AssistantSettings>(&env.kind, plain, current_settings)?;
                pref_assistant = Some(parsed);
            }
            record_kinds::PREF_NOW => {
                let (parsed, _) = decode_synced_now(plain, current_settings)?;
                pref_now = Some(parsed);
            }
            record_kinds::PREF_PROFILES => {
                decode_profile_bytes(plain)?
                    .normalized()
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
            }
            record_kinds::ACCOUNT_GROUPS => {
                decode_account_groups_bytes(plain)?;
            }
            record_kinds::PREF_AI => {
                let (parsed, _, _) = decode_synced_ai(plain, current_settings)?;
                pref_ai = Some(parsed);
            }
            record_kinds::PREF_NETWORK if categories.network_routes => {
                let (parsed, _) =
                    decode_generic_pref::<NetworkSettings>(&env.kind, plain, current_settings)?;
                pref_network = Some(parsed.sanitized());
            }
            record_kinds::PREF_OFFLINE if categories.offline_cache => {
                let (parsed, _) = decode_generic_pref::<SyncedPrefOfflinePayload>(
                    &env.kind,
                    plain,
                    current_settings,
                )?;
                pref_offline = Some(parsed.offline_window);
            }
            record_kinds::ACCOUNT_OFFLINE if categories.offline_cache => {
                let raw: serde_json::Value = serde_json::from_slice(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                if let Some(v) = raw.as_object().and_then(|m| m.get("offlineWindow"))
                    && !v.is_null()
                    && !v.is_string()
                {
                    return Err(AppError::new(ErrorCode::SyncCorruptData));
                }
                serde_json::from_value::<SyncedAccountOfflinePayload>(raw)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
            }
            record_kinds::SECRET_ACCOUNT if categories.secrets => {
                serde_json::from_slice::<AccountSecretPayload>(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
            }
            record_kinds::SECRET_IDENTITY_SMTP if categories.secrets => {
                serde_json::from_slice::<IdentitySmtpSecretPayload>(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
            }
            record_kinds::SECRET_AI if categories.secrets => {
                serde_json::from_slice::<AiSecretPayload>(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
            }
            record_kinds::SECRET_TRANSLATION if categories.secrets => {
                serde_json::from_slice::<TranslationSecretPayload>(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
            }
            record_kinds::SECRET_NETWORK if categories.network_routes && categories.secrets => {
                serde_json::from_slice::<NetworkSecretPayload>(plain)
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
            }
            _ => {}
        }
    }

    let any_pref = pref_general.is_some()
        || pref_appearance.is_some()
        || pref_mail.is_some()
        || pref_security.is_some()
        || pref_compose.is_some()
        || pref_translation.is_some()
        || pref_assistant.is_some()
        || pref_now.is_some()
        || pref_ai.is_some()
        || pref_network.is_some()
        || pref_offline.is_some()
        || pref_account_order.is_some()
        || pref_alert_rules.is_some();

    if any_pref {
        let synced_offline_window = if !categories.offline_cache {
            None
        } else if let Some(explicit) = pref_offline {
            Some(explicit)
        } else if let Some(mail) = pref_mail.as_ref() {
            if remote_has_pref_offline {
                None
            } else {
                Some(mail.offline_window)
            }
        } else {
            None
        };
        crate::settings::merge_synced_settings(
            current_settings,
            categories.network_routes,
            synced_offline_window,
            |app| {
                if let Some(v) = pref_general {
                    app.general = v;
                }
                if let Some(v) = pref_appearance {
                    app.appearance = v;
                }
                if let Some(mut v) = pref_mail {
                    v.account_archive_modes = v
                        .account_archive_modes
                        .into_iter()
                        .map(|(id, mode)| {
                            let local = account_id_remap.get(&id).cloned().unwrap_or(id);
                            (local, mode)
                        })
                        .collect();
                    app.mail = v;
                }
                if let Some(v) = pref_security {
                    app.security = v;
                }
                if let Some(mut v) = pref_compose {
                    if let Some(local_id) = account_id_remap.get(&v.default_account_id) {
                        v.default_account_id = local_id.clone();
                    }
                    app.compose = v;
                }
                if let Some(mut v) = pref_translation {
                    if !categories.network_routes {
                        v.route = app.translation.route.clone();
                    }
                    app.translation = v;
                }
                if let Some(mut v) = pref_assistant {
                    v.excluded_accounts = v
                        .excluded_accounts
                        .into_iter()
                        .map(|id| account_id_remap.get(&id).cloned().unwrap_or(id))
                        .collect();
                    app.assistant = v;
                }
                if let Some(v) = pref_now {
                    app.now = v;
                }
                if let Some(mut v) = pref_ai {
                    if !categories.network_routes {
                        v.route = app.ai.route.clone();
                    }
                    app.ai = v;
                }
                if let Some(v) = pref_network {
                    app.network = v;
                }
                if let Some(order) = pref_account_order {
                    let mut next_order = Vec::new();
                    let mut seen = HashSet::new();
                    for id in order.account_ids {
                        let local_id = account_id_remap.get(&id).cloned().unwrap_or(id);
                        if seen.insert(local_id.clone()) {
                            next_order.push(local_id);
                        }
                    }
                    for local_id in &app.layout.account_order {
                        if seen.insert(local_id.clone()) {
                            next_order.push(local_id.clone());
                        }
                    }
                    app.layout.account_order = next_order;
                }
                if let Some(rules) = pref_alert_rules {
                    app.notifications.muted_accounts = rules
                        .muted_accounts
                        .into_iter()
                        .map(|id| account_id_remap.get(&id).cloned().unwrap_or(id))
                        .collect();
                    app.notifications.muted_senders = rules.muted_senders;
                    app.notifications.scope = rules.notification_scope;
                    app.notifications.priority_only =
                        rules.notification_scope == NotificationScope::PriorityOnly;
                    app.badge.excluded_accounts = rules
                        .badge_excluded_accounts
                        .into_iter()
                        .map(|id| account_id_remap.get(&id).cloned().unwrap_or(id))
                        .collect();
                    app.badge.include_reminders = rules.badge_include_reminders;
                }
            },
        )
        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
    }

    Ok(())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SyncedAlertRulesPayload {
    muted_accounts: Vec<String>,
    muted_senders: Vec<String>,
    notification_scope: NotificationScope,
    badge_excluded_accounts: Vec<String>,
    badge_include_reminders: bool,
}

#[derive(Clone, Copy)]
pub(super) enum ProfileTransfer<'a> {
    Cloud(Option<&'a BTreeMap<String, SyncRecordEnvelope>>),
    Backup,
}

impl<'a> ProfileTransfer<'a> {
    fn manifest(self) -> Option<&'a BTreeMap<String, SyncRecordEnvelope>> {
        match self {
            Self::Cloud(records) => records,
            Self::Backup => None,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProfilePreferences<'a> {
    profiles: &'a [MailProfile],
    shortcut_slots: &'a [Option<Uuid>],
    #[serde(skip_serializing_if = "Option::is_none")]
    active_profile_id: Option<Uuid>,
}

fn profile_bytes(
    state: &ProfilesSettings,
    transfer: ProfileTransfer<'_>,
) -> Result<Vec<u8>, AppError> {
    serde_json::to_vec(&ProfilePreferences {
        profiles: &state.profiles,
        shortcut_slots: &state.shortcut_slots,
        active_profile_id: match transfer {
            ProfileTransfer::Cloud(_) => None,
            ProfileTransfer::Backup => state.active_profile_id,
        },
    })
    .map_err(|_| AppError::new(ErrorCode::Internal))
}

fn decode_profile_bytes(bytes: &[u8]) -> Result<ProfilesSettings, AppError> {
    serde_json::from_slice::<ProfilesSettings>(bytes)
        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?
        .normalized()
        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))
}

fn profile_mailboxes(service: &AccountService) -> Result<HashMap<Uuid, bool>, AppError> {
    Ok(service
        .list()?
        .into_iter()
        .filter(|account| !matches!(account.connection, MailConnection::Local { .. }))
        .filter_map(|account| Some((Uuid::parse_str(&account.id).ok()?, account.can_send())))
        .collect())
}

fn remap_profile_mailboxes(
    mut state: ProfilesSettings,
    mut resolve: impl FnMut(Uuid) -> Option<(Uuid, bool)>,
) -> ProfilesSettings {
    for profile in &mut state.profiles {
        profile.account_ids = profile
            .account_ids
            .iter()
            .filter_map(|id| resolve(*id).map(|(id, _)| id))
            .collect();
        profile.account_ids.sort_unstable();
        profile.account_ids.dedup();
        profile.default_sender_account_id = profile
            .default_sender_account_id
            .and_then(&mut resolve)
            .and_then(|(id, can_send)| {
                (can_send && profile.account_ids.contains(&id)).then_some(id)
            });
    }
    state
}

fn portable_profiles(
    state: ProfilesSettings,
    mailboxes: &HashMap<Uuid, bool>,
    account_aliases: &BTreeMap<String, String>,
    tombstoned_accounts: &HashSet<String>,
) -> ProfilesSettings {
    remap_profile_mailboxes(state, |id| {
        let can_send = *mailboxes.get(&id)?;
        let id_text = id.to_string();
        let vault_id = account_aliases.get(&id_text).unwrap_or(&id_text);
        if tombstoned_accounts.contains(vault_id) {
            return None;
        }
        Some((Uuid::parse_str(vault_id).ok()?, can_send))
    })
}

fn preserve_unavailable_memberships(
    portable: &mut ProfilesSettings,
    remote: ProfilesSettings,
    known_mailboxes: &HashSet<String>,
    tombstoned_accounts: &HashSet<String>,
    previous_projection: Option<&StoredProfilesProjection>,
) {
    let unavailable = |account_id: Uuid| {
        let id = account_id.to_string();
        !tombstoned_accounts.contains(&id)
            && (!known_mailboxes.contains(&id)
                || previous_projection.is_some_and(|projection| {
                    projection.unavailable_accounts.contains(&account_id)
                }))
    };
    let remote_by_id: HashMap<_, _> = remote.profiles.into_iter().map(|p| (p.id, p)).collect();
    for profile in &mut portable.profiles {
        let Some(remote) = remote_by_id.get(&profile.id) else {
            continue;
        };
        profile.account_ids.extend(
            remote
                .account_ids
                .iter()
                .copied()
                .filter(|id| unavailable(*id)),
        );
        profile.account_ids.sort_unstable();
        profile.account_ids.dedup();
        if profile.default_sender_account_id.is_none() {
            profile.default_sender_account_id = remote
                .default_sender_account_id
                .filter(|id| unavailable(*id) && profile.account_ids.contains(id));
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SyncedAccountGroupsPayload {
    pub(super) groups: Vec<AccountGroup>,
    pub(super) tree_order: Vec<String>,
}

/// Lenient wire representations for `pref_account_groups` so future builds can
/// add per-group fields without breaking sync on older versions.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct WireAccountGroup {
    id: Uuid,
    name: String,
    color: Option<String>,
    account_ids: Vec<Uuid>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct WireAccountGroupsPayload {
    groups: Vec<WireAccountGroup>,
    tree_order: Vec<String>,
}

fn account_groups_bytes(state: &SyncedAccountGroupsPayload) -> Result<Vec<u8>, AppError> {
    serde_json::to_vec(state).map_err(|_| AppError::new(ErrorCode::Internal))
}

pub(super) fn decode_account_groups_bytes(
    bytes: &[u8],
) -> Result<SyncedAccountGroupsPayload, AppError> {
    let payload: WireAccountGroupsPayload =
        serde_json::from_slice(bytes).map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
    let layout = LayoutSettings {
        account_groups: payload
            .groups
            .into_iter()
            .map(|group| AccountGroup {
                id: group.id,
                name: group.name,
                color: group.color,
                account_ids: group.account_ids,
            })
            .collect(),
        account_tree_order: payload.tree_order,
        ..LayoutSettings::default()
    };
    let groups = layout
        .normalized_account_groups()
        .ok_or_else(|| AppError::new(ErrorCode::SyncCorruptData))?;
    let tree_order = layout
        .normalized_account_tree_order(&groups)
        .ok_or_else(|| AppError::new(ErrorCode::SyncCorruptData))?;
    Ok(SyncedAccountGroupsPayload { groups, tree_order })
}

fn remap_account_groups(
    state: SyncedAccountGroupsPayload,
    mut resolve: impl FnMut(Uuid) -> Option<Uuid>,
) -> SyncedAccountGroupsPayload {
    let max_members = crate::settings::MAX_ACCOUNT_ORDER;
    let max_tree = crate::settings::MAX_ACCOUNT_TREE_ORDER;
    let mut seen_members = HashSet::new();
    let mut groups =
        Vec::with_capacity(state.groups.len().min(crate::settings::MAX_ACCOUNT_GROUPS));
    for mut group in state.groups {
        if groups.len() >= crate::settings::MAX_ACCOUNT_GROUPS {
            break;
        }
        let mut next_ids = Vec::with_capacity(group.account_ids.len());
        for raw_id in group.account_ids {
            if seen_members.len() >= max_members {
                break;
            }
            if let Some(mapped) = resolve(raw_id)
                && seen_members.insert(mapped)
            {
                next_ids.push(mapped);
            }
        }
        group.account_ids = next_ids;
        groups.push(group);
    }
    if groups.is_empty() {
        return SyncedAccountGroupsPayload {
            groups,
            tree_order: Vec::new(),
        };
    }
    let valid_group_ids: HashSet<Uuid> = groups.iter().map(|g| g.id).collect();
    let max_accounts = max_members.min(max_tree.saturating_sub(groups.len()));
    let mut seen_tokens = HashSet::new();
    let mut tree_order = Vec::with_capacity(state.tree_order.len().min(max_tree));
    let mut account_count = 0usize;
    for token in state.tree_order {
        if tree_order.len() >= max_tree {
            break;
        }
        if let Some(rest) = token.strip_prefix("group:") {
            if let Ok(gid) = Uuid::parse_str(rest)
                && valid_group_ids.contains(&gid)
            {
                let canonical = format!("group:{gid}");
                if seen_tokens.insert(canonical.clone()) {
                    tree_order.push(canonical);
                }
            }
        } else if let Some(rest) = token.strip_prefix("account:")
            && account_count < max_accounts
            && let Ok(raw_id) = Uuid::parse_str(rest)
            && let Some(mapped) = resolve(raw_id)
            && !seen_members.contains(&mapped)
        {
            let canonical = format!("account:{mapped}");
            if seen_tokens.insert(canonical.clone()) {
                account_count += 1;
                tree_order.push(canonical);
            }
        }
    }
    for group in &groups {
        if tree_order.len() >= max_tree {
            break;
        }
        let token = format!("group:{}", group.id);
        if seen_tokens.insert(token.clone()) {
            tree_order.push(token);
        }
    }
    SyncedAccountGroupsPayload { groups, tree_order }
}

fn portable_account_groups(
    groups: &[AccountGroup],
    tree_order: &[String],
    mailboxes: &HashMap<Uuid, bool>,
    account_aliases: &BTreeMap<String, String>,
    tombstoned_accounts: &HashSet<String>,
) -> SyncedAccountGroupsPayload {
    remap_account_groups(
        SyncedAccountGroupsPayload {
            groups: groups.to_vec(),
            tree_order: tree_order.to_vec(),
        },
        |id| {
            if !mailboxes.contains_key(&id) {
                return None;
            }
            let id_text = id.to_string();
            let vault_id = account_aliases.get(&id_text).unwrap_or(&id_text);
            if tombstoned_accounts.contains(vault_id) {
                return None;
            }
            Uuid::parse_str(vault_id).ok()
        },
    )
}

fn insert_preserving_relative_order<T: Eq + Clone>(
    target: &mut Vec<T>,
    reference: &[T],
    idx: usize,
    value: T,
) {
    for prev in reference[..idx].iter().rev() {
        if let Some(pos) = target.iter().position(|item| item == prev) {
            target.insert(pos + 1, value);
            return;
        }
    }
    for next in &reference[idx + 1..] {
        if let Some(pos) = target.iter().position(|item| item == next) {
            target.insert(pos, value);
            return;
        }
    }
    target.push(value);
}

pub(super) fn preserve_unavailable_account_groups(
    portable: &mut SyncedAccountGroupsPayload,
    remote: SyncedAccountGroupsPayload,
    known_mailboxes: &HashSet<String>,
    tombstoned_accounts: &HashSet<String>,
    previous_projection: Option<&StoredAccountGroupsProjection>,
) {
    if portable.groups.is_empty() {
        portable.tree_order.clear();
        return;
    }
    let max_members = crate::settings::MAX_ACCOUNT_ORDER;
    let max_tree = crate::settings::MAX_ACCOUNT_TREE_ORDER;
    let unavailable = |account_id: Uuid| {
        let id = account_id.to_string();
        !tombstoned_accounts.contains(&id)
            && (!known_mailboxes.contains(&id)
                || previous_projection.is_some_and(|projection| {
                    projection.unavailable_accounts.contains(&account_id)
                }))
    };
    let mut claimed: HashSet<Uuid> = portable
        .groups
        .iter()
        .flat_map(|g| g.account_ids.iter().copied())
        .collect();
    let remote_by_id: HashMap<_, _> = remote.groups.into_iter().map(|g| (g.id, g)).collect();
    for group in &mut portable.groups {
        let Some(remote_group) = remote_by_id.get(&group.id) else {
            continue;
        };
        for (idx, &member_id) in remote_group.account_ids.iter().enumerate() {
            if claimed.len() >= max_members {
                break;
            }
            if unavailable(member_id) && claimed.insert(member_id) {
                insert_preserving_relative_order(
                    &mut group.account_ids,
                    &remote_group.account_ids,
                    idx,
                    member_id,
                );
            }
        }
    }
    let max_accounts = max_members.min(max_tree.saturating_sub(portable.groups.len()));
    let mut account_count = portable
        .tree_order
        .iter()
        .filter(|token| token.starts_with("account:"))
        .count();
    let mut seen_tokens: HashSet<String> = portable.tree_order.iter().cloned().collect();
    for (idx, token) in remote.tree_order.iter().enumerate() {
        if portable.tree_order.len() >= max_tree || account_count >= max_accounts {
            break;
        }
        if let Some(rest) = token.strip_prefix("account:")
            && let Ok(account_id) = Uuid::parse_str(rest)
            && unavailable(account_id)
            && !claimed.contains(&account_id)
        {
            let canonical = format!("account:{account_id}");
            if seen_tokens.insert(canonical.clone()) {
                account_count += 1;
                insert_preserving_relative_order(
                    &mut portable.tree_order,
                    &remote.tree_order,
                    idx,
                    canonical,
                );
            }
        }
    }
}

fn apply_manifest_account_status(
    tombstones: &mut HashSet<String>,
    records: Option<&BTreeMap<String, SyncRecordEnvelope>>,
) {
    for env in records
        .into_iter()
        .flat_map(BTreeMap::values)
        .filter(|env| {
            env.kind == record_kinds::ACCOUNT && env.schema_version <= CURRENT_SCHEMA_VERSION
        })
    {
        if env.deleted {
            tombstones.insert(env.id.clone());
        } else {
            tombstones.remove(&env.id);
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountSecretPayload {
    /// Non-OAuth receive password (IMAP / EWS / POP3).
    pub receive_password: Option<String>,
    /// Separate SMTP password when not shared.
    pub submit_password: Option<String>,
    /// Custom account proxy password if configured.
    pub proxy_password: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdentitySmtpSecretPayload {
    pub password: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AiSecretPayload {
    pub api_key: Option<String>,
    pub headers_json: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TranslationSecretPayload {
    pub api_key: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NetworkSecretPayload {
    pub password: String,
}

fn network_secret_key(record_id: &str) -> Option<&'static str> {
    match record_id {
        "default" => Some(NETWORK_PROXY_PASSWORD_SECRET),
        "translation" => Some("mailx/translation/proxy-password"),
        "ai" => Some("mailx/ai/proxy-password"),
        _ => None,
    }
}

/// Result of collecting all local Layer 1 records ready to merge/encrypt.
pub struct CollectedLocalState {
    pub records: BTreeMap<String, SyncRecordEnvelope>,
    /// Map of `blob_hash -> raw plaintext bytes` referenced by signatures/templates.
    pub blobs: BTreeMap<String, Vec<u8>>,
    /// Map of `record_key -> payload_hash` for net-change detection.
    pub payload_hashes: HashMap<String, String>,
    /// Record keys that did not yet have a tracking row in `e2ee_sync_records`.
    pub untracked_keys: HashSet<String>,
    pub updated_hlc: HlcTimestamp,
}

/// Result of applying winning remote records locally.
#[derive(Clone, Debug, Default)]
pub struct ApplyReport {
    pub applied_records: u32,
    pub accounts_changed: bool,
    pub settings_revision: Option<u64>,
    pub affected_account_ids: Vec<String>,
    /// Accounts whose per-account `offline_window` override changed without
    /// requiring full mail-sync/outbox worker restarts.
    pub offline_window_account_ids: Vec<String>,
    /// Record keys whose `e2ee_sync_records` tracking rows were persisted during apply.
    pub applied_keys: HashSet<String>,
    /// True when applying remote records merged duplicate local entities (e.g.
    /// contacts/groups reconciled by natural key), requiring re-collection so the
    /// merged state and retired-duplicate tombstones publish cleanly.
    pub recollect_needed: bool,
}

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn translation_key_providers() -> [TranslationProviderId; 3] {
    [
        TranslationProviderId::Deepl,
        TranslationProviderId::Microsoft,
        TranslationProviderId::Google,
    ]
}

fn translation_secret_name(provider: TranslationProviderId) -> String {
    format!("mailx/translation/{}", provider.as_str())
}

fn ai_key_secret_name(connection_id: &str) -> String {
    format!("mailx/ai/{connection_id}/api-key")
}

fn ai_headers_secret_name(connection_id: &str) -> String {
    format!("mailx/ai/{connection_id}/headers")
}

/// Collects all local Layer 1 entities matching `categories`, updates/reuses their
/// HLCs in `e2ee_sync_records`, and encrypts each into a `SyncRecordEnvelope`.
fn normalize_raw_hmac_dirty_rows(
    storage: &crate::storage::Storage,
    meta_key: &[u8; 32],
    account_aliases: &BTreeMap<String, String>,
    existing_rows: &mut HashMap<String, E2eeSyncRecordRow>,
) {
    let map_account_id = |local_id: &str| -> String {
        account_aliases
            .get(local_id)
            .cloned()
            .unwrap_or_else(|| local_id.to_owned())
    };
    let stale_keys: Vec<String> = existing_rows
        .iter()
        .filter(|(k, r)| {
            is_legacy_placeholder_key(k)
                || (is_hmac_record_kind(&r.kind) && !is_valid_hmac_hex(&r.record_id))
        })
        .map(|(k, _)| k.clone())
        .collect();
    for old_key in stale_keys {
        if let Some(raw_row) = existing_rows.remove(&old_key) {
            let _ = storage.delete_e2ee_sync_record(&old_key);
            if is_legacy_placeholder_key(&old_key) {
                continue;
            }
            let stripped = raw_row
                .record_id
                .strip_prefix("raw:")
                .unwrap_or(&raw_row.record_id);
            let natural = match raw_row.kind.as_str() {
                record_kinds::IDENTITY_DISMISSAL => {
                    if let Some((acct, addr)) = stripped.split_once(':') {
                        format!("{}:{}", map_account_id(acct), addr.to_ascii_lowercase())
                    } else {
                        stripped.to_ascii_lowercase()
                    }
                }
                record_kinds::MESSAGE_TAG | record_kinds::FOLDER_PREF => {
                    if let Some((acct, rest)) = stripped.split_once('\n') {
                        format!("{}\n{rest}", map_account_id(acct))
                    } else {
                        stripped.to_owned()
                    }
                }
                record_kinds::CONTACT_AGGREGATION => {
                    if let Some((addr, sn_key)) = stripped.split_once('\n') {
                        format!("{}\n{sn_key}", addr.to_ascii_lowercase())
                    } else {
                        format!("{}\n", stripped.to_ascii_lowercase())
                    }
                }
                _ => stripped.to_ascii_lowercase(),
            };
            let hashed_id = hmac_record_id(meta_key, &raw_row.kind, &natural);
            let hashed_key = format!("{}:{hashed_id}", raw_row.kind);
            let take_raw = existing_rows
                .get(&hashed_key)
                .is_none_or(|prev| raw_row.hlc > prev.hlc);
            if take_raw {
                let normalized = E2eeSyncRecordRow {
                    record_key: hashed_key.clone(),
                    kind: raw_row.kind,
                    record_id: hashed_id,
                    hlc: raw_row.hlc,
                    deleted: raw_row.deleted,
                    deleted_at_ms: raw_row.deleted_at_ms,
                    dirty: true,
                    payload_hash: None,
                };
                let _ = storage.upsert_e2ee_sync_record(&normalized);
                existing_rows.insert(hashed_key, normalized);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn collect_local_records(
    service: &AccountService,
    settings: &SettingsStore,
    secrets: &dyn SecretStore,
    dek: &VaultDek,
    vault_id: &str,
    categories: &E2eeSyncCategories,
    account_aliases: &BTreeMap<String, String>,
    now_ms: u64,
    transfer: ProfileTransfer<'_>,
) -> Result<CollectedLocalState, AppError> {
    let storage = service.storage();
    let state_row = storage.ensure_e2ee_sync_state()?;
    let device_id = state_row.device_id.clone();
    let mut clock = HlcTimestamp::parse(&state_row.last_hlc).unwrap_or_else(HlcTimestamp::zero);
    let meta_key =
        derive_meta_key(dek, vault_id).map_err(|_| AppError::new(ErrorCode::Internal))?;

    let mut existing_rows: HashMap<String, E2eeSyncRecordRow> = storage
        .list_e2ee_sync_records()?
        .into_iter()
        .map(|r| (r.record_key.clone(), r))
        .collect();
    for row in existing_rows.values() {
        if let Some(parsed) = HlcTimestamp::parse(&row.hlc)
            && parsed > clock
        {
            clock = parsed;
        }
    }

    let map_account_id = |local_id: &str| -> String {
        account_aliases
            .get(local_id)
            .cloned()
            .unwrap_or_else(|| local_id.to_owned())
    };

    // Normalize any local unhashed HMAC-keyed dirty markers (written while
    // locked without VaultDek) into their canonical HMAC keys, and purge legacy
    // placeholder keys so raw emails or bogus keys NEVER leave the device as tombstones.
    normalize_raw_hmac_dirty_rows(storage, &meta_key, account_aliases, &mut existing_rows);

    // Accounts remotely tombstoned on another device are kept in local SQLite
    // for cached-mail safety, so do not re-export them as live unless the user
    // explicitly mutated them locally (`row.dirty == true`).
    let remotely_tombstoned_accounts = compute_remotely_tombstoned_accounts(
        &existing_rows,
        account_aliases,
        &state_row.config.pending_rebound_accounts,
    );
    // OpenPGP keys holding a local private key are likewise preserved locally
    // when another device deletes its copy, so do not re-export them as live
    // unless the user explicitly mutates/re-imports them locally.
    let remotely_tombstoned_openpgp_keys: HashSet<String> = existing_rows
        .values()
        .filter(|r| r.kind == record_kinds::OPENPGP_KEY && r.deleted && !r.dirty)
        .map(|r| r.record_id.clone())
        .collect();

    let pending_keys: HashSet<String> = storage
        .list_e2ee_pending()
        .unwrap_or_default()
        .into_iter()
        .map(|(k, _)| k)
        .collect();

    let mut plain_entries: Vec<(String, String, Vec<u8>)> = Vec::new();
    let mut prebuilt_envelopes: BTreeMap<String, (SyncRecordEnvelope, Option<String>)> =
        BTreeMap::new();
    // Record keys that still exist locally even if temporarily unreadable (e.g. locked OS keychain),
    // so the tombstone loop does not falsely emit a deletion tombstone for them.
    let mut preserved_live_keys: HashSet<String> = HashSet::new();
    let mut blobs: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let remote_profiles = transfer
        .manifest()
        .and_then(|records| records.get(record_kinds::PROFILES_KEY))
        .filter(|env| {
            env.kind == record_kinds::PREF_PROFILES
                && env.schema_version <= CURRENT_SCHEMA_VERSION
                && !env.deleted
        });
    let mut profiles_for_publication = None;
    let previous_profile_projection = state_row
        .config
        .profiles_projection
        .as_ref()
        .filter(|projection| projection.vault_id == vault_id);
    let remote_account_groups = transfer
        .manifest()
        .and_then(|records| records.get(record_kinds::ACCOUNT_GROUPS_KEY))
        .filter(|env| {
            env.kind == record_kinds::ACCOUNT_GROUPS
                && env.schema_version <= CURRENT_SCHEMA_VERSION
                && !env.deleted
        });
    let mut account_groups_for_publication = None;
    let previous_account_groups_projection = state_row
        .config
        .account_groups_projection
        .as_ref()
        .filter(|projection| projection.vault_id == vault_id);

    // 1. Accounts & optional account secrets
    if categories.accounts || categories.secrets {
        let exported_accounts = storage.export_synced_accounts()?;
        for (mut acct, (recv_ref, submit_ref, proxy_ref)) in exported_accounts {
            let vault_acct_id = map_account_id(&acct.id);
            if remotely_tombstoned_accounts.contains(&vault_acct_id) {
                continue;
            }
            acct.id = vault_acct_id.clone();
            if !categories.network_routes {
                acct.route = RouteConfig::Inherit;
            }
            if categories.accounts {
                if let (Some(crate::accounts::types::AccountIcon::Custom { hash, .. }), Some(size)) =
                    (&acct.icon, acct.icon_blob_size)
                    && !blobs.contains_key(hash)
                    && let Ok(raw) = storage.blobs.read(&StoredBlob {
                        sha256: hash.clone(),
                        size,
                    })
                {
                    blobs.insert(hash.clone(), raw);
                }
                let bytes =
                    serde_json::to_vec(&acct).map_err(|_| AppError::new(ErrorCode::Internal))?;
                plain_entries.push((
                    record_kinds::ACCOUNT.to_owned(),
                    vault_acct_id.clone(),
                    bytes,
                ));
            }
            if categories.secrets {
                let receive_password = if acct.oauth_binding.is_none() {
                    recv_ref
                        .as_deref()
                        .and_then(|r| secrets.get(r).ok().flatten())
                        .map(|s| s.expose_secret().to_owned())
                } else {
                    None
                };
                let submit_password = if acct.oauth_binding.is_none() {
                    submit_ref
                        .as_deref()
                        .and_then(|r| secrets.get(r).ok().flatten())
                        .map(|s| s.expose_secret().to_owned())
                } else {
                    None
                };
                let proxy_password = if categories.network_routes {
                    proxy_ref
                        .as_deref()
                        .and_then(|r| secrets.get(r).ok().flatten())
                        .map(|s| s.expose_secret().to_owned())
                } else {
                    None
                };
                if receive_password.is_some()
                    || submit_password.is_some()
                    || proxy_password.is_some()
                {
                    let sec = AccountSecretPayload {
                        receive_password,
                        submit_password,
                        proxy_password,
                    };
                    let bytes =
                        serde_json::to_vec(&sec).map_err(|_| AppError::new(ErrorCode::Internal))?;
                    plain_entries.push((
                        record_kinds::SECRET_ACCOUNT.to_owned(),
                        vault_acct_id,
                        bytes,
                    ));
                }
            }
        }

        let exported_identities = storage.export_synced_identities()?;
        let mut live_exported_identities = HashSet::new();
        for (mut ident, smtp_secret_ref) in exported_identities {
            ident.account_id = map_account_id(&ident.account_id);
            if remotely_tombstoned_accounts.contains(&ident.account_id) {
                continue;
            }
            live_exported_identities.insert(ident.id.clone());
            if categories.accounts {
                let bytes =
                    serde_json::to_vec(&ident).map_err(|_| AppError::new(ErrorCode::Internal))?;
                plain_entries.push((
                    record_kinds::SENDER_IDENTITY.to_owned(),
                    ident.id.clone(),
                    bytes,
                ));
            }
            if categories.secrets
                && let Some(sref) = smtp_secret_ref
                && let Some(pw) = secrets.get(&sref).ok().flatten()
            {
                let sec = IdentitySmtpSecretPayload {
                    password: pw.expose_secret().to_owned(),
                };
                let bytes =
                    serde_json::to_vec(&sec).map_err(|_| AppError::new(ErrorCode::Internal))?;
                plain_entries.push((
                    record_kinds::SECRET_IDENTITY_SMTP.to_owned(),
                    ident.id.clone(),
                    bytes,
                ));
            }
        }

        if categories.accounts {
            for mut dismissal in storage.export_synced_identity_dismissals()? {
                dismissal.account_id = map_account_id(&dismissal.account_id);
                if remotely_tombstoned_accounts.contains(&dismissal.account_id) {
                    continue;
                }
                let natural = format!(
                    "{}:{}",
                    dismissal.account_id,
                    dismissal.address.to_ascii_lowercase()
                );
                let rec_id = hmac_record_id(&meta_key, record_kinds::IDENTITY_DISMISSAL, &natural);
                let bytes = serde_json::to_vec(&dismissal)
                    .map_err(|_| AppError::new(ErrorCode::Internal))?;
                plain_entries.push((record_kinds::IDENTITY_DISMISSAL.to_owned(), rec_id, bytes));
            }
            for mut target in storage.export_synced_sent_folder_targets()? {
                if target.scope == "account" {
                    target.target_id = map_account_id(&target.target_id);
                    if remotely_tombstoned_accounts.contains(&target.target_id) {
                        continue;
                    }
                } else if target.scope == "identity"
                    && !live_exported_identities.contains(&target.target_id)
                {
                    continue;
                }
                let rec_id = format!("{}:{}", target.scope, target.target_id);
                let bytes =
                    serde_json::to_vec(&target).map_err(|_| AppError::new(ErrorCode::Internal))?;
                plain_entries.push((record_kinds::SENT_FOLDER_TARGET.to_owned(), rec_id, bytes));
            }
            for mut ov in storage.export_synced_folder_role_overrides()? {
                ov.account_id = map_account_id(&ov.account_id);
                if remotely_tombstoned_accounts.contains(&ov.account_id) {
                    continue;
                }
                let rec_id = format!("{}:{}", ov.account_id, ov.role);
                let bytes =
                    serde_json::to_vec(&ov).map_err(|_| AppError::new(ErrorCode::Internal))?;
                plain_entries.push((record_kinds::FOLDER_ROLE_OVERRIDE.to_owned(), rec_id, bytes));
            }
            for mut fp in storage.export_synced_folder_prefs()? {
                fp.account_id = map_account_id(&fp.account_id);
                if remotely_tombstoned_accounts.contains(&fp.account_id) {
                    continue;
                }
                let rec_id = hmac_record_id(
                    &meta_key,
                    record_kinds::FOLDER_PREF,
                    &format!("{}\n{}", fp.account_id, fp.remote_name),
                );
                let bytes =
                    serde_json::to_vec(&fp).map_err(|_| AppError::new(ErrorCode::Internal))?;
                plain_entries.push((record_kinds::FOLDER_PREF.to_owned(), rec_id, bytes));
            }
            let snap = settings.get()?;
            let mut mapped_order = Vec::new();
            let mut seen_order = HashSet::new();
            for id in &snap.settings.layout.account_order {
                if storage
                    .account_backend(id)
                    .ok()
                    .is_some_and(|b| b.backend == crate::accounts::backend::MailBackend::Local)
                {
                    continue;
                }
                let mapped = map_account_id(id);
                if remotely_tombstoned_accounts.contains(&mapped) {
                    continue;
                }
                if seen_order.insert(mapped.clone()) {
                    mapped_order.push(mapped);
                }
            }
            let order_key = format!("{}:singleton", record_kinds::ACCOUNT_ORDER);
            if matches!(transfer, ProfileTransfer::Backup)
                || !mapped_order.is_empty()
                || existing_rows.get(&order_key).is_some_and(|r| !r.deleted)
            {
                let opaque = matches!(transfer, ProfileTransfer::Cloud(_))
                    .then(|| state_row.config.pref_opaque_fields.get(&order_key))
                    .flatten();
                let bytes = project_pref_record_bytes(
                    record_kinds::ACCOUNT_ORDER,
                    &snap.settings,
                    storage,
                    categories,
                    account_aliases,
                    &remotely_tombstoned_accounts,
                    opaque,
                    None,
                )?;
                plain_entries.push((
                    record_kinds::ACCOUNT_ORDER.to_owned(),
                    "singleton".to_owned(),
                    bytes,
                ));
            }
        }
    }

    if categories.offline_cache {
        for (local_id, offline_window) in storage.export_account_offline_windows()? {
            let vault_acct_id = map_account_id(&local_id);
            if remotely_tombstoned_accounts.contains(&vault_acct_id) {
                continue;
            }
            let payload = SyncedAccountOfflinePayload {
                offline_window: offline_window.map(|w| match w {
                    OfflineWindow::Invalid => OfflineWindow::Off,
                    valid => valid,
                }),
            };
            let bytes =
                serde_json::to_vec(&payload).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((
                record_kinds::ACCOUNT_OFFLINE.to_owned(),
                vault_acct_id,
                bytes,
            ));
        }
    }

    // 2. Compose assets (Signatures, Templates & Blobs)
    if categories.compose_assets {
        for sig in storage.export_synced_signatures()? {
            for img in &sig.images {
                if !blobs.contains_key(&img.blob_hash)
                    && let Ok(raw) = storage.blobs.read(&StoredBlob {
                        sha256: img.blob_hash.clone(),
                        size: img.size,
                    })
                {
                    blobs.insert(img.blob_hash.clone(), raw);
                }
            }
            let bytes = serde_json::to_vec(&sig).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::SIGNATURE.to_owned(), sig.id.clone(), bytes));
        }
        for mut binding in storage.export_synced_signature_bindings()? {
            if binding.scope == "account" {
                binding.target_id = map_account_id(&binding.target_id);
                if remotely_tombstoned_accounts.contains(&binding.target_id) {
                    continue;
                }
            }
            let rec_id = format!("{}:{}", binding.scope, binding.target_id);
            let bytes =
                serde_json::to_vec(&binding).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::SIGNATURE_BINDING.to_owned(), rec_id, bytes));
        }
        for mut binding in storage.export_synced_reply_signature_bindings()? {
            if binding.scope == "account" {
                binding.target_id = map_account_id(&binding.target_id);
                if remotely_tombstoned_accounts.contains(&binding.target_id) {
                    continue;
                }
            }
            let rec_id = format!("{}:{}", binding.scope, binding.target_id);
            let bytes =
                serde_json::to_vec(&binding).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((
                record_kinds::SIGNATURE_REPLY_BINDING.to_owned(),
                rec_id,
                bytes,
            ));
        }
        for tmpl in storage.export_synced_templates()? {
            for file in &tmpl.files {
                if !blobs.contains_key(&file.blob_hash)
                    && let Ok(raw) = storage.blobs.read(&StoredBlob {
                        sha256: file.blob_hash.clone(),
                        size: file.size,
                    })
                {
                    blobs.insert(file.blob_hash.clone(), raw);
                }
            }
            let bytes =
                serde_json::to_vec(&tmpl).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::TEMPLATE.to_owned(), tmpl.id.clone(), bytes));
        }
        for mut binding in storage.export_synced_template_bindings()? {
            if binding.scope == "account"
                && let Some(tid) = binding.target_id.as_deref()
            {
                let mapped = map_account_id(tid);
                if remotely_tombstoned_accounts.contains(&mapped) {
                    continue;
                }
                binding.target_id = Some(mapped);
            }
            let rec_id = format!(
                "{}:{}:{}",
                binding.scope,
                binding.target_id.as_deref().unwrap_or("global"),
                binding.kind
            );
            let bytes =
                serde_json::to_vec(&binding).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::TEMPLATE_BINDING.to_owned(), rec_id, bytes));
        }
    }

    // 3. Organize (Mail categories, tags & sender rules)
    if categories.organize {
        for mut cat in storage.export_synced_mail_categories()? {
            if let Some(ref mut rule) = cat.auto_rule {
                rule.account_ids = rule
                    .account_ids
                    .iter()
                    .map(|acct| map_account_id(acct))
                    .filter(|mapped| !remotely_tombstoned_accounts.contains(mapped))
                    .collect();
            }
            let bytes = serde_json::to_vec(&cat).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((
                record_kinds::MAIL_CATEGORY.to_owned(),
                cat.id.clone(),
                bytes,
            ));
        }
        for tag in storage.export_synced_mail_tags()? {
            let bytes = serde_json::to_vec(&tag).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::MAIL_TAG.to_owned(), tag.id.clone(), bytes));
        }
        for mut msg_tag in storage.export_synced_message_tags()? {
            let mapped = map_account_id(&msg_tag.account_id);
            if remotely_tombstoned_accounts.contains(&mapped) {
                continue;
            }
            msg_tag.account_id = mapped.clone();
            let rec_id = hmac_record_id(
                &meta_key,
                record_kinds::MESSAGE_TAG,
                &format!("{mapped}\n{}", msg_tag.message_id),
            );
            let bytes =
                serde_json::to_vec(&msg_tag).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::MESSAGE_TAG.to_owned(), rec_id, bytes));
        }
        for rule in storage.export_synced_sender_rules()? {
            // Privacy: hash sender email address so raw addresses never appear in outer keys.
            let rec_id = hmac_record_id(
                &meta_key,
                record_kinds::SENDER_RULE,
                &rule.address.to_ascii_lowercase(),
            );
            let bytes =
                serde_json::to_vec(&rule).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::SENDER_RULE.to_owned(), rec_id, bytes));
        }
        for mut mail_rule in storage.export_synced_mail_rules()? {
            if let Some(ref acct) = mail_rule.account_id {
                let mapped = map_account_id(acct);
                if remotely_tombstoned_accounts.contains(&mapped) {
                    continue;
                }
                mail_rule.account_id = Some(mapped);
            }
            let bytes =
                serde_json::to_vec(&mail_rule).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((
                record_kinds::MAIL_RULE.to_owned(),
                mail_rule.id.clone(),
                bytes,
            ));
        }
    }

    // 3b. Contacts (saved contacts, groups, sender grouping rules, autocomplete suppressions)
    if categories.contacts {
        for group in storage.export_synced_contact_groups()? {
            let bytes =
                serde_json::to_vec(&group).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((
                record_kinds::CONTACT_GROUP.to_owned(),
                group.id.clone(),
                bytes,
            ));
        }
        for contact in storage.export_synced_contacts()? {
            let bytes =
                serde_json::to_vec(&contact).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::CONTACT.to_owned(), contact.id.clone(), bytes));
        }
        for agg in storage.export_synced_contact_aggregations()? {
            let natural = format!(
                "{}\n{}",
                agg.address.to_ascii_lowercase(),
                agg.sender_name_key
            );
            let rec_id = hmac_record_id(&meta_key, record_kinds::CONTACT_AGGREGATION, &natural);
            let bytes = serde_json::to_vec(&agg).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::CONTACT_AGGREGATION.to_owned(), rec_id, bytes));
        }
        for address in storage.export_synced_contact_suppressions()? {
            let rec_id = hmac_record_id(
                &meta_key,
                record_kinds::CONTACT_SUPPRESSION,
                &address.to_ascii_lowercase(),
            );
            let bytes = serde_json::to_vec(&SyncedContactSuppressionPayload { address })
                .map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::CONTACT_SUPPRESSION.to_owned(), rec_id, bytes));
        }
    }

    // 3c. OpenPGP public keys, per-sender defaults, and opt-in secret keys
    if categories.openpgp {
        for (fingerprint, public_key, secret_opt) in storage.export_synced_openpgp_keys()? {
            if !(matches!(transfer, ProfileTransfer::Cloud(_))
                && remotely_tombstoned_openpgp_keys.contains(&fingerprint))
            {
                let payload = SyncedOpenPgpKeyPayload {
                    fingerprint: fingerprint.clone(),
                    public_key_b64: B64.encode(&public_key),
                };
                let bytes =
                    serde_json::to_vec(&payload).map_err(|_| AppError::new(ErrorCode::Internal))?;
                plain_entries.push((
                    record_kinds::OPENPGP_KEY.to_owned(),
                    fingerprint.clone(),
                    bytes,
                ));
            }
            if categories.secrets
                && let Some((sec_bytes, sec_ref)) = secret_opt
            {
                let record_key = format!("{}:{fingerprint}", record_kinds::SECRET_OPENPGP);
                // If cloud sync previously received a `secret_openpgp` tombstone (e.g. from
                // "Clear cloud secrets"), keep the local private key intact without
                // re-uploading it unless the user explicitly mutated/re-imported it locally.
                if matches!(transfer, ProfileTransfer::Cloud(_))
                    && existing_rows
                        .get(&record_key)
                        .is_some_and(|r| r.deleted && !r.dirty)
                {
                    continue;
                }
                let reused_remote = if matches!(transfer, ProfileTransfer::Cloud(_))
                    && let Some(remote_env) = transfer.manifest().and_then(|m| m.get(&record_key))
                    && !remote_env.deleted
                    && let Some(row) = existing_rows.get(&record_key)
                    && !row.deleted
                    && !row.dirty
                    && row.hlc == remote_env.hlc
                    && row.payload_hash.is_some()
                {
                    prebuilt_envelopes.insert(
                        record_key.clone(),
                        (remote_env.clone(), row.payload_hash.clone()),
                    );
                    true
                } else {
                    false
                };
                if !reused_remote {
                    if let Some(protection) = secrets.get(&sec_ref).ok().flatten()
                        && let Ok(unlocked) =
                            crate::openpgp::unlock_secret_bytes(&sec_bytes, &protection)
                    {
                        let payload = SyncedOpenPgpSecretPayload {
                            fingerprint: fingerprint.clone(),
                            secret_key_b64: B64.encode(unlocked.as_slice()),
                        };
                        let bytes = serde_json::to_vec(&payload)
                            .map_err(|_| AppError::new(ErrorCode::Internal))?;
                        plain_entries.push((
                            record_kinds::SECRET_OPENPGP.to_owned(),
                            fingerprint,
                            bytes,
                        ));
                    } else {
                        // Local secret key row exists, but OS keychain/unlock transiently failed:
                        // preserve any remote envelope and do not emit a false tombstone.
                        preserved_live_keys.insert(record_key.clone());
                        if let Some(remote_env) =
                            transfer.manifest().and_then(|m| m.get(&record_key))
                            && !remote_env.deleted
                        {
                            prebuilt_envelopes.insert(
                                record_key,
                                (
                                    remote_env.clone(),
                                    existing_rows
                                        .get(&format!(
                                            "{}:{fingerprint}",
                                            record_kinds::SECRET_OPENPGP
                                        ))
                                        .and_then(|r| r.payload_hash.clone()),
                                ),
                            );
                        }
                    }
                }
            }
        }
        for sender_key in storage.export_synced_openpgp_sender_keys()? {
            let rec_id = hmac_record_id(
                &meta_key,
                record_kinds::OPENPGP_SENDER_KEY,
                &sender_key.address.to_ascii_lowercase(),
            );
            let bytes =
                serde_json::to_vec(&sender_key).map_err(|_| AppError::new(ErrorCode::Internal))?;
            plain_entries.push((record_kinds::OPENPGP_SENDER_KEY.to_owned(), rec_id, bytes));
        }
    }

    // 4. Preferences, opt-in Network Routes / Offline Cache & AI/Translation/Proxy secrets
    let mut legacy_v010_appearance_hash: Option<String> = None;
    let mut current_settings_for_appearance: Option<AppSettings> = None;
    if categories.preferences
        || categories.secrets
        || categories.network_routes
        || categories.offline_cache
    {
        let snap = settings.get()?;
        let s = &snap.settings;
        let opaque_for = |kind: &str| -> Option<&serde_json::Value> {
            if matches!(transfer, ProfileTransfer::Cloud(_)) {
                let key = format!("{kind}:singleton");
                state_row.config.pref_opaque_fields.get(&key)
            } else {
                None
            }
        };
        if categories.preferences {
            current_settings_for_appearance = Some(s.clone());
            if opaque_for(record_kinds::PREF_APPEARANCE).is_none() {
                legacy_v010_appearance_hash = serde_json::to_vec(&s.appearance)
                    .ok()
                    .map(|b| sha256_hex(&b));
            }
        }
        let ai_opaque_ref = matches!(transfer, ProfileTransfer::Cloud(_))
            .then_some(state_row.config.ai_opaque.as_ref())
            .flatten();
        if categories.network_routes {
            let bytes = project_pref_record_bytes(
                record_kinds::PREF_NETWORK,
                s,
                storage,
                categories,
                account_aliases,
                &remotely_tombstoned_accounts,
                opaque_for(record_kinds::PREF_NETWORK),
                None,
            )?;
            plain_entries.push((
                record_kinds::PREF_NETWORK.to_owned(),
                "singleton".to_owned(),
                bytes,
            ));
        }
        if categories.offline_cache {
            let bytes = project_pref_record_bytes(
                record_kinds::PREF_OFFLINE,
                s,
                storage,
                categories,
                account_aliases,
                &remotely_tombstoned_accounts,
                opaque_for(record_kinds::PREF_OFFLINE),
                None,
            )?;
            plain_entries.push((
                record_kinds::PREF_OFFLINE.to_owned(),
                "singleton".to_owned(),
                bytes,
            ));
        }
        if categories.preferences {
            if matches!(transfer, ProfileTransfer::Backup)
                || !s.profiles.profiles.is_empty()
                || existing_rows
                    .get(record_kinds::PROFILES_KEY)
                    .is_some_and(|row| !row.deleted)
            {
                let mailboxes = profile_mailboxes(service)?;
                let portable = portable_profiles(
                    s.profiles.clone(),
                    &mailboxes,
                    account_aliases,
                    &remotely_tombstoned_accounts,
                );
                let projected_bytes = profile_bytes(&portable, transfer)?;
                if matches!(transfer, ProfileTransfer::Cloud(_))
                    && let Some(env) = remote_profiles
                    && let Some(row) = existing_rows.get(record_kinds::PROFILES_KEY)
                    && !row.deleted
                    && (row.dirty
                        || row.hlc != env.hlc
                        || row.payload_hash.as_deref()
                            != Some(sha256_hex(&projected_bytes).as_str()))
                {
                    let mut tombstones: HashSet<_> = existing_rows
                        .values()
                        .filter(|r| r.kind == record_kinds::ACCOUNT && r.deleted)
                        .map(|r| r.record_id.clone())
                        .collect();
                    if let Some(projection) = previous_profile_projection {
                        tombstones.extend(projection.retired_accounts.iter().map(Uuid::to_string));
                    }
                    apply_manifest_account_status(&mut tombstones, transfer.manifest());
                    tombstones.extend(
                        existing_rows
                            .values()
                            .filter(|r| r.kind == record_kinds::ACCOUNT && r.deleted && r.dirty)
                            .map(|r| r.record_id.clone()),
                    );
                    let known_mailboxes = mailboxes
                        .keys()
                        .map(|id| map_account_id(&id.to_string()))
                        .collect();
                    let incoming = decrypt_record(
                        dek,
                        vault_id,
                        record_kinds::PROFILES_KEY,
                        &env.kind,
                        &env.id,
                        &env.hlc,
                        false,
                        env.schema_version,
                        &env.nonce_b64,
                        &env.ciphertext_b64,
                    )
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    let mut merged = portable.clone();
                    preserve_unavailable_memberships(
                        &mut merged,
                        decode_profile_bytes(&incoming)?,
                        &known_mailboxes,
                        &tombstones,
                        previous_profile_projection,
                    );
                    profiles_for_publication = Some(profile_bytes(&merged, transfer)?);
                }
                plain_entries.push((
                    record_kinds::PREF_PROFILES.to_owned(),
                    "singleton".to_owned(),
                    projected_bytes,
                ));
            }

            if matches!(transfer, ProfileTransfer::Backup)
                || !s.layout.account_groups.is_empty()
                || !s.layout.account_tree_order.is_empty()
                || existing_rows
                    .get(record_kinds::ACCOUNT_GROUPS_KEY)
                    .is_some_and(|row| !row.deleted)
            {
                let mailboxes = profile_mailboxes(service)?;
                let portable = portable_account_groups(
                    &s.layout.account_groups,
                    &s.layout.account_tree_order,
                    &mailboxes,
                    account_aliases,
                    &remotely_tombstoned_accounts,
                );
                let projected_bytes = account_groups_bytes(&portable)?;
                if matches!(transfer, ProfileTransfer::Cloud(_))
                    && let Some(env) = remote_account_groups
                    && let Some(row) = existing_rows.get(record_kinds::ACCOUNT_GROUPS_KEY)
                    && !row.deleted
                    && (row.dirty
                        || row.hlc != env.hlc
                        || row.payload_hash.as_deref()
                            != Some(sha256_hex(&projected_bytes).as_str()))
                {
                    let mut tombstones: HashSet<_> = existing_rows
                        .values()
                        .filter(|r| r.kind == record_kinds::ACCOUNT && r.deleted)
                        .map(|r| r.record_id.clone())
                        .collect();
                    if let Some(projection) = previous_account_groups_projection {
                        tombstones.extend(projection.retired_accounts.iter().map(Uuid::to_string));
                    }
                    apply_manifest_account_status(&mut tombstones, transfer.manifest());
                    tombstones.extend(
                        existing_rows
                            .values()
                            .filter(|r| r.kind == record_kinds::ACCOUNT && r.deleted && r.dirty)
                            .map(|r| r.record_id.clone()),
                    );
                    let known_mailboxes = mailboxes
                        .keys()
                        .map(|id| map_account_id(&id.to_string()))
                        .collect();
                    let incoming = decrypt_record(
                        dek,
                        vault_id,
                        record_kinds::ACCOUNT_GROUPS_KEY,
                        &env.kind,
                        &env.id,
                        &env.hlc,
                        false,
                        env.schema_version,
                        &env.nonce_b64,
                        &env.ciphertext_b64,
                    )
                    .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    let mut merged = portable.clone();
                    preserve_unavailable_account_groups(
                        &mut merged,
                        decode_account_groups_bytes(&incoming)?,
                        &known_mailboxes,
                        &tombstones,
                        previous_account_groups_projection,
                    );
                    account_groups_for_publication = Some(account_groups_bytes(&merged)?);
                }
                plain_entries.push((
                    record_kinds::ACCOUNT_GROUPS.to_owned(),
                    "singleton".to_owned(),
                    projected_bytes,
                ));
            }

            for kind in [
                record_kinds::PREF_GENERAL,
                record_kinds::PREF_APPEARANCE,
                record_kinds::PREF_MAIL,
                record_kinds::PREF_SECURITY,
                record_kinds::PREF_COMPOSE,
                record_kinds::PREF_TRANSLATION,
                record_kinds::PREF_ASSISTANT,
                record_kinds::PREF_NOW,
                record_kinds::PREF_AI,
            ] {
                let bytes = project_pref_record_bytes(
                    kind,
                    s,
                    storage,
                    categories,
                    account_aliases,
                    &remotely_tombstoned_accounts,
                    opaque_for(kind),
                    (kind == record_kinds::PREF_AI)
                        .then_some(ai_opaque_ref)
                        .flatten(),
                )?;
                plain_entries.push((kind.to_owned(), "singleton".to_owned(), bytes));
            }

            // Portable sidebar customization (excluding local collapsed section state
            // and resolving `folder:<id>` tokens to `(account_id, remote_name)`).
            let sidebar_key = format!("{}:singleton", record_kinds::PREF_SIDEBAR);
            let sidebar_non_default = !s.layout.sidebar.header.is_empty()
                || !s.layout.sidebar.main.is_empty()
                || !s.layout.sidebar.more.is_empty()
                || !s.layout.sidebar.hidden.is_empty()
                || !s.layout.sidebar.sections.is_empty()
                || s.layout.sidebar.hide_tags_section
                || !s.layout.sidebar.pinned_tag_ids.is_empty()
                || s.layout.sidebar.pinned_order.iter().any(|token| {
                    token.starts_with("tag:")
                        || token.strip_prefix("folder:").is_some_and(|folder_id| {
                            storage
                                .remote_folder_by_id(folder_id)
                                .ok()
                                .flatten()
                                .is_some_and(|(acct_id, _)| {
                                    !remotely_tombstoned_accounts
                                        .contains(&map_account_id(&acct_id))
                                })
                        })
                })
                || s.layout
                    .sidebar
                    .archived_placement
                    .iter()
                    .any(|(acct_id, anchor)| {
                        storage.account_backend(acct_id).ok().is_some_and(|b| {
                            b.backend != crate::accounts::backend::MailBackend::Local
                        }) && !remotely_tombstoned_accounts.contains(&map_account_id(acct_id))
                            && (anchor == "__start__"
                                || storage
                                    .remote_folder_by_id(anchor)
                                    .ok()
                                    .flatten()
                                    .is_some_and(|(folder_acct, _)| folder_acct == *acct_id))
                    });
            if matches!(transfer, ProfileTransfer::Backup)
                || (!pending_keys.contains(&sidebar_key)
                    && (sidebar_non_default
                        || existing_rows.get(&sidebar_key).is_some_and(|r| !r.deleted)))
            {
                let bytes = project_pref_record_bytes(
                    record_kinds::PREF_SIDEBAR,
                    s,
                    storage,
                    categories,
                    account_aliases,
                    &remotely_tombstoned_accounts,
                    opaque_for(record_kinds::PREF_SIDEBAR),
                    None,
                )?;
                plain_entries.push((
                    record_kinds::PREF_SIDEBAR.to_owned(),
                    "singleton".to_owned(),
                    bytes,
                ));
            } else if pending_keys.contains(&sidebar_key)
                && let Some(remote_env) = transfer.manifest().and_then(|m| m.get(&sidebar_key))
            {
                // Keep canonical remote envelope untouched until pending folder tokens resolve.
                prebuilt_envelopes.insert(sidebar_key, (remote_env.clone(), None));
            }

            let alert_bytes = project_pref_record_bytes(
                record_kinds::PREF_ALERT_RULES,
                s,
                storage,
                categories,
                account_aliases,
                &remotely_tombstoned_accounts,
                opaque_for(record_kinds::PREF_ALERT_RULES),
                None,
            )?;
            plain_entries.push((
                record_kinds::PREF_ALERT_RULES.to_owned(),
                "singleton".to_owned(),
                alert_bytes,
            ));
        }
        if categories.secrets {
            let mut collected_ai_secret_ids: HashSet<String> = HashSet::new();
            for conn in &s.ai.connections {
                collected_ai_secret_ids.insert(conn.id.clone());
                let api_key = secrets
                    .get(&ai_key_secret_name(&conn.id))
                    .ok()
                    .flatten()
                    .map(|v| v.expose_secret().to_owned());
                let headers_json = secrets
                    .get(&ai_headers_secret_name(&conn.id))
                    .ok()
                    .flatten()
                    .map(|v| v.expose_secret().to_owned());
                if api_key.is_some() || headers_json.is_some() {
                    let sec = AiSecretPayload {
                        api_key,
                        headers_json,
                    };
                    let bytes =
                        serde_json::to_vec(&sec).map_err(|_| AppError::new(ErrorCode::Internal))?;
                    plain_entries.push((
                        record_kinds::SECRET_AI.to_owned(),
                        conn.id.clone(),
                        bytes,
                    ));
                }
            }
            // Preserve `secret_ai:<id>` for unknown-protocol AI connections stored in
            // `ai_opaque` so older builds never emit tombstones deleting newer peers' keys.
            if let Some(proj) = ai_opaque_ref {
                for opaque_id in proj.connection_ids() {
                    if !collected_ai_secret_ids.insert(opaque_id.to_owned()) {
                        continue;
                    }
                    let api_key = secrets
                        .get(&ai_key_secret_name(opaque_id))
                        .ok()
                        .flatten()
                        .map(|v| v.expose_secret().to_owned());
                    let headers_json = secrets
                        .get(&ai_headers_secret_name(opaque_id))
                        .ok()
                        .flatten()
                        .map(|v| v.expose_secret().to_owned());
                    if api_key.is_some() || headers_json.is_some() {
                        let sec = AiSecretPayload {
                            api_key,
                            headers_json,
                        };
                        let bytes = serde_json::to_vec(&sec)
                            .map_err(|_| AppError::new(ErrorCode::Internal))?;
                        plain_entries.push((
                            record_kinds::SECRET_AI.to_owned(),
                            opaque_id.to_owned(),
                            bytes,
                        ));
                    } else {
                        let sec_key = format!("{}:{opaque_id}", record_kinds::SECRET_AI);
                        preserved_live_keys.insert(sec_key.clone());
                        if let Some(remote_env) = transfer
                            .manifest()
                            .and_then(|m| m.get(&sec_key))
                            .filter(|e| !e.deleted)
                        {
                            prebuilt_envelopes.insert(
                                sec_key.clone(),
                                (
                                    remote_env.clone(),
                                    existing_rows
                                        .get(&sec_key)
                                        .and_then(|r| r.payload_hash.clone()),
                                ),
                            );
                        }
                    }
                }
            }
            // When `preferences` sync is disabled while `secrets` is enabled, keep
            // previously synced `secret_ai` credentials whose secret still exists in
            // local SecretStore instead of tombstoning them due to missing `pref_ai`.
            if !categories.preferences && matches!(transfer, ProfileTransfer::Cloud(_)) {
                for row in existing_rows.values() {
                    if row.kind != record_kinds::SECRET_AI
                        || row.deleted
                        || row.dirty
                        || !collected_ai_secret_ids.insert(row.record_id.clone())
                    {
                        continue;
                    }
                    let api_key = secrets
                        .get(&ai_key_secret_name(&row.record_id))
                        .ok()
                        .flatten()
                        .map(|v| v.expose_secret().to_owned());
                    let headers_json = secrets
                        .get(&ai_headers_secret_name(&row.record_id))
                        .ok()
                        .flatten()
                        .map(|v| v.expose_secret().to_owned());
                    if api_key.is_some() || headers_json.is_some() {
                        let sec = AiSecretPayload {
                            api_key,
                            headers_json,
                        };
                        let bytes = serde_json::to_vec(&sec)
                            .map_err(|_| AppError::new(ErrorCode::Internal))?;
                        plain_entries.push((
                            record_kinds::SECRET_AI.to_owned(),
                            row.record_id.clone(),
                            bytes,
                        ));
                    }
                }
            }
            for provider in translation_key_providers() {
                if let Some(key) = secrets
                    .get(&translation_secret_name(provider))
                    .ok()
                    .flatten()
                {
                    let sec = TranslationSecretPayload {
                        api_key: key.expose_secret().to_owned(),
                    };
                    let bytes =
                        serde_json::to_vec(&sec).map_err(|_| AppError::new(ErrorCode::Internal))?;
                    plain_entries.push((
                        record_kinds::SECRET_TRANSLATION.to_owned(),
                        provider.as_str().to_owned(),
                        bytes,
                    ));
                }
            }
            if categories.network_routes {
                for rec_id in ["default", "translation", "ai"] {
                    if let Some(secret_name) = network_secret_key(rec_id)
                        && let Some(pw) = secrets.get(secret_name).ok().flatten()
                    {
                        let sec = NetworkSecretPayload {
                            password: pw.expose_secret().to_owned(),
                        };
                        let bytes = serde_json::to_vec(&sec)
                            .map_err(|_| AppError::new(ErrorCode::Internal))?;
                        plain_entries.push((
                            record_kinds::SECRET_NETWORK.to_owned(),
                            rec_id.to_owned(),
                            bytes,
                        ));
                    }
                }
            }
        }
    }

    let mut records = BTreeMap::new();
    let mut payload_hashes = HashMap::new();
    let mut untracked_keys = HashSet::new();
    let mut live_keys = preserved_live_keys;

    for (record_key, (env, hash_opt)) in prebuilt_envelopes {
        live_keys.insert(record_key.clone());
        if let Some(hash) = hash_opt {
            payload_hashes.insert(record_key.clone(), hash);
        }
        records.insert(record_key, env);
    }

    for (kind, id, plaintext) in plain_entries {
        let plaintext = Zeroizing::new(plaintext);
        let record_key = format!("{kind}:{id}");
        live_keys.insert(record_key.clone());
        let p_hash = sha256_hex(&plaintext);
        payload_hashes.insert(record_key.clone(), p_hash.clone());
        if !existing_rows.contains_key(&record_key) {
            untracked_keys.insert(record_key.clone());
        }

        let hash_matches = existing_rows.get(&record_key).is_some_and(|row| {
            !row.deleted
                && (row.payload_hash.as_deref() == Some(p_hash.as_str())
                    || (kind == record_kinds::PREF_APPEARANCE
                        && legacy_v010_appearance_hash
                            .as_deref()
                            .is_some_and(|lh| row.payload_hash.as_deref() == Some(lh))))
        });

        // Reuse the canonical remote encrypted envelope when this local record is clean
        // and unchanged (same HLC and payload hash, including legacy v0.10.0 appearance
        // hash on upgrade). Avoids random-nonce churn, upgrade mass re-ticks, and
        // pointless PUTs on no-op syncs.
        if matches!(transfer, ProfileTransfer::Cloud(_))
            && hash_matches
            && (kind != record_kinds::PREF_PROFILES
                || profiles_for_publication.is_none()
                || remote_profiles.is_some())
            && (kind != record_kinds::ACCOUNT_GROUPS
                || account_groups_for_publication.is_none()
                || remote_account_groups.is_some())
            && let Some(row) = existing_rows.get(&record_key)
            && !row.dirty
            && let Some(remote_env) = transfer.manifest().and_then(|m| m.get(&record_key))
            && !remote_env.deleted
            && remote_env.schema_version <= CURRENT_SCHEMA_VERSION
            && row.hlc == remote_env.hlc
        {
            records.insert(record_key, remote_env.clone());
            continue;
        }

        // Cross-version semantic envelope reuse for `pref_appearance`: if a remote peer
        // (e.g. `mobile-v0.1.0-beta.1` or `desktop v0.10.0`) encoded identical appearance
        // settings using an older wire format, preserve the remote envelope verbatim on
        // clean/first-join syncs instead of ticking HLC and pushing a re-encoded copy.
        if matches!(transfer, ProfileTransfer::Cloud(_))
            && kind == record_kinds::PREF_APPEARANCE
            && !hash_matches
            && !existing_rows.get(&record_key).is_some_and(|r| r.dirty)
            && let Some(ref cur_s) = current_settings_for_appearance
            && let Some(remote_env) = transfer.manifest().and_then(|m| m.get(&record_key))
            && !remote_env.deleted
            && remote_env.schema_version <= CURRENT_SCHEMA_VERSION
            && let Ok(remote_plain) = decrypt_record(
                dek,
                vault_id,
                &record_key,
                &remote_env.kind,
                &remote_env.id,
                &remote_env.hlc,
                false,
                remote_env.schema_version,
                &remote_env.nonce_b64,
                &remote_env.ciphertext_b64,
            )
            && let (Ok(local_decoded), Ok(remote_decoded)) = (
                decode_synced_appearance(plaintext.as_slice(), cur_s),
                decode_synced_appearance(remote_plain.as_slice(), cur_s),
            )
            && local_decoded == remote_decoded
        {
            records.insert(record_key, remote_env.clone());
            continue;
        }

        let hlc = match existing_rows.get(&record_key) {
            Some(row) if hash_matches => row.hlc.clone(),
            Some(row) if !row.deleted && !row.dirty && row.payload_hash.is_none() => {
                // First time hashing a pre-existing row: tick once.
                clock = HlcTimestamp::tick(&clock, now_ms, &device_id);
                clock.encode()
            }
            Some(row) if !row.deleted && row.dirty => row.hlc.clone(),
            _ => {
                clock = HlcTimestamp::tick(&clock, now_ms, &device_id);
                clock.encode()
            }
        };

        let outgoing = if kind == record_kinds::PREF_PROFILES {
            profiles_for_publication.as_deref().unwrap_or(&plaintext)
        } else if kind == record_kinds::ACCOUNT_GROUPS {
            account_groups_for_publication
                .as_deref()
                .unwrap_or(&plaintext)
        } else {
            &plaintext
        };
        let (nonce_b64, ciphertext_b64) = encrypt_record(
            dek,
            vault_id,
            &record_key,
            &kind,
            &id,
            &hlc,
            false,
            CURRENT_SCHEMA_VERSION,
            outgoing,
        )
        .map_err(|_| AppError::new(ErrorCode::Internal))?;

        records.insert(
            record_key,
            SyncRecordEnvelope {
                kind,
                id,
                schema_version: CURRENT_SCHEMA_VERSION,
                hlc,
                deleted: false,
                deleted_at_ms: None,
                nonce_b64,
                ciphertext_b64,
            },
        );
    }

    // Carry forward tombstones from `e2ee_sync_records` (or records that existed
    // previously and were deleted locally) when syncing.
    if matches!(transfer, ProfileTransfer::Cloud(_)) {
        for (record_key, row) in &existing_rows {
            // An exact binding may temporarily have no portable owner. Only
            // a recorded removal can emit a message-tag tombstone.
            if (row.kind == record_kinds::MESSAGE_TAG && !row.deleted)
                || live_keys.contains(record_key)
                || pending_keys.contains(record_key)
                || !record_kinds::enabled_by(&row.kind, categories)
            {
                continue;
            }
            // Defensive metadata-privacy guard: never emit an unhashed email,
            // folder path, or Message-ID key into the remote document for HMAC-keyed kinds.
            if is_hmac_record_kind(&row.kind) && !is_valid_hmac_hex(&row.record_id) {
                continue;
            }
            if row.deleted
                && !row.dirty
                && !row.hlc.is_empty()
                && let Some(remote_env) = transfer.manifest().and_then(|m| m.get(record_key))
                && remote_env.deleted
                && remote_env.schema_version <= CURRENT_SCHEMA_VERSION
                && remote_env.hlc == row.hlc
            {
                records.insert(record_key.clone(), remote_env.clone());
                continue;
            }
            let (hlc, deleted_at_ms) = if row.deleted && !row.hlc.is_empty() {
                (row.hlc.clone(), row.deleted_at_ms.or(Some(now_ms)))
            } else {
                clock = HlcTimestamp::tick(&clock, now_ms, &device_id);
                (clock.encode(), Some(now_ms))
            };
            let (nonce_b64, ciphertext_b64) = encrypt_record(
                dek,
                vault_id,
                record_key,
                &row.kind,
                &row.record_id,
                &hlc,
                true,
                CURRENT_SCHEMA_VERSION,
                b"",
            )
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
            records.insert(
                record_key.clone(),
                SyncRecordEnvelope {
                    kind: row.kind.clone(),
                    id: row.record_id.clone(),
                    schema_version: CURRENT_SCHEMA_VERSION,
                    hlc,
                    deleted: true,
                    deleted_at_ms,
                    nonce_b64,
                    ciphertext_b64,
                },
            );
        }
    }

    Ok(CollectedLocalState {
        records,
        blobs,
        payload_hashes,
        untracked_keys,
        updated_hlc: clock,
    })
}

/// Inspects a decrypted remote/backup `SyncDocument` to build an `E2eeMergePreview`
/// including duplicate-account detection (`email + backend + host`).
pub fn preview_remote_document(
    service: &AccountService,
    doc: &SyncDocument,
    dek: &VaultDek,
    stale_device_warning: bool,
) -> Result<E2eeMergePreview, AppError> {
    let local_accounts = service.storage().export_synced_accounts()?;
    let local_by_dedup: HashMap<_, String> = local_accounts
        .iter()
        .map(|(a, _)| (account_dedup_key(a), a.id.clone()))
        .collect();

    let mut remote_account_count = 0u32;
    let mut remote_signature_count = 0u32;
    let mut remote_template_count = 0u32;
    let mut remote_tag_count = 0u32;
    let mut remote_rule_count = 0u32;
    let mut remote_contact_count = 0u32;
    let mut remote_openpgp_key_count = 0u32;
    let mut has_remote_preferences = false;
    let mut has_remote_secrets = false;
    let mut passthrough_record_count = 0u32;
    let mut duplicate_account_emails = Vec::new();

    for (key, env) in &doc.records {
        if env.deleted {
            continue;
        }
        if !record_kinds::is_known(&env.kind) || env.schema_version > CURRENT_SCHEMA_VERSION {
            passthrough_record_count = passthrough_record_count.saturating_add(1);
            continue;
        }
        match env.kind.as_str() {
            record_kinds::ACCOUNT => {
                remote_account_count += 1;
                if let Ok(plain) = decrypt_record(
                    dek,
                    &doc.vault_id,
                    key,
                    &env.kind,
                    &env.id,
                    &env.hlc,
                    env.deleted,
                    env.schema_version,
                    &env.nonce_b64,
                    &env.ciphertext_b64,
                ) && let Ok(acct) = serde_json::from_slice::<SyncedAccountPayload>(&plain)
                {
                    let dk = account_dedup_key(&acct);
                    if let Some(local_id) = local_by_dedup.get(&dk)
                        && local_id != &acct.id
                        && !duplicate_account_emails.contains(&acct.email_address)
                    {
                        duplicate_account_emails.push(acct.email_address);
                    }
                }
            }
            record_kinds::SIGNATURE => remote_signature_count += 1,
            record_kinds::TEMPLATE => remote_template_count += 1,
            record_kinds::MAIL_TAG => remote_tag_count += 1,
            record_kinds::SENDER_RULE | record_kinds::MAIL_RULE => remote_rule_count += 1,
            record_kinds::CONTACT => remote_contact_count += 1,
            record_kinds::OPENPGP_KEY => remote_openpgp_key_count += 1,
            k if k.starts_with("pref_") => has_remote_preferences = true,
            k if record_kinds::is_secret(k) => has_remote_secrets = true,
            _ => {}
        }
    }

    Ok(E2eeMergePreview {
        vault_id: doc.vault_id.clone(),
        format_version: doc.format_version,
        app_version: doc.app_version.clone(),
        source_kind: doc.source_kind,
        created_at_ms: doc.created_at_ms,
        updated_at_ms: doc.updated_at_ms,
        updated_by_device: doc.updated_by_device.clone(),
        remote_account_count,
        remote_signature_count,
        remote_template_count,
        remote_tag_count,
        remote_rule_count,
        remote_contact_count,
        remote_openpgp_key_count,
        has_remote_preferences,
        has_remote_secrets,
        passthrough_record_count,
        duplicate_account_emails,
        stale_device_warning,
    })
}

/// Applies winning remote record envelopes in topological order (`RemoteApply`,
/// writing `dirty = 0` so it never feeds back into `DirtySignal`).
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_remote_winners(
    service: &mut AccountService,
    settings: &SettingsStore,
    secrets: &dyn SecretStore,
    dek: &VaultDek,
    vault_id: &str,
    winners: &[(String, SyncRecordEnvelope)],
    decrypted_blobs: &BTreeMap<String, Vec<u8>>,
    categories: &E2eeSyncCategories,
    account_aliases: &BTreeMap<String, String>,
    transfer: ProfileTransfer<'_>,
    remote_has_pref_offline: bool,
) -> Result<ApplyReport, AppError> {
    let mut report = apply_remote_winners_inner(
        service,
        settings,
        secrets,
        dek,
        vault_id,
        winners,
        decrypted_blobs,
        categories,
        account_aliases,
        transfer,
        remote_has_pref_offline,
    )?;

    if matches!(transfer, ProfileTransfer::Backup) {
        // Existing pending records belong to the cloud vault and cannot be
        // decrypted with an offline backup's key.
        return Ok(report);
    }

    // Replay any deferred child envelopes from `e2ee_sync_pending` whose parent
    // may have just arrived, skipping keys already attempted in this batch or
    // superseded by a newer local dirty edit (normalizing any `raw:` HMAC dirty
    // markers first so HMAC-keyed pending records never clobber newer local edits).
    let attempted: HashSet<&str> = winners.iter().map(|(k, _)| k.as_str()).collect();
    let raw_pending = service.storage().list_e2ee_pending()?;
    let pending: Vec<(String, SyncRecordEnvelope)> = if raw_pending.is_empty() {
        Vec::new()
    } else {
        let meta_key =
            derive_meta_key(dek, vault_id).map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut existing_rows: HashMap<String, E2eeSyncRecordRow> = service
            .storage()
            .list_e2ee_sync_records()?
            .into_iter()
            .map(|r| (r.record_key.clone(), r))
            .collect();
        normalize_raw_hmac_dirty_rows(
            service.storage(),
            &meta_key,
            account_aliases,
            &mut existing_rows,
        );
        let mut eligible = Vec::new();
        for (k, env) in raw_pending {
            if attempted.contains(k.as_str()) {
                continue;
            }
            if existing_rows.get(&k).is_some_and(|row| {
                row.dirty && super::merge::compare_hlc(&row.hlc, &env.hlc).is_ge()
            }) {
                service.storage().delete_e2ee_pending(&k)?;
                continue;
            }
            eligible.push((k, env));
        }
        eligible
    };
    if !pending.is_empty() {
        let replay = apply_remote_winners_inner(
            service,
            settings,
            secrets,
            dek,
            vault_id,
            &pending,
            decrypted_blobs,
            categories,
            account_aliases,
            transfer,
            remote_has_pref_offline,
        )?;
        report.applied_records = report
            .applied_records
            .saturating_add(replay.applied_records);
        report.accounts_changed |= replay.accounts_changed;
        if replay.settings_revision.is_some() {
            report.settings_revision = replay.settings_revision;
        }
        report
            .affected_account_ids
            .extend(replay.affected_account_ids);
        report
            .offline_window_account_ids
            .extend(replay.offline_window_account_ids);
        report.applied_keys.extend(replay.applied_keys);
        report.recollect_needed |= replay.recollect_needed;
    }

    Ok(report)
}

#[allow(clippy::too_many_arguments)]
fn apply_remote_winners_inner(
    service: &mut AccountService,
    settings: &SettingsStore,
    secrets: &dyn SecretStore,
    dek: &VaultDek,
    vault_id: &str,
    winners: &[(String, SyncRecordEnvelope)],
    decrypted_blobs: &BTreeMap<String, Vec<u8>>,
    categories: &E2eeSyncCategories,
    account_aliases: &BTreeMap<String, String>,
    transfer: ProfileTransfer<'_>,
    remote_has_pref_offline: bool,
) -> Result<ApplyReport, AppError> {
    if winners.is_empty() {
        return Ok(ApplyReport::default());
    }

    let now = now_rfc3339();
    let now_ms = Utc::now().timestamp_millis().max(0) as u64;
    let meta_key =
        derive_meta_key(dek, vault_id).map_err(|_| AppError::new(ErrorCode::Internal))?;

    // 1. Decrypt all winning envelopes up front so any tamper error fails closed BEFORE mutating blobs or DB!
    let mut decrypted: Vec<(String, SyncRecordEnvelope, Zeroizing<Vec<u8>>)> =
        Vec::with_capacity(winners.len());
    for (key, env) in winners {
        if !record_kinds::is_known(&env.kind)
            || env.schema_version > CURRENT_SCHEMA_VERSION
            || !record_kinds::enabled_by(&env.kind, categories)
        {
            continue;
        }
        let plain = decrypt_record(
            dek,
            vault_id,
            key,
            &env.kind,
            &env.id,
            &env.hlc,
            env.deleted,
            env.schema_version,
            &env.nonce_b64,
            &env.ciphertext_b64,
        )
        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
        decrypted.push((key.clone(), env.clone(), plain));
    }

    // Build duplicate-account remap map (`remote_account_id -> local_account_id`)
    // BEFORE pre-validation so settings normalization sees the exact remapped IDs.
    // Start with persisted vault->local aliases, then apply strictly 1:1 unambiguous
    // dedup matches by `(email, backend, host)`.
    let mut account_id_remap: HashMap<String, String> = HashMap::new();
    let mut used_local_ids: HashSet<String> = HashSet::new();
    let mut discovered_aliases: Vec<(String, String)> = Vec::new();
    for (local_id, vault_acct_id) in account_aliases {
        account_id_remap.insert(vault_acct_id.clone(), local_id.clone());
        used_local_ids.insert(local_id.clone());
    }
    if decrypted
        .iter()
        .any(|(_, env, _)| env.kind == record_kinds::ACCOUNT && !env.deleted)
    {
        let local_accounts = service.storage().export_synced_accounts()?;
        let local_ids: HashSet<String> = local_accounts.iter().map(|(a, _)| a.id.clone()).collect();
        let mut local_dedup_groups: HashMap<_, Vec<String>> = HashMap::new();
        for (a, _) in &local_accounts {
            local_dedup_groups
                .entry(account_dedup_key(a))
                .or_default()
                .push(a.id.clone());
        }
        let mut remote_dedup_groups: HashMap<_, Vec<String>> = HashMap::new();
        for (_, env, plain) in &decrypted {
            if env.kind == record_kinds::ACCOUNT
                && !env.deleted
                && !account_id_remap.contains_key(&env.id)
                && !local_ids.contains(&env.id)
                && let Ok(acct) = serde_json::from_slice::<SyncedAccountPayload>(plain)
            {
                remote_dedup_groups
                    .entry(account_dedup_key(&acct))
                    .or_default()
                    .push(acct.id);
            }
        }
        for (dedup_key, mut remote_ids) in remote_dedup_groups {
            if remote_ids.len() != 1 {
                continue;
            }
            let Some(local_group) = local_dedup_groups.get(&dedup_key) else {
                continue;
            };
            if local_group.len() != 1 {
                continue;
            }
            let local_id = &local_group[0];
            let remote_id = remote_ids.remove(0);
            if local_id != &remote_id && !used_local_ids.contains(local_id) {
                account_id_remap.insert(remote_id.clone(), local_id.clone());
                used_local_ids.insert(local_id.clone());
                discovered_aliases.push((local_id.clone(), remote_id));
            }
        }
    }

    // 1b. Pre-validate wire syntax, cryptographic invariants, storage domain rules,
    // and scratch AppSettings normalization for ALL decrypted payloads BEFORE storing
    // any blobs or mutating SQLite / SettingsStore / SecretStore!
    let current_settings = settings.get()?.settings;
    prevalidate_wire_payloads(
        &decrypted,
        categories,
        &current_settings,
        service.storage(),
        &account_id_remap,
        remote_has_pref_offline,
    )?;

    // 2. Store any newly downloaded plaintext blobs into BlobStore after decryption & pre-validation succeed.
    for raw in decrypted_blobs.values() {
        let _ = service.storage().blobs.put(raw)?;
    }

    // Topological priority order:
    // 0: accounts
    // 1: sender_identities
    // 2: signatures & templates
    // 3: bindings & dismissals
    // 4: mail_tags & sender_rules
    // 5: preference groups
    // 6: secrets (applied after accounts/identities exist so secret_refs are ready)
    fn topo_rank(kind: &str) -> u8 {
        match kind {
            record_kinds::ACCOUNT => 0,
            record_kinds::SENDER_IDENTITY | record_kinds::ACCOUNT_OFFLINE => 1,
            record_kinds::SENT_FOLDER_TARGET
            | record_kinds::FOLDER_ROLE_OVERRIDE
            | record_kinds::FOLDER_PREF
            | record_kinds::SIGNATURE
            | record_kinds::TEMPLATE => 2,
            record_kinds::SIGNATURE_BINDING
            | record_kinds::SIGNATURE_REPLY_BINDING
            | record_kinds::TEMPLATE_BINDING
            | record_kinds::IDENTITY_DISMISSAL => 3,
            record_kinds::MAIL_CATEGORY | record_kinds::MAIL_TAG | record_kinds::OPENPGP_KEY => 4,
            record_kinds::SENDER_RULE
            | record_kinds::CONTACT_GROUP
            | record_kinds::SECRET_OPENPGP => 5,
            record_kinds::CONTACT
            | record_kinds::CONTACT_AGGREGATION
            | record_kinds::CONTACT_SUPPRESSION
            | record_kinds::MAIL_RULE
            | record_kinds::MESSAGE_TAG
            | record_kinds::OPENPGP_SENDER_KEY => 6,
            k if k.starts_with("pref_") => 7,
            k if record_kinds::is_secret(k) => 8,
            _ => 9,
        }
    }
    decrypted.sort_by_key(|(_, env, _)| topo_rank(&env.kind));

    // Validate the preference before applying any of its account dependencies.
    let incoming_profiles = decrypted
        .iter()
        .find(|(key, env, _)| {
            key == record_kinds::PROFILES_KEY && env.kind == record_kinds::PREF_PROFILES
        })
        .map(|(key, env, plain)| {
            let state = if env.deleted {
                ProfilesSettings::default()
            } else {
                decode_profile_bytes(plain)?
            };
            Ok::<_, AppError>((key, env, state))
        })
        .transpose()?;
    let incoming_account_groups = decrypted
        .iter()
        .find(|(key, env, _)| {
            key == record_kinds::ACCOUNT_GROUPS_KEY && env.kind == record_kinds::ACCOUNT_GROUPS
        })
        .map(|(key, env, plain)| {
            let state = if env.deleted {
                SyncedAccountGroupsPayload::default()
            } else {
                decode_account_groups_bytes(plain)?
            };
            Ok::<_, AppError>((key, env, state))
        })
        .transpose()?;

    let mut applied_live_account_vault_ids: Vec<String> = Vec::new();

    let mut report = ApplyReport::default();
    let mut account_secret_refs: HashMap<String, crate::storage::e2ee_sync::AccountSecretRefs> =
        HashMap::new();
    let mut identity_smtp_refs: HashMap<String, String> = HashMap::new();
    let mut msg_tag_tombstone_index: Option<HashMap<String, Vec<(String, String)>>> = None;

    // Deferred preference mutations applied atomically in one SettingsStore write.
    let mut pref_general: Option<GeneralSettings> = None;
    let mut pref_appearance: Option<AppearanceSettings> = None;
    let mut pref_mail: Option<MailSettings> = None;
    let mut pref_security: Option<SecuritySettings> = None;
    let mut pref_compose: Option<ComposeSettings> = None;
    let mut pref_translation: Option<TranslationSettings> = None;
    let mut pref_assistant: Option<AssistantSettings> = None;
    let mut pref_now: Option<NowSettings> = None;
    let mut pref_ai: Option<AiSettings> = None;
    let mut pending_ai_opaque: Option<Option<StoredAiOpaqueProjection>> = None;
    let mut pref_network: Option<NetworkSettings> = None;
    let mut pref_offline: Option<OfflineWindow> = None;
    let mut pref_account_order: Option<SyncedAccountOrderPayload> = None;
    let mut pref_sidebar: Option<SidebarSettings> = None;
    let mut pref_alert_rules: Option<SyncedAlertRulesPayload> = None;
    let mut default_network_secret_changed = false;
    // Deferred tracking rows & wholesale opaque unknown-field updates for applied
    // singleton preferences (persisted AFTER `apply_synced_settings` using the exact
    // same canonical projection as `collect_local_records` to guarantee zero HLC ping-pong).
    let mut deferred_pref_tracking: Vec<(&String, &SyncRecordEnvelope, Option<serde_json::Value>)> =
        Vec::new();

    for (key, env, plain) in &decrypted {
        let payload_hash = (!env.deleted).then(|| sha256_hex(plain));
        let mut applied_ok = true;

        match env.kind.as_str() {
            record_kinds::ACCOUNT => {
                if env.deleted {
                    // Do not silently destroy local cached mail if user deleted an account on
                    // another machine; keep local account safety unless absent.
                    report.applied_records += 1;
                } else {
                    let mut acct: SyncedAccountPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if let Some(mapped) = account_id_remap.get(&acct.id) {
                        acct.id = mapped.clone();
                    }
                    if !categories.network_routes {
                        // Preserve this device's local per-account route when
                        // network route sync is disabled.
                        acct.route = service
                            .storage()
                            .load(&acct.id)
                            .map(|snap| snap.account.route)
                            .unwrap_or(RouteConfig::Inherit);
                    }
                    if let Some(crate::accounts::types::AccountIcon::Custom { hash, .. }) =
                        &acct.icon
                    {
                        if let Some(raw) = decrypted_blobs.get(hash) {
                            match service.storage().blobs.put(raw) {
                                Ok(stored) => acct.icon_blob_size = Some(stored.size),
                                Err(_) => {
                                    acct.icon = None;
                                    acct.icon_blob_size = None;
                                }
                            }
                        } else {
                            let local_present = acct.icon_blob_size.is_some_and(|size| {
                                service
                                    .storage()
                                    .blobs
                                    .read(&StoredBlob {
                                        sha256: hash.clone(),
                                        size,
                                    })
                                    .is_ok()
                            });
                            if !local_present {
                                acct.icon = None;
                                acct.icon_blob_size = None;
                            }
                        }
                    }
                    let refs = service.storage_mut().apply_synced_account(&acct, &now)?;
                    account_secret_refs.insert(acct.id.clone(), refs);
                    applied_live_account_vault_ids.push(env.id.clone());
                    report.accounts_changed = true;
                    report.affected_account_ids.push(acct.id);
                    report.applied_records += 1;
                }
            }
            record_kinds::SENDER_IDENTITY => {
                if env.deleted {
                    service.storage_mut().delete_synced_identity(&env.id)?;
                    report.applied_records += 1;
                } else {
                    let mut ident: SyncedIdentityPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if let Some(mapped) = account_id_remap.get(&ident.account_id) {
                        ident.account_id = mapped.clone();
                    }
                    match service.storage_mut().apply_synced_identity(&ident, &now) {
                        Ok(sref) => {
                            if let Some(s) = sref {
                                identity_smtp_refs.insert(ident.id.clone(), s);
                            }
                            report.applied_records += 1;
                        }
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::IDENTITY_DISMISSAL => {
                if env.deleted {
                    for dismissal in service.storage().export_synced_identity_dismissals()? {
                        let vault_acct = account_aliases
                            .get(&dismissal.account_id)
                            .map(String::as_str)
                            .unwrap_or(&dismissal.account_id);
                        let natural =
                            format!("{vault_acct}:{}", dismissal.address.to_ascii_lowercase());
                        if hmac_record_id(&meta_key, record_kinds::IDENTITY_DISMISSAL, &natural)
                            == env.id
                        {
                            service.storage().delete_synced_identity_dismissal(
                                &dismissal.account_id,
                                &dismissal.address,
                            )?;
                        }
                    }
                    report.applied_records += 1;
                } else {
                    let mut dismissal: SyncedIdentityDismissalPayload =
                        serde_json::from_slice(plain)
                            .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if let Some(mapped) = account_id_remap.get(&dismissal.account_id) {
                        dismissal.account_id = mapped.clone();
                    }
                    match service
                        .storage()
                        .apply_synced_identity_dismissal(&dismissal, &now)
                    {
                        Ok(()) => report.applied_records += 1,
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::SIGNATURE => {
                if env.deleted {
                    service.storage().delete_synced_signature(&env.id)?;
                    report.applied_records += 1;
                } else {
                    let mut sig: SyncedSignaturePayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    // Drop references to blobs that were skipped (e.g. Gist size budget)
                    // so draft sending never fails on a missing BlobStore file.
                    sig.images.retain(|img| {
                        service
                            .storage()
                            .blobs
                            .read(&StoredBlob {
                                sha256: img.blob_hash.clone(),
                                size: img.size,
                            })
                            .is_ok()
                    });
                    service.storage_mut().apply_synced_signature(&sig, &now)?;
                    report.applied_records += 1;
                }
            }
            record_kinds::SIGNATURE_BINDING => {
                if env.deleted {
                    if let Some((scope, raw_target)) = env.id.split_once(':') {
                        let target = if scope == "account" {
                            account_id_remap
                                .get(raw_target)
                                .map(String::as_str)
                                .unwrap_or(raw_target)
                        } else {
                            raw_target
                        };
                        service
                            .storage()
                            .delete_synced_signature_binding(scope, target)?;
                    }
                    report.applied_records += 1;
                } else {
                    let mut binding: SyncedSignatureBindingPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if binding.scope == "account"
                        && let Some(mapped) = account_id_remap.get(&binding.target_id)
                    {
                        binding.target_id = mapped.clone();
                    }
                    match service.storage().apply_synced_signature_binding(&binding) {
                        Ok(()) => report.applied_records += 1,
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::SIGNATURE_REPLY_BINDING => {
                if env.deleted {
                    if let Some((scope, raw_target)) = env.id.split_once(':') {
                        let target = if scope == "account" {
                            account_id_remap
                                .get(raw_target)
                                .map(String::as_str)
                                .unwrap_or(raw_target)
                        } else {
                            raw_target
                        };
                        service
                            .storage()
                            .delete_synced_reply_signature_binding(scope, target)?;
                    }
                    report.applied_records += 1;
                } else {
                    let mut binding: SyncedSignatureBindingPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if binding.scope == "account"
                        && let Some(mapped) = account_id_remap.get(&binding.target_id)
                    {
                        binding.target_id = mapped.clone();
                    }
                    match service
                        .storage()
                        .apply_synced_reply_signature_binding(&binding)
                    {
                        Ok(()) => report.applied_records += 1,
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::TEMPLATE => {
                if env.deleted {
                    service.storage().delete_synced_template(&env.id)?;
                    report.applied_records += 1;
                } else {
                    let mut tmpl: SyncedTemplatePayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    tmpl.files.retain(|f| {
                        service
                            .storage()
                            .blobs
                            .read(&StoredBlob {
                                sha256: f.blob_hash.clone(),
                                size: f.size,
                            })
                            .is_ok()
                    });
                    service.storage_mut().apply_synced_template(&tmpl, &now)?;
                    report.applied_records += 1;
                }
            }
            record_kinds::TEMPLATE_BINDING => {
                if env.deleted {
                    let parts: Vec<&str> = env.id.split(':').collect();
                    if parts.len() == 3 {
                        let scope = parts[0];
                        let raw_target = parts[1];
                        let kind = parts[2];
                        let target = if scope == "default" {
                            None
                        } else if scope == "account" {
                            Some(
                                account_id_remap
                                    .get(raw_target)
                                    .map(String::as_str)
                                    .unwrap_or(raw_target),
                            )
                        } else {
                            Some(raw_target)
                        };
                        service
                            .storage()
                            .delete_synced_template_binding(scope, target, kind)?;
                    }
                    report.applied_records += 1;
                } else {
                    let mut binding: SyncedTemplateBindingPayload =
                        serde_json::from_slice(plain)
                            .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if binding.scope == "account"
                        && let Some(tid) = binding.target_id.as_deref()
                        && let Some(mapped) = account_id_remap.get(tid)
                    {
                        binding.target_id = Some(mapped.clone());
                    }
                    match service.storage().apply_synced_template_binding(&binding) {
                        Ok(()) => report.applied_records += 1,
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::MAIL_CATEGORY => {
                if env.deleted {
                    service.storage_mut().delete_synced_mail_category(&env.id)?;
                    report.applied_records += 1;
                } else {
                    let mut cat: crate::storage::categories::SyncedMailCategoryPayload =
                        serde_json::from_slice(plain)
                            .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if let Some(ref mut rule) = cat.auto_rule {
                        rule.account_ids = rule
                            .account_ids
                            .iter()
                            .map(|id| {
                                account_id_remap
                                    .get(id)
                                    .cloned()
                                    .unwrap_or_else(|| id.clone())
                            })
                            .collect();
                    }
                    service
                        .storage_mut()
                        .apply_synced_mail_category(&cat, &now)?;
                    report.applied_records += 1;
                }
            }
            record_kinds::MAIL_TAG => {
                if env.deleted {
                    service.storage().delete_synced_mail_tag(&env.id)?;
                    report.applied_records += 1;
                } else {
                    let tag: SyncedMailTagPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    service.storage_mut().apply_synced_mail_tag(&tag, &now)?;
                    report.applied_records += 1;
                }
            }
            record_kinds::MESSAGE_TAG => {
                if env.deleted {
                    if msg_tag_tombstone_index.is_none() {
                        let mut index: HashMap<String, Vec<(String, String)>> = HashMap::new();
                        let mut local_to_portables: HashMap<&str, Vec<&str>> = HashMap::new();
                        for (portable, local) in &account_id_remap {
                            local_to_portables
                                .entry(local.as_str())
                                .or_default()
                                .push(portable.as_str());
                        }
                        for binding in service.storage().export_synced_message_tags()? {
                            let pair = (binding.account_id.clone(), binding.message_id.clone());
                            let direct_hmac = hmac_record_id(
                                &meta_key,
                                record_kinds::MESSAGE_TAG,
                                &format!("{}\n{}", binding.account_id, binding.message_id),
                            );
                            index.entry(direct_hmac).or_default().push(pair.clone());
                            if let Some(portables) =
                                local_to_portables.get(binding.account_id.as_str())
                            {
                                for portable in portables {
                                    let alias_hmac = hmac_record_id(
                                        &meta_key,
                                        record_kinds::MESSAGE_TAG,
                                        &format!("{portable}\n{}", binding.message_id),
                                    );
                                    index.entry(alias_hmac).or_default().push(pair.clone());
                                }
                            }
                        }
                        msg_tag_tombstone_index = Some(index);
                    }
                    if let Some(matches) = msg_tag_tombstone_index
                        .as_mut()
                        .and_then(|idx| idx.remove(&env.id))
                    {
                        for (account_id, message_id) in matches {
                            service
                                .storage()
                                .delete_synced_message_tag(&account_id, &message_id)?;
                            if !report.affected_account_ids.contains(&account_id) {
                                report.affected_account_ids.push(account_id);
                            }
                        }
                    }
                    report.applied_records += 1;
                } else {
                    let mut binding: SyncedMessageTagPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if let Some(mapped) = account_id_remap.get(&binding.account_id) {
                        binding.account_id = mapped.clone();
                    }
                    match service
                        .storage_mut()
                        .apply_synced_message_tag(&binding, &now)
                    {
                        Ok(()) => {
                            if !report.affected_account_ids.contains(&binding.account_id) {
                                report.affected_account_ids.push(binding.account_id);
                            }
                            report.applied_records += 1;
                        }
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::SENDER_RULE => {
                if env.deleted {
                    for rule in service.storage().export_synced_sender_rules()? {
                        let hashed = hmac_record_id(
                            &meta_key,
                            record_kinds::SENDER_RULE,
                            &rule.address.to_ascii_lowercase(),
                        );
                        if hashed == env.id {
                            service.storage().delete_synced_sender_rule(&rule.address)?;
                        }
                    }
                    report.applied_records += 1;
                } else {
                    let rule: SyncedSenderRulePayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    service.storage().apply_synced_sender_rule(&rule, &now)?;
                    report.applied_records += 1;
                }
            }
            record_kinds::MAIL_RULE => {
                if env.deleted {
                    service.storage().delete_synced_mail_rule(&env.id)?;
                    report.applied_records += 1;
                } else {
                    let mut rule: SyncedMailRulePayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if let Some(acct_id) = rule.account_id.as_deref()
                        && let Some(mapped) = account_id_remap.get(acct_id)
                    {
                        rule.account_id = Some(mapped.clone());
                    }
                    match service.storage_mut().apply_synced_mail_rule(&rule) {
                        Ok(()) => report.applied_records += 1,
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::CONTACT_GROUP => {
                if env.deleted {
                    service.storage().delete_synced_contact_group(&env.id)?;
                    report.applied_records += 1;
                } else {
                    let group: SyncedContactGroupPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    let merged = service
                        .storage_mut()
                        .apply_synced_contact_group(&group, &now, now_ms)?;
                    report.recollect_needed |= merged;
                    report.applied_records += 1;
                }
            }
            record_kinds::CONTACT => {
                if env.deleted {
                    service.storage().delete_synced_contact(&env.id)?;
                    report.applied_records += 1;
                } else {
                    let contact: SyncedContactPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    let merged = service
                        .storage_mut()
                        .apply_synced_contact(&contact, &now, now_ms)?;
                    report.recollect_needed |= merged;
                    report.applied_records += 1;
                }
            }
            record_kinds::SENT_FOLDER_TARGET => {
                if env.deleted {
                    if let Some((scope, raw_id)) = env.id.split_once(':') {
                        let target_id = if scope == "account" {
                            account_id_remap
                                .get(raw_id)
                                .map(String::as_str)
                                .unwrap_or(raw_id)
                        } else {
                            raw_id
                        };
                        service
                            .storage()
                            .delete_synced_sent_folder_target(scope, target_id)?;
                    }
                    report.applied_records += 1;
                } else {
                    let mut target: SyncedSentFolderTargetPayload =
                        serde_json::from_slice(plain)
                            .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if target.scope == "account"
                        && let Some(mapped) = account_id_remap.get(&target.target_id)
                    {
                        target.target_id = mapped.clone();
                    }
                    match service.storage().apply_synced_sent_folder_target(&target) {
                        Ok(()) => report.applied_records += 1,
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::FOLDER_ROLE_OVERRIDE => {
                if env.deleted {
                    if let Some((raw_acct, role)) = env.id.split_once(':') {
                        let acct_id = account_id_remap
                            .get(raw_acct)
                            .map(String::as_str)
                            .unwrap_or(raw_acct);
                        service
                            .storage_mut()
                            .delete_synced_folder_role_override(acct_id, role)?;
                        if !report.affected_account_ids.contains(&acct_id.to_owned()) {
                            report.affected_account_ids.push(acct_id.to_owned());
                        }
                    }
                    report.applied_records += 1;
                } else {
                    let mut ov: SyncedFolderRoleOverridePayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if let Some(mapped) = account_id_remap.get(&ov.account_id) {
                        ov.account_id = mapped.clone();
                    }
                    match service.storage_mut().apply_synced_folder_role_override(&ov) {
                        Ok(()) => {
                            if !report.affected_account_ids.contains(&ov.account_id) {
                                report.affected_account_ids.push(ov.account_id);
                            }
                            report.applied_records += 1;
                        }
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::FOLDER_PREF => {
                if env.deleted {
                    let mut local_to_portables: HashMap<&str, Vec<&str>> = HashMap::new();
                    for (portable, local) in &account_id_remap {
                        local_to_portables
                            .entry(local.as_str())
                            .or_default()
                            .push(portable.as_str());
                    }
                    for pref in service.storage().export_synced_folder_prefs()? {
                        let direct = hmac_record_id(
                            &meta_key,
                            record_kinds::FOLDER_PREF,
                            &format!("{}\n{}", pref.account_id, pref.remote_name),
                        );
                        let matched = direct == env.id
                            || local_to_portables
                                .get(pref.account_id.as_str())
                                .is_some_and(|portables| {
                                    portables.iter().any(|p| {
                                        hmac_record_id(
                                            &meta_key,
                                            record_kinds::FOLDER_PREF,
                                            &format!("{p}\n{}", pref.remote_name),
                                        ) == env.id
                                    })
                                });
                        if matched {
                            service.storage().delete_synced_folder_pref(
                                &pref.account_id,
                                &pref.remote_name,
                                &now,
                            )?;
                            if !report.affected_account_ids.contains(&pref.account_id) {
                                report.affected_account_ids.push(pref.account_id);
                            }
                        }
                    }
                    report.applied_records += 1;
                } else {
                    let mut pref: SyncedFolderPrefPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if let Some(mapped) = account_id_remap.get(&pref.account_id) {
                        pref.account_id = mapped.clone();
                    }
                    match service.storage().apply_synced_folder_pref(&pref, &now) {
                        Ok(()) => {
                            if !report.affected_account_ids.contains(&pref.account_id) {
                                report.affected_account_ids.push(pref.account_id);
                            }
                            report.applied_records += 1;
                        }
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::CONTACT_AGGREGATION => {
                if env.deleted {
                    for agg in service.storage().export_synced_contact_aggregations()? {
                        let natural = format!(
                            "{}\n{}",
                            agg.address.to_ascii_lowercase(),
                            agg.sender_name_key
                        );
                        if hmac_record_id(&meta_key, record_kinds::CONTACT_AGGREGATION, &natural)
                            == env.id
                        {
                            service.storage().delete_synced_contact_aggregation(
                                &agg.address,
                                &agg.sender_name_key,
                            )?;
                        }
                    }
                    report.applied_records += 1;
                } else {
                    let agg: SyncedContactAggregationPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    service
                        .storage()
                        .apply_synced_contact_aggregation(&agg, &now)?;
                    report.applied_records += 1;
                }
            }
            record_kinds::CONTACT_SUPPRESSION => {
                if env.deleted {
                    for addr in service.storage().export_synced_contact_suppressions()? {
                        if hmac_record_id(
                            &meta_key,
                            record_kinds::CONTACT_SUPPRESSION,
                            &addr.to_ascii_lowercase(),
                        ) == env.id
                        {
                            service.storage().delete_synced_contact_suppression(&addr)?;
                        }
                    }
                    report.applied_records += 1;
                } else {
                    let sup: SyncedContactSuppressionPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    service
                        .storage()
                        .apply_synced_contact_suppression(&sup.address, &now)?;
                    report.applied_records += 1;
                }
            }
            record_kinds::OPENPGP_KEY => {
                if env.deleted {
                    // Never silently destroy a locally held OpenPGP private key on a remote
                    // `OPENPGP_KEY` tombstone (e.g. deleted from a public-only peer where
                    // `confirm_secret` wasn't required). Only public-only keys are removed;
                    // local private keys remain safe and stay suppressed from re-export via
                    // the `deleted = true, dirty = false` tracking row.
                    let has_local_secret = service
                        .storage()
                        .openpgp_key(&env.id)?
                        .is_some_and(|row| row.secret_ref.is_some());
                    if !has_local_secret {
                        let _ = service.storage_mut().delete_openpgp_key(&env.id)?;
                    }
                    report.applied_records += 1;
                } else {
                    let payload: SyncedOpenPgpKeyPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if payload.fingerprint != env.id {
                        return Err(AppError::new(ErrorCode::SyncCorruptData));
                    }
                    let raw = B64
                        .decode(&payload.public_key_b64)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    let parsed = crate::openpgp::public_from_bytes(&raw)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    let cleaned = crate::openpgp::clean(parsed)
                        .ok_or_else(|| AppError::new(ErrorCode::SyncCorruptData))?;
                    if crate::openpgp::fingerprint_hex(&cleaned) != payload.fingerprint {
                        return Err(AppError::new(ErrorCode::SyncCorruptData));
                    }
                    service.openpgp_store_import(cleaned, None)?;
                    report.applied_records += 1;
                }
            }
            record_kinds::SECRET_OPENPGP if categories.openpgp && categories.secrets => {
                if env.deleted {
                    // Never delete a locally stored OpenPGP secret key on a remote secret
                    // tombstone (e.g. from "Clear cloud secrets"): explicit key deletion
                    // propagates via `OPENPGP_KEY` tombstones instead.
                    report.applied_records += 1;
                } else {
                    let payload: SyncedOpenPgpSecretPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if payload.fingerprint != env.id {
                        return Err(AppError::new(ErrorCode::SyncCorruptData));
                    }
                    let unlocked = Zeroizing::new(
                        B64.decode(&payload.secret_key_b64)
                            .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?,
                    );
                    let protection = crate::openpgp::new_protection_passphrase();
                    let (cleaned_public, protected_bytes) =
                        crate::openpgp::reprotect_synced_secret(
                            unlocked.as_slice(),
                            &payload.fingerprint,
                            &protection,
                        )?;
                    let secret_ref = format!("mailx/openpgp/{}", Uuid::new_v4());
                    secrets.set(&secret_ref, &protection)?;
                    let had_secret = service
                        .storage()
                        .openpgp_key(&payload.fingerprint)?
                        .is_some_and(|row| row.secret_ref.is_some());
                    if had_secret {
                        if let Err(err) = service.openpgp_store_import(cleaned_public, None) {
                            let _ = secrets.delete(&secret_ref);
                            return Err(err);
                        }
                        match service.storage_mut().replace_synced_openpgp_secret_key(
                            &payload.fingerprint,
                            &protected_bytes,
                            &secret_ref,
                            &now,
                        ) {
                            Ok(prev_ref) => {
                                if let Some(old_ref) = prev_ref {
                                    let _ = secrets.delete(&old_ref);
                                }
                            }
                            Err(err) => {
                                let _ = secrets.delete(&secret_ref);
                                return Err(err);
                            }
                        }
                    } else {
                        match service.openpgp_store_import(
                            cleaned_public,
                            Some((&protected_bytes, &secret_ref)),
                        ) {
                            Ok(stored) => {
                                if !stored.secret_added {
                                    let _ = secrets.delete(&secret_ref);
                                }
                            }
                            Err(err) => {
                                let _ = secrets.delete(&secret_ref);
                                return Err(err);
                            }
                        }
                    }
                    report.applied_records += 1;
                }
            }
            record_kinds::OPENPGP_SENDER_KEY => {
                if env.deleted {
                    for binding in service.storage().export_synced_openpgp_sender_keys()? {
                        if hmac_record_id(
                            &meta_key,
                            record_kinds::OPENPGP_SENDER_KEY,
                            &binding.address.to_ascii_lowercase(),
                        ) == env.id
                        {
                            service
                                .storage_mut()
                                .delete_synced_openpgp_sender_key(&binding.address)?;
                        }
                    }
                    report.applied_records += 1;
                } else {
                    let binding: SyncedOpenPgpSenderKeyPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    match service
                        .storage_mut()
                        .apply_synced_openpgp_sender_key(&binding)
                    {
                        Ok(()) => report.applied_records += 1,
                        Err(e) if e.code == ErrorCode::NotFound => {
                            service
                                .storage()
                                .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                            applied_ok = false;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            record_kinds::ACCOUNT_ORDER if !env.deleted => {
                let (parsed, opaque) = decode_generic_pref::<SyncedAccountOrderPayload>(
                    &env.kind,
                    plain,
                    &current_settings,
                )?;
                pref_account_order = Some(parsed);
                deferred_pref_tracking.push((key, env, opaque));
                report.applied_records += 1;
                continue;
            }
            record_kinds::PREF_SIDEBAR if !env.deleted => {
                let (parsed, has_archived_placements, opaque) =
                    decode_synced_sidebar(plain, &current_settings)?;
                let mut pinned_order = Vec::new();
                let mut unresolved_folder = false;
                for item in &parsed.pinned_items {
                    match item {
                        SyncedPinnedItem::Tag { id } => pinned_order.push(format!("tag:{id}")),
                        SyncedPinnedItem::Folder {
                            account_id,
                            remote_name,
                        } => {
                            let local_acct = account_id_remap
                                .get(account_id)
                                .map(String::as_str)
                                .unwrap_or(account_id.as_str());
                            if let Some(folder_id) = service
                                .storage()
                                .local_remote_folder_id(local_acct, remote_name)?
                            {
                                pinned_order.push(format!("folder:{folder_id}"));
                            } else {
                                unresolved_folder = true;
                            }
                        }
                    }
                }
                // Preserve any device-local folder tokens (e.g. local-only folders) at the end,
                // and skip rewriting `settings.json` if the resolved portable sidebar already
                // matches the current local sidebar (avoids settings churn on pending replay).
                let current_sidebar = settings.get().ok().map(|snap| snap.settings.layout.sidebar);
                if let Some(existing) = current_sidebar.as_ref() {
                    for existing_token in &existing.pinned_order {
                        if let Some(fid) = existing_token.strip_prefix("folder:")
                            && service.storage().remote_folder_by_id(fid)?.is_none()
                            && !pinned_order.contains(existing_token)
                        {
                            pinned_order.push(existing_token.clone());
                        }
                    }
                }
                // Older writers (e.g. v0.10.0) predate `archivedPlacements` and omit the key;
                // preserve local `archived_placement` instead of wiping it, while honoring an
                // explicit `"archivedPlacements": []` from newer writers on reset.
                let mut archived_placement = BTreeMap::new();
                if has_archived_placements {
                    for entry in &parsed.archived_placements {
                        let acct = entry.account_id.trim();
                        if acct.is_empty() {
                            continue;
                        }
                        let local_acct = account_id_remap
                            .get(acct)
                            .cloned()
                            .unwrap_or_else(|| acct.to_owned());
                        match &entry.anchor {
                            SyncedArchivedAnchor::Start => {
                                let is_remote = service
                                    .storage()
                                    .account_backend(&local_acct)
                                    .ok()
                                    .is_some_and(|b| {
                                        b.backend != crate::accounts::backend::MailBackend::Local
                                    });
                                if is_remote {
                                    archived_placement.insert(local_acct, "__start__".to_owned());
                                } else {
                                    unresolved_folder = true;
                                }
                            }
                            SyncedArchivedAnchor::AfterFolder { remote_name } => {
                                if let Some(folder_id) = service
                                    .storage()
                                    .local_remote_folder_id(&local_acct, remote_name)?
                                {
                                    archived_placement.insert(local_acct, folder_id);
                                } else {
                                    unresolved_folder = true;
                                }
                            }
                        }
                    }
                } else if let Some(existing) = current_sidebar.as_ref() {
                    archived_placement = existing.archived_placement.clone();
                }
                let next_sidebar = SidebarSettings {
                    header: parsed.header,
                    main: parsed.main,
                    more: parsed.more,
                    hidden: parsed.hidden,
                    sections: parsed.sections,
                    collapsed_sections: Vec::new(),
                    hide_tags_section: parsed.hide_tags_section,
                    pinned_tag_ids: parsed.pinned_tag_ids,
                    pinned_order,
                    archived_placement,
                };
                let portable_changed = current_sidebar.as_ref().is_none_or(|cur| {
                    let mut cur_portable = cur.clone();
                    cur_portable.collapsed_sections.clear();
                    cur_portable != next_sidebar
                });
                if portable_changed {
                    pref_sidebar = Some(next_sidebar);
                }
                if unresolved_folder {
                    service
                        .storage()
                        .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                    applied_ok = false;
                } else {
                    deferred_pref_tracking.push((key, env, opaque));
                    report.applied_records += 1;
                    continue;
                }
            }
            record_kinds::PREF_ALERT_RULES if !env.deleted => {
                let (parsed, opaque) = decode_generic_pref::<SyncedAlertRulesPayload>(
                    &env.kind,
                    plain,
                    &current_settings,
                )?;
                pref_alert_rules = Some(parsed);
                deferred_pref_tracking.push((key, env, opaque));
                report.applied_records += 1;
                continue;
            }
            record_kinds::PREF_GENERAL if !env.deleted => {
                let (parsed, opaque) =
                    decode_generic_pref::<GeneralSettings>(&env.kind, plain, &current_settings)?;
                pref_general = Some(parsed);
                deferred_pref_tracking.push((key, env, opaque));
                report.applied_records += 1;
                continue;
            }
            record_kinds::PREF_APPEARANCE if !env.deleted => {
                let (parsed, opaque) = decode_synced_appearance(plain, &current_settings)?;
                pref_appearance = Some(parsed);
                deferred_pref_tracking.push((key, env, opaque));
                report.applied_records += 1;
                continue;
            }
            record_kinds::PREF_MAIL if !env.deleted => {
                let (parsed, opaque) =
                    decode_generic_pref::<MailSettings>(&env.kind, plain, &current_settings)?;
                pref_mail = Some(parsed);
                deferred_pref_tracking.push((key, env, opaque));
                report.applied_records += 1;
                continue;
            }
            record_kinds::PREF_SECURITY if !env.deleted => {
                let (parsed, opaque) =
                    decode_generic_pref::<SecuritySettings>(&env.kind, plain, &current_settings)?;
                pref_security = Some(parsed);
                deferred_pref_tracking.push((key, env, opaque));
                report.applied_records += 1;
                continue;
            }
            record_kinds::PREF_COMPOSE if !env.deleted => {
                let (parsed, opaque) =
                    decode_generic_pref::<ComposeSettings>(&env.kind, plain, &current_settings)?;
                pref_compose = Some(parsed);
                deferred_pref_tracking.push((key, env, opaque));
                report.applied_records += 1;
                continue;
            }
            record_kinds::PREF_TRANSLATION if !env.deleted => {
                let (parsed, opaque) = decode_generic_pref::<TranslationSettings>(
                    &env.kind,
                    plain,
                    &current_settings,
                )?;
                pref_translation = Some(parsed);
                deferred_pref_tracking.push((key, env, opaque));
                report.applied_records += 1;
                continue;
            }
            record_kinds::PREF_ASSISTANT if !env.deleted => {
                let (parsed, opaque) =
                    decode_generic_pref::<AssistantSettings>(&env.kind, plain, &current_settings)?;
                pref_assistant = Some(parsed);
                deferred_pref_tracking.push((key, env, opaque));
                report.applied_records += 1;
                continue;
            }
            record_kinds::PREF_NOW if !env.deleted => {
                let (parsed, opaque) = decode_synced_now(plain, &current_settings)?;
                pref_now = Some(parsed);
                deferred_pref_tracking.push((key, env, opaque));
                report.applied_records += 1;
                continue;
            }
            // Persist these tracking rows only after the settings write succeeds.
            record_kinds::PREF_PROFILES | record_kinds::ACCOUNT_GROUPS => continue,
            record_kinds::PREF_AI if !env.deleted => {
                let (parsed, opaque, ai_opaque) = decode_synced_ai(plain, &current_settings)?;
                pref_ai = Some(parsed);
                pending_ai_opaque = Some(ai_opaque);
                deferred_pref_tracking.push((key, env, opaque));
                report.applied_records += 1;
                continue;
            }
            record_kinds::PREF_NETWORK if !env.deleted && categories.network_routes => {
                let (parsed, opaque) =
                    decode_generic_pref::<NetworkSettings>(&env.kind, plain, &current_settings)?;
                pref_network = Some(parsed.sanitized());
                deferred_pref_tracking.push((key, env, opaque));
                report.applied_records += 1;
                continue;
            }
            record_kinds::PREF_OFFLINE if !env.deleted && categories.offline_cache => {
                let (parsed, opaque) = decode_generic_pref::<SyncedPrefOfflinePayload>(
                    &env.kind,
                    plain,
                    &current_settings,
                )?;
                pref_offline = Some(parsed.offline_window);
                deferred_pref_tracking.push((key, env, opaque));
                report.applied_records += 1;
                continue;
            }
            record_kinds::ACCOUNT_OFFLINE if categories.offline_cache => {
                let target_id = account_id_remap.get(&env.id).unwrap_or(&env.id);
                if env.deleted {
                    if service
                        .storage()
                        .set_account_offline_window(target_id, None, &now)?
                    {
                        report.accounts_changed = true;
                        report.offline_window_account_ids.push(target_id.clone());
                    }
                    report.applied_records += 1;
                } else {
                    let parsed = serde_json::from_slice::<SyncedAccountOfflinePayload>(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    let sanitized = match parsed.offline_window {
                        Some(OfflineWindow::Invalid) => None,
                        other => other,
                    };
                    if service
                        .storage()
                        .set_account_offline_window(target_id, sanitized, &now)?
                    {
                        report.accounts_changed = true;
                        report.offline_window_account_ids.push(target_id.clone());
                        report.applied_records += 1;
                    } else {
                        service
                            .storage()
                            .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                        applied_ok = false;
                    }
                }
            }
            record_kinds::SECRET_ACCOUNT if categories.secrets => {
                let target_id = account_id_remap.get(&env.id).unwrap_or(&env.id);
                let refs = if let Some(cached) = account_secret_refs.get(target_id).cloned() {
                    Some(cached)
                } else if let Ok(snap) = service.storage().load(target_id) {
                    Some(account_secret_refs_from_snapshot(&snap))
                } else {
                    None
                };
                if env.deleted {
                    if let Some((recv_ref, submit_ref, proxy_ref)) = refs {
                        if let Some(r) = recv_ref {
                            let _ = secrets.delete(&r);
                        }
                        if let Some(s) = submit_ref {
                            let _ = secrets.delete(&s);
                        }
                        if let Some(p) = proxy_ref
                            && categories.network_routes
                        {
                            let _ = secrets.delete(&p);
                        }
                    }
                    report.applied_records += 1;
                } else {
                    let sec: AccountSecretPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if let Some((recv_ref, submit_ref, proxy_ref)) = refs {
                        if let (Some(r), Some(pw)) = (recv_ref, sec.receive_password) {
                            secrets.set(&r, &SecretValue::new(pw))?;
                        }
                        if let (Some(s), Some(pw)) = (submit_ref, sec.submit_password) {
                            secrets.set(&s, &SecretValue::new(pw))?;
                        }
                        if categories.network_routes
                            && let (Some(p), Some(pw)) = (proxy_ref, sec.proxy_password)
                        {
                            secrets.set(&p, &SecretValue::new(pw))?;
                        }
                        report.accounts_changed = true;
                        report.affected_account_ids.push(target_id.clone());
                        report.applied_records += 1;
                    } else {
                        service
                            .storage()
                            .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                        applied_ok = false;
                    }
                }
            }
            record_kinds::SECRET_IDENTITY_SMTP if categories.secrets => {
                let sref = identity_smtp_refs.get(&env.id).cloned().or_else(|| {
                    service
                        .storage()
                        .alias_smtp(&env.id)
                        .ok()
                        .flatten()
                        .map(|(_, profile)| profile.secret_ref)
                });
                if env.deleted {
                    if let Some(sref) = sref {
                        let _ = secrets.delete(&sref);
                    }
                    report.applied_records += 1;
                } else {
                    let sec: IdentitySmtpSecretPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    if let Some(sref) = sref {
                        secrets.set(&sref, &SecretValue::new(sec.password))?;
                        report.applied_records += 1;
                    } else {
                        service
                            .storage()
                            .upsert_e2ee_pending(key, &env.kind, &env.hlc, env)?;
                        applied_ok = false;
                    }
                }
            }
            record_kinds::SECRET_AI if categories.secrets => {
                if env.deleted {
                    let _ = secrets.delete(&ai_key_secret_name(&env.id));
                    let _ = secrets.delete(&ai_headers_secret_name(&env.id));
                    report.applied_records += 1;
                } else {
                    let sec: AiSecretPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    match sec.api_key {
                        Some(k) => {
                            secrets.set(&ai_key_secret_name(&env.id), &SecretValue::new(k))?
                        }
                        None => {
                            let _ = secrets.delete(&ai_key_secret_name(&env.id));
                        }
                    }
                    match sec.headers_json {
                        Some(h) => {
                            secrets.set(&ai_headers_secret_name(&env.id), &SecretValue::new(h))?
                        }
                        None => {
                            let _ = secrets.delete(&ai_headers_secret_name(&env.id));
                        }
                    }
                    report.applied_records += 1;
                }
            }
            record_kinds::SECRET_TRANSLATION if categories.secrets => {
                let key_name = format!("mailx/translation/{}", env.id);
                if env.deleted {
                    let _ = secrets.delete(&key_name);
                    report.applied_records += 1;
                } else {
                    let sec: TranslationSecretPayload = serde_json::from_slice(plain)
                        .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                    secrets.set(&key_name, &SecretValue::new(sec.api_key))?;
                    report.applied_records += 1;
                }
            }
            record_kinds::SECRET_NETWORK if categories.network_routes && categories.secrets => {
                if let Some(secret_name) = network_secret_key(&env.id) {
                    if env.deleted {
                        let _ = secrets.delete(secret_name);
                    } else {
                        let sec: NetworkSecretPayload = serde_json::from_slice(plain)
                            .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
                        secrets.set(secret_name, &SecretValue::new(sec.password))?;
                    }
                    if env.id == "default" {
                        default_network_secret_changed = true;
                    }
                    report.applied_records += 1;
                }
            }
            _ => {}
        }

        if applied_ok {
            service.storage().delete_e2ee_pending(key)?;
            service
                .storage()
                .upsert_e2ee_sync_record(&E2eeSyncRecordRow {
                    record_key: key.clone(),
                    kind: env.kind.clone(),
                    record_id: env.id.clone(),
                    hlc: env.hlc.clone(),
                    deleted: env.deleted,
                    deleted_at_ms: env.deleted_at_ms,
                    dirty: false,
                    payload_hash,
                })?;
            report.applied_keys.insert(key.clone());
        }
    }

    let mut profile_tracking = None;
    let mut pref_profiles = None;
    if let Some((key, env, incoming)) = incoming_profiles {
        let mailboxes = profile_mailboxes(service)?;
        let mut tombstones = HashSet::new();
        if matches!(transfer, ProfileTransfer::Cloud(_)) {
            let state = service.storage().ensure_e2ee_sync_state()?;
            tombstones.extend(
                service
                    .storage()
                    .list_e2ee_sync_records()?
                    .into_iter()
                    .filter(|row| row.kind == record_kinds::ACCOUNT && row.deleted && !row.dirty)
                    .map(|row| row.record_id),
            );
            if let Some(projection) = state
                .config
                .profiles_projection
                .filter(|p| p.vault_id == vault_id)
            {
                tombstones.extend(projection.retired_accounts.iter().map(Uuid::to_string));
            }
            // Account settings can be disabled while Profiles are enabled. In
            // that case account tombstones never enter the applied-record table.
            apply_manifest_account_status(&mut tombstones, transfer.manifest());
        }
        let mut unavailable_accounts = BTreeSet::new();
        let mut retired_accounts = BTreeSet::new();
        let mut profiles = remap_profile_mailboxes(incoming, |id| {
            let id_text = id.to_string();
            if tombstones.contains(&id_text) {
                retired_accounts.insert(id);
                return None;
            }
            let local_id = if let Some(local_id) = account_id_remap.get(&id_text) {
                Uuid::parse_str(local_id).ok()?
            } else {
                id
            };
            let Some(&can_send) = mailboxes.get(&local_id) else {
                unavailable_accounts.insert(id);
                return None;
            };
            Some((local_id, can_send))
        });
        let current = settings.get()?.settings.profiles;
        if matches!(transfer, ProfileTransfer::Cloud(_)) {
            profiles.active_profile_id = current.active_profile_id;
        }
        let profiles = profiles
            .normalized()
            .map_err(|_| AppError::new(ErrorCode::SyncCorruptData))?;
        let payload_hash = sha256_hex(&profile_bytes(
            &portable_profiles(profiles.clone(), &mailboxes, account_aliases, &tombstones),
            transfer,
        )?);
        if profiles != current {
            pref_profiles = Some(profiles);
        }
        profile_tracking = Some((
            key,
            env,
            payload_hash,
            unavailable_accounts,
            retired_accounts,
        ));
    }

    let mut account_groups_tracking = None;
    let mut pref_account_groups = None;
    if let Some((key, env, incoming)) = incoming_account_groups {
        let mailboxes = profile_mailboxes(service)?;
        let mut tombstones = HashSet::new();
        if matches!(transfer, ProfileTransfer::Cloud(_)) {
            let state = service.storage().ensure_e2ee_sync_state()?;
            tombstones.extend(
                service
                    .storage()
                    .list_e2ee_sync_records()?
                    .into_iter()
                    .filter(|row| row.kind == record_kinds::ACCOUNT && row.deleted && !row.dirty)
                    .map(|row| row.record_id),
            );
            if let Some(projection) = state
                .config
                .account_groups_projection
                .filter(|p| p.vault_id == vault_id)
            {
                tombstones.extend(projection.retired_accounts.iter().map(Uuid::to_string));
            }
            apply_manifest_account_status(&mut tombstones, transfer.manifest());
        }
        let mut unavailable_accounts = BTreeSet::new();
        let mut retired_accounts = BTreeSet::new();
        let mapped = remap_account_groups(incoming, |id| {
            let id_text = id.to_string();
            if tombstones.contains(&id_text) {
                retired_accounts.insert(id);
                return None;
            }
            let local_id = if let Some(local_id) = account_id_remap.get(&id_text) {
                Uuid::parse_str(local_id).ok()?
            } else {
                id
            };
            if !mailboxes.contains_key(&local_id) {
                unavailable_accounts.insert(id);
                return None;
            }
            Some(local_id)
        });
        let current_layout = settings.get()?.settings.layout;
        let payload_hash = sha256_hex(&account_groups_bytes(&portable_account_groups(
            &mapped.groups,
            &mapped.tree_order,
            &mailboxes,
            account_aliases,
            &tombstones,
        ))?);
        if mapped.groups != current_layout.account_groups
            || mapped.tree_order != current_layout.account_tree_order
        {
            pref_account_groups = Some(mapped);
        }
        account_groups_tracking = Some((
            key,
            env,
            payload_hash,
            unavailable_accounts,
            retired_accounts,
        ));
    }

    // Apply all preference groups atomically to SettingsStore (preserves local-only fields).
    let applied_network = pref_network.clone();
    let profiles_changed = pref_profiles.is_some();
    let account_groups_changed = pref_account_groups.is_some();
    let any_pref = pref_general.is_some()
        || pref_appearance.is_some()
        || pref_mail.is_some()
        || pref_security.is_some()
        || pref_compose.is_some()
        || pref_translation.is_some()
        || pref_assistant.is_some()
        || pref_now.is_some()
        || profiles_changed
        || account_groups_changed
        || pref_ai.is_some()
        || pref_network.is_some()
        || pref_offline.is_some()
        || pref_account_order.is_some()
        || pref_sidebar.is_some()
        || pref_alert_rules.is_some();
    let mut post_apply_settings: Option<AppSettings> = None;
    if any_pref {
        let sync_routes = categories.network_routes;
        let mut migrated_legacy_offline = false;
        let synced_offline_window = if !categories.offline_cache {
            None
        } else if let Some(explicit) = pref_offline {
            Some(explicit)
        } else if let Some(mail) = pref_mail.as_ref() {
            if remote_has_pref_offline {
                None
            } else {
                let valid = match mail.offline_window {
                    OfflineWindow::Invalid => OfflineWindow::Off,
                    valid => valid,
                };
                if valid.is_enabled() {
                    migrated_legacy_offline = true;
                }
                Some(valid)
            }
        } else {
            None
        };
        let snap = settings.apply_synced_settings(sync_routes, synced_offline_window, |app| {
            if let Some(v) = pref_general {
                app.general = v;
            }
            if let Some(v) = pref_appearance {
                app.appearance = v;
            }
            if let Some(mut v) = pref_mail {
                v.account_archive_modes = v
                    .account_archive_modes
                    .into_iter()
                    .map(|(id, mode)| {
                        let local = account_id_remap.get(&id).cloned().unwrap_or(id);
                        (local, mode)
                    })
                    .collect();
                app.mail = v;
            }
            if let Some(v) = pref_security {
                app.security = v;
            }
            if let Some(mut v) = pref_compose {
                if let Some(local_id) = account_id_remap.get(&v.default_account_id) {
                    v.default_account_id = local_id.clone();
                }
                app.compose = v;
            }
            if let Some(mut v) = pref_translation {
                if !sync_routes {
                    v.route = app.translation.route.clone();
                }
                app.translation = v;
            }
            if let Some(mut v) = pref_assistant {
                v.excluded_accounts = v
                    .excluded_accounts
                    .into_iter()
                    .map(|id| account_id_remap.get(&id).cloned().unwrap_or(id))
                    .collect();
                app.assistant = v;
            }
            if let Some(v) = pref_now {
                app.now = v;
            }
            if let Some(mut v) = pref_profiles {
                if matches!(transfer, ProfileTransfer::Cloud(_)) {
                    v.active_profile_id = app.profiles.active_profile_id;
                }
                app.profiles = v;
            }
            if let Some(v) = pref_account_groups {
                app.layout.account_groups = v.groups;
                app.layout.account_tree_order = v.tree_order;
            }
            if let Some(mut v) = pref_ai {
                if !sync_routes {
                    v.route = app.ai.route.clone();
                }
                app.ai = v;
            }
            if let Some(v) = pref_network {
                app.network = v;
            }
            if let Some(order) = pref_account_order {
                let mut next_order = Vec::new();
                let mut seen = HashSet::new();
                for id in order.account_ids {
                    let local_id = account_id_remap.get(&id).cloned().unwrap_or(id);
                    if seen.insert(local_id.clone()) {
                        next_order.push(local_id);
                    }
                }
                for local_id in &app.layout.account_order {
                    if seen.insert(local_id.clone()) {
                        next_order.push(local_id.clone());
                    }
                }
                app.layout.account_order = next_order;
            }
            if let Some(sidebar) = pref_sidebar {
                app.layout.sidebar = sidebar;
            }
            if let Some(rules) = pref_alert_rules {
                let is_local_only =
                    |id: &str| {
                        service.storage().account_backend(id).ok().is_some_and(|b| {
                            b.backend == crate::accounts::backend::MailBackend::Local
                        })
                    };
                let mut next_muted: Vec<String> = rules
                    .muted_accounts
                    .into_iter()
                    .map(|id| account_id_remap.get(&id).cloned().unwrap_or(id))
                    .collect();
                for existing in &app.notifications.muted_accounts {
                    if is_local_only(existing) && !next_muted.contains(existing) {
                        next_muted.push(existing.clone());
                    }
                }
                app.notifications.muted_accounts = next_muted;
                app.notifications.muted_senders = rules.muted_senders;
                app.notifications.scope = rules.notification_scope;
                app.notifications.priority_only =
                    rules.notification_scope == NotificationScope::PriorityOnly;
                let mut next_excluded: Vec<String> = rules
                    .badge_excluded_accounts
                    .into_iter()
                    .map(|id| account_id_remap.get(&id).cloned().unwrap_or(id))
                    .collect();
                for existing in &app.badge.excluded_accounts {
                    if is_local_only(existing) && !next_excluded.contains(existing) {
                        next_excluded.push(existing.clone());
                    }
                }
                app.badge.excluded_accounts = next_excluded;
                app.badge.include_reminders = rules.badge_include_reminders;
            }
        })?;
        report.settings_revision = Some(snap.revision);
        if migrated_legacy_offline {
            report.recollect_needed = true;
        }
        let _ = service.set_subject_change_threading(snap.settings.mail.subject_change_threading);
        service.set_archive_policy(crate::settings::ArchivePolicy::from_mail_settings(
            &snap.settings.mail,
        ));
        post_apply_settings = Some(snap.settings);
    }

    if matches!(transfer, ProfileTransfer::Cloud(_))
        && (!discovered_aliases.is_empty() || !applied_live_account_vault_ids.is_empty())
    {
        let mut state = service.storage().ensure_e2ee_sync_state()?;
        let mut state_changed = false;
        for (local_id, vault_acct_id) in &discovered_aliases {
            if !state.config.account_id_aliases.contains_key(local_id)
                && !state
                    .config
                    .account_id_aliases
                    .values()
                    .any(|v| v == vault_acct_id)
            {
                state
                    .config
                    .account_id_aliases
                    .insert(local_id.clone(), vault_acct_id.clone());
                state_changed = true;
            }
        }
        for vault_acct_id in &applied_live_account_vault_ids {
            if state.config.pending_rebound_accounts.remove(vault_acct_id) {
                state_changed = true;
            }
        }
        if state_changed {
            service.storage().save_e2ee_sync_state(&state)?;
        }
    }

    if !deferred_pref_tracking.is_empty() {
        let final_settings = match post_apply_settings {
            Some(s) => s,
            None => settings.get()?.settings,
        };
        let mut effective_aliases = account_aliases.clone();
        for (vault_id, local_id) in &account_id_remap {
            effective_aliases
                .entry(local_id.clone())
                .or_insert_with(|| vault_id.clone());
        }
        let mut state_opaque = BTreeMap::new();
        let mut state_ai_opaque: Option<StoredAiOpaqueProjection> = None;
        let mut post_pending_rebound = BTreeSet::new();
        if matches!(transfer, ProfileTransfer::Cloud(_)) {
            let mut state = service.storage().ensure_e2ee_sync_state()?;
            let mut opaque_changed = false;
            for (key, _env, opaque) in &deferred_pref_tracking {
                match opaque {
                    Some(val) => {
                        if state.config.pref_opaque_fields.get(*key) != Some(val) {
                            state
                                .config
                                .pref_opaque_fields
                                .insert((*key).clone(), val.clone());
                            opaque_changed = true;
                        }
                    }
                    None => {
                        if state.config.pref_opaque_fields.remove(*key).is_some() {
                            opaque_changed = true;
                        }
                    }
                }
            }
            if let Some(next_ai_opaque) = pending_ai_opaque.take()
                && state.config.ai_opaque != next_ai_opaque
            {
                state.config.ai_opaque = next_ai_opaque;
                opaque_changed = true;
            }
            if opaque_changed {
                service.storage().save_e2ee_sync_state(&state)?;
            }
            state_opaque = state.config.pref_opaque_fields;
            state_ai_opaque = state.config.ai_opaque;
            post_pending_rebound = state.config.pending_rebound_accounts;
        }
        let post_existing_rows: HashMap<String, E2eeSyncRecordRow> = service
            .storage()
            .list_e2ee_sync_records()?
            .into_iter()
            .map(|r| (r.record_key.clone(), r))
            .collect();
        let post_tombstoned = compute_remotely_tombstoned_accounts(
            &post_existing_rows,
            &effective_aliases,
            &post_pending_rebound,
        );
        for (key, env, _opaque) in &deferred_pref_tracking {
            let opaque_ref = matches!(transfer, ProfileTransfer::Cloud(_))
                .then(|| state_opaque.get(*key))
                .flatten();
            let ai_opaque_arg = (matches!(transfer, ProfileTransfer::Cloud(_))
                && env.kind == record_kinds::PREF_AI)
                .then_some(state_ai_opaque.as_ref())
                .flatten();
            let projected_bytes = project_pref_record_bytes(
                &env.kind,
                &final_settings,
                service.storage(),
                categories,
                &effective_aliases,
                &post_tombstoned,
                opaque_ref,
                ai_opaque_arg,
            )?;
            let canonical_hash = sha256_hex(&projected_bytes);
            service.storage().delete_e2ee_pending(key)?;
            service
                .storage()
                .upsert_e2ee_sync_record(&E2eeSyncRecordRow {
                    record_key: (*key).clone(),
                    kind: env.kind.clone(),
                    record_id: env.id.clone(),
                    hlc: env.hlc.clone(),
                    deleted: env.deleted,
                    deleted_at_ms: env.deleted_at_ms,
                    dirty: false,
                    payload_hash: Some(canonical_hash),
                })?;
            report.applied_keys.insert((*key).clone());
        }
    }
    let network_route_changed = applied_network
        .map(|network| service.set_default_route(network.route))
        .unwrap_or(false);
    if network_route_changed || default_network_secret_changed {
        crate::net::system_proxy::invalidate_cache();
        if default_network_secret_changed && !network_route_changed {
            service.bump_default_route_revision();
        }
        if let Ok(accounts) = service.list() {
            for account in accounts {
                if !matches!(account.connection, MailConnection::Local { .. })
                    && matches!(account.route, RouteConfig::Inherit)
                {
                    report.affected_account_ids.push(account.id);
                }
            }
        }
    }

    if let Some((key, env, payload_hash, unavailable_accounts, retired_accounts)) = profile_tracking
    {
        if matches!(transfer, ProfileTransfer::Cloud(_)) {
            let projection = (!unavailable_accounts.is_empty() || !retired_accounts.is_empty())
                .then(|| StoredProfilesProjection {
                    vault_id: vault_id.to_owned(),
                    unavailable_accounts,
                    retired_accounts,
                });
            let mut state = service.storage().ensure_e2ee_sync_state()?;
            if state.config.profiles_projection != projection {
                state.config.profiles_projection = projection;
                service.storage().save_e2ee_sync_state(&state)?;
            }
        }
        service.storage().delete_e2ee_pending(key)?;
        service
            .storage()
            .upsert_e2ee_sync_record(&E2eeSyncRecordRow {
                record_key: key.clone(),
                kind: env.kind.clone(),
                record_id: env.id.clone(),
                hlc: env.hlc.clone(),
                deleted: env.deleted,
                deleted_at_ms: env.deleted_at_ms,
                dirty: false,
                payload_hash: (!env.deleted).then_some(payload_hash),
            })?;
        report.applied_keys.insert(key.clone());
        report.applied_records += u32::from(profiles_changed);
    }

    if let Some((key, env, payload_hash, unavailable_accounts, retired_accounts)) =
        account_groups_tracking
    {
        if matches!(transfer, ProfileTransfer::Cloud(_)) {
            let projection = (!unavailable_accounts.is_empty() || !retired_accounts.is_empty())
                .then(|| StoredAccountGroupsProjection {
                    vault_id: vault_id.to_owned(),
                    unavailable_accounts,
                    retired_accounts,
                });
            let mut state = service.storage().ensure_e2ee_sync_state()?;
            if state.config.account_groups_projection != projection {
                state.config.account_groups_projection = projection;
                service.storage().save_e2ee_sync_state(&state)?;
            }
        }
        service.storage().delete_e2ee_pending(key)?;
        service
            .storage()
            .upsert_e2ee_sync_record(&E2eeSyncRecordRow {
                record_key: key.clone(),
                kind: env.kind.clone(),
                record_id: env.id.clone(),
                hlc: env.hlc.clone(),
                deleted: env.deleted,
                deleted_at_ms: env.deleted_at_ms,
                dirty: false,
                payload_hash: (!env.deleted).then_some(payload_hash),
            })?;
        report.applied_keys.insert(key.clone());
        report.applied_records += u32::from(account_groups_changed);
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_synced_sidebar_detects_legacy_omission_and_skips_unknown_anchor_variants() {
        let current = AppSettings::default();

        // Legacy v0.10.0 payload without `archivedPlacements` reports `has_archived_placements = false`.
        let legacy = br#"{"header":["now"],"main":["inbox"],"more":[],"hidden":[],"sections":[],"hideTagsSection":true,"pinnedTagIds":[],"pinnedItems":[]}"#;
        let (parsed_legacy, has_legacy, _) = decode_synced_sidebar(legacy, &current).unwrap();
        assert!(!has_legacy);
        assert!(parsed_legacy.hide_tags_section);
        assert!(parsed_legacy.archived_placements.is_empty());

        // Newer payload with an explicit empty array reports `has_archived_placements = true`.
        let reset = br#"{"header":[],"main":[],"more":[],"hidden":[],"sections":[],"hideTagsSection":false,"pinnedTagIds":[],"pinnedItems":[],"archivedPlacements":[]}"#;
        let (parsed_reset, has_reset, _) = decode_synced_sidebar(reset, &current).unwrap();
        assert!(has_reset);
        assert!(parsed_reset.archived_placements.is_empty());

        // Future unknown anchor variant is skipped lossily while known entries are kept.
        let future = br#"{"header":[],"main":[],"more":[],"hidden":[],"sections":[],"hideTagsSection":false,"pinnedTagIds":[],"pinnedItems":[],"archivedPlacements":[{"accountId":"acct-1","anchor":{"kind":"start"}},{"accountId":"acct-2","anchor":{"kind":"futureMode","extra":1}},{"accountId":"acct-3","anchor":{"kind":"afterFolder","remoteName":"Sent"}}]}"#;
        let (parsed_future, has_future, _) = decode_synced_sidebar(future, &current).unwrap();
        assert!(has_future);
        assert_eq!(
            parsed_future.archived_placements,
            vec![
                SyncedArchivedPlacement {
                    account_id: "acct-1".to_owned(),
                    anchor: SyncedArchivedAnchor::Start,
                },
                SyncedArchivedPlacement {
                    account_id: "acct-3".to_owned(),
                    anchor: SyncedArchivedAnchor::AfterFolder {
                        remote_name: "Sent".to_owned(),
                    },
                },
            ]
        );
    }

    #[test]
    fn decode_pref_general_preserves_zh_tw_and_ja_and_falls_back_unknown_language() {
        let mut current = AppSettings::default();
        current.general.language = "ja".to_owned();

        for code in ["zh-TW", "ja", "zh-CN", "en", "system"] {
            let payload = format!(r#"{{"language":"{code}"}}"#);
            let (parsed, _) = decode_generic_pref::<GeneralSettings>(
                record_kinds::PREF_GENERAL,
                payload.as_bytes(),
                &current,
            )
            .unwrap();
            assert_eq!(parsed.language, code);
        }

        let future_lang = br#"{"language":"ko"}"#;
        let (parsed_future, _) = decode_generic_pref::<GeneralSettings>(
            record_kinds::PREF_GENERAL,
            future_lang,
            &current,
        )
        .unwrap();
        assert_eq!(parsed_future.language, "ja");
    }
}
