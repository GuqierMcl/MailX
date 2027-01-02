#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod action_items;
mod app_icon;
mod app_menu;
mod assistant;
mod attachment_save;
mod attachment_storage;
mod auto_copy;
mod autostart;
mod badge;
mod body_protocol;
mod commands;
mod compose;
mod compose_assist;
mod compose_files;
mod default_mail;
mod diagnostics;
mod eventkit;
mod fonts;
mod gh_cli;
mod identities;
mod inbox_prefetch;
mod lifecycle;
mod locale;
mod mailto;
mod mcp;
mod mcp_clients;
mod mcp_sidecar;
mod notifications;
mod openpgp;
mod print;
mod rpc_bridge;
mod secret_split;
mod secret_store;
mod secret_vault;
mod signatures;
mod state;
mod storage_location;
mod templates;
mod trackpad;
mod tray;
#[cfg(target_os = "linux")]
mod tray_support;
// Only Windows draws its own unread pictures; tests run everywhere.
#[cfg(any(target_os = "windows", test))]
mod unread_icons;
mod updater;
mod verification_codes;
mod webview_runtime;
mod window_access;
mod window_chrome;

use std::sync::{Arc, Mutex};
use tauri::{Emitter, EventTarget, Manager};

pub(crate) type LateDiagnostics = Arc<Mutex<Option<mailx_core::diagnostics::DiagnosticSink>>>;

struct DesktopEvents {
    ui: mailx_core::Events,
    handle: Option<tauri::AppHandle>,
    diagnostics: LateDiagnostics,
}

impl mailx_core::EventSink for DesktopEvents {
    fn emit(&self, event: &mailx_core::CoreEvent) {
        self.ui.emit(event);
    }

    fn on_inbox_arrivals(&self, mail: &mailx_core::NewMail) {
        if let Some(handle) = &self.handle {
            auto_copy::new_mail(handle, mail);
        }
    }

