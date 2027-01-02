//! Shared host-agnostic domain RPC dispatcher for MailX hosts.
//!
//! Desktop's command names and JSON parameter shapes are the canonical wire
//! contract shared across Desktop (Tauri), Server (HTTP), and Mobile (C-ABI).
//! Host-specific concerns (OS dialogs, native clipboard/calendar, custom body
//! protocol tokens, OAuth browser sessions, window/menu lifecycle) stay in
//! each host crate.

pub mod accounts;
pub mod action_items;
pub mod ai;
pub mod assistant;
pub mod categories;
pub mod compose_assist;
pub mod contacts;
pub mod drafts;
pub mod e2ee_sync;
pub mod emails;
pub mod folders;
pub mod identities;
pub mod openpgp;
pub mod outbox;
pub mod rules;
pub mod settings;
pub mod signatures;
pub mod sync;
pub mod tags;
pub mod templates;
pub mod translation;

use std::future::Future;
use std::sync::Arc;

use mailx_core::{
    AiService, AppError, Assistant, Caller, Draft, ErrorCode, MailxCore, SenderIdentity,
    SettingsSnapshot, SettingsStore, SignaturesState, TemplatesState,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use uuid::Uuid;

/// Caller scope for a host RPC invocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RpcScope {
    Main,
    /// A dedicated composer window bound to a single draft UUID.
    Composer {
        draft_id: Uuid,
    },
}

/// Shared commands that name a draft; a composer scope may only name its own.
pub const DRAFT_SCOPED_COMMANDS: &[&str] = &[
    "drafts_get",
    "drafts_update",
    "attachments_remove",
    "drafts_apply_signature",
    "drafts_apply_template",
    "templates_save_from_draft",
    "drafts_delete",
    "outbox_queue_send",
    "compose_assist_start",
];

/// A draft id in the canonical lowercase hyphenated form; anything else
/// (braces, URN prefix, upper case) is not an id this host created.
pub fn parse_draft_id(id: &str) -> Option<Uuid> {
    let parsed = Uuid::parse_str(id).ok()?;
    (parsed.hyphenated().to_string() == id).then_some(parsed)
}

/// The outbox item behind a local Sent copy id: exactly `local-sent:` and a
/// canonical lowercase hyphenated uuid.
pub fn local_copy_outbox_id(email_id: &str) -> Option<&str> {
    let outbox = email_id.strip_prefix(mailx_core::LOCAL_SENT_PREFIX)?;
    parse_draft_id(outbox).map(|_| outbox)
}

/// An email id this host hands out: a canonical uuid (synced message) or a
/// local Sent copy id. Anything else is not an id the host created.
pub fn valid_email_id(id: &str) -> bool {
    parse_draft_id(id).is_some() || local_copy_outbox_id(id).is_some()
}

impl RpcScope {
    /// The principal the core sees for calls from this scope.
    pub fn caller(self) -> Caller {
        match self {
            Self::Main => Caller::MainWindow,
            Self::Composer { .. } => Caller::Composer,
        }
    }

    /// For commands that name a draft: a composer scope may only name its own.
    /// Replicates `desktop/src/window_access.rs::check_draft` verbatim.
    pub fn check_draft(self, command: &str, draft: &str) -> Result<(), AppError> {
        match self {
            Self::Composer { draft_id: own }
                if DRAFT_SCOPED_COMMANDS.contains(&command)
                    && parse_draft_id(draft) != Some(own) =>
            {
                Err(AppError::validation("caller"))
            }
            _ => Ok(()),
        }
    }
}

/// Empty request body (`{}`), rejecting any unexpected fields.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmptyArgs {}

/// Standard `{ "request": T }` wrapper used by canonical Desktop write commands.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriteArgs<T> {
    pub request: T,
}

/// Standard `{ "id": "..." }` argument shape.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IdArgs {
    pub id: String,
}

/// Standard `{ "accountId": "..." }` argument shape.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountIdArgs {
    pub account_id: String,
}

/// Standard `{ "emailId": "..." }` argument shape.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EmailIdArgs {
    pub email_id: String,
}

/// Standard `{ "batchId": "..." }` argument shape.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BatchIdArgs {
    pub batch_id: String,
}

/// Parses a JSON payload with redacted `validation("request")` errors on any
/// structural, type, or unknown-field mismatch.
pub fn parse_args<T: DeserializeOwned>(payload: Value) -> Result<T, AppError> {
    serde_json::from_value(payload).map_err(|_| AppError::validation("request"))
}

