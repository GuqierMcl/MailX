//! Which window may call which host command.
//!
//! Tauri's capabilities already limit commands per window label; this module
//! is the second, host-side check every command makes. Two window kinds exist:
//! the main window and one composer window per draft (`composer-<uuid>`). A
//! composer may only touch its own draft, and the caller identity handed to
//! the core is derived from the window kind here, never from the request.

use mailx_core::{AppError, Caller};
use uuid::Uuid;

use crate::window_chrome::MAIN_WINDOW;

pub(crate) const COMPOSER_PREFIX: &str = "composer-";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowKind {
    Main,
    /// The draft this window edits; fixed by the window label.
    Composer(Uuid),
}

/// `composer-{draftId}`.
pub(crate) fn composer_label(draft_id: &Uuid) -> String {
    format!("{COMPOSER_PREFIX}{}", draft_id.hyphenated())
}

/// Whether `draft_id` is being edited: it has a composer window among
/// `labels`, or it is the main window's inline composer draft. Anything that
/// is not a canonical draft id is never open.
pub(crate) fn draft_open_in(
    labels: impl IntoIterator<Item = String>,
    inline: Option<Uuid>,
    draft_id: &str,
) -> bool {
    let Some(id) = parse_draft_id(draft_id) else {
        return false;
    };
    if inline == Some(id) {
        return true;
    }
    let wanted = composer_label(&id);
    labels.into_iter().any(|label| label == wanted)
}

/// A draft id in the canonical lowercase hyphenated form; anything else
/// (braces, URN prefix, upper case) is not an id this host created.
pub(crate) fn parse_draft_id(id: &str) -> Option<Uuid> {
    let parsed = Uuid::parse_str(id).ok()?;
    (parsed.hyphenated().to_string() == id).then_some(parsed)
}

/// The outbox item behind a local Sent copy id: exactly `local-sent:` and a
/// canonical lowercase hyphenated uuid.
pub(crate) fn local_copy_outbox_id(email_id: &str) -> Option<&str> {
    let outbox = email_id.strip_prefix(mailx_core::LOCAL_SENT_PREFIX)?;
    parse_draft_id(outbox).map(|_| outbox)
}

/// An email id this host hands out: a canonical uuid (synced message) or a
/// local Sent copy id. Anything else is not an id the host created.
pub(crate) fn valid_email_id(id: &str) -> bool {
    parse_draft_id(id).is_some() || local_copy_outbox_id(id).is_some()
}

impl WindowKind {
    pub(crate) fn parse(label: &str) -> Option<Self> {
        if label == MAIN_WINDOW {
            return Some(Self::Main);
        }
        parse_draft_id(label.strip_prefix(COMPOSER_PREFIX)?).map(Self::Composer)
    }

    /// The principal the core sees for calls from this window.
    pub(crate) fn caller(self) -> Caller {
        match self {
            Self::Main => Caller::MainWindow,
            Self::Composer(_) => Caller::Composer,
        }
    }
}

/// The page itself must be the bundled app (or the dev server in debug
/// builds), without credentials in the URL. Path and query are free: a
/// composer window loads `index.html?composer=<id>`.
pub(crate) fn url_allowed(url: &tauri::Url) -> bool {
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let bundled = matches!(
        (url.scheme(), url.host_str(), url.port()),
        ("tauri", Some("localhost"), None) | ("http" | "https", Some("tauri.localhost"), None)
    );
    let development = cfg!(debug_assertions)
        && url.scheme() == "http"
        && url.host_str() == Some("localhost")
        && url.port() == Some(5173);
    bundled || development
}