    fn diagnostics(&self) -> Option<mailx_core::diagnostics::DiagnosticSink> {
        self.diagnostics.lock().ok().and_then(|slot| slot.clone())
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    webview_runtime::apply_linux_compatibility_renderer();

    // A copy or undo action reaching a fresh process has nothing to act on;
    // an open action starts MailX normally.
    #[cfg(windows)]
    let notification_launch = {
        let args = std::env::args().collect::<Vec<_>>();
        notifications::is_action_launch(&args) && !notifications::is_open_launch(&args)
    };
    let builder = tauri::Builder::default()
        .manage(auto_copy::AutoCopy::default())
        .manage(verification_codes::VerificationCodes::default())
        .manage(compose::InlineComposerDraft::default())
        .manage(compose::ComposerWindowState::default())
        .manage(window_chrome::WindowMaterialState::default())
        .manage(signatures::StagedSignaturePreviews::default())
        .manage(autostart::StartupIntent::default())
        .manage(mailto::MailtoQueue::from_startup_args(std::env::args()))
        .manage(autostart::foreground_environment(tauri::Env::default()));
    // AppKit otherwise activates the app even when its initial window is
    // hidden and unfocused. A visible/manual launch still focuses explicitly.
    #[cfg(target_os = "macos")]
    let builder =
        builder.activate_ignoring_other_apps(!autostart::is_login_launch(std::env::args()));
    // Registered first, as the plugin requires. A second launch hands over to the
    // running instance and exits, so it never reaches the data-directory lock.
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
        #[cfg(windows)]
        if notifications::is_action_launch(&args) {
            if !notifications::is_open_launch(&args) && compose::is_exiting(app) {
                return;
            }
            if notifications::handle_launch(app, &args) {
                return;
            }
        }
        if mailto::handle_single_instance(app, &args) {
            return;
        }
        if !autostart::is_login_launch(args) {
            if compose::handle_reopen_during_quit(app, &[]) == compose::ReopenOutcome::RelaunchArmed
            {
                return;
            }
            window_chrome::focus_main_window(app);
        }
    }));
    let builder = builder.plugin(tauri_plugin_notification::init());
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    let builder = builder
        .plugin(tauri_plugin_dialog::init())
        .append_invoke_initialization_script(include_str!("subframe_guard.js"))
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        );
    // Must run before `window_state_plugin` (and portable `window_state::restore`)
    // so hidden undecorated Windows HWNDs recalculate their borderless client rect
    // before any saved size is restored.
    #[cfg(target_os = "windows")]
    let builder = builder.plugin(window_chrome::undecorated_frame_plugin());
    let builder = if storage_location::PORTABLE_BUILD {
        builder
    } else {
        builder.plugin(window_chrome::window_state_plugin())
    };
    // Packaged builds only: development keeps the inspector and reload.
    #[cfg(windows)]
    let builder = if cfg!(debug_assertions) {
        builder
    } else {
        builder.plugin(window_chrome::browser_defaults_plugin())
    };
    let builder = app_menu::register(builder);
    let app = body_protocol::register(builder)
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            trackpad::macos::install(app.handle());
            // A second process has already forwarded actions to the live instance.
            // On a cold start its in-memory copy capability no longer exists.
            #[cfg(windows)]
            if notification_launch {
                app.handle().exit(0);
                return Ok(());
            }
            let app_data_dir = app
                .path()
                .app_data_dir()
                .map_err(|_| mailx_core::AppError::new(mailx_core::ErrorCode::StorageUnavailable));
            let resolved_storage = storage_location::resolve_current(app_data_dir);
            let storage_state = storage_location::StorageLocationState::new(&resolved_storage);
            let has_pending_migration = storage_state.has_pending_migration();
            app.manage(storage_state.clone());
            let secret_service = resolved_storage.secret_service;
            // While a one-time startup migration runs, keep DesktopState's
            // data_dir gated behind CoreNotReady until migration finishes so
            // settings/diagnostics/updater never touch source or target mid-copy.
            let data_dir = if has_pending_migration {
                Err(mailx_core::AppError::new(
                    mailx_core::ErrorCode::CoreNotReady,
                ))
            } else {
                resolved_storage.data_dir
            };
            let secrets = secret_store::system_store(secret_service);
            // Sync and write-back events only hint the UI to refetch or
            // tell the user something; a lost one is harmless. The events
            // that can change an inbox's unread count also refresh the app
            // icon badge (local deletions and their undo have no core event;
            // their commands refresh it themselves).
            let handle = app.handle().clone();
            let settings_handle = app.handle().clone();
            let notification_accounts = Arc::new(notifications::AccountNotifications::default());
            notifications::setup(app.handle(), notification_accounts.clone());
            let badge_sync = badge::SyncUpdates::default();
            let events: mailx_core::Events =
                Arc::new(move |event: &mailx_core::CoreEvent| match event {
                    mailx_core::CoreEvent::Sync(sync_state) => {
                        if badge_sync.needs_refresh(sync_state) {
                            badge::refresh(&handle);
                            tray::reconcile_flashing(&handle);
                        }
                        let _ = handle.emit_to(
                            EventTarget::webview_window(window_chrome::MAIN_WINDOW),
                            event.wire_name(),
                            sync_state,
                        );
                    }
                    mailx_core::CoreEvent::FlagWriteBack(written) => {
                        badge::refresh(&handle);
                        let _ = handle.emit_to(
                            EventTarget::webview_window(window_chrome::MAIN_WINDOW),
                            event.wire_name(),
                            written,
                        );
                    }
                    mailx_core::CoreEvent::MailStateChanged(change) => {
                        badge::refresh(&handle);
                        tray::reconcile_flashing(&handle);
                        let _ = handle.emit_to(
                            EventTarget::webview_window(window_chrome::MAIN_WINDOW),
                            event.wire_name(),
                            change,
                        );
                    }
                    mailx_core::CoreEvent::Deletions(deleted) => {
                        badge::refresh(&handle);
                        tray::reconcile_flashing(&handle);
                        let _ = handle.emit_to(
                            EventTarget::webview_window(window_chrome::MAIN_WINDOW),
                            event.wire_name(),
                            deleted,
                        );
                    }
                    mailx_core::CoreEvent::Moves(moved) => {
                        badge::refresh(&handle);
                        tray::reconcile_flashing(&handle);
                        let _ = handle.emit_to(
                            EventTarget::webview_window(window_chrome::MAIN_WINDOW),
                            event.wire_name(),
                            moved,
                        );
                    }
                    mailx_core::CoreEvent::Previews(previews) => {
                        let _ = handle.emit_to(
                            EventTarget::webview_window(window_chrome::MAIN_WINDOW),
                            event.wire_name(),
                            previews,
                        );
                    }
                    mailx_core::CoreEvent::BodyDownloadProgress(progress) => {
                        let _ = handle.emit_to(
                            EventTarget::webview_window(window_chrome::MAIN_WINDOW),
                            event.wire_name(),
                            progress,
                        );
                    }
                    mailx_core::CoreEvent::SentCopies(changed) => {
                        let _ = handle.emit_to(
                            EventTarget::webview_window(window_chrome::MAIN_WINDOW),
                            event.wire_name(),
                            changed,
                        );
                    }
                    mailx_core::CoreEvent::Outbox(change) => {
                        compose::emit_outbox(&handle, event.wire_name(), change);
                        let app = settings_handle.clone();
                        let outbox_id = change.outbox_id.clone();
                        notifications::send_result(
                            &handle,
                            change.clone(),
                            notification_accounts.clone(),
                            move || {
                                let state = app.try_state::<state::DesktopState>()?;
                                let (settings, locale) = state.notification_settings()?;
                                // The subject is read only to show it, and only
                                // when previews are on.
                                let subject = settings
                                    .show_preview
                                    .then(|| state.core().ok()?.outbox_read(&outbox_id).ok())
                                    .flatten()
                                    .map(|item| item.subject);
                                Some((settings, subject, locale))
                            },
                        );
                    }
                    mailx_core::CoreEvent::AccountRemoved(removed) => {
                        badge::refresh(&handle);
                        badge_sync.retire(&removed.account_id);
                        tray::retire_account(&handle, &removed.account_id);
                        notification_accounts.retire(&removed.account_id);
                        notifications::retire_codes(&handle, &removed.account_id);
                        notifications::retire_open_targets(&handle, &removed.account_id);
                        verification_codes::retire(&handle, &removed.account_id);
                        if let Some(protocol) =
                            handle.try_state::<std::sync::Arc<body_protocol::BodyProtocol>>()
                        {
                            protocol.revoke_account(&removed.account_id);
                        }
                        compose::emit_account_removed(&handle, event.wire_name(), removed);
                    }
                    mailx_core::CoreEvent::DraftChanged(change) => {
                        compose::emit_draft(&handle, event.wire_name(), change);
                    }
                    mailx_core::CoreEvent::NewMail(mail) => {
                        badge::refresh(&handle);
                        tray::new_mail(&handle, mail);
                        notifications::new_mail(
                            &handle,
                            mail.clone(),
                            notification_accounts.clone(),
                        );
                    }
                    mailx_core::CoreEvent::SnoozeDue(due) => {
                        badge::refresh(&handle);
                        let _ = handle.emit_to(
                            EventTarget::webview_window(window_chrome::MAIN_WINDOW),
                            event.wire_name(),
                            due,
                        );
                        notifications::snooze_due(
                            &handle,
                            due.clone(),
                            notification_accounts.clone(),
                        );
                    }
                    mailx_core::CoreEvent::RemindersDue(due) => {
                        badge::refresh(&handle);
                        tray::reminders_due(&handle, due);
                        let _ = handle.emit_to(
                            EventTarget::webview_window(window_chrome::MAIN_WINDOW),
                            event.wire_name(),
                            due,
                        );
                        notifications::reminders_due(
                            &handle,
                            due.clone(),
                            notification_accounts.clone(),
                        );
                    }
                    // Run state, text, tools and confirmation requests; the
                    // main window is the only one that can answer them. A
                    // compose run's events go only to the window that has its
                    // draft: its composer window, else the main window's
                    // inline composer.
                    mailx_core::CoreEvent::Assistant(assistant_event) => {
                        let target = assistant_event
                            .draft_id
                            .as_deref()
                            .and_then(window_access::parse_draft_id)
                            .map(|id| window_access::composer_label(&id))
                            .filter(|label| handle.get_webview_window(label).is_some())
                            .unwrap_or_else(|| window_chrome::MAIN_WINDOW.to_owned());
                        let _ = handle.emit_to(
                            EventTarget::webview_window(target),
                            event.wire_name(),
                            assistant_event,
                        );
                    }
                    // Saved conversations changed; the history list refetches.
                    mailx_core::CoreEvent::AssistantConversationsChanged(changed) => {
                        let _ = handle.emit_to(
                            EventTarget::webview_window(window_chrome::MAIN_WINDOW),
                            event.wire_name(),
                            changed,
                        );
                    }
                    mailx_core::CoreEvent::Backfill(tasks) => {
                        let _ = handle.emit_to(
                            EventTarget::webview_window(window_chrome::MAIN_WINDOW),
                            event.wire_name(),
                            tasks,
                        );
                    }
                    mailx_core::CoreEvent::OfflineDownload(progress) => {
                        let _ = handle.emit_to(
                            EventTarget::webview_window(window_chrome::MAIN_WINDOW),
                            event.wire_name(),
                            progress,
                        );
                    }
                    mailx_core::CoreEvent::FolderTransfer(progress) => {
                        let _ = handle.emit_to(
                            EventTarget::webview_window(window_chrome::MAIN_WINDOW),
                            event.wire_name(),
                            progress,
                        );
                    }
                    mailx_core::CoreEvent::E2eeSync(changed) => {
                        let _ = handle.emit_to(
                            EventTarget::webview_window(window_chrome::MAIN_WINDOW),
                            event.wire_name(),
                            changed,
                        );
                        if let Some(revision) = changed.settings_revision {
                            let _ = handle.emit(
                                "mailx://settings-changed",
                                mailx_core::SettingsChanged { revision },
                            );
                            let icon_app = handle.clone();
                            tauri::async_runtime::spawn(async move {
                                app_icon::refresh_from_store(&icon_app).await;
                            });
                        }
                    }
                });
            let late_diagnostics: LateDiagnostics = Arc::new(Mutex::new(None));
            if let Ok(path) = &data_dir {
                let diagnostics = diagnostics::Diagnostics::start(path);
                let sink = diagnostics.sink();
                sink(mailx_core::diagnostics::DiagnosticEvent::Startup);
                diagnostics::record_panics(sink.clone());
                if let Ok(mut slot) = late_diagnostics.lock() {
                    *slot = Some(sink);
                }
                app.manage(diagnostics);
            }
            let events: mailx_core::Events = Arc::new(DesktopEvents {
                ui: events,
                handle: Some(app.handle().clone()),
                diagnostics: late_diagnostics.clone(),
            });
            let state = state::DesktopState::new(data_dir, secrets, events);
            state.attach_startup_context(app.handle().clone(), storage_state, late_diagnostics);
            app.manage(state.clone());
            action_items::cleanup_stale_ics_temp_files(app.handle());
            app.manage(app_icon::AppIconState::default());
            app.manage(compose::Lifecycle::default());
            compose::load_window_state(app.handle());
            app.manage(compose_files::DroppedFiles::default());
            app.manage(lifecycle::LifecycleState::default());
            app.manage(tray::TrayState::default());
            app.manage(updater::UpdaterState::default());
            app.manage(autostart::AutostartState::new(app.handle()));
            #[cfg(windows)]
            default_mail::repair_stale_registration_in_background();
            #[cfg(target_os = "linux")]
            default_mail::refresh_appimage_entry_in_background(app.handle());
            if !has_pending_migration {
                updater::start_scheduler(app.handle());
            }
            // Prepare the data directory before exposing business commands;
            // the task itself runs on Tauri's blocking pool.
            // Registered before initialization so the ready hook fires; the
            // single-instance plugin has already let this process live.
            mcp::setup(app.handle(), &state);
            auto_copy::setup(app.handle(), &state);
            badge::setup(app.handle());
            mailto::setup(app.handle(), &state);
            let tray_app = app.handle().clone();
            state.add_ready_hook(move || tray::refresh(&tray_app));
            state.start_initialization();
            attachment_storage::schedule(app.handle());
            notifications::on_click(app.handle());
            let login_launch = autostart::is_login_launch(std::env::args());
            let cold_mailto_hide =
                !has_pending_migration && mailto::can_start_hidden_for_mailto(std::env::args());
            if !login_launch || autostart::user_activated(app.handle()) {
                if cold_mailto_hide {
                    app.state::<mailto::MailtoQueue>().mark_started_hidden();
                }
                window_chrome::create_main_window(app.handle(), !cold_mailto_hide)?;
            } else {
                lifecycle::set_login_startup_deferred(app.handle());
            }
            lifecycle::setup(app.handle());
            app_icon::setup(app.handle());
            if login_launch {
                autostart::prepare_startup(app.handle());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_get_startup_status,
            commands::app_retry_startup,
            lifecycle::app_get_lifecycle,
            lifecycle::app_resolve_close,
            lifecycle::app_quit,
            lifecycle::app_cancel_quit,
            lifecycle::app_confirm_quit,
            lifecycle::app_confirm_background_release,
            lifecycle::app_cancel_background_release,
            lifecycle::app_desktop_ready,
            autostart::autostart_get,
            autostart::autostart_set,
            default_mail::default_mail_get,
            default_mail::default_mail_set,
            storage_location::storage_get_location,
            storage_location::storage_pick_directory,
            storage_location::storage_apply_location,
            storage_location::storage_cancel_migration,
            storage_location::storage_restore_default,
            storage_location::storage_cleanup_previous,
            storage_location::storage_reveal_directory,
            storage_location::storage_repair_database,
            commands::accounts_list,
            commands::accounts_get,
            commands::accounts_create,
            commands::accounts_remove,
            commands::accounts_update_connection,
            commands::accounts_update_profile,
            commands::accounts_set_icon,
            commands::accounts_get_icon,
            commands::accounts_update_route,
            commands::accounts_oauth_reauthorize,
            commands::accounts_oauth_begin,
            commands::accounts_oauth_finish,
            commands::accounts_oauth_confirm_mailbox,
            commands::accounts_oauth_create,
            commands::accounts_oauth_reauthorize_finish,
            commands::accounts_oauth_cancel,
            commands::accounts_verify_connection,
            commands::accounts_cancel_verification,
            commands::accounts_verify_draft_connection,
            commands::accounts_discover_ews_settings,
            commands::accounts_oauth_token_verify,
            commands::accounts_oauth_token_create,
            commands::accounts_oauth_token_reauthorize,
            commands::accounts_cancel_draft_verification,
            commands::accounts_open_provider_help,
            commands::folders_list,
            commands::folders_create,
            commands::folders_rename,
            commands::folders_delete,
            commands::folders_empty,
            commands::folders_role_overrides_get,
            commands::folders_role_overrides_set,
            commands::folders_preferences_set,
            commands::folders_offline_status,
            commands::folders_offline_estimate,
            commands::folders_offline_download,
            commands::folders_offline_retry,
            commands::folders_offline_clear,
            commands::folders_offline_clear_all,
            commands::folders_offline_storage,
            commands::folders_export_mbox,
            commands::folders_backup_to_local,
            commands::folders_transfer_cancel,
            commands::folders_pinned_reorder,
            commands::folders_reorder,
            commands::folders_order_reset,
            commands::folders_create_local,
            commands::folders_rename_local,
            commands::folders_delete_local,
            commands::local_import,
            commands::local_import_undo,
            commands::local_export_message,
            commands::local_export_folder,
            commands::emails_list,
            commands::emails_save_to_local,
            commands::emails_overview,
            commands::emails_get,
            commands::emails_get_conversation,
            commands::emails_header_insights,
            commands::emails_fetch_body,
            verification_codes::emails_verification_code_status,
            verification_codes::emails_copy_verification_code,
            verification_codes::emails_undo_verification_code_delete,
            commands::emails_request_previews,
            commands::emails_warm_body_session,
            commands::emails_prepare_body,
            print::emails_print,
            commands::emails_image_status,
            commands::emails_retry_images,
            commands::emails_release_body,
            commands::emails_body_delivered,
            commands::emails_body_subresource_status,
            commands::emails_body_links,
            commands::links_request,
            commands::links_open,
            commands::links_copy,
            commands::links_open_context,
            commands::links_kind,
            commands::links_open_external,
            commands::sync_states,
            commands::sync_refresh,
            commands::sync_backfill_tasks,
            commands::sync_load_older_folder,
            commands::sync_control_backfill,
            commands::sync_focus_folder,
            commands::sync_network_online,
            commands::emails_set_flag,
            commands::emails_delete,
            commands::emails_undo_delete,
            commands::emails_move,
            commands::emails_undo_move,
            commands::emails_move_batches,
            commands::emails_move_details,
            commands::emails_claim_move_notice,
            commands::emails_recheck_move,
            commands::emails_save_move_original,
            commands::emails_discard_move_flag,
            commands::emails_clear_move_pin,
            commands::emails_archive,
            commands::emails_archive_category,
            commands::emails_migrate_local_archives,
            commands::emails_unarchive,
            commands::emails_set_flags,
            commands::emails_mark_scope_read,
            commands::emails_select,
            commands::subscriptions_list,
            commands::subscriptions_unsubscribe_one_click,
            commands::subscriptions_set_state,
            commands::subscriptions_cleanup,
            commands::emails_set_tags,
            commands::emails_set_category,
            commands::emails_restore_category,
            commands::categories_list,
            commands::categories_create,
            commands::categories_update,
            commands::categories_delete,
            commands::categories_reorder,
            commands::tags_list,
            commands::tags_create,
            commands::tags_update,
            commands::tags_delete,
            commands::tags_reorder,
            commands::rules_list,
            commands::rules_upsert,
            commands::rules_delete,
            commands::rules_reorder,
            commands::rules_preview,
            commands::rules_run,
            commands::rules_ai_draft,
            commands::contacts_list,
            commands::contacts_upsert,
            commands::contacts_delete,
            commands::contacts_list_groups,
            commands::contacts_upsert_group,
            commands::contacts_delete_group,
            commands::contacts_list_collected,
            commands::contacts_list_suppressions,
            commands::contacts_set_suppression,
            commands::contacts_import_vcard,
            commands::contacts_export_vcard,
            commands::contacts_save_vcard_file,
            commands::contacts_merge,
            commands::contacts_import_csv,
            commands::contacts_export_csv,
            commands::contacts_save_csv_file,
            commands::contacts_list_stats,
            commands::contacts_list_attachments,
            commands::contacts_list_org_peers,
            commands::contacts_email_context,
            commands::contacts_extract_signature,
            commands::contacts_ai_extract_signature,
            commands::contacts_set_auto_save_preference,
            commands::contacts_list_aggregations,
            commands::contacts_set_aggregation,
            commands::contacts_rename_aggregation,
            commands::contacts_inspect_aggregation,
            commands::contacts_list_sender_rules,
            commands::contacts_set_sender_rule,
            commands::contacts_suggest,
            commands::emails_undo_archive,
            commands::emails_set_aside,
            commands::emails_unset_aside,
            commands::emails_undo_set_aside,
            commands::emails_snooze,
            commands::emails_unsnooze,
            commands::emails_undo_snooze,
            commands::emails_acknowledge_snooze,
            commands::emails_watch_reply,
            commands::emails_unwatch_reply,
            commands::emails_undo_watch_reply,
            commands::reminders_list,
            commands::reminders_dismiss,
            commands::reminders_snooze,
            commands::emails_set_reply_dismissed,
            commands::attachments_save,
            commands::attachments_reveal,
            commands::attachments_open,
            commands::attachments_copy,
            commands::attachments_preview_image,
            commands::emails_preview_body_image,
            commands::emails_hydrate_body_image,
            commands::emails_copy_body_image,
            commands::emails_save_body_image,
            commands::emails_copy_body_image_url,
            commands::clipboard_write_text,
            commands::avatars_get,
            commands::image_cache_clear,
            commands::translation_status,
            commands::translation_translate,
            commands::translation_cancel,
            commands::translation_clear,
            commands::translation_clear_all,
            commands::translation_cache_stats,
            commands::translation_keys,
            commands::translation_set_key,
            commands::translation_remove_key,
            commands::translation_proxy_password,
            commands::translation_set_proxy_password,
            commands::translation_remove_proxy_password,
            commands::translation_test,
            commands::ai_state,
            commands::ai_save_connection,
            commands::ai_remove_connection,
            commands::ai_save_model,
            commands::ai_remove_model,
            commands::ai_set_default_model,
            commands::ai_set_translation_model,
            commands::ai_set_route,
            commands::ai_set_proxy_password,
            commands::ai_remove_proxy_password,
            commands::ai_catalog,
            commands::ai_list_models,
            commands::ai_test,
            commands::ai_provider_icon,
            assistant::assistant_start,
            assistant::assistant_cancel,
            assistant::assistant_snapshot,
            assistant::assistant_respond,
            assistant::assistant_grant_consent,
            assistant::assistant_revoke_consent,
            assistant::assistant_list_conversations,
            assistant::assistant_get_conversation,
            assistant::assistant_delete_conversation,
            assistant::assistant_clear_conversations,
            assistant::assistant_email_summary,
            assistant::assistant_clear_email_summaries,
            action_items::assistant_email_action_items,
            action_items::mail_get_calendar_items,
            action_items::mail_format_action_item_text,
            action_items::mail_list_document_actions,
            action_items::mail_set_action_item_status,
            diagnostics::diagnostics_report_ui_failure,
            diagnostics::diagnostics_overview,
            diagnostics::diagnostics_export,
            action_items::mail_open_action_item_calendar,
            action_items::mail_save_action_item_ics,
            action_items::mail_copy_action_item_text,
            action_items::mail_action_item_capabilities,
            action_items::mail_add_action_item_native,
            action_items::mail_open_calendar_privacy_settings,
            compose_assist::compose_assist_state,
            compose_assist::compose_assist_grant_consent,
            compose_assist::compose_assist_start,
            compose_assist::compose_assist_cancel,
            compose_assist::compose_assist_snapshot,
            commands::settings_get,
            commands::settings_update,
            commands::network_proxy_password,
            commands::network_set_proxy_password,
            commands::network_remove_proxy_password,
            commands::network_test_route,
            commands::settings_list_system_fonts,
            commands::settings_pick_download_directory,
            commands::settings_clear_download_directory,
            commands::notifications_test,
            commands::notifications_preview_sound,
            commands::window_get_chrome,
            commands::window_perform,
            commands::window_set_theme,
            app_menu::app_menu_update,
            app_menu::app_menu_windows,
            app_menu::app_menu_focus_window,
            app_menu::app_menu_main_action,
            compose::drafts_create,
            compose::drafts_create_from,
            compose::drafts_list,
            compose::drafts_get,
            compose::drafts_prepare_body,
            compose::drafts_update,
            compose_files::attachments_add,
            compose_files::attachments_add_dropped,
            compose_files::attachments_add_clipboard,
            compose_files::attachments_add_bytes,
            compose_files::attachments_remove,
            compose_files::attachments_policy,
            compose_files::inline_images_add,
            compose_files::inline_images_add_bytes,
            compose_files::inline_image_preview,
            identities::identities_list,
            identities::identities_save,
            identities::identities_save_smtp,
            identities::identities_remove_smtp,
            identities::identities_verify_smtp,
            identities::identities_save_primary,
            identities::identities_suggestions,
            identities::identities_dismiss_suggestion,
            identities::identities_delete,
            identities::identities_set_default,
            commands::openpgp_state,
            commands::openpgp_preview_import,
            commands::openpgp_import,
            commands::openpgp_delete_key,
            commands::openpgp_export_public_key,
            commands::openpgp_set_sender_key,
            commands::openpgp_decrypt_message,
            commands::openpgp_generate_key,
            commands::openpgp_set_expiry,
            commands::openpgp_revoke_key,
            commands::openpgp_set_sender_defaults,
            commands::openpgp_lookup_key,
            openpgp::openpgp_prepare_body,
            commands::openpgp_compose_status,
            signatures::signatures_list,
            signatures::signatures_save,
            signatures::signatures_delete,
            signatures::signatures_set_default,
            signatures::signatures_set_account_default,
            signatures::signatures_add_image,
            signatures::signatures_add_image_bytes,
            signatures::signatures_image_preview,
            signatures::drafts_apply_signature,
            templates::templates_list,
            templates::templates_save,
            templates::templates_save_from_draft,
            templates::templates_delete,
            templates::templates_set_default,
            templates::templates_set_account_default,
            templates::templates_image_preview,
            templates::templates_add_attachments,
            templates::drafts_apply_template,
            compose::drafts_delete,
            compose::outbox_queue_send,
            compose::outbox_list,
            compose::outbox_get,
            compose::outbox_cancel,
            compose::outbox_delete_failed,
            compose::outbox_delete,
            compose::outbox_send_now,
            compose::outbox_retry_now,
            compose::outbox_retry_sent_copy,
            compose::outbox_resolve_unknown,
            compose::outbox_remove_local_copy,
            compose::composer_open,
            compose::composer_focus,
            compose::composer_set_inline,
            compose::composer_close,
            compose::composer_cancel_close,
            updater::updater_get_state,
            updater::updater_acknowledge_installed,
            updater::updater_check,
            updater::updater_download,
            updater::updater_cancel,
            updater::updater_restart,
            mcp::mcp_get_status,
            mcp::mcp_set_enabled,
            mcp::mcp_set_allow_trash,
            mcp::mcp_set_read_html,
            mcp::mcp_set_max_connections,
            mcp::mcp_set_excluded_accounts,
            mcp::mcp_get_activity,
            mcp::mcp_client_config,
            mcp_clients::mcp_agents,
            mcp_clients::mcp_agent_setup,
            mcp_clients::mcp_agent_remove,
            mcp_clients::mcp_diagnose,
            commands::e2ee_sync_status,
            commands::e2ee_sync_save_config,
            commands::e2ee_sync_test_connection,
            commands::e2ee_sync_setup_or_unlock,
            commands::e2ee_sync_run_now,
            commands::e2ee_sync_restore_from_remote,
            commands::e2ee_sync_lock,
            commands::e2ee_sync_disconnect,
            commands::e2ee_sync_change_passphrase,
            commands::e2ee_sync_recovery_key,
            commands::e2ee_sync_reset_passphrase,
            commands::e2ee_sync_clear_remote_secrets,
            commands::e2ee_backup_export,
            commands::e2ee_backup_pick,
            commands::e2ee_backup_preview,
            commands::e2ee_backup_import,
        ])
        .build(tauri::generate_context!())
        .expect("failed to build the MailX desktop host");
    #[cfg(target_os = "macos")]
    let app = {
        let mut app = app;
        let policy = if autostart::is_login_launch(std::env::args()) {
            tauri::ActivationPolicy::Accessory
        } else {
            tauri::ActivationPolicy::Regular
        };
        app.set_activation_policy(policy);
        app
    };
    app.run(|_app, _event| {
        // Explicit quit bypasses the main-window close preference and waits
        // for UI persistence and active sending before committing exit.
        if let tauri::RunEvent::ExitRequested { api, code, .. } = &_event
            && !compose::is_exiting(_app)
        {
            api.prevent_exit();
            // Destroying the last window on purpose (releasing the UI to
            // background) emits ExitRequested with `code: None`; keep the
            // Rust core alive instead of quitting the application.
            if !(code.is_none() && lifecycle::take_expected_window_empty_exit(_app)) {
                compose::request_quit(_app);
            }
        }
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Opened { urls } = &_event {
            let mailtos = urls
                .iter()
                .filter(|url| url.scheme().eq_ignore_ascii_case("mailto"))
                .map(|url| url.as_str().to_owned())
                .collect::<Vec<_>>();
            if !mailtos.is_empty() {
                mailto::enqueue_or_dispatch(_app, mailtos);
            }
        }
        #[cfg(target_os = "macos")]
        if matches!(_event, tauri::RunEvent::Reopen { .. })
            && compose::handle_reopen_during_quit(_app, &[])
                != compose::ReopenOutcome::RelaunchArmed
        {
            window_chrome::focus_main_window(_app);
        }
        // Every window is gone and every composer has saved: install a
        // downloaded update now, and relaunch when the user asked to.
        if matches!(_event, tauri::RunEvent::Exit) {
            // Close the local MCP endpoint and remove its discovery file
            // before an update installer or relaunch takes over.
            mcp::shutdown(_app);
            if compose::saved_main_state_on_quit(_app) {
                if let Some(snapshot) = compose::take_saved_main_state_snapshot(_app) {
                    window_chrome::restore_main_window_state_snapshot(_app, &snapshot);
                }
            } else {
                window_chrome::save_main_window_state(_app);
            }
            compose::flush_window_state(_app);
            // Explicitly tear down DesktopState (closing SQLite and releasing
            // `mailx.lock`) before `tauri::process::restart` calls `exit(0)`,
            // which bypasses Rust destructors on managed state.
            if let Some(state) = _app.try_state::<state::DesktopState>() {
                state.shutdown();
            }
            if let Some(logs) = _app.try_state::<diagnostics::Diagnostics>() {
                logs.shutdown();
            }
            let default_env = _app.env();
            let relaunch = compose::take_relaunch_on_exit(_app);
            let relaunch_env = relaunch
                .as_ref()
                .map(|mailtos| autostart::relaunch_environment(&default_env, mailtos));
            if storage_location::commit_exit_transition_and_should_relaunch(_app) {
                tauri::process::restart(relaunch_env.as_ref().unwrap_or(&default_env));
            }
            updater::on_exit(_app, relaunch.is_some(), relaunch_env.as_ref());
            if let Some(env) = relaunch_env {
                tauri::process::restart(&env);
            }
        }
    });
}