/// Serializes a command return value into JSON.
pub fn to_json<T: Serialize>(value: T) -> Result<Value, AppError> {
    serde_json::to_value(value).map_err(|_| AppError::new(ErrorCode::Internal))
}

/// Host bridge supplied to `mailx_host_rpc::dispatch`.
pub trait HostRpcContext: Send + Sync {
    /// Returns a ready `MailxCore` clone for direct/async operations.
    fn core(&self) -> Result<MailxCore, AppError>;

    /// Executes a synchronous `MailxCore` operation off the async runtime.
    fn run_core<T, F>(&self, op: F) -> impl Future<Output = Result<T, AppError>> + Send
    where
        T: Send + 'static,
        F: FnOnce(&MailxCore) -> Result<T, AppError> + Send + 'static;

    /// Executes a synchronous `SettingsStore` operation off the async runtime.
    /// Must remain usable before `MailxCore` finishes startup when supported by the host.
    fn run_settings<T, F>(&self, op: F) -> impl Future<Output = Result<T, AppError>> + Send
    where
        T: Send + 'static,
        F: FnOnce(&SettingsStore) -> Result<T, AppError> + Send + 'static;

    /// Returns the `AiService` handle.
    fn ai(&self) -> Result<Arc<AiService>, AppError>;

    /// Returns the built-in `Assistant` handle.
    fn assistant(&self) -> Result<Assistant, AppError>;

    /// Called after `accounts_remove` or `accounts_update_connection` succeeds.
    fn on_account_revoked(&self, _account_id: &str) {}

    /// Called after `settings_update` narrows remote-image loading permissions
    /// (tightening `remote_images` or removing a trusted sender/domain).
    fn on_remote_images_revoked(&self) {}

    /// Called after `settings_update` (or settings-mutating commands like
    /// `folders_offline_clear_all`) persists a new snapshot.
    fn on_settings_updated(&self, _snapshot: &SettingsSnapshot) {}

    /// Called after `assistant_grant_consent`, `assistant_revoke_consent`, or
    /// `compose_assist_grant_consent` changes consent stored in settings.
    fn on_assistant_consent_changed(&self) {}

    /// Called after `drafts_update` succeeds.
    fn on_draft_updated(&self, _draft: &Draft) {}

    /// Called after `emails_delete`, `emails_undo_delete`, `emails_move`, or
    /// `emails_undo_move` succeeds.
    fn on_badge_changed(&self) {}

    /// Called after `contacts_set_sender_rule` blocks `address`.
    fn on_sender_blocked(&self, _address: &str) {}

    /// Called after any mutating `identities_*` command succeeds.
    fn on_identities_changed(&self, _identities: &[SenderIdentity]) {}

    /// Called after any mutating `signatures_*` command succeeds.
    fn on_signatures_changed(&self, _state: &SignaturesState) {}

    /// Called after any mutating `templates_*` command succeeds.
    fn on_templates_changed(&self, _state: &TemplatesState) {}
}