/// Commands only the main window may call.
const MAIN_ONLY: &[&str] = &[
    "app_get_startup_status",
    "app_retry_startup",
    "app_get_lifecycle",
    "app_resolve_close",
    "app_quit",
    "app_cancel_quit",
    "app_confirm_quit",
    "app_confirm_background_release",
    "app_cancel_background_release",
    "app_desktop_ready",
    "storage_get_location",
    "storage_pick_directory",
    "storage_apply_location",
    "storage_cancel_migration",
    "storage_restore_default",
    "storage_cleanup_previous",
    "storage_reveal_directory",
    "storage_repair_database",
    "accounts_get",
    "accounts_create",
    "accounts_remove",
    "accounts_update_connection",
    "accounts_update_profile",
    "accounts_set_icon",
    "accounts_update_route",
    "accounts_oauth_reauthorize",
    "accounts_oauth_begin",
    "accounts_oauth_finish",
    "accounts_oauth_confirm_mailbox",
    "accounts_oauth_create",
    "accounts_oauth_reauthorize_finish",
    "accounts_oauth_cancel",
    "accounts_verify_connection",
    "accounts_cancel_verification",
    "accounts_verify_draft_connection",
    "accounts_discover_ews_settings",
    "accounts_oauth_token_verify",
    "accounts_oauth_token_create",
    "accounts_oauth_token_reauthorize",
    "accounts_cancel_draft_verification",
    "accounts_open_provider_help",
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
    "local_import",
    "local_import_undo",
    "local_export_message",
    "local_export_folder",
    "emails_list",
    "emails_save_to_local",
    "emails_overview",
    "emails_get",
    "emails_get_conversation",
    "emails_header_insights",
    "emails_fetch_body",
    "emails_verification_code_status",
    "emails_copy_verification_code",
    "emails_undo_verification_code_delete",
    "emails_request_previews",
    "emails_warm_body_session",
    "emails_prepare_body",
    "emails_print",
    "emails_image_status",
    "emails_retry_images",
    "emails_release_body",
    "emails_body_delivered",
    "emails_body_subresource_status",
    "emails_body_links",
    "links_request",
    "links_open",
    "links_copy",
    "links_open_context",
    "links_kind",
    "sync_states",
    "sync_refresh",
    "sync_backfill_tasks",
    "sync_load_older_folder",
    "sync_control_backfill",
    "sync_focus_folder",
    "sync_network_online",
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
    "categories_list",
    "categories_create",
    "categories_update",
    "categories_delete",
    "categories_reorder",
    "tags_list",
    "tags_create",
    "tags_update",
    "tags_delete",
    "tags_reorder",
    "rules_list",
    "rules_upsert",
    "rules_delete",
    "rules_reorder",
    "rules_preview",
    "rules_run",
    "rules_ai_draft",
    "contacts_upsert",
    "contacts_delete",
    "contacts_upsert_group",
    "contacts_delete_group",
    "contacts_list_suppressions",
    "contacts_set_suppression",
    "contacts_import_vcard",
    "contacts_export_vcard",
    "contacts_save_vcard_file",
    "contacts_merge",
    "contacts_import_csv",
    "contacts_export_csv",
    "contacts_save_csv_file",
    "contacts_list_stats",
    "contacts_list_attachments",
    "contacts_list_org_peers",
    "contacts_email_context",
    "contacts_extract_signature",
    "contacts_ai_extract_signature",
    "contacts_list_aggregations",
    "contacts_set_aggregation",
    "contacts_rename_aggregation",
    "contacts_inspect_aggregation",
    "contacts_list_sender_rules",
    "contacts_set_sender_rule",
    "attachments_save",
    "attachments_reveal",
    "attachments_open",
    "attachments_copy",
    "attachments_preview_image",
    "emails_preview_body_image",
    "emails_hydrate_body_image",
    "emails_copy_body_image",
    "emails_save_body_image",
    "emails_copy_body_image_url",
    "clipboard_write_text",
    "avatars_get",
    "image_cache_clear",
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
    "assistant_email_action_items",
    "mail_get_calendar_items",
    "mail_format_action_item_text",
    "mail_list_document_actions",
    "mail_set_action_item_status",
    "mail_open_action_item_calendar",
    "mail_save_action_item_ics",
    "mail_copy_action_item_text",
    "mail_action_item_capabilities",
    "mail_add_action_item_native",
    "mail_open_calendar_privacy_settings",
    "settings_update",
    "network_proxy_password",
    "network_set_proxy_password",
    "network_remove_proxy_password",
    "network_test_route",
    "settings_pick_download_directory",
    "settings_clear_download_directory",
    "autostart_get",
    "autostart_set",
    "default_mail_get",
    "default_mail_set",
    "notifications_test",
    "notifications_preview_sound",
    "drafts_create",
    "drafts_create_from",
    "drafts_list",
    "drafts_prepare_body",
    "identities_save",
    "identities_save_smtp",
    "identities_remove_smtp",
    "identities_verify_smtp",
    "identities_save_primary",
    "identities_suggestions",
    "identities_dismiss_suggestion",
    "identities_delete",
    "identities_set_default",
    "openpgp_state",
    "openpgp_preview_import",
    "openpgp_import",
    "openpgp_delete_key",
    "openpgp_export_public_key",
    "openpgp_set_sender_key",
    "openpgp_decrypt_message",
    "openpgp_generate_key",
    "openpgp_set_expiry",
    "openpgp_revoke_key",
    "openpgp_set_sender_defaults",
    "openpgp_lookup_key",
    "openpgp_prepare_body",
    "signatures_save",
    "signatures_delete",
    "signatures_set_default",
    "signatures_set_account_default",
    "signatures_add_image",
    "signatures_add_image_bytes",
    "signatures_image_preview",
    "templates_save",
    "templates_delete",
    "templates_set_default",
    "templates_set_account_default",
    "templates_image_preview",
    "templates_add_attachments",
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
    "composer_open",
    "composer_focus",
    "composer_set_inline",
    "updater_get_state",
    "updater_acknowledge_installed",
    "updater_check",
    "updater_download",
    "updater_cancel",
    "updater_restart",
    "mcp_get_status",
    "mcp_set_enabled",
    "mcp_set_allow_trash",
    "mcp_set_read_html",
    "mcp_set_max_connections",
    "mcp_set_excluded_accounts",
    "mcp_get_activity",
    "mcp_client_config",
    "mcp_agents",
    "mcp_agent_setup",
    "mcp_agent_remove",
    "mcp_diagnose",
    "e2ee_sync_status",
    "e2ee_sync_save_config",
    "e2ee_sync_test_connection",
    "e2ee_sync_setup_or_unlock",
    "e2ee_sync_run_now",
    "e2ee_sync_restore_from_remote",
    "e2ee_sync_lock",
    "e2ee_sync_disconnect",
    "e2ee_sync_change_passphrase",
    "e2ee_sync_recovery_key",
    "e2ee_sync_reset_passphrase",
    "e2ee_sync_clear_remote_secrets",
    "e2ee_backup_export",
    "e2ee_backup_pick",
    "e2ee_backup_preview",
    "e2ee_backup_import",
    "diagnostics_overview",
    "diagnostics_export",
];