/// Complete list of host-agnostic domain RPC commands handled by [`dispatch`].
pub const SHARED_RPC_COMMANDS: &[&str] = &[
    // accounts (14)
    "accounts_list",
    "accounts_get",
    "accounts_create",
    "accounts_remove",
    "accounts_update_connection",
    "accounts_update_profile",
    "accounts_set_icon",
    "accounts_get_icon",
    "accounts_update_route",
    "accounts_verify_connection",
    "accounts_cancel_verification",
    "accounts_verify_draft_connection",
    "accounts_cancel_draft_verification",
    "accounts_discover_ews_settings",
    "accounts_oauth_token_verify",
    "accounts_oauth_token_create",
    "accounts_oauth_token_reauthorize",
    // folders (24)
    "folders_list",
    "folders_create",
    "folders_rename",
    "folders_delete",
    "folders_empty",
    "folders_role_overrides_get",
    "folders_role_overrides_set",
    "folders_preferences_set",
    "folders_offline_status",
    "folders_offline_estimate",
    "folders_offline_download",
    "folders_offline_retry",
    "folders_offline_clear",
    "folders_offline_clear_all",
    "folders_offline_storage",
    "folders_export_mbox",
    "folders_backup_to_local",
    "folders_transfer_cancel",
    "folders_pinned_reorder",
    "folders_reorder",
    "folders_order_reset",
    "folders_create_local",
    "folders_rename_local",
    "folders_delete_local",
    "local_import_undo",
    // emails and move recovery
    "emails_list",
    "emails_save_to_local",
    "emails_overview",
    "emails_get",
    "emails_get_conversation",
    "emails_header_insights",
    "emails_fetch_body",
    "emails_verification_code_status",
    "emails_request_previews",
    "emails_warm_body_session",
    "emails_set_flag",
    "emails_delete",
    "emails_undo_delete",
    "emails_move",
    "emails_undo_move",
    "emails_move_batches",
    "emails_move_details",
    "emails_claim_move_notice",
    "emails_recheck_move",
    "emails_save_move_original",
    "emails_discard_move_flag",
    "emails_clear_move_pin",
    "emails_archive",
    "emails_archive_category",
    "emails_migrate_local_archives",
    "emails_unarchive",
    "emails_undo_archive",
    "emails_set_aside",
    "emails_unset_aside",
    "emails_undo_set_aside",
    "emails_snooze",
    "emails_unsnooze",
    "emails_undo_snooze",
    "emails_acknowledge_snooze",
    "emails_watch_reply",
    "emails_unwatch_reply",
    "emails_undo_watch_reply",
    "reminders_list",
    "reminders_dismiss",
    "reminders_snooze",
    "emails_set_reply_dismissed",
    "emails_set_flags",
    "emails_set_tags",
    "emails_set_category",
    "emails_restore_category",
    "emails_mark_scope_read",
    "emails_select",
    "subscriptions_list",
    "subscriptions_unsubscribe_one_click",
    "subscriptions_set_state",
    "subscriptions_cleanup",
    "avatars_get",
    "image_cache_clear",
    // categories (5)
    "categories_list",
    "categories_create",
    "categories_update",
    "categories_delete",
    "categories_reorder",
    // tags (5)
    "tags_list",
    "tags_create",
    "tags_update",
    "tags_delete",
    "tags_reorder",
    // rules (7)
    "rules_list",
    "rules_upsert",
    "rules_delete",
    "rules_reorder",
    "rules_preview",
    "rules_run",
    "rules_ai_draft",
    // sync (5)
    "sync_states",
    "sync_refresh",
    "sync_backfill_tasks",
    "sync_load_older_folder",
    "sync_control_backfill",
    "sync_focus_folder",
    "sync_network_online",
    // contacts (28)
    "contacts_list",
    "contacts_upsert",
    "contacts_delete",
    "contacts_list_groups",
    "contacts_upsert_group",
    "contacts_delete_group",
    "contacts_list_collected",
    "contacts_list_suppressions",
    "contacts_set_suppression",
    "contacts_import_vcard",
    "contacts_export_vcard",
    "contacts_merge",
    "contacts_import_csv",
    "contacts_export_csv",
    "contacts_list_stats",
    "contacts_list_attachments",
    "contacts_list_org_peers",
    "contacts_email_context",
    "contacts_extract_signature",
    "contacts_ai_extract_signature",
    "contacts_set_auto_save_preference",
    "contacts_list_aggregations",
    "contacts_set_aggregation",
    "contacts_rename_aggregation",
    "contacts_inspect_aggregation",
    "contacts_list_sender_rules",
    "contacts_set_sender_rule",
    "contacts_suggest",
    // translation (13)
    "translation_status",
    "translation_translate",
    "translation_cancel",
    "translation_clear",
    "translation_clear_all",
    "translation_cache_stats",
    "translation_keys",
    "translation_set_key",
    "translation_remove_key",
    "translation_proxy_password",
    "translation_set_proxy_password",
    "translation_remove_proxy_password",
    "translation_test",
    // ai (14)
    "ai_state",
    "ai_save_connection",
    "ai_remove_connection",
    "ai_save_model",
    "ai_remove_model",
    "ai_set_default_model",
    "ai_set_translation_model",
    "ai_set_route",
    "ai_set_proxy_password",
    "ai_remove_proxy_password",
    "ai_catalog",
    "ai_list_models",
    "ai_test",
    "ai_provider_icon",
    // assistant (12)
    "assistant_start",
    "assistant_cancel",
    "assistant_snapshot",
    "assistant_respond",
    "assistant_grant_consent",
    "assistant_revoke_consent",
    "assistant_list_conversations",
    "assistant_get_conversation",
    "assistant_delete_conversation",
    "assistant_clear_conversations",
    "assistant_email_summary",
    "assistant_clear_email_summaries",
    // action items (4)
    "assistant_email_action_items",
    "mail_get_calendar_items",
    "mail_format_action_item_text",
    "mail_set_action_item_status",
    // compose assist (5)
    "compose_assist_state",
    "compose_assist_grant_consent",
    "compose_assist_start",
    "compose_assist_cancel",
    "compose_assist_snapshot",
    // settings & network (6)
    "settings_get",
    "settings_update",
    "network_proxy_password",
    "network_set_proxy_password",
    "network_remove_proxy_password",
    "network_test_route",
    // drafts & attachment metadata (8)
    "drafts_create",
    "drafts_create_from",
    "drafts_list",
    "drafts_get",
    "drafts_update",
    "drafts_delete",
    "attachments_remove",
    "attachments_policy",
    // identities (10)
    "identities_list",
    "identities_save",
    "identities_save_smtp",
    "identities_remove_smtp",
    "identities_verify_smtp",
    "identities_save_primary",
    "identities_suggestions",
    "identities_dismiss_suggestion",
    "identities_delete",
    "identities_set_default",
    // openpgp (13)
    "openpgp_state",
    "openpgp_preview_import",
    "openpgp_import",
    "openpgp_delete_key",
    "openpgp_export_public_key",
    "openpgp_set_sender_key",
    "openpgp_set_sender_defaults",
    "openpgp_generate_key",
    "openpgp_set_expiry",
    "openpgp_revoke_key",
    "openpgp_lookup_key",
    "openpgp_compose_status",
    "openpgp_decrypt_message",
    // signatures (6)
    "signatures_list",
    "signatures_save",
    "signatures_delete",
    "signatures_set_default",
    "signatures_set_account_default",
    "drafts_apply_signature",
    // templates (7)
    "templates_list",
    "templates_save",
    "templates_save_from_draft",
    "templates_delete",
    "templates_set_default",
    "templates_set_account_default",
    "drafts_apply_template",
    // outbox (11)
    "outbox_queue_send",
    "outbox_list",
    "outbox_get",
    "outbox_cancel",
    "outbox_delete_failed",
    "outbox_delete",
    "outbox_send_now",
    "outbox_retry_now",
    "outbox_retry_sent_copy",
    "outbox_resolve_unknown",
    "outbox_remove_local_copy",
    // e2ee_sync (12)
    "e2ee_sync_status",
    "e2ee_sync_save_config",
    "e2ee_sync_test_connection",
    "e2ee_sync_setup_or_unlock",
    "e2ee_sync_change_passphrase",
    "e2ee_sync_recovery_key",
    "e2ee_sync_reset_passphrase",
    "e2ee_sync_lock",
    "e2ee_sync_disconnect",
    "e2ee_sync_run_now",
    "e2ee_sync_restore_from_remote",
    "e2ee_sync_clear_remote_secrets",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RpcDomain {
    Accounts,
    Folders,
    Emails,
    MoveRecovery,
    Subscriptions,
    Categories,
    Tags,
    Rules,
    Sync,
    Contacts,
    Translation,
    Ai,
    Assistant,
    ActionItems,
    ComposeAssist,
    Settings,
    Drafts,
    Identities,
    OpenPgp,
    Signatures,
    Templates,
    Outbox,
    E2eeSync,
}

fn domain_for_command(command: &str) -> Option<RpcDomain> {
    match command {
        "accounts_list"
        | "accounts_get"
        | "accounts_create"
        | "accounts_remove"
        | "accounts_update_connection"
        | "accounts_update_profile"
        | "accounts_set_icon"
        | "accounts_get_icon"
        | "accounts_update_route"
        | "accounts_verify_connection"
        | "accounts_cancel_verification"
        | "accounts_verify_draft_connection"
        | "accounts_cancel_draft_verification"
        | "accounts_discover_ews_settings"
        | "accounts_oauth_token_verify"
        | "accounts_oauth_token_create"
        | "accounts_oauth_token_reauthorize" => Some(RpcDomain::Accounts),

        "folders_list"
        | "folders_create"
        | "folders_rename"
        | "folders_delete"
        | "folders_empty"
        | "folders_role_overrides_get"
        | "folders_role_overrides_set"
        | "folders_preferences_set"
        | "folders_offline_status"
        | "folders_offline_estimate"
        | "folders_offline_download"
        | "folders_offline_retry"
        | "folders_offline_clear"
        | "folders_offline_clear_all"
        | "folders_offline_storage"
        | "folders_export_mbox"
        | "folders_backup_to_local"
        | "folders_transfer_cancel"
        | "folders_pinned_reorder"
        | "folders_reorder"
        | "folders_order_reset"
        | "folders_create_local"
        | "folders_rename_local"
        | "folders_delete_local"
        | "local_import_undo" => Some(RpcDomain::Folders),

        "emails_move_batches"
        | "emails_move_details"
        | "emails_claim_move_notice"
        | "emails_recheck_move"
        | "emails_save_move_original"
        | "emails_discard_move_flag"
        | "emails_clear_move_pin" => Some(RpcDomain::MoveRecovery),
        "emails_list"
        | "emails_save_to_local"
        | "emails_overview"
        | "emails_get"
        | "emails_get_conversation"
        | "emails_header_insights"
        | "emails_fetch_body"
        | "emails_verification_code_status"
        | "emails_request_previews"
        | "emails_warm_body_session"
        | "emails_set_flag"
        | "emails_delete"
        | "emails_undo_delete"
        | "emails_move"
        | "emails_undo_move"
        | "emails_archive"
        | "emails_archive_category"
        | "emails_migrate_local_archives"
        | "emails_unarchive"
        | "emails_undo_archive"
        | "emails_set_aside"
        | "emails_unset_aside"
        | "emails_undo_set_aside"
        | "emails_snooze"
        | "emails_unsnooze"
        | "emails_undo_snooze"
        | "emails_acknowledge_snooze"
        | "emails_watch_reply"
        | "emails_unwatch_reply"
        | "emails_undo_watch_reply"
        | "reminders_list"
        | "reminders_dismiss"
        | "reminders_snooze"
        | "emails_set_reply_dismissed"
        | "emails_set_flags"
        | "emails_set_tags"
        | "emails_set_category"
        | "emails_restore_category"
        | "emails_mark_scope_read"
        | "emails_select"
        | "avatars_get"
        | "image_cache_clear" => Some(RpcDomain::Emails),

        "subscriptions_list"
        | "subscriptions_unsubscribe_one_click"
        | "subscriptions_set_state"
        | "subscriptions_cleanup" => Some(RpcDomain::Subscriptions),

        "categories_list" | "categories_create" | "categories_update" | "categories_delete"
        | "categories_reorder" => Some(RpcDomain::Categories),

        "tags_list" | "tags_create" | "tags_update" | "tags_delete" | "tags_reorder" => {
            Some(RpcDomain::Tags)
        }

        "rules_list" | "rules_upsert" | "rules_delete" | "rules_reorder" | "rules_preview"
        | "rules_run" | "rules_ai_draft" => Some(RpcDomain::Rules),

        "sync_states"
        | "sync_refresh"
        | "sync_backfill_tasks"
        | "sync_load_older_folder"
        | "sync_control_backfill"
        | "sync_focus_folder"
        | "sync_network_online" => Some(RpcDomain::Sync),

        "contacts_list"
        | "contacts_upsert"
        | "contacts_delete"
        | "contacts_list_groups"
        | "contacts_upsert_group"
        | "contacts_delete_group"
        | "contacts_list_collected"
        | "contacts_list_suppressions"
        | "contacts_set_suppression"
        | "contacts_import_vcard"
        | "contacts_export_vcard"
        | "contacts_merge"
        | "contacts_import_csv"
        | "contacts_export_csv"
        | "contacts_list_stats"
        | "contacts_list_attachments"
        | "contacts_list_org_peers"
        | "contacts_email_context"
        | "contacts_extract_signature"
        | "contacts_ai_extract_signature"
        | "contacts_set_auto_save_preference"
        | "contacts_list_aggregations"
        | "contacts_set_aggregation"
        | "contacts_rename_aggregation"
        | "contacts_inspect_aggregation"
        | "contacts_list_sender_rules"
        | "contacts_set_sender_rule"
        | "contacts_suggest" => Some(RpcDomain::Contacts),

        "translation_status"
        | "translation_translate"
        | "translation_cancel"
        | "translation_clear"
        | "translation_clear_all"
        | "translation_cache_stats"
        | "translation_keys"
        | "translation_set_key"
        | "translation_remove_key"
        | "translation_proxy_password"
        | "translation_set_proxy_password"
        | "translation_remove_proxy_password"
        | "translation_test" => Some(RpcDomain::Translation),

        "ai_state"
        | "ai_save_connection"
        | "ai_remove_connection"
        | "ai_save_model"
        | "ai_remove_model"
        | "ai_set_default_model"
        | "ai_set_translation_model"
        | "ai_set_route"
        | "ai_set_proxy_password"
        | "ai_remove_proxy_password"
        | "ai_catalog"
        | "ai_list_models"
        | "ai_test"
        | "ai_provider_icon" => Some(RpcDomain::Ai),

        "assistant_start"
        | "assistant_cancel"
        | "assistant_snapshot"
        | "assistant_respond"
        | "assistant_grant_consent"
        | "assistant_revoke_consent"
        | "assistant_list_conversations"
        | "assistant_get_conversation"
        | "assistant_delete_conversation"
        | "assistant_clear_conversations"
        | "assistant_email_summary"
        | "assistant_clear_email_summaries" => Some(RpcDomain::Assistant),

        "assistant_email_action_items"
        | "mail_get_calendar_items"
        | "mail_format_action_item_text"
        | "mail_set_action_item_status" => Some(RpcDomain::ActionItems),

        "compose_assist_state"
        | "compose_assist_grant_consent"
        | "compose_assist_start"
        | "compose_assist_cancel"
        | "compose_assist_snapshot" => Some(RpcDomain::ComposeAssist),

        "settings_get"
        | "settings_update"
        | "network_proxy_password"
        | "network_set_proxy_password"
        | "network_remove_proxy_password"
        | "network_test_route" => Some(RpcDomain::Settings),

        "drafts_create" | "drafts_create_from" | "drafts_list" | "drafts_get" | "drafts_update"
        | "drafts_delete" | "attachments_remove" | "attachments_policy" => Some(RpcDomain::Drafts),

        "identities_list"
        | "identities_save"
        | "identities_save_smtp"
        | "identities_remove_smtp"
        | "identities_verify_smtp"
        | "identities_save_primary"
        | "identities_suggestions"
        | "identities_dismiss_suggestion"
        | "identities_delete"
        | "identities_set_default" => Some(RpcDomain::Identities),

        "openpgp_state"
        | "openpgp_preview_import"
        | "openpgp_import"
        | "openpgp_delete_key"
        | "openpgp_export_public_key"
        | "openpgp_set_sender_key"
        | "openpgp_set_sender_defaults"
        | "openpgp_generate_key"
        | "openpgp_set_expiry"
        | "openpgp_revoke_key"
        | "openpgp_lookup_key"
        | "openpgp_compose_status"
        | "openpgp_decrypt_message" => Some(RpcDomain::OpenPgp),

        "signatures_list"
        | "signatures_save"
        | "signatures_delete"
        | "signatures_set_default"
        | "signatures_set_account_default"
        | "drafts_apply_signature" => Some(RpcDomain::Signatures),

        "templates_list"
        | "templates_save"
        | "templates_save_from_draft"
        | "templates_delete"
        | "templates_set_default"
        | "templates_set_account_default"
        | "drafts_apply_template" => Some(RpcDomain::Templates),

        "outbox_queue_send"
        | "outbox_list"
        | "outbox_get"
        | "outbox_cancel"
        | "outbox_delete_failed"
        | "outbox_delete"
        | "outbox_send_now"
        | "outbox_retry_now"
        | "outbox_retry_sent_copy"
        | "outbox_resolve_unknown"
        | "outbox_remove_local_copy" => Some(RpcDomain::Outbox),

        "e2ee_sync_status"
        | "e2ee_sync_save_config"
        | "e2ee_sync_test_connection"
        | "e2ee_sync_setup_or_unlock"
        | "e2ee_sync_change_passphrase"
        | "e2ee_sync_recovery_key"
        | "e2ee_sync_reset_passphrase"
        | "e2ee_sync_lock"
        | "e2ee_sync_disconnect"
        | "e2ee_sync_run_now"
        | "e2ee_sync_restore_from_remote"
        | "e2ee_sync_clear_remote_secrets" => Some(RpcDomain::E2eeSync),

        _ => None,
    }
}

/// Returns `true` if `command` is handled by the shared domain RPC dispatcher.
pub fn is_shared_command(command: &str) -> bool {
    domain_for_command(command).is_some()
}

/// Dispatches a shared domain RPC command under `scope`.
pub async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    scope: RpcScope,
    command: &str,
    payload: Value,
) -> Result<Value, AppError> {
    let Some(domain) = domain_for_command(command) else {
        return Err(AppError::new(ErrorCode::Unsupported));
    };
    let result = match domain {
        RpcDomain::Accounts => accounts::dispatch(ctx, command, payload).await,
        RpcDomain::Folders => folders::dispatch(ctx, command, payload).await,
        RpcDomain::MoveRecovery => {
            if !matches!(scope, RpcScope::Main) {
                return Err(AppError::new(ErrorCode::NotFound));
            }
            emails::dispatch(ctx, command, payload).await
        }
        RpcDomain::Emails => emails::dispatch(ctx, command, payload).await,
        RpcDomain::Subscriptions => {
            if !matches!(scope, RpcScope::Main) {
                return Err(AppError::validation("caller"));
            }
            emails::dispatch_subscriptions(ctx, command, payload).await
        }
        RpcDomain::Categories => categories::dispatch(ctx, command, payload).await,
        RpcDomain::Tags => tags::dispatch(ctx, command, payload).await,
        RpcDomain::Rules => rules::dispatch(ctx, command, payload).await,
        RpcDomain::Sync => sync::dispatch(ctx, command, payload).await,
        RpcDomain::Contacts => contacts::dispatch(ctx, command, payload).await,
        RpcDomain::Translation => translation::dispatch(ctx, command, payload).await,
        RpcDomain::Ai => ai::dispatch(ctx, command, payload).await,
        RpcDomain::Assistant => assistant::dispatch(ctx, command, payload).await,
        RpcDomain::ActionItems => action_items::dispatch(ctx, command, payload).await,
        RpcDomain::ComposeAssist => compose_assist::dispatch(ctx, scope, command, payload).await,
        RpcDomain::Settings => settings::dispatch(ctx, command, payload).await,
        RpcDomain::Drafts => drafts::dispatch(ctx, scope, command, payload).await,
        RpcDomain::Identities => identities::dispatch(ctx, command, payload).await,
        RpcDomain::OpenPgp => openpgp::dispatch(ctx, command, payload).await,
        RpcDomain::Signatures => signatures::dispatch(ctx, scope, command, payload).await,
        RpcDomain::Templates => templates::dispatch(ctx, scope, command, payload).await,
        RpcDomain::Outbox => outbox::dispatch(ctx, scope, command, payload).await,
        RpcDomain::E2eeSync => Box::pin(e2ee_sync::dispatch(ctx, command, payload)).await,
    };
    result.unwrap_or_else(|| Err(AppError::new(ErrorCode::Unsupported)))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::json;

    use super::*;

    struct NotReadyContext;

    impl HostRpcContext for NotReadyContext {
        fn core(&self) -> Result<MailxCore, AppError> {
            Err(AppError::new(ErrorCode::CoreNotReady))
        }

        async fn run_core<T, F>(&self, _op: F) -> Result<T, AppError>
        where
            T: Send + 'static,
            F: FnOnce(&MailxCore) -> Result<T, AppError> + Send + 'static,
        {
            Err(AppError::new(ErrorCode::CoreNotReady))
        }

        async fn run_settings<T, F>(&self, _op: F) -> Result<T, AppError>
        where
            T: Send + 'static,
            F: FnOnce(&SettingsStore) -> Result<T, AppError> + Send + 'static,
        {
            Err(AppError::new(ErrorCode::CoreNotReady))
        }

        fn ai(&self) -> Result<Arc<AiService>, AppError> {
            Err(AppError::new(ErrorCode::CoreNotReady))
        }

        fn assistant(&self) -> Result<Assistant, AppError> {
            Err(AppError::new(ErrorCode::CoreNotReady))
        }
    }

    #[test]
    fn shared_rpc_commands_has_no_duplicates() {
        let mut seen = BTreeSet::new();
        for &cmd in SHARED_RPC_COMMANDS {
            assert!(
                seen.insert(cmd),
                "duplicate command in SHARED_RPC_COMMANDS: {cmd}"
            );
            assert!(is_shared_command(cmd));
        }
        assert!(!is_shared_command("nonexistent_command"));
    }

    #[tokio::test]
    async fn formatting_an_action_item_does_not_need_state_or_mark_it_added() {
        let result = dispatch(
            &NotReadyContext,
            RpcScope::Main,
            "mail_format_action_item_text",
            json!({ "request": {
                "emailId": "email", "itemId": "item", "kind": "task",
                "title": "Review", "allDay": false, "url": "file:///private"
            } }),
        )
        .await
        .unwrap();
        assert_eq!(result, "- [ ] Review");
    }

    #[tokio::test]
    async fn every_shared_command_is_handled_by_dispatch() {
        let ctx = NotReadyContext;
        for &cmd in SHARED_RPC_COMMANDS {
            let err = dispatch(&ctx, RpcScope::Main, cmd, json!({}))
                .await
                .expect_err("NotReadyContext must not succeed");
            assert_ne!(
                err.code,
                ErrorCode::Unsupported,
                "command `{cmd}` in SHARED_RPC_COMMANDS was not handled by dispatch"
            );
        }
        let unknown = dispatch(&ctx, RpcScope::Main, "not_a_real_command", json!({}))
            .await
            .unwrap_err();
        assert_eq!(unknown.code, ErrorCode::Unsupported);
    }

    #[tokio::test]
    async fn move_recovery_is_scoped_before_parsing_or_opening_the_core() {
        let composer = RpcScope::Composer {
            draft_id: Uuid::new_v4(),
        };
        for cmd in [
            "emails_move_batches",
            "emails_move_details",
            "emails_claim_move_notice",
            "emails_recheck_move",
            "emails_save_move_original",
            "emails_discard_move_flag",
            "emails_clear_move_pin",
        ] {
            assert_eq!(
                dispatch(&NotReadyContext, composer, cmd, json!({}))
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::NotFound
            );
            assert_eq!(
                dispatch(
                    &NotReadyContext,
                    RpcScope::Main,
                    cmd,
                    json!({"request":{"uid":42}})
                )
                .await
                .unwrap_err()
                .code,
                ErrorCode::Validation
            );
        }
        let payload = json!({"request":{"accountId":"a","before":null}});
        assert_eq!(
            dispatch(
                &NotReadyContext,
                RpcScope::Main,
                "emails_move_batches",
                payload
            )
            .await
            .unwrap_err()
            .code,
            ErrorCode::CoreNotReady
        );
    }

    #[test]
    fn composer_scope_enforces_exact_draft_ownership() {
        let own = Uuid::new_v4();
        let own_str = own.hyphenated().to_string();
        let other_str = Uuid::new_v4().hyphenated().to_string();
        let composer = RpcScope::Composer { draft_id: own };

        assert_eq!(RpcScope::Main.caller(), Caller::MainWindow);
        assert_eq!(composer.caller(), Caller::Composer);

        for &cmd in DRAFT_SCOPED_COMMANDS {
            assert!(
                is_shared_command(cmd),
                "draft-scoped `{cmd}` must be shared"
            );
            assert!(RpcScope::Main.check_draft(cmd, &other_str).is_ok());
            assert!(composer.check_draft(cmd, &own_str).is_ok());
            for bad in [
                other_str.as_str(),
                own_str.to_uppercase().as_str(),
                own.simple().to_string().as_str(),
                &format!("{{{own_str}}}"),
                "",
                "not-a-uuid",
            ] {
                assert_eq!(
                    composer.check_draft(cmd, bad).unwrap_err(),
                    AppError::validation("caller"),
                    "cmd={cmd} bad={bad}"
                );
            }
        }
    }

    #[tokio::test]
    async fn dispatch_rejects_cross_draft_calls_before_reaching_core() {
        let ctx = NotReadyContext;
        let own = Uuid::new_v4();
        let other = Uuid::new_v4().hyphenated().to_string();
        let composer = RpcScope::Composer { draft_id: own };

        let err = dispatch(&ctx, composer, "drafts_get", json!({ "id": other }))
            .await
            .unwrap_err();
        assert_eq!(err, AppError::validation("caller"));

        let err = dispatch(
            &ctx,
            composer,
            "outbox_queue_send",
            json!({
                "draftId": other,
                "expectedRevision": 1,
                "clientMutationId": Uuid::new_v4().to_string()
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(err, AppError::validation("caller"));
    }

    #[test]
    fn compose_assist_owned_run_enforces_scope() {
        let own = Uuid::new_v4();
        let other = Uuid::new_v4().hyphenated().to_string();
        let composer = RpcScope::Composer { draft_id: own };

        assert!(compose_assist::owned_run(composer, Some(own.hyphenated().to_string())).is_ok());
        assert!(compose_assist::owned_run(composer, Some(other.clone())).is_err());
        assert!(compose_assist::owned_run(composer, None).is_err());
        assert!(compose_assist::owned_run(RpcScope::Main, Some(other)).is_ok());
        assert!(compose_assist::owned_run(RpcScope::Main, None).is_err());
    }
}