/// Commands both kinds may call.
const BOTH: &[&str] = &[
    "accounts_list",
    "accounts_get_icon",
    "settings_get",
    "settings_list_system_fonts",
    "window_get_chrome",
    "window_perform",
    "app_menu_update",
    "app_menu_windows",
    "app_menu_focus_window",
    "app_menu_main_action",
    "window_set_theme",
    "drafts_get",
    "drafts_update",
    "drafts_delete",
    "contacts_list",
    "contacts_list_groups",
    "contacts_list_collected",
    "contacts_set_auto_save_preference",
    "contacts_suggest",
    // The composer's own commands, also used by the main window's inline
    // composer (sending.md section 17.7). Dropped files stay composer-only:
    // the main window does not take file drops.
    "openpgp_compose_status",
    "outbox_queue_send",
    "attachments_add",
    "attachments_remove",
    "attachments_policy",
    "inline_images_add",
    "inline_images_add_bytes",
    "inline_image_preview",
    "identities_list",
    "signatures_list",
    "drafts_apply_signature",
    "templates_list",
    "templates_save_from_draft",
    "drafts_apply_template",
    // Writing help: each window only for its own draft (compose_assist.rs).
    "compose_assist_state",
    "compose_assist_grant_consent",
    "compose_assist_start",
    "compose_assist_cancel",
    "compose_assist_snapshot",
    // App-supplied web links (AI replies in either window, help, about).
    "links_open_external",
    // Files dropped on the window or pasted from the OS clipboard: a composer's
    // own draft, or main's inline one.
    "attachments_add_dropped",
    "attachments_add_clipboard",
    "attachments_add_bytes",
    // FailureBoundary diagnostics (area name only, never mail content).
    "diagnostics_report_ui_failure",
];

/// Commands only a composer window may call.
const COMPOSER_ONLY: &[&str] = &["composer_close", "composer_cancel_close"];

/// Commands that name a draft; a composer may only name its own.
const DRAFT_SCOPED: &[&str] = &[
    "drafts_get",
    "drafts_update",
    "attachments_add",
    "attachments_add_dropped",
    "attachments_add_clipboard",
    "attachments_add_bytes",
    "attachments_remove",
    "inline_images_add",
    "inline_images_add_bytes",
    "inline_image_preview",
    "drafts_apply_signature",
    "drafts_apply_template",
    "templates_save_from_draft",
    "drafts_delete",
    "outbox_queue_send",
    "compose_assist_start",
];

pub(crate) fn command_allowed(kind: WindowKind, command: &str) -> bool {
    match kind {
        WindowKind::Main => MAIN_ONLY.contains(&command) || BOTH.contains(&command),
        WindowKind::Composer(_) => COMPOSER_ONLY.contains(&command) || BOTH.contains(&command),
    }
}

/// Every command with its permission identifier, for tests and docs.
#[cfg(test)]
pub(crate) fn all_commands() -> impl Iterator<Item = &'static str> {
    MAIN_ONLY.iter().chain(BOTH).chain(COMPOSER_ONLY).copied()
}

/// Decides whether this window may call this command at all. Every refusal is
/// the same redacted `validation` failure, so a page learns nothing about the
/// whitelist.
pub(crate) fn check_kind(
    label: &str,
    url: &tauri::Url,
    command: &str,
) -> Result<WindowKind, AppError> {
    let kind = WindowKind::parse(label).ok_or_else(refused)?;
    if url_allowed(url) && command_allowed(kind, command) {
        Ok(kind)
    } else {
        Err(refused())
    }
}

/// For commands that name a draft: a composer window may only name its own.
pub(crate) fn check_draft(kind: WindowKind, command: &str, draft: &str) -> Result<(), AppError> {
    match kind {
        WindowKind::Composer(own)
            if DRAFT_SCOPED.contains(&command) && parse_draft_id(draft) != Some(own) =>
        {
            Err(refused())
        }
        _ => Ok(()),
    }
}

fn refused() -> AppError {
    AppError::validation("caller")
}

/// `check_kind` and `check_draft` in one step. `draft` is the id the request
/// names; the check fails closed if a draft-scoped command is checked without
/// one.
#[cfg(test)]
pub(crate) fn check(
    label: &str,
    url: &tauri::Url,
    command: &str,
    draft: Option<&str>,
) -> Result<WindowKind, AppError> {
    let kind = check_kind(label, url, command)?;
    check_draft(kind, command, draft.unwrap_or(""))?;
    Ok(kind)
}

#[cfg(test)]
mod registry_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> tauri::Url {
        tauri::Url::parse(text).unwrap()
    }

    fn id() -> Uuid {
        Uuid::new_v4()
    }

    #[test]
    fn a_draft_is_open_only_in_its_own_composer_window_or_the_inline_composer() {
        let draft = id();
        let other = id();
        let labels = || {
            vec![
                "main".to_string(),
                composer_label(&other),
                "composer-x".to_string(),
            ]
        };
        let text = |id: &Uuid| id.hyphenated().to_string();
        assert!(!draft_open_in(labels(), None, &text(&draft)));
        let mut with_draft = labels();
        with_draft.push(composer_label(&draft));
        assert!(draft_open_in(with_draft, None, &text(&draft)));
        assert!(draft_open_in(labels(), None, &text(&other)));
        // The inline composer's draft is open without any composer window.
        assert!(draft_open_in(Vec::new(), Some(draft), &text(&draft)));
        assert!(!draft_open_in(Vec::new(), Some(other), &text(&draft)));
        // Not canonical ids: never open.
        assert!(!draft_open_in(
            labels(),
            Some(other),
            &text(&other).to_uppercase()
        ));
        assert!(!draft_open_in(labels(), None, "composer-x"));
        assert!(!draft_open_in(labels(), None, ""));
    }

    #[test]
    fn labels_parse_to_window_kinds() {
        let draft = id();
        assert_eq!(WindowKind::parse("main"), Some(WindowKind::Main));
        assert_eq!(
            WindowKind::parse(&composer_label(&draft)),
            Some(WindowKind::Composer(draft))
        );
        for label in [
            "composer-x",
            "composer-",
            "composer",
            "Main",
            "mail-body",
            "other",
            "",
            "main2",
            "composer-main",
            &format!("composer-{}", draft.hyphenated().to_string().to_uppercase()),
            &format!("composer-{}", draft.simple()),
            &format!("composer-{{{}}}", draft.hyphenated()),
            &format!("composer-{}-extra", draft.hyphenated()),
            &format!("composer-composer-{}", draft.hyphenated()),
        ] {
            assert_eq!(WindowKind::parse(label), None, "{label}");
        }
    }

    #[test]
    fn email_ids_are_uuids_or_exact_local_copies() {
        let uuid = id().hyphenated().to_string();
        let local = format!("local-sent:{uuid}");
        assert!(valid_email_id(&uuid));
        assert!(valid_email_id(&local));
        assert_eq!(local_copy_outbox_id(&local), Some(uuid.as_str()));
        assert_eq!(local_copy_outbox_id(&uuid), None);
        for bad in [
            "".to_owned(),
            "local-sent:".to_owned(),
            "local-sent:x".to_owned(),
            format!("local-sent:{}", uuid.to_uppercase()),
            format!("local-sent:{}", id().simple()),
            format!("local-sent:{{{uuid}}}"),
            format!("local-sent:{uuid}/extra"),
            format!("local-sent:{uuid} "),
            format!(" local-sent:{uuid}"),
            format!("Local-Sent:{uuid}"),
            format!("local-sent{uuid}"),
            format!("local-sent:local-sent:{uuid}"),
            format!("local-sent:../{uuid}"),
        ] {
            assert!(!valid_email_id(&bad), "{bad}");
            assert_eq!(local_copy_outbox_id(&bad), None, "{bad}");
        }
    }

    #[test]
    fn window_kinds_map_to_core_callers() {
        assert_eq!(WindowKind::Main.caller(), Caller::MainWindow);
        assert_eq!(WindowKind::Composer(id()).caller(), Caller::Composer);
    }

    #[test]
    fn origin_checks_are_the_same_for_both_kinds() {
        let draft = id();
        let labels = ["main".to_owned(), composer_label(&draft)];
        for label in &labels {
            for ok in [
                "tauri://localhost",
                "http://tauri.localhost",
                "https://tauri.localhost",
                "tauri://localhost/index.html?composer=x",
            ] {
                assert!(
                    check(label, &url(ok), "settings_get", None).is_ok(),
                    "{label} {ok}"
                );
            }
            for bad in [
                "https://example.com",
                "http://localhost:5174",
                "https://localhost:5173",
                "http://tauri.localhost:9000",
                "http://user:pw@tauri.localhost",
                "mailx-body://localhost/document/example",
                "http://mailx-body.localhost/document/example",
            ] {
                assert!(
                    check(label, &url(bad), "settings_get", None).is_err(),
                    "{label} {bad}"
                );
            }
            assert_eq!(
                check(label, &url("http://localhost:5173"), "settings_get", None).is_ok(),
                cfg!(debug_assertions)
            );
        }
        assert!(check("mail-body", &url("tauri://localhost"), "settings_get", None).is_err());
    }

    #[test]
    fn assistant_commands_are_for_the_main_window_alone() {
        let app = url("tauri://localhost");
        let composer = composer_label(&id());
        for command in [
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
            "assistant_email_action_items",
        ] {
            assert_eq!(check("main", &app, command, None), Ok(WindowKind::Main));
            // A composer window (or a mail body frame) cannot answer a
            // confirmation or grant consent.
            assert!(check(&composer, &app, command, None).is_err(), "{command}");
            assert!(check("mail-body", &app, command, None).is_err());
            assert!(check("main", &url("https://example.com"), command, None).is_err());
        }
    }

    #[test]
    fn the_whitelist_table() {
        let composer = WindowKind::Composer(id());
        let main = WindowKind::Main;
        // (command, main, composer)
        let table = [
            ("app_get_startup_status", true, false),
            ("app_get_lifecycle", true, false),
            ("autostart_get", true, false),
            ("autostart_set", true, false),
            ("default_mail_get", true, false),
            ("default_mail_set", true, false),
            ("storage_get_location", true, false),
            ("storage_pick_directory", true, false),
            ("storage_apply_location", true, false),
            ("storage_cancel_migration", true, false),
            ("storage_restore_default", true, false),
            ("storage_cleanup_previous", true, false),
            ("storage_reveal_directory", true, false),
            ("storage_repair_database", true, false),
            ("app_resolve_close", true, false),
            ("app_quit", true, false),
            ("app_cancel_quit", true, false),
            ("app_confirm_quit", true, false),
            ("app_confirm_background_release", true, false),
            ("app_cancel_background_release", true, false),
            ("app_desktop_ready", true, false),
            ("accounts_list", true, true),
            ("accounts_get_icon", true, true),
            ("accounts_get", true, false),
            ("accounts_create", true, false),
            ("accounts_remove", true, false),
            ("accounts_update_connection", true, false),
            ("accounts_update_profile", true, false),
            ("accounts_set_icon", true, false),
            ("accounts_oauth_reauthorize", true, false),
            ("accounts_oauth_begin", true, false),
            ("accounts_oauth_finish", true, false),
            ("accounts_oauth_confirm_mailbox", true, false),
            ("accounts_update_route", true, false),
            ("accounts_oauth_create", true, false),
            ("accounts_oauth_reauthorize_finish", true, false),
            ("accounts_oauth_cancel", true, false),
            ("accounts_verify_connection", true, false),
            ("accounts_cancel_verification", true, false),
            ("accounts_verify_draft_connection", true, false),
            ("accounts_discover_ews_settings", true, false),
            ("accounts_oauth_token_verify", true, false),
            ("accounts_oauth_token_create", true, false),
            ("accounts_oauth_token_reauthorize", true, false),
            ("accounts_cancel_draft_verification", true, false),
            ("accounts_open_provider_help", true, false),
            ("folders_list", true, false),
            ("folders_create", true, false),
            ("folders_rename", true, false),
            ("folders_delete", true, false),
            ("folders_empty", true, false),
            ("folders_role_overrides_get", true, false),
            ("folders_role_overrides_set", true, false),
            ("folders_preferences_set", true, false),
            ("folders_offline_status", true, false),
            ("folders_offline_estimate", true, false),
            ("folders_offline_download", true, false),
            ("folders_offline_retry", true, false),
            ("folders_offline_clear", true, false),
            ("folders_offline_clear_all", true, false),
            ("folders_offline_storage", true, false),
            ("folders_export_mbox", true, false),
            ("folders_backup_to_local", true, false),
            ("folders_transfer_cancel", true, false),
            ("folders_pinned_reorder", true, false),
            ("folders_reorder", true, false),
            ("folders_order_reset", true, false),
            ("folders_create_local", true, false),
            ("folders_rename_local", true, false),
            ("folders_delete_local", true, false),
            ("local_import", true, false),
            ("local_import_undo", true, false),
            ("local_export_message", true, false),
            ("local_export_folder", true, false),
            ("emails_list", true, false),
            ("emails_save_to_local", true, false),
            ("emails_overview", true, false),
            ("emails_get", true, false),
            ("emails_get_conversation", true, false),
            ("emails_header_insights", true, false),
            ("emails_fetch_body", true, false),
            ("emails_request_previews", true, false),
            ("emails_warm_body_session", true, false),
            ("emails_prepare_body", true, false),
            ("emails_print", true, false),
            ("emails_image_status", true, false),
            ("emails_retry_images", true, false),
            ("emails_release_body", true, false),
            ("emails_body_delivered", true, false),
            ("emails_body_subresource_status", true, false),
            ("emails_body_links", true, false),
            ("links_request", true, false),
            ("links_open", true, false),
            ("links_copy", true, false),
            ("links_open_context", true, false),
            ("links_kind", true, false),
            ("attachments_save", true, false),
            ("attachments_reveal", true, false),
            ("attachments_open", true, false),
            ("attachments_copy", true, false),
            ("attachments_preview_image", true, false),
            ("emails_preview_body_image", true, false),
            ("emails_hydrate_body_image", true, false),
            ("emails_copy_body_image", true, false),
            ("emails_save_body_image", true, false),
            ("emails_copy_body_image_url", true, false),
            ("clipboard_write_text", true, false),
            ("avatars_get", true, false),
            ("image_cache_clear", true, false),
            ("translation_status", true, false),
            ("translation_translate", true, false),
            ("translation_cancel", true, false),
            ("translation_clear", true, false),
            ("translation_clear_all", true, false),
            ("translation_cache_stats", true, false),
            ("translation_keys", true, false),
            ("translation_set_key", true, false),
            ("translation_remove_key", true, false),
            ("translation_proxy_password", true, false),
            ("translation_set_proxy_password", true, false),
            ("translation_remove_proxy_password", true, false),
            ("translation_test", true, false),
            ("ai_state", true, false),
            ("ai_save_connection", true, false),
            ("ai_remove_connection", true, false),
            ("ai_save_model", true, false),
            ("ai_remove_model", true, false),
            ("ai_set_default_model", true, false),
            ("ai_set_translation_model", true, false),
            ("ai_set_route", true, false),
            ("ai_set_proxy_password", true, false),
            ("ai_remove_proxy_password", true, false),
            ("ai_catalog", true, false),
            ("ai_list_models", true, false),
            ("ai_test", true, false),
            ("ai_provider_icon", true, false),
            ("assistant_start", true, false),
            ("assistant_cancel", true, false),
            ("assistant_snapshot", true, false),
            ("assistant_respond", true, false),
            ("assistant_grant_consent", true, false),
            ("assistant_revoke_consent", true, false),
            ("assistant_list_conversations", true, false),
            ("assistant_get_conversation", true, false),
            ("assistant_delete_conversation", true, false),
            ("assistant_clear_conversations", true, false),
            ("assistant_email_summary", true, false),
            ("assistant_clear_email_summaries", true, false),
            ("assistant_email_action_items", true, false),
            ("mail_get_calendar_items", true, false),
            ("mail_format_action_item_text", true, false),
            ("mail_list_document_actions", true, false),
            ("mail_set_action_item_status", true, false),
            ("mail_open_action_item_calendar", true, false),
            ("mail_save_action_item_ics", true, false),
            ("mail_copy_action_item_text", true, false),
            ("mail_action_item_capabilities", true, false),
            ("mail_add_action_item_native", true, false),
            ("mail_open_calendar_privacy_settings", true, false),
            ("emails_set_flag", true, false),
            ("emails_delete", true, false),
            ("emails_verification_code_status", true, false),
            ("emails_copy_verification_code", true, false),
            ("emails_undo_verification_code_delete", true, false),
            ("emails_undo_delete", true, false),
            ("emails_move", true, false),
            ("emails_undo_move", true, false),
            ("emails_move_batches", true, false),
            ("emails_move_details", true, false),
            ("emails_claim_move_notice", true, false),
            ("emails_recheck_move", true, false),
            ("emails_save_move_original", true, false),
            ("emails_discard_move_flag", true, false),
            ("emails_clear_move_pin", true, false),
            ("emails_archive", true, false),
            ("emails_archive_category", true, false),
            ("emails_migrate_local_archives", true, false),
            ("emails_unarchive", true, false),
            ("emails_undo_archive", true, false),
            ("emails_set_aside", true, false),
            ("emails_unset_aside", true, false),
            ("emails_undo_set_aside", true, false),
            ("emails_snooze", true, false),
            ("emails_unsnooze", true, false),
            ("emails_undo_snooze", true, false),
            ("emails_acknowledge_snooze", true, false),
            ("emails_watch_reply", true, false),
            ("emails_unwatch_reply", true, false),
            ("emails_undo_watch_reply", true, false),
            ("reminders_list", true, false),
            ("reminders_dismiss", true, false),
            ("reminders_snooze", true, false),
            ("emails_set_reply_dismissed", true, false),
            ("emails_set_flags", true, false),
            ("emails_set_tags", true, false),
            ("emails_set_category", true, false),
            ("emails_restore_category", true, false),
            ("emails_mark_scope_read", true, false),
            ("emails_select", true, false),
            ("subscriptions_list", true, false),
            ("subscriptions_unsubscribe_one_click", true, false),
            ("subscriptions_set_state", true, false),
            ("subscriptions_cleanup", true, false),
            ("categories_list", true, false),
            ("categories_create", true, false),
            ("categories_update", true, false),
            ("categories_delete", true, false),
            ("categories_reorder", true, false),
            ("tags_list", true, false),
            ("tags_create", true, false),
            ("tags_update", true, false),
            ("tags_delete", true, false),
            ("tags_reorder", true, false),
            ("rules_list", true, false),
            ("rules_upsert", true, false),
            ("rules_delete", true, false),
            ("rules_reorder", true, false),
            ("rules_preview", true, false),
            ("rules_run", true, false),
            ("rules_ai_draft", true, false),
            ("contacts_list", true, true),
            ("contacts_upsert", true, false),
            ("contacts_delete", true, false),
            ("contacts_list_groups", true, true),
            ("contacts_upsert_group", true, false),
            ("contacts_delete_group", true, false),
            ("contacts_list_collected", true, true),
            ("contacts_list_suppressions", true, false),
            ("contacts_set_suppression", true, false),
            ("contacts_import_vcard", true, false),
            ("contacts_export_vcard", true, false),
            ("contacts_save_vcard_file", true, false),
            ("contacts_merge", true, false),
            ("contacts_import_csv", true, false),
            ("contacts_export_csv", true, false),
            ("contacts_save_csv_file", true, false),
            ("contacts_list_stats", true, false),
            ("contacts_list_attachments", true, false),
            ("contacts_list_org_peers", true, false),
            ("contacts_email_context", true, false),
            ("contacts_extract_signature", true, false),
            ("contacts_ai_extract_signature", true, false),
            ("contacts_set_auto_save_preference", true, true),
            ("contacts_list_aggregations", true, false),
            ("contacts_set_aggregation", true, false),
            ("contacts_rename_aggregation", true, false),
            ("contacts_inspect_aggregation", true, false),
            ("contacts_list_sender_rules", true, false),
            ("contacts_set_sender_rule", true, false),
            ("contacts_suggest", true, true),
            ("sync_states", true, false),
            ("sync_refresh", true, false),
            ("sync_backfill_tasks", true, false),
            ("sync_load_older_folder", true, false),
            ("sync_control_backfill", true, false),
            ("sync_focus_folder", true, false),
            ("sync_network_online", true, false),
            ("settings_get", true, true),
            ("settings_update", true, false),
            ("network_proxy_password", true, false),
            ("network_set_proxy_password", true, false),
            ("network_remove_proxy_password", true, false),
            ("network_test_route", true, false),
            ("settings_list_system_fonts", true, true),
            ("settings_pick_download_directory", true, false),
            ("settings_clear_download_directory", true, false),
            ("mcp_get_status", true, false),
            ("mcp_set_enabled", true, false),
            ("mcp_set_allow_trash", true, false),
            ("mcp_set_read_html", true, false),
            ("mcp_set_max_connections", true, false),
            ("mcp_set_excluded_accounts", true, false),
            ("mcp_get_activity", true, false),
            ("mcp_client_config", true, false),
            ("mcp_agents", true, false),
            ("mcp_agent_setup", true, false),
            ("mcp_agent_remove", true, false),
            ("mcp_diagnose", true, false),
            ("notifications_test", true, false),
            ("notifications_preview_sound", true, false),
            ("window_get_chrome", true, true),
            ("window_perform", true, true),
            ("app_menu_update", true, true),
            ("app_menu_windows", true, true),
            ("app_menu_focus_window", true, true),
            ("app_menu_main_action", true, true),
            ("window_set_theme", true, true),
            ("drafts_create", true, false),
            ("drafts_create_from", true, false),
            ("drafts_list", true, false),
            ("drafts_get", true, true),
            ("drafts_prepare_body", true, false),
            ("drafts_update", true, true),
            ("drafts_delete", true, true),
            ("attachments_add", true, true),
            ("attachments_add_dropped", true, true),
            ("attachments_add_clipboard", true, true),
            ("attachments_add_bytes", true, true),
            ("attachments_remove", true, true),
            ("attachments_policy", true, true),
            ("inline_images_add", true, true),
            ("inline_images_add_bytes", true, true),
            ("inline_image_preview", true, true),
            ("identities_list", true, true),
            ("identities_save", true, false),
            ("identities_save_smtp", true, false),
            ("identities_remove_smtp", true, false),
            ("identities_verify_smtp", true, false),
            ("identities_save_primary", true, false),
            ("identities_suggestions", true, false),
            ("identities_dismiss_suggestion", true, false),
            ("identities_delete", true, false),
            ("identities_set_default", true, false),
            ("openpgp_state", true, false),
            ("openpgp_preview_import", true, false),
            ("openpgp_import", true, false),
            ("openpgp_delete_key", true, false),
            ("openpgp_export_public_key", true, false),
            ("openpgp_set_sender_key", true, false),
            ("openpgp_decrypt_message", true, false),
            ("openpgp_generate_key", true, false),
            ("openpgp_set_expiry", true, false),
            ("openpgp_revoke_key", true, false),
            ("openpgp_set_sender_defaults", true, false),
            ("openpgp_lookup_key", true, false),
            ("openpgp_prepare_body", true, false),
            ("openpgp_compose_status", true, true),
            ("signatures_list", true, true),
            ("signatures_save", true, false),
            ("signatures_delete", true, false),
            ("signatures_set_default", true, false),
            ("signatures_set_account_default", true, false),
            ("signatures_add_image", true, false),
            ("signatures_add_image_bytes", true, false),
            ("signatures_image_preview", true, false),
            ("drafts_apply_signature", true, true),
            ("templates_list", true, true),
            ("templates_save", true, false),
            ("templates_save_from_draft", true, true),
            ("templates_delete", true, false),
            ("templates_set_default", true, false),
            ("templates_set_account_default", true, false),
            ("templates_image_preview", true, false),
            ("templates_add_attachments", true, false),
            ("drafts_apply_template", true, true),
            ("outbox_queue_send", true, true),
            ("compose_assist_state", true, true),
            ("compose_assist_grant_consent", true, true),
            ("compose_assist_start", true, true),
            ("compose_assist_cancel", true, true),
            ("compose_assist_snapshot", true, true),
            ("outbox_list", true, false),
            ("outbox_get", true, false),
            ("outbox_cancel", true, false),
            ("outbox_delete_failed", true, false),
            ("outbox_delete", true, false),
            ("outbox_send_now", true, false),
            ("outbox_retry_now", true, false),
            ("outbox_retry_sent_copy", true, false),
            ("outbox_resolve_unknown", true, false),
            ("outbox_remove_local_copy", true, false),
            ("composer_open", true, false),
            ("composer_focus", true, false),
            ("composer_set_inline", true, false),
            ("composer_close", false, true),
            ("composer_cancel_close", false, true),
            ("updater_get_state", true, false),
            ("updater_acknowledge_installed", true, false),
            ("updater_check", true, false),
            ("updater_download", true, false),
            ("updater_cancel", true, false),
            ("updater_restart", true, false),
            ("links_open_external", true, true),
            ("diagnostics_report_ui_failure", true, true),
            ("diagnostics_overview", true, false),
            ("diagnostics_export", true, false),
            ("e2ee_sync_status", true, false),
            ("e2ee_sync_save_config", true, false),
            ("e2ee_sync_test_connection", true, false),
            ("e2ee_sync_setup_or_unlock", true, false),
            ("e2ee_sync_run_now", true, false),
            ("e2ee_sync_restore_from_remote", true, false),
            ("e2ee_sync_lock", true, false),
            ("e2ee_sync_disconnect", true, false),
            ("e2ee_sync_change_passphrase", true, false),
            ("e2ee_sync_recovery_key", true, false),
            ("e2ee_sync_reset_passphrase", true, false),
            ("e2ee_sync_clear_remote_secrets", true, false),
            ("e2ee_backup_export", true, false),
            ("e2ee_backup_pick", true, false),
            ("e2ee_backup_preview", true, false),
            ("e2ee_backup_import", true, false),
        ];
        for (command, by_main, by_composer) in table {
            assert_eq!(command_allowed(main, command), by_main, "main {command}");
            assert_eq!(
                command_allowed(composer, command),
                by_composer,
                "composer {command}"
            );
        }
        // The table covers every whitelisted command, and nothing else exists.
        let listed: Vec<_> = table.iter().map(|row| row.0).collect();
        for command in all_commands() {
            assert!(
                listed.contains(&command) || command == "app_retry_startup",
                "{command}"
            );
        }
        assert!(!command_allowed(main, "settings_set"));
        assert!(!command_allowed(composer, "nonexistent"));
    }

    #[test]
    fn a_composer_may_only_touch_its_own_draft() {
        let own = id();
        let other = id();
        let label = composer_label(&own);
        let app = url("tauri://localhost");
        for command in [
            "drafts_get",
            "drafts_update",
            "attachments_add",
            "attachments_add_dropped",
            "attachments_add_clipboard",
            "attachments_add_bytes",
            "attachments_remove",
            "inline_images_add",
            "inline_images_add_bytes",
            "inline_image_preview",
            "drafts_delete",
            "outbox_queue_send",
        ] {
            let own_text = own.hyphenated().to_string();
            let other_text = other.hyphenated().to_string();
            assert_eq!(
                check(&label, &app, command, Some(&own_text)),
                Ok(WindowKind::Composer(own))
            );
            assert!(check(&label, &app, command, Some(&other_text)).is_err());
            assert!(check(&label, &app, command, Some(&own_text.to_uppercase())).is_err());
            assert!(check(&label, &app, command, Some("")).is_err());
            // Fails closed when the caller forgot to name the draft.
            assert!(check(&label, &app, command, None).is_err());
        }
    }

    #[test]
    fn main_may_queue_any_draft_for_its_inline_composer_and_resolve() {
        let app = url("tauri://localhost");
        let draft = id().hyphenated().to_string();
        // The inline composer edits whichever draft the user opened there.
        for command in [
            "outbox_queue_send",
            "attachments_add",
            "attachments_add_dropped",
            "attachments_add_clipboard",
            "attachments_add_bytes",
            "attachments_remove",
            "inline_images_add",
            "inline_images_add_bytes",
            "inline_image_preview",
        ] {
            assert_eq!(
                check("main", &app, command, Some(&draft)),
                Ok(WindowKind::Main),
                "{command}"
            );
        }
        assert_eq!(
            check("main", &app, "outbox_resolve_unknown", None),
            Ok(WindowKind::Main)
        );
        // A composer may not manage the outbox: settling goes through main.
        let label = composer_label(&id());
        assert!(check(&label, &app, "outbox_resolve_unknown", None).is_err());
        assert!(check(&label, &app, "composer_open", None).is_err());
        assert!(check(&label, &app, "composer_focus", None).is_err());
        assert!(check("main", &app, "composer_close", None).is_err());
    }
}
