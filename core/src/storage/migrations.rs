//! Embedded, ordered database migrations.
//!
//! Migration SQL is part of the binary. Once a migration has shipped, its SQL
//! and checksum are normally immutable; schema changes are added as a new
//! numbered entry. When an already-shipped migration's SQL must be rewritten
//! strictly for execution performance with identical resulting schema and data
//! semantics, its retired SHA-256 is accepted by `verify_history` so
//! already-migrated databases continue to open without re-running.

use crate::{AppError, ErrorCode};
use rusqlite::{Connection, Transaction, TransactionBehavior};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Migration {
    pub version: u32,
    pub description: &'static str,
    /// Objects that must exist once this migration is recorded. This keeps
    /// the history check from treating an unrelated table as a valid schema.
    pub required_tables: &'static [&'static str],
    pub sql: &'static str,
}

/// The production migration manifest. Keep entries ordered and append-only.
pub(crate) const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        description: "account configuration baseline",
        required_tables: &[
            "schema_migrations",
            "accounts",
            "auth_profiles",
            "mail_connections",
            "network_routes",
            "create_requests",
            "credential_journal",
        ],
        sql: include_str!("migrations/0001_account_configuration.sql"),
    },
    Migration {
        version: 2,
        description: "folder list cache",
        required_tables: &["folders"],
        sql: include_str!("migrations/0002_folders.sql"),
    },
    Migration {
        version: 3,
        description: "message header cache and folder synchronization cursors",
        required_tables: &["folder_sync_cursors", "messages"],
        sql: include_str!("migrations/0003_messages.sql"),
    },
    Migration {
        version: 4,
        description: "message body and attachment metadata cache",
        required_tables: &["message_bodies", "message_parts"],
        sql: include_str!("migrations/0004_message_bodies.sql"),
    },
    Migration {
        version: 5,
        description: "account display color",
        required_tables: &["accounts"],
        sql: include_str!("migrations/0005_account_color.sql"),
    },
    Migration {
        version: 6,
        description: "pending read and starred changes",
        required_tables: &["flag_changes"],
        sql: include_str!("migrations/0006_flag_changes.sql"),
    },
    Migration {
        version: 7,
        description: "local drafts and account sender name",
        required_tables: &["drafts"],
        sql: include_str!("migrations/0007_drafts.sql"),
    },
    Migration {
        version: 8,
        description: "send queue and local sent copies",
        required_tables: &["outbox"],
        sql: include_str!("migrations/0008_outbox.sql"),
    },
    Migration {
        version: 9,
        description: "authoritative rich-text draft body",
        required_tables: &["drafts"],
        sql: include_str!("migrations/0009_draft_body_html.sql"),
    },
    Migration {
        version: 10,
        description: "explicit image proxy DNS policy",
        required_tables: &["network_routes"],
        sql: include_str!("migrations/0010_image_proxy_dns.sql"),
    },
    Migration {
        version: 11,
        description: "recoverable local account removal",
        required_tables: &["account_removals", "removed_create_requests", "secret_gc"],
        sql: include_str!("migrations/0011_account_removal.sql"),
    },
    Migration {
        version: 12,
        description: "account provider icon preference",
        required_tables: &["accounts"],
        sql: include_str!("migrations/0012_account_provider_icon.sql"),
    },
    Migration {
        version: 13,
        description: "compose draft attachments",
        required_tables: &["draft_attachments"],
        sql: include_str!("migrations/0013_draft_attachments.sql"),
    },
    Migration {
        version: 14,
        description: "send queue snapshots stored as blobs",
        required_tables: &["outbox"],
        sql: include_str!("migrations/0014_outbox_snapshot_blob.sql"),
    },
    Migration {
        version: 15,
        description: "account SMTP size limit",
        required_tables: &["accounts"],
        sql: include_str!("migrations/0015_account_smtp_size_limit.sql"),
    },
    Migration {
        version: 16,
        description: "message list preview state",
        required_tables: &["messages"],
        sql: include_str!("migrations/0016_preview_state.sql"),
    },
    Migration {
        version: 17,
        description: "inline image content ids",
        required_tables: &["draft_attachments"],
        sql: include_str!("migrations/0017_inline_image_content_id.sql"),
    },
    Migration {
        version: 18,
        description: "outbox sent copy list fields",
        required_tables: &["outbox"],
        sql: include_str!("migrations/0018_outbox_sent_copy_list.sql"),
    },
    Migration {
        version: 19,
        description: "local full-text search index",
        required_tables: &["search_fts", "search_docs", "search_index_state"],
        sql: include_str!("migrations/0019_search_index.sql"),
    },
    Migration {
        version: 20,
        description: "scheduled message deletions",
        required_tables: &["message_deletions"],
        sql: include_str!("migrations/0020_message_deletions.sql"),
    },
    Migration {
        version: 21,
        description: "local message archive",
        required_tables: &["message_archives"],
        sql: include_str!("migrations/0021_message_archives.sql"),
    },
    Migration {
        version: 22,
        description: "draft origin",
        required_tables: &[],
        sql: include_str!("migrations/0022_draft_origin.sql"),
    },
    Migration {
        version: 23,
        description: "attachment origin for agents",
        required_tables: &["draft_attachments"],
        sql: include_str!("migrations/0023_attachment_origin.sql"),
    },
    Migration {
        version: 24,
        description: "provider-neutral sent copy identity",
        required_tables: &["messages"],
        sql: include_str!("migrations/0024_sent_copy_identity.sql"),
    },
    Migration {
        version: 25,
        description: "OAuth grant bindings and authorization-aware send admission",
        required_tables: &["auth_profiles", "oauth_client_registrations"],
        sql: include_str!("migrations/0025_oauth_bindings.sql"),
    },
    Migration {
        version: 26,
        description: "contact aggregation rules and sender lookup index",
        required_tables: &["contact_aggregations"],
        sql: include_str!("migrations/0026_contact_aggregations.sql"),
    },
    Migration {
        version: 27,
        description: "conversation threading headers and conversation identity",
        required_tables: &["messages"],
        sql: include_str!("migrations/0027_conversation_threading.sql"),
    },
    Migration {
        version: 28,
        description: "rebuild conversation identity with threading version",
        required_tables: &["messages"],
        sql: include_str!("migrations/0028_conversation_rethread.sql"),
    },
    Migration {
        version: 29,
        description: "cached message translations",
        required_tables: &["message_translations"],
        sql: include_str!("migrations/0029_message_translations.sql"),
    },
    Migration {
        version: 30,
        description: "starred unread index for the Now page overview",
        required_tables: &["messages"],
        sql: include_str!("migrations/0030_starred_unread_index.sql"),
    },
    Migration {
        version: 31,
        description: "folder sync cursor history completion",
        required_tables: &["folder_sync_cursors"],
        sql: include_str!("migrations/0031_cursor_history_complete.sql"),
    },
    Migration {
        version: 32,
        description: "assistant chat conversations",
        required_tables: &[
            "assistant_conversations",
            "assistant_conversation_accounts",
            "assistant_messages",
        ],
        sql: include_str!("migrations/0032_assistant_conversations.sql"),
    },
    Migration {
        version: 33,
        description: "sender address and name index for recipient suggestions",
        required_tables: &["messages"],
        sql: include_str!("migrations/0033_sender_name_index.sql"),
    },
    Migration {
        version: 34,
        description: "self-hosted Exchange connections and item identities",
        required_tables: &["ews_connections", "ews_items", "ews_folder_state"],
        sql: include_str!("migrations/0034_exchange_ews.sql"),
    },
    Migration {
        version: 35,
        description: "cached message summaries",
        required_tables: &["message_summaries"],
        sql: include_str!("migrations/0035_message_summaries.sql"),
    },
    Migration {
        version: 36,
        description: "unread sender index for the Now page overview",
        required_tables: &["messages"],
        sql: include_str!("migrations/0036_unread_sender_index.sql"),
    },
    Migration {
        version: 37,
        description: "account sync window and folder historical backfill state",
        required_tables: &["accounts", "folder_sync_cursors"],
        sql: include_str!("migrations/0037_history_sync.sql"),
    },
    Migration {
        version: 38,
        description: "cached message action item extractions and user states",
        required_tables: &["message_action_extractions", "message_action_states"],
        sql: include_str!("migrations/0038_action_items.sql"),
    },
    Migration {
        version: 39,
        description: "pending deletions accept a zero UIDVALIDITY generation",
        required_tables: &["message_deletions"],
        sql: include_str!("migrations/0039_zero_uid_validity.sql"),
    },
    Migration {
        version: 40,
        description: "global email signatures, signature inline images, and account defaults",
        required_tables: &["signatures", "signature_images", "account_signatures"],
        sql: include_str!("migrations/0040_signatures.sql"),
    },
    Migration {
        version: 41,
        description: "global default signature flag and account follow-default mode",
        required_tables: &["signatures", "account_signatures"],
        sql: include_str!("migrations/0041_signature_default_mode.sql"),
    },
    Migration {
        version: 42,
        description: "scheduled moves to another server folder",
        required_tables: &["message_moves"],
        sql: include_str!("migrations/0042_message_moves.sql"),
    },
    Migration {
        version: 43,
        description: "unencrypted mail connections and trusted certificates",
        required_tables: &["mail_connections"],
        sql: include_str!("migrations/0043_connection_security.sql"),
    },
    Migration {
        version: 44,
        description: "trusted certificates for self-hosted Exchange",
        required_tables: &["ews_connections"],
        sql: include_str!("migrations/0044_ews_trusted_certificate.sql"),
    },
    Migration {
        version: 45,
        description: "email templates, their files, per-kind defaults and draft template stamps",
        required_tables: &[
            "templates",
            "template_files",
            "template_defaults",
            "account_templates",
        ],
        sql: include_str!("migrations/0045_templates.sql"),
    },
    Migration {
        version: 46,
        description: "sender identities (aliases), their signatures and the draft sender address",
        required_tables: &["sender_identities", "identity_signatures"],
        sql: include_str!("migrations/0046_sender_identities.sql"),
    },
    Migration {
        version: 47,
        description: "attachments a template brought into a draft",
        required_tables: &["draft_attachments"],
        sql: include_str!("migrations/0047_template_files.sql"),
    },
    Migration {
        version: 48,
        description: "sender auto-Bcc, primary reply address and dismissed address suggestions",
        required_tables: &["sender_identities", "identity_suggestion_dismissals"],
        sql: include_str!("migrations/0048_identity_bcc_and_suggestions.sql"),
    },
    Migration {
        version: 49,
        description: "per-alias SMTP connections and credential cleanup for live accounts",
        required_tables: &["identity_smtp", "secret_gc"],
        sql: include_str!("migrations/0049_identity_smtp.sql"),
    },
    Migration {
        version: 50,
        description: "sent-copy destinations and durable IMAP writes",
        required_tables: &["accounts", "sender_identities", "outbox"],
        sql: include_str!("migrations/0050_sent_copy_targets.sql"),
    },
    Migration {
        version: 51,
        description: "freeze IMAP folder generations for sent copies",
        required_tables: &["folders", "outbox"],
        sql: include_str!("migrations/0051_sent_copy_generation.sql"),
    },
    Migration {
        version: 52,
        description: "per-address template overrides",
        required_tables: &["sender_identities", "identity_templates"],
        sql: include_str!("migrations/0052_identity_templates.sql"),
    },
    Migration {
        version: 53,
        description: "signature editor mode",
        required_tables: &["signatures"],
        sql: include_str!("migrations/0053_signature_editor_mode.sql"),
    },
    Migration {
        version: 54,
        description: "local-first ownership columns, folder sequence allocator and blob retirements",
        required_tables: &[
            "accounts",
            "folders",
            "folder_seq",
            "messages",
            "blob_retirements",
        ],
        sql: include_str!("migrations/0054_local_first_ownership.sql"),
    },
    Migration {
        version: 55,
        description: "partial index for search documents with cached bodies",
        required_tables: &["search_docs"],
        sql: include_str!("migrations/0055_search_docs_body_index.sql"),
    },
    Migration {
        version: 56,
        description: "local import batches and their messages",
        required_tables: &["import_batches", "messages"],
        sql: include_str!("migrations/0056_import_batches.sql"),
    },
    Migration {
        version: 57,
        description: "scheduled send timestamp on outbox items",
        required_tables: &["outbox"],
        sql: include_str!("migrations/0057_outbox_scheduled_at.sql"),
    },
    Migration {
        version: 58,
        description: "local-only message snoozes and due reminders",
        required_tables: &["message_snoozes"],
        sql: include_str!("migrations/0058_message_snoozes.sql"),
    },
    Migration {
        version: 59,
        description: "POP3 connections and UIDL state",
        required_tables: &["pop3_connections", "pop3_uidl_state"],
        sql: include_str!("migrations/0059_pop3.sql"),
    },
    Migration {
        version: 60,
        description: "POP3 first-sync history read marking",
        required_tables: &["pop3_connections"],
        sql: include_str!("migrations/0060_pop3_first_sync.sql"),
    },
    Migration {
        version: 61,
        description: "global sender priority and local block rules",
        required_tables: &["sender_rules"],
        sql: include_str!("migrations/0061_sender_rules.sql"),
    },
    Migration {
        version: 62,
        description: "smart mail category classification and main-list sender preferences",
        required_tables: &["sender_rules", "messages"],
        sql: include_str!("migrations/0062_mail_categories.sql"),
    },
    Migration {
        version: 63,
        description: "local mail tags and message bindings",
        required_tables: &["mail_tags", "message_tags"],
        sql: include_str!("migrations/0063_mail_tags.sql"),
    },
    Migration {
        version: 64,
        description: "list-unsubscribe header column on messages",
        required_tables: &["messages"],
        sql: include_str!("migrations/0064_list_unsubscribe.sql"),
    },
    Migration {
        version: 65,
        description: "end-to-end encrypted configuration sync metadata tables",
        required_tables: &[
            "e2ee_sync_state",
            "e2ee_sync_records",
            "e2ee_sync_passthrough",
            "e2ee_sync_pending",
            "e2ee_sync_blob_cache",
        ],
        sql: include_str!("migrations/0065_e2ee_sync.sql"),
    },
    Migration {
        version: 66,
        description: "contact aggregation sender scopes and custom display names",
        required_tables: &["contact_aggregations", "messages"],
        sql: include_str!("migrations/0066_contact_aggregation_scopes.sql"),
    },
    Migration {
        version: 67,
        description: "OpenPGP key manager",
        required_tables: &[
            "openpgp_keys",
            "openpgp_key_addresses",
            "openpgp_sender_keys",
        ],
        sql: include_str!("migrations/0067_openpgp_keys.sql"),
    },
    Migration {
        version: 68,
        description: "upgrade pre-network direct account and sync routes to inherit",
        required_tables: &["network_routes", "e2ee_sync_state"],
        sql: include_str!("migrations/0068_account_route_inherit.sql"),
    },
    Migration {
        version: 69,
        description: "Microsoft Graph connections, item mappings, and delta cursors",
        required_tables: &["graph_connections", "graph_items", "graph_folder_cursors"],
        sql: include_str!("migrations/0069_microsoft_graph.sql"),
    },
    Migration {
        version: 70,
        description: "partial message body cache",
        required_tables: &["message_bodies"],
        sql: include_str!("migrations/0070_partial_message_bodies.sql"),
    },
    Migration {
        version: 71,
        description: "per-account special folder role overrides",
        required_tables: &["folders", "account_folder_role_overrides"],
        sql: include_str!("migrations/0071_folder_role_overrides.sql"),
    },
    Migration {
        version: 72,
        description: "local sidebar folder preferences and ordering",
        required_tables: &["folders", "folder_preferences"],
        sql: include_str!("migrations/0072_folder_preferences.sql"),
    },
    Migration {
        version: 73,
        description: "local-first address books, contacts, groups, and suggestion suppressions",
        required_tables: &[
            "address_books",
            "contacts",
            "contact_emails",
            "contact_groups",
            "contact_group_members",
            "contact_suggestion_suppressions",
        ],
        sql: include_str!("migrations/0073_contacts.sql"),
    },
    Migration {
        version: 74,
        description: "per-folder offline body downloads and permanent skip marker",
        required_tables: &["folders", "folder_preferences", "messages"],
        sql: include_str!("migrations/0074_folder_offline.sql"),
    },
    Migration {
        version: 75,
        description: "trash copy progress of pending deletions",
        required_tables: &["message_deletions"],
        sql: include_str!("migrations/0075_deletion_trash_copy.sql"),
    },
    Migration {
        version: 76,
        description: "message replied and forwarded flags with server write-back",
        required_tables: &["messages", "flag_changes"],
        sql: include_str!("migrations/0076_message_response_flags.sql"),
    },
    Migration {
        version: 77,
        description: "local awaiting-reply dismissals for the Now page",
        required_tables: &["message_reply_dismissals"],
        sql: include_str!("migrations/0077_reply_dismissals.sql"),
    },
    Migration {
        version: 78,
        description: "preset recipients on email templates and template-owned draft recipients",
        required_tables: &["templates", "drafts"],
        sql: include_str!("migrations/0078_template_recipients.sql"),
    },
    Migration {
        version: 79,
        description: "retry IMAP message bodies previously rejected as too large",
        required_tables: &["accounts", "messages"],
        sql: include_str!("migrations/0079_retry_oversize_bodies.sql"),
    },
    Migration {
        version: 80,
        description: "per-contact subject aggregation mode",
        required_tables: &["contact_aggregations"],
        sql: include_str!("migrations/0080_contact_aggregation_subject.sql"),
    },
    Migration {
        version: 81,
        description: "incoming mail automation rules and per-message category override",
        required_tables: &[
            "mail_rules",
            "mail_rule_tags",
            "mail_rule_applied",
            "messages",
        ],
        sql: include_str!("migrations/0081_mail_rules.sql"),
    },
    Migration {
        version: 82,
        description: "list preview decode generation for lazy stale-base64 self-healing",
        required_tables: &["messages"],
        sql: include_str!("migrations/0082_preview_version.sql"),
    },
    Migration {
        version: 83,
        description: "conversation threading state, outbox conversation link, and draft thread detach metadata",
        required_tables: &["outbox", "drafts", "threading_state"],
        sql: include_str!("migrations/0083_conversation_threading_v2.sql"),
    },
    Migration {
        version: 84,
        description: "per-account mail sync interval override",
        required_tables: &["accounts"],
        sql: include_str!("migrations/0084_sync_interval.sql"),
    },
    Migration {
        version: 85,
        description: "background category re-derivation state for bulk sender subdomains",
        required_tables: &["category_backfill_state"],
        sql: include_str!("migrations/0085_category_backfill.sql"),
    },
    Migration {
        version: 86,
        description: "separate reply/forward default signature overrides for global, accounts, and aliases",
        required_tables: &[
            "signature_reply_default",
            "account_reply_signatures",
            "identity_reply_signatures",
        ],
        sql: include_str!("migrations/0086_signature_reply_defaults.sql"),
    },
    Migration {
        version: 87,
        description: "per-account custom icon (preset, emoji, or normalized blob image)",
        required_tables: &["accounts"],
        sql: include_str!("migrations/0087_account_custom_icon.sql"),
    },
    Migration {
        version: 88,
        description: "unified reminder notification tracking and watch-for-reply follow-up state",
        required_tables: &["message_snoozes", "message_reply_watches"],
        sql: include_str!("migrations/0088_unified_reminders_and_watch_reply.sql"),
    },
    Migration {
        version: 89,
        description: "local message set-aside parking",
        required_tables: &["message_set_aside"],
        sql: include_str!("migrations/0089_message_set_aside.sql"),
    },
    Migration {
        version: 90,
        description: "custom mail categories, per-message overrides and rule ledger",
        required_tables: &[
            "mail_categories",
            "message_category_overrides",
            "message_assigned_categories",
            "sender_rules",
            "mail_rules",
            "mail_rule_tags",
        ],
        sql: include_str!("migrations/0090_custom_mail_categories.sql"),
    },
    Migration {
        version: 91,
        description: "O(1) storage performance indexes, body_inflight and message_thread_refs",
        required_tables: &[
            "drafts",
            "outbox",
            "folder_sync_cursors",
            "blob_retirements",
            "body_inflight",
            "storage_perf_state",
            "message_thread_refs",
            "threading_state",
        ],
        sql: include_str!("migrations/0091_storage_performance_indexes.sql"),
    },
    Migration {
        version: 92,
        description: "per-contact automatic sender grouping exemptions",
        required_tables: &["contact_aggregations"],
        sql: include_str!("migrations/0092_contact_aggregation_exemptions.sql"),
    },
    Migration {
        version: 93,
        description: "per-account offline download window override",
        required_tables: &["accounts"],
        sql: include_str!("migrations/0093_account_offline_window.sql"),
    },
    Migration {
        version: 94,
        description: "mail identity, writeback recovery and verified originals",
        required_tables: &[
            "flag_changes",
            "message_moves",
            "message_deletions",
            "body_inflight",
            "flag_operation_clock",
            "message_versions",
            "message_move_batches",
            "message_move_resolutions",
            "move_recovery_copies",
            "message_provider_identities",
            "message_content_pending",
            "organization_local",
            "organization_decisions",
            "organization_repair",
            "organization_source_changes",
            "organization_unresolved",
            "label_group_versions",
            "move_content_evidence",
            "exchange_observations",
            "saved_copy_deletions",
            "unverified_deletions",
        ],
        sql: include_str!("migrations/0094_mail_identity_and_content.sql"),
    },
    Migration {
        version: 95,
        description: "Mail backup library, scheduling, original retention and reversible cleanup",
        required_tables: &[
            "mail_backup_collections",
            "mail_backup_sources",
            "mail_backup_copies",
            "mail_backup_memberships",
            "mail_backup_deliveries",
            "mail_backup_links",
            "mail_backup_parts",
            "mail_backup_search_fts",
            "mail_backup_search_docs",
            "mail_backup_blob_holds",
            "blob_retirement_cursor",
            "message_original_dates",
            "pop3_skipped_deliveries",
            "mail_backup_runs",
            "mail_backup_run_folders",
            "mail_backup_items",
            "mail_backup_scan_changes",
            "mail_backup_receipts",
            "mail_backup_index_cursor",
            "mail_backup_policies",
            "mail_backup_policy_folders",
            "mail_backup_policy_requests",
            "mail_backup_gaps",
            "mail_backup_skips",
            "mail_backup_scheduler",
            "mail_backup_limits",
            "mail_backup_summaries",
            "mail_backup_review_cursor",
            "mail_backup_search_epoch",
            "mail_backup_damaged_caches",
            "mail_backup_choices",
            "mail_backup_cleanups",
            "mail_backup_cleanup_items",
            "mail_backup_cleanup_order",
            "mail_backup_fences",
            "mail_backup_trash_links",
            "mail_backup_restore_requests",
            "mail_backup_retention",
            "mail_backup_retention_previews",
            "mail_backup_reclaims",
            "mail_backup_expiry_evidence",
            "mail_backup_move_conflicts",
            "mail_backup_restore_moves",
            "mail_backup_move_originals",
            "mail_backup_held_positions",
            "mail_backup_held_moves",
            "mail_backup_batch_stats",
            "mail_backup_batch_blobs",
        ],
        sql: include_str!("migrations/0095_mail_backup.sql"),
    },
];

pub(crate) fn checksum(sql: &str) -> String {
    format!("{:x}", Sha256::digest(sql.as_bytes()))
}

/// Non-sensitive progress snapshot reported before each pending step when
/// upgrading an existing database (`from_version > 0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MigrationProgress {
    pub from_version: u32,
    pub to_version: u32,
    pub current_version: u32,
}

/// Prepare a database using an explicit migration manifest.
///
/// The manifest is intentionally supplied as an argument so the storage tests
/// can exercise multi-step and failing migrations without changing the
/// production list. Production callers use [`MIGRATIONS`].
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn apply(db: &mut Connection, migrations: &[Migration]) -> Result<(), AppError> {
    apply_with(db, migrations, None, None)
}

/// Prepare a database using an explicit migration manifest, reporting live
/// migration diagnostics and per-step upgrade progress when upgrading an
/// existing database (`from_version > 0`).
///
/// All pending migrations run inside a single `BEGIN IMMEDIATE` transaction so
/// a failed or interrupted multi-step upgrade atomically rolls back to the
/// pre-upgrade `user_version` rather than stranding the database halfway.
pub(crate) fn apply_with(
    db: &mut Connection,
    migrations: &[Migration],
    diagnostics: Option<&crate::diagnostics::DiagnosticSink>,
    on_progress: Option<&dyn Fn(MigrationProgress)>,
) -> Result<(), AppError> {
    validate_manifest(migrations)?;

    // user_version is an SQLite integer. Reading it as u32 rejects negative
    // values and keeps all comparisons in the same domain as the manifest.
    let user_version: u32 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
    let latest = migrations
        .last()
        .map(|migration| migration.version)
        .unwrap_or(0);
    if user_version > latest {
        return Err(AppError::new(ErrorCode::StorageIncompatible));
    }

    let has_user_tables = has_user_tables(db)?;
    if user_version == 0 {
        // Only a genuinely empty SQLite file may be initialized. In
        // particular, never overwrite an unversioned user database.
        if has_user_tables {
            return Err(AppError::new(ErrorCode::StorageIncompatible));
        }
    } else {
        // A versioned database must expose a complete, verified history before
        // any new migration is attempted.
        if !has_user_tables || !history_table_exists(db)? {
            return Err(AppError::new(ErrorCode::StorageIncompatible));
        }
        verify_history(db, user_version, migrations)?;
        verify_required_schema(db, &migrations[..user_version as usize])?;
    }

    // These connection settings are part of the storage contract and are set
    // before migration work starts. The directory lock held by
    // Storage::open_with prevents another MailX process from racing this
    // change.
    // Pending schema migrations run under FULL inside one atomic transaction;
    // steady-state operation uses WAL + synchronous=NORMAL to avoid redundant
    // per-commit WAL fsyncs while irreversible external side-effect barriers
    // elevate temporarily to FULL via `with_durable_synchronous_ref` /
    // `with_durable_synchronous_mut`.
    db.pragma_update(None, "journal_mode", "WAL")?;

    let applied = user_version;
    let pending: Vec<Migration> = migrations
        .iter()
        .copied()
        .filter(|migration| migration.version > applied)
        .collect();
    if pending.is_empty() {
        db.pragma_update(None, "synchronous", "NORMAL")?;
        return Ok(());
    }

    struct RestoreNormalSync<'a> {
        db: &'a mut Connection,
        armed: bool,
    }
    impl Drop for RestoreNormalSync<'_> {
        fn drop(&mut self) {
            if self.armed && self.db.is_autocommit() {
                let _ = self.db.pragma_update(None, "synchronous", "NORMAL");
            }
        }
    }

    db.pragma_update(None, "synchronous", "FULL")?;
    let mut sync_guard = RestoreNormalSync { db, armed: true };
    if applied > 0
        && let Some(sink) = diagnostics
    {
        sink(crate::diagnostics::DiagnosticEvent::MigrationStarted {
            from_version: applied,
            to_version: latest,
        });
    }

    let started = std::time::Instant::now();
    let outcome = (|| -> Result<
        (),
        (
            u32,
            AppError,
            Option<crate::diagnostics::StorageDiagnosticCause>,
            Option<i32>,
        ),
    > {
        let first_version = pending[0].version;
        // IMMEDIATE obtains the write reservation at transaction start so every
        // pending migration's SQL body, history rows, and `user_version` commit
        // or roll back together as one atomic upgrade.
        let tx = sync_guard
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| {
                let (cause, ext) = crate::diagnostics::StorageDiagnosticCause::from_rusqlite(&err);
                (first_version, AppError::from(err), Some(cause), ext)
            })?;
        for migration in &pending {
            if applied > 0
                && let Some(report) = on_progress
            {
                report(MigrationProgress {
                    from_version: applied,
                    to_version: latest,
                    current_version: migration.version,
                });
            }
            execute_migration(&tx, *migration).map_err(|(err, cause, ext)| {
                (migration.version, err, Some(cause), ext)
            })?;
        }
        // Validate newly installed objects while rollback is still possible.
        verify_required_schema(&tx, &pending).map_err(|err| {
            let cause = crate::diagnostics::StorageDiagnosticCause::from_app_error(&err);
            (latest, err, Some(cause), None)
        })?;
        tx.commit().map_err(|err| {
            let (cause, ext) = crate::diagnostics::StorageDiagnosticCause::from_rusqlite(&err);
            (latest, AppError::from(err), Some(cause), ext)
        })
    })();

    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    match outcome {
        Ok(()) => {
            sync_guard.armed = false;
            sync_guard.db.pragma_update(None, "synchronous", "NORMAL")?;
            if applied > 0
                && let Some(sink) = diagnostics
            {
                sink(crate::diagnostics::DiagnosticEvent::MigrationFinished {
                    from_version: applied,
                    to_version: latest,
                    elapsed_ms,
                });
            }
            Ok(())
        }
        Err((failed_version, err, cause, sqlite_extended_code)) => {
            drop(sync_guard);
            if let Some(sink) = diagnostics {
                sink(crate::diagnostics::DiagnosticEvent::MigrationFailed {
                    from_version: applied,
                    to_version: latest,
                    failed_version,
                    elapsed_ms,
                    cause,
                    sqlite_extended_code,
                });
            }
            Err(err)
        }
    }
}

/// Temporarily elevates a top-level autocommit WAL connection to
/// `PRAGMA synchronous = FULL` around an irreversible external side-effect
/// barrier, restoring the previous synchronous level on drop.
///
/// Rejects calls when a transaction is already open (`!db.is_autocommit()`)
/// so a durability barrier can never silently downgrade to `NORMAL`.
pub(crate) fn with_durable_synchronous_ref<T>(
    db: &Connection,
    op: impl FnOnce(&Connection) -> Result<T, AppError>,
) -> Result<T, AppError> {
    struct DurableSyncGuardRef<'a> {
        db: &'a Connection,
        previous_synchronous: i64,
    }
    impl Drop for DurableSyncGuardRef<'_> {
        fn drop(&mut self) {
            if !self.db.is_autocommit() {
                let _ = self.db.execute_batch("ROLLBACK");
            }
            let _ = self
                .db
                .pragma_update(None, "synchronous", self.previous_synchronous);
        }
    }

    if !db.is_autocommit() {
        return Err(AppError::new(ErrorCode::Internal));
    }
    let previous_synchronous: i64 = db.pragma_query_value(None, "synchronous", |row| row.get(0))?;
    if previous_synchronous != 2 {
        db.pragma_update(None, "synchronous", "FULL")?;
    }
    let guard = DurableSyncGuardRef {
        db,
        previous_synchronous,
    };
    op(guard.db)
}

/// Mutable counterpart to [`with_durable_synchronous_ref`] for callers that
/// open a `rusqlite::Transaction` via `&mut Connection`.
pub(crate) fn with_durable_synchronous_mut<T>(
    db: &mut Connection,
    op: impl FnOnce(&mut Connection) -> Result<T, AppError>,
) -> Result<T, AppError> {
    struct DurableSyncGuardMut<'a> {
        db: &'a mut Connection,
        previous_synchronous: i64,
    }
    impl Drop for DurableSyncGuardMut<'_> {
        fn drop(&mut self) {
            if !self.db.is_autocommit() {
                let _ = self.db.execute_batch("ROLLBACK");
            }
            let _ = self
                .db
                .pragma_update(None, "synchronous", self.previous_synchronous);
        }
    }

    if !db.is_autocommit() {
        return Err(AppError::new(ErrorCode::Internal));
    }
    let previous_synchronous: i64 = db.pragma_query_value(None, "synchronous", |row| row.get(0))?;
    if previous_synchronous != 2 {
        db.pragma_update(None, "synchronous", "FULL")?;
    }
    let guard = DurableSyncGuardMut {
        db,
        previous_synchronous,
    };
    op(guard.db)
}

fn validate_manifest(migrations: &[Migration]) -> Result<(), AppError> {
    let valid = migrations.first().is_some_and(|first| first.version == 1)
        && migrations
            .iter()
            .all(|migration| !migration.description.trim().is_empty())
        && migrations
            .windows(2)
            .all(|pair| pair[1].version == pair[0].version.saturating_add(1));
    if valid {
        Ok(())
    } else {
        Err(AppError::new(ErrorCode::StorageIncompatible))
    }
}

fn has_user_tables(db: &Connection) -> Result<bool, AppError> {
    db.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM sqlite_master
            WHERE type IN ('table', 'index', 'view', 'trigger')
              AND name NOT LIKE 'sqlite_%'
        )",
        [],
        |row| row.get(0),
    )
    .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))
}

fn history_table_exists(db: &Connection) -> Result<bool, AppError> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations')",
        [],
        |row| row.get(0),
    )
    .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))
}

fn verify_required_schema(db: &Connection, migrations: &[Migration]) -> Result<(), AppError> {
    for migration in migrations {
        for table in migration.required_tables {
            let exists: bool = db
                .query_row(
                    "SELECT EXISTS(
                        SELECT 1 FROM sqlite_master
                        WHERE type = 'table' AND name = ?1
                    )",
                    [table],
                    |row| row.get(0),
                )
                .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
            if !exists {
                return Err(AppError::new(ErrorCode::StorageIncompatible));
            }
        }
        if migration.version == 94 {
            verify_mail_identity(db)?;
        }
    }
    Ok(())
}

/// History alone cannot reveal an interrupted restore that lost a trigger.
/// Resolve columns at prepare time and probe only schema metadata and the clock.
fn verify_mail_identity(db: &Connection) -> Result<(), AppError> {
    let incompatible = || AppError::new(ErrorCode::StorageIncompatible);
    db.prepare(
        "SELECT f.operation_version, v.position_version, v.content_version,
                m.method, m.step, m.attempt_id, m.position_version, m.receipt_uid,
                m.receipt_remote_id, m.receipt_change_key, d.selected_id, b.rebuilding,
                t.move_retention, s.position_version, s.content_version, s.revision,
                s.copy_id, s.target_id, s.sha256, s.size, u.message_id
         FROM flag_changes f, message_versions v, message_moves m, message_deletions d,
              body_inflight b, folders t, saved_copy_deletions s, unverified_deletions u
         LIMIT 0",
    )
    .map_err(|_| incompatible())?;
    let valid: bool = db.query_row(
        "WITH required(kind, name) AS (VALUES
                ('index','messages_by_message_id'),
                ('index','messages_by_original_message_id'),
                ('index','outbox_unreconciled_sent'),
                ('index','message_moves_target'),
                ('index','messages_unread_by_sender'),
                ('index','message_tags_by_tag'),
                ('trigger','message_position_changed'),
                ('trigger','move_execution_finished'),
                ('trigger','move_recovery_taken'),
                ('trigger','move_recovery_exclusive'),
                ('trigger','message_content_invalidated'),
                ('trigger','graph_item_changed'),
                ('trigger','graph_item_removed'),
                ('trigger','ews_item_changed'),
                ('trigger','ews_item_removed'),
                ('view','live_object_positions'),
                ('view','message_object_members'),
                ('view','message_object_links'),
                ('trigger','release_deletion_label'),
                ('view','organization_objects'),
                ('view','organization_keys'),
                ('view','confirmed_move_targets'),
                ('trigger','organization_source_changed'),
                ('view','delivery_groups'),
                ('view','label_display_links'),
                ('view','grouped_label_positions'),
                ('trigger','label_position_moving'),
                ('trigger','label_position_settled'),
                ('trigger','move_content_capture'),
                ('trigger','move_content_graph_updated'),
                ('trigger','move_content_graph_removed'),
                ('trigger','move_content_ews_updated'),
                ('trigger','move_content_ews_removed'),
                ('view','label_membership_changes'),
                ('view','label_header_barriers'),
                ('trigger','label_position_leaving'),
                ('trigger','label_position_entering'),
                ('trigger','label_position_removed'),
                ('trigger','label_position_isolated'),
                ('trigger','label_position_released'),
                ('trigger','label_position_hidden'),
                ('trigger','label_position_restored'),
                ('view','numbered_record_keys'),
                ('trigger','pin_organization_decisions'),
                ('trigger','pin_message_tags'),
                ('trigger','pin_message_category_overrides'),
                ('trigger','pin_message_assigned_categories'),
                ('trigger','pin_message_snoozes'),
                ('trigger','pin_message_reply_dismissals'),
                ('trigger','pin_message_set_aside'),
                ('trigger','pin_message_archives'),
                ('trigger','pin_message_reply_watches'),
                ('trigger','pin_mail_rule_applied'),
                ('view','label_folder_effects'),
                ('trigger','label_folder_changed'),
                ('trigger','label_folder_hiding')
         )
         SELECT EXISTS(SELECT 1 FROM flag_operation_clock WHERE id=1 AND version>=0)
            AND NOT EXISTS(SELECT kind, name FROM required EXCEPT SELECT type, name FROM sqlite_schema)",
        [], |row| row.get(0),
    ).map_err(|_| incompatible())?;
    if !valid {
        return Err(incompatible());
    }
    Ok(())
}

/// Original SHA-256 of `0076_message_response_flags.sql` shipped in v0.9.7,
/// retained so databases that already completed migration 76 on v0.9.7 pass
/// history verification after the O(N^2) Sent backfill query rewrite.
const LEGACY_0076_V0_9_7_CHECKSUM: &str =
    "3198dc801915b1a5b09df55f038ef0a82fba977a3be557c12261c5cd2b3ea1c5";

fn matches_migration_checksum(migration: Migration, saved_checksum: &str) -> bool {
    if saved_checksum == checksum(migration.sql) {
        return true;
    }
    migration.version == 76
        && MIGRATIONS
            .get(75)
            .is_some_and(|prod_76| migration.sql == prod_76.sql)
        && saved_checksum == LEGACY_0076_V0_9_7_CHECKSUM
}

fn verify_history(
    db: &Connection,
    user_version: u32,
    migrations: &[Migration],
) -> Result<(), AppError> {
    let mut statement = db
        .prepare("SELECT version, checksum FROM schema_migrations ORDER BY version")
        .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;

    let mut history = Vec::new();
    for row in rows {
        history.push(row.map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?);
    }
    if history.len() != user_version as usize {
        return Err(AppError::new(ErrorCode::StorageIncompatible));
    }

    for (index, (version, saved_checksum)) in history.iter().enumerate() {
        let expected_version = (index as u32) + 1;
        let Some(migration) = migrations.get(index) else {
            return Err(AppError::new(ErrorCode::StorageIncompatible));
        };
        if *version != i64::from(expected_version)
            || migration.version != expected_version
            || !matches_migration_checksum(*migration, saved_checksum)
        {
            return Err(AppError::new(ErrorCode::StorageIncompatible));
        }
    }
    Ok(())
}

/// Verifies that an already-opened read-only SQLite connection is a non-empty,
/// schema-compatible MailX database (`1 <= user_version <= latest`) with valid
/// migration history and required tables.
pub fn verify_existing_schema(db: &Connection) -> Result<(), AppError> {
    let user_version = verify_existing_history(db)?;
    verify_required_schema(db, &MIGRATIONS[..user_version as usize])
}

/// Clean rebuild can recover damaged tables, but must still establish which
/// schema wrote them before copying rows into a freshly initialized database.
pub(super) fn verify_existing_history(db: &Connection) -> Result<u32, AppError> {
    validate_manifest(MIGRATIONS)?;
    let user_version: u32 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
    let latest = MIGRATIONS
        .last()
        .map(|migration| migration.version)
        .unwrap_or(0);
    if user_version == 0 || user_version > latest {
        return Err(AppError::new(ErrorCode::StorageIncompatible));
    }
    if !has_user_tables(db)? || !history_table_exists(db)? {
        return Err(AppError::new(ErrorCode::StorageIncompatible));
    }
    verify_history(db, user_version, MIGRATIONS)?;
    Ok(user_version)
}

fn execute_migration(
    tx: &Transaction<'_>,
    migration: Migration,
) -> Result<
    (),
    (
        AppError,
        crate::diagnostics::StorageDiagnosticCause,
        Option<i32>,
    ),
> {
    let map_err = |err: rusqlite::Error| {
        let (cause, ext) = crate::diagnostics::StorageDiagnosticCause::from_rusqlite(&err);
        (AppError::from(err), cause, ext)
    };
    tx.execute_batch(migration.sql).map_err(map_err)?;
    tx.execute(
        "INSERT INTO schema_migrations(version, checksum) VALUES (?1, ?2)",
        (migration.version, checksum(migration.sql)),
    )
    .map_err(map_err)?;
    tx.pragma_update(None, "user_version", migration.version)
        .map_err(map_err)?;
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use rusqlite::OptionalExtension;
    use tempfile::TempDir;

    fn open_db() -> (TempDir, Connection) {
        let directory = TempDir::new().unwrap();
        let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
        (directory, db)
    }

    const V1: &str = "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, checksum TEXT NOT NULL) STRICT; CREATE TABLE one(value TEXT NOT NULL) STRICT;";
    const V2: &str = "ALTER TABLE one ADD COLUMN second TEXT;";
    const V3: &str = "CREATE TABLE three(value INTEGER NOT NULL) STRICT;";

    fn test_manifest() -> [Migration; 3] {
        [
            Migration {
                version: 1,
                description: "test baseline",
                required_tables: &["schema_migrations", "one"],
                sql: V1,
            },
            Migration {
                version: 2,
                description: "test second migration",
                required_tables: &[],
                sql: V2,
            },
            Migration {
                version: 3,
                description: "test third migration",
                required_tables: &[],
                sql: V3,
            },
        ]
    }

    #[test]
    fn new_database_runs_all_migrations_in_order() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &test_manifest()).unwrap();
        assert_eq!(
            db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
                .unwrap(),
            3
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM schema_migrations", [], |row| row
                .get::<_, u32>(0))
                .unwrap(),
            3
        );
        assert!(
            db.query_row(
                "SELECT 1 FROM pragma_table_info('one') WHERE name='second'",
                [],
                |row| row.get::<_, u32>(0),
            )
            .is_ok()
        );
        apply(&mut db, &test_manifest()).unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM schema_migrations", [], |row| row
                .get::<_, u32>(0))
                .unwrap(),
            3
        );
    }

    #[test]
    fn failing_migration_rolls_back_entire_pending_batch() {
        // Case A: fresh empty DB (0 -> [1 ok, 2 fail, 3]) rolls back cleanly to 0.
        let (_directory, mut db) = open_db();
        let fresh_manifest = [
            Migration {
                version: 1,
                description: "test baseline",
                required_tables: &["schema_migrations", "one"],
                sql: V1,
            },
            Migration {
                version: 2,
                description: "test failing migration",
                required_tables: &[],
                sql: "CREATE TABLE two(value TEXT); THIS IS INVALID;",
            },
            Migration {
                version: 3,
                description: "test third migration",
                required_tables: &[],
                sql: V3,
            },
        ];
        assert_eq!(
            apply(&mut db, &fresh_manifest).unwrap_err().code,
            ErrorCode::StorageUnavailable
        );
        assert_eq!(
            db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
                .unwrap(),
            0
        );
        assert!(!has_user_tables(&db).unwrap());
        let synchronous: i64 = db
            .pragma_query_value(None, "synchronous", |row| row.get(0))
            .unwrap();
        assert_eq!(synchronous, 1, "synchronous must be restored to NORMAL");

        // Case B: existing v1 DB (1 -> [2 ok, 3 fail]) rolls back BOTH v2 and v3
        // so the database stays cleanly at v1 rather than stranded at v2.
        apply(&mut db, &test_manifest()[..1]).unwrap();
        let upgrade_manifest = [
            test_manifest()[0],
            test_manifest()[1],
            Migration {
                version: 3,
                description: "test failing third migration",
                required_tables: &[],
                sql: "CREATE TABLE three(value INTEGER NOT NULL) STRICT; THIS IS INVALID;",
            },
        ];
        assert_eq!(
            apply(&mut db, &upgrade_manifest).unwrap_err().code,
            ErrorCode::StorageUnavailable
        );
        assert_eq!(
            db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM schema_migrations", [], |row| row
                .get::<_, u32>(0))
                .unwrap(),
            1
        );
        assert!(
            db.query_row(
                "SELECT 1 FROM pragma_table_info('one') WHERE name='second'",
                [],
                |row| row.get::<_, u32>(0),
            )
            .optional()
            .unwrap()
            .is_none()
        );
        assert!(
            db.query_row(
                "SELECT name FROM sqlite_master WHERE name='three'",
                [],
                |row| row.get::<_, String>(0)
            )
            .optional()
            .unwrap()
            .is_none()
        );
        let synchronous: i64 = db
            .pragma_query_value(None, "synchronous", |row| row.get(0))
            .unwrap();
        assert_eq!(synchronous, 1, "synchronous must be restored to NORMAL");
    }

    #[test]
    fn apply_with_emits_migration_diagnostics_and_progress_only_on_existing_db_upgrades() {
        use crate::diagnostics::{DiagnosticEvent, DiagnosticSink};
        use std::sync::{Arc, Mutex};

        let make_recorder = || {
            let log = Arc::new(Mutex::new(Vec::<DiagnosticEvent>::new()));
            let log_clone = log.clone();
            let sink: DiagnosticSink = Arc::new(move |event| {
                log_clone.lock().unwrap().push(event);
            });
            (log, sink)
        };

        // 1. Fresh DB (0 -> 3): no MigrationStarted/MigrationFinished and no progress callback.
        let (_dir1, mut db1) = open_db();
        let (events1, sink1) = make_recorder();
        let progress1 = Mutex::new(Vec::<MigrationProgress>::new());
        apply_with(
            &mut db1,
            &test_manifest(),
            Some(&sink1),
            Some(&|p| progress1.lock().unwrap().push(p)),
        )
        .unwrap();
        assert!(events1.lock().unwrap().is_empty());
        assert!(progress1.lock().unwrap().is_empty());

        // 2. Failing fresh DB (0 -> 3 failing at 2): still records MigrationFailed.
        let (_dir2, mut db2) = open_db();
        let (events2, sink2) = make_recorder();
        let bad_fresh = [
            test_manifest()[0],
            Migration {
                version: 2,
                description: "broken step 2",
                required_tables: &[],
                sql: "THIS IS INVALID;",
            },
            test_manifest()[2],
        ];
        assert_eq!(
            apply_with(&mut db2, &bad_fresh, Some(&sink2), None)
                .unwrap_err()
                .code,
            ErrorCode::StorageUnavailable
        );
        let ev2 = events2.lock().unwrap();
        assert_eq!(ev2.len(), 1);
        assert!(matches!(
            ev2[0],
            DiagnosticEvent::MigrationFailed {
                from_version: 0,
                to_version: 3,
                failed_version: 2,
                ..
            }
        ));

        // 3. Existing v1 DB upgrade (1 -> 3): records MigrationStarted before progress callbacks,
        //    then MigrationFinished after commit.
        let (_dir3, mut db3) = open_db();
        apply(&mut db3, &test_manifest()[..1]).unwrap();
        let trace = Arc::new(Mutex::new(Vec::<String>::new()));
        let trace_sink = trace.clone();
        let sink3: DiagnosticSink = Arc::new(move |event| match event {
            DiagnosticEvent::MigrationStarted {
                from_version,
                to_version,
            } => trace_sink
                .lock()
                .unwrap()
                .push(format!("started:{from_version}->{to_version}")),
            DiagnosticEvent::MigrationFinished {
                from_version,
                to_version,
                ..
            } => trace_sink
                .lock()
                .unwrap()
                .push(format!("finished:{from_version}->{to_version}")),
            other => trace_sink.lock().unwrap().push(format!("other:{other:?}")),
        });
        let trace_progress = trace.clone();
        apply_with(
            &mut db3,
            &test_manifest(),
            Some(&sink3),
            Some(&move |p| {
                trace_progress.lock().unwrap().push(format!(
                    "progress:{}->{}@{}",
                    p.from_version, p.to_version, p.current_version
                ));
            }),
        )
        .unwrap();
        assert_eq!(
            *trace.lock().unwrap(),
            vec![
                "started:1->3",
                "progress:1->3@2",
                "progress:1->3@3",
                "finished:1->3",
            ]
        );

        // 4. Failing existing v1 DB upgrade (1 -> 3 failing at 3): emits MigrationStarted then
        //    MigrationFailed with failed_version == 3, and leaves DB at user_version == 1.
        let (_dir4, mut db4) = open_db();
        apply(&mut db4, &test_manifest()[..1]).unwrap();
        let (events4, sink4) = make_recorder();
        let bad_upgrade = [
            test_manifest()[0],
            test_manifest()[1],
            Migration {
                version: 3,
                description: "broken step 3",
                required_tables: &[],
                sql: "THIS IS INVALID;",
            },
        ];
        assert_eq!(
            apply_with(&mut db4, &bad_upgrade, Some(&sink4), None)
                .unwrap_err()
                .code,
            ErrorCode::StorageUnavailable
        );
        let ev4 = events4.lock().unwrap();
        assert_eq!(ev4.len(), 2);
        assert_eq!(
            ev4[0],
            DiagnosticEvent::MigrationStarted {
                from_version: 1,
                to_version: 3,
            }
        );
        assert!(matches!(
            ev4[1],
            DiagnosticEvent::MigrationFailed {
                from_version: 1,
                to_version: 3,
                failed_version: 3,
                ..
            }
        ));
        let version_after: u32 = db4
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version_after, 1);
    }

    #[test]
    fn history_must_be_a_verified_complete_prefix() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &test_manifest()).unwrap();
        db.execute("DELETE FROM schema_migrations WHERE version = 2", [])
            .unwrap();
        assert_eq!(
            apply(&mut db, &test_manifest()).unwrap_err().code,
            ErrorCode::StorageIncompatible
        );
    }

    #[test]
    fn zero_uid_validity_migration_keeps_pending_deletions() {
        let (_directory, mut db) = open_db();
        let before = MIGRATIONS
            .iter()
            .position(|migration| migration.version == 39)
            .unwrap();
        apply(&mut db, &MIGRATIONS[..before]).unwrap();
        // Parents are irrelevant here; only the deletion row's own checks matter.
        db.pragma_update(None, "foreign_keys", false).unwrap();
        let insert = |db: &Connection, id: &str, validity: i64| {
            db.execute(
                "INSERT INTO message_deletions (message_id, batch_id, account_id, mailbox_source_id,
                     folder_id, uid_validity, uid, permanent, due_at, created_at)
                 VALUES (?1, 'b', 'a', 's', 'f', ?2, 7, 0, 'due', 'now')",
                rusqlite::params![id, validity],
            )
        };
        insert(&db, "kept", 9).unwrap();
        assert!(insert(&db, "zero-before", 0).is_err());

        apply(&mut db, MIGRATIONS).unwrap();
        let kept: (i64, i64) = db
            .query_row(
                "SELECT uid_validity, uid FROM message_deletions WHERE message_id = 'kept'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(kept, (9, 7));
        insert(&db, "zero", 0).unwrap();
        assert!(insert(&db, "negative", -1).is_err());
        let indexes: i64 = db
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'index'
                 AND name IN ('message_deletions_account_due', 'message_deletions_batch')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(indexes, 2);
    }

    #[test]
    fn original_v1_schema_bytes_remain_compatible() {
        let (_directory, mut db) = open_db();
        let original = include_str!("schema.sql");
        db.execute_batch(original).unwrap();
        db.execute(
            "INSERT INTO schema_migrations(version, checksum) VALUES (1, ?1)",
            [checksum(original)],
        )
        .unwrap();
        db.pragma_update(None, "user_version", 1).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        // A v1 database is accepted and upgraded through every later migration.
        assert_eq!(
            db.query_row("SELECT count(*) FROM schema_migrations", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            MIGRATIONS.len() as i64
        );
    }

    #[test]
    fn unversioned_schema_objects_are_not_overwritten() {
        let (_directory, mut db) = open_db();
        db.execute_batch("CREATE VIEW existing AS SELECT 1;")
            .unwrap();
        assert_eq!(
            apply(&mut db, MIGRATIONS).unwrap_err().code,
            ErrorCode::StorageIncompatible
        );
        assert!(
            db.query_row(
                "SELECT name FROM sqlite_master WHERE name='existing'",
                [],
                |row| row.get::<_, String>(0)
            )
            .is_ok()
        );
    }

    #[test]
    fn versioned_history_requires_production_schema_tables() {
        let (_directory, mut db) = open_db();
        db.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, checksum TEXT NOT NULL) STRICT;
             CREATE TABLE unrelated(value TEXT) STRICT;
             INSERT INTO unrelated VALUES ('keep');",
        )
        .unwrap();
        db.execute(
            "INSERT INTO schema_migrations(version, checksum) VALUES (1, ?1)",
            [checksum(MIGRATIONS[0].sql)],
        )
        .unwrap();
        db.pragma_update(None, "user_version", 1).unwrap();

        assert_eq!(
            apply(&mut db, MIGRATIONS).unwrap_err().code,
            ErrorCode::StorageIncompatible
        );
        assert_eq!(
            db.query_row("SELECT value FROM unrelated", [], |row| row
                .get::<_, String>(0))
                .unwrap(),
            "keep"
        );
        assert!(
            db.query_row(
                "SELECT name FROM sqlite_master WHERE name='unrelated'",
                [],
                |row| row.get::<_, String>(0)
            )
            .is_ok()
        );
    }

    fn manifest_up_to(version: u32) -> Vec<Migration> {
        MIGRATIONS
            .iter()
            .copied()
            .filter(|migration| migration.version <= version)
            .collect()
    }

    #[test]
    fn v51_binds_existing_pending_copies_to_their_known_folder_generation() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(50)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at)
             VALUES ('a',1,'Work','me@example.org','src','t','t');
             INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,attributes,unread_count,total_count,synced_at,uid_validity)
             VALUES ('f','a','src','Filed','Filed','other',1,'[]',0,0,'t',31);
             INSERT INTO outbox(id,account_id,client_mutation_id,queue_canonical,message_id,envelope,
                subject,recipients_preview,recipient_count,state,not_before,first_queued_at,accepted_at,created_at,updated_at,
                copy_status,copy_folder_id,copy_source_id)
             VALUES ('11111111-1111-1111-1111-111111111111','a','22222222-2222-2222-2222-222222222222','{}',
                '<msg@local>','{}','','[]',1,'accepted','t','t','t','t','t','pending','f','src');",
        ).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        assert!(db.query_row(
            "SELECT copy_remote_name='Filed' AND copy_target_uid_validity=31 AND copy_status='pending'
            AND copy_attempts=0 FROM outbox",[], |r| r.get::<_,bool>(0)
        ).unwrap());
    }

    #[test]
    fn v50_preserves_earlier_sent_copies_without_scheduling_an_upload() {
        let (directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(49)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at)
             VALUES ('a',1,'Work','me@example.org','src','t','t');
             INSERT INTO sender_identities(id,account_id,address,created_at,updated_at)
             VALUES ('alias','a','alias@example.org','t','t');
             INSERT INTO outbox(id,account_id,client_mutation_id,queue_canonical,message_id,envelope,
                subject,recipients_preview,recipient_count,state,not_before,first_queued_at,accepted_at,created_at,updated_at)
             VALUES ('11111111-1111-1111-1111-111111111111','a','22222222-2222-2222-2222-222222222222','{}',
                '<msg@local>','{}','','[]',1,'accepted','t','t','t','t','t');",
        ).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        assert!(
            db.query_row(
                "SELECT state='accepted' AND copy_status='notNeeded' AND copy_attempts=0
            AND copy_source_id IS NULL AND copy_folder_id IS NULL FROM outbox",
                [],
                |r| r.get::<_, bool>(0)
            )
            .unwrap()
        );
        drop(db);
        let s = crate::storage::Storage::open(directory.path()).unwrap();
        assert!(
            s.identities_of_account("a")
                .unwrap()
                .iter()
                .all(|i| i.sent_folder.is_none())
        );
    }

    #[test]
    fn v49_preserves_pending_credential_cleanup_for_removed_accounts() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(48)).unwrap();
        db.execute_batch(
            "INSERT INTO account_removals VALUES ('old-account', 2, '[]');
             INSERT INTO secret_gc(secret_ref, account_id) VALUES ('retired-key','old-account');",
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        let key: String = db
            .query_row(
                "SELECT secret_ref FROM secret_gc WHERE account_id='old-account'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(key, "retired-key");
        db.execute(
            "INSERT INTO secret_gc(secret_ref, account_id) VALUES ('alias-key','live-account')",
            [],
        )
        .unwrap();
    }

    #[test]
    fn v48_preserves_existing_identities_with_empty_primary_settings_and_auto_bcc() {
        let (directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(46)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at)
             VALUES ('a',1,'Work','me@example.org','src','t','t');
             INSERT INTO sender_identities(id,account_id,address,is_default,created_at,updated_at)
             VALUES ('alias','a','sales@example.org',1,'t','t');
             INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at)
             VALUES ('b',1,'Team','me@team.org','src-b','t','t');
             INSERT INTO sender_identities(id,account_id,address,is_default,created_at,updated_at)
             VALUES ('pattern','b','*@team.org',1,'t','t');",
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        let bcc: String = db
            .query_row(
                "SELECT bcc FROM sender_identities WHERE id='alias' AND is_default=1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(bcc, "[]");
        let (primary_reply_to, primary_bcc): (Option<String>, String) = db
            .query_row(
                "SELECT reply_to, bcc FROM accounts WHERE id='a'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(primary_reply_to, None);
        assert_eq!(primary_bcc, "[]");
        assert!(
            db.query_row(
                "SELECT is_default AND NOT is_wildcard FROM sender_identities WHERE id='pattern'",
                [],
                |row| row.get::<_, bool>(0),
            )
            .unwrap()
        );
        db.execute(
            "INSERT INTO identity_suggestion_dismissals VALUES ('a','old@example.org','t')",
            [],
        )
        .unwrap();
        assert!(
            db.execute(
                "INSERT INTO identity_suggestion_dismissals VALUES ('a','old@example.org','later')",
                [],
            )
            .is_err()
        );
        drop(db);
        let storage = crate::storage::Storage::open(directory.path()).unwrap();
        let team = storage.identities_of_account("b").unwrap();
        let literal = crate::identities::sender_identity(&team, "*@team.org").unwrap();
        assert!(literal.is_default && !literal.is_wildcard);
        assert!(crate::identities::sender_identity(&team, "finance@team.org").is_none());
    }

    #[test]
    fn drafts_migration_applies_to_a_fresh_database() {
        let (_directory, mut db) = open_db();
        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(MIGRATIONS.last().unwrap().version, 95);
        let columns: Vec<String> = db
            .prepare("SELECT name FROM pragma_table_info('drafts')")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for column in [
            "id",
            "account_id",
            "kind",
            "revision",
            "client_mutation_id",
            "origin",
        ] {
            assert!(columns.iter().any(|name| name == column), "{column}");
        }
        assert!(
            db.query_row(
                "SELECT 1 FROM pragma_table_info('accounts') WHERE name = 'sender_name'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .is_ok()
        );
    }

    #[test]
    fn contact_aggregations_migration_adds_rules_table_and_sender_index() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(25)).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        db.execute(
            "INSERT INTO contact_aggregations(address, created_at) VALUES ('a@example.test', 't')",
            [],
        )
        .unwrap();
        assert!(
            db.execute(
                "INSERT INTO contact_aggregations(address, created_at) VALUES ('a@example.test', 't')",
                [],
            )
            .is_err(),
            "one rule per address"
        );
        let index: i64 = db
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = 'messages_by_sender'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(index, 1);
    }

    #[test]
    fn starred_unread_index_is_added_to_an_existing_database() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(29)).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        let index: i64 = db
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = 'messages_starred_unread'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(index, 1);
    }

    #[test]
    fn unread_sender_index_is_added_to_an_existing_database() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(35)).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        let index: i64 = db
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = 'messages_unread_by_sender'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(index, 1);
    }

    #[test]
    fn assistant_conversations_migration_applies_fresh_and_upgrades_from_31() {
        for upgraded in [false, true] {
            let (_directory, mut db) = open_db();
            db.pragma_update(None, "foreign_keys", true).unwrap();
            if upgraded {
                apply(&mut db, &manifest_up_to(31)).unwrap();
                let exists: i64 = db
                    .query_row(
                        "SELECT count(*) FROM sqlite_master WHERE name = 'assistant_messages'",
                        [],
                        |row| row.get(0),
                    )
                    .unwrap();
                assert_eq!(exists, 0);
            }
            apply(&mut db, MIGRATIONS).unwrap();
            db.execute(
                "INSERT INTO assistant_conversations(id, title, created_at, updated_at, message_count)
                 VALUES ('c', 'T', 't', 't', 1)",
                [],
            )
            .unwrap();
            db.execute(
                "INSERT INTO assistant_messages(conversation_id, seq, role, content, created_at)
                 VALUES ('c', 0, 'user', '{}', 't')",
                [],
            )
            .unwrap();
            db.execute(
                "INSERT INTO assistant_conversation_accounts(conversation_id, account_id)
                 VALUES ('c', 'a')",
                [],
            )
            .unwrap();
            assert!(
                db.execute(
                    "INSERT INTO assistant_messages(conversation_id, seq, role, content, created_at)
                     VALUES ('c', 1, 'robot', '{}', 't')",
                    [],
                )
                .is_err(),
                "unknown roles are refused"
            );
            assert!(
                db.execute(
                    "INSERT INTO assistant_messages(conversation_id, seq, role, content, created_at)
                     VALUES ('missing', 0, 'user', '{}', 't')",
                    [],
                )
                .is_err(),
                "a message needs its conversation"
            );
            db.execute("DELETE FROM assistant_conversations WHERE id = 'c'", [])
                .unwrap();
            for table in ["assistant_messages", "assistant_conversation_accounts"] {
                let left: i64 = db
                    .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                        row.get(0)
                    })
                    .unwrap();
                assert_eq!(left, 0, "{table} follows its conversation");
            }
        }
    }

    #[test]
    fn sender_name_index_is_added_to_an_existing_database() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(32)).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        let index: i64 = db
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = 'messages_by_sender_name'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(index, 1);
    }

    #[test]
    fn history_complete_migration_backfills_finished_uncapped_cursors() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(30)).unwrap();
        db.execute(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id,
             created_at, updated_at) VALUES ('a', 1, 'Keep', 'local@example.test', 'source', 't', 't')",
            [],
        )
        .unwrap();
        let cases = [
            ("done", 1, 0, 1),
            ("capped", 1, 1, 0),
            ("running", 0, 0, 0),
            ("running-capped", 0, 1, 0),
        ];
        for (id, done, capped, _) in cases {
            db.execute(
                "INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role,
                 selectable, attributes, unread_count, total_count, synced_at)
                 VALUES (?1, 'a', 'source', ?1, ?1, 'other', 1, '[]', 0, 0, 't')",
                [id],
            )
            .unwrap();
            db.execute(
                "INSERT INTO folder_sync_cursors(folder_id, uid_validity, window_start,
                 window_capped, backfill_done, highest_uid, updated_at)
                 VALUES (?1, 1, '2026-01-01', ?2, ?3, 5, 't')",
                rusqlite::params![id, capped, done],
            )
            .unwrap();
        }
        apply(&mut db, MIGRATIONS).unwrap();
        for (id, _, _, expected) in cases {
            let complete: i64 = db
                .query_row(
                    "SELECT history_complete FROM folder_sync_cursors WHERE folder_id = ?1",
                    [id],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(complete, expected, "{id}");
        }
        assert!(
            db.execute(
                "UPDATE folder_sync_cursors SET history_complete = 2 WHERE folder_id = 'done'",
                [],
            )
            .is_err()
        );
    }

    #[test]
    fn drafts_migration_upgrades_a_v6_database_and_keeps_its_accounts() {
        let (_directory, mut db) = open_db();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        apply(&mut db, &manifest_up_to(6)).unwrap();
        db.execute(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
             VALUES ('a', 1, 'Work', 'work@example.com', 's', 't', 't')",
            [],
        )
        .unwrap();

        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(
            db.query_row(
                "SELECT sender_name FROM accounts WHERE id = 'a'",
                [],
                |row| row.get::<_, Option<String>>(0)
            )
            .unwrap(),
            None
        );
        let insert = |id: &str, mutation: &str, kind: &str| {
            db.execute(
                "INSERT INTO drafts(id, account_id, kind, to_addresses, cc_addresses, bcc_addresses,
                 subject, body_text, created_at, updated_at, client_mutation_id, create_canonical)
                 VALUES (?1, 'a', ?3, '[]', '[]', '[]', '', '', 't', 't', ?2, '{}')",
                [id, mutation, kind],
            )
        };
        let id = |n: char| n.to_string().repeat(36);
        insert(&id('1'), &id('a'), "new").unwrap();
        // Mutation ids are unique per account; kinds and revisions are checked.
        assert!(insert(&id('2'), &id('a'), "new").is_err());
        assert!(insert(&id('3'), &id('b'), "other").is_err());
        assert!(
            db.execute("UPDATE drafts SET revision = 0", []).is_err(),
            "revision starts at 1"
        );
        assert!(
            db.execute("UPDATE accounts SET sender_name = ''", [])
                .is_err(),
            "an empty name is stored as NULL"
        );
        db.execute("DELETE FROM accounts WHERE id = 'a'", [])
            .unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM drafts", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn outbox_migration_upgrades_a_v7_database_and_enforces_its_constraints() {
        let (_directory, mut db) = open_db();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        apply(&mut db, &manifest_up_to(7)).unwrap();
        db.execute(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
             VALUES ('a', 1, 'Work', 'work@example.com', 's', 't', 't')",
            [],
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        let id = |n: char| n.to_string().repeat(36);
        let insert = |row: &str, mutation: &str, state: &str| {
            db.execute(
                "INSERT INTO outbox(id, account_id, client_mutation_id, queue_canonical, message_id,
                 mime, envelope, subject, recipients_preview, recipient_count, state, not_before,
                 first_queued_at, created_at, updated_at)
                 VALUES (?1, 'a', ?2, '{}', '<m@x>', x'00', '{}', '', '[]', 1, ?3, 't', 't', 't', 't')",
                [row, mutation, state],
            )
        };
        insert(&id('1'), &id('a'), "queued").unwrap();
        assert!(
            insert(&id('2'), &id('a'), "queued").is_err(),
            "unique per account"
        );
        assert!(
            insert(&id('3'), &id('b'), "sent").is_err(),
            "state is checked"
        );
        assert!(
            insert(&id('4'), &id('c'), "accepted").is_err(),
            "accepted needs accepted_at"
        );
        assert!(
            db.execute("UPDATE outbox SET data_started_at = 't'", [])
                .is_err(),
            "a queued item has not started its body"
        );
        db.execute("DELETE FROM accounts WHERE id = 'a'", [])
            .unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM outbox", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0,
            "the queue goes with its account"
        );
    }

    #[test]
    fn sent_copy_list_fields_are_nullable_and_the_migration_reruns() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(17)).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        for column in ["preview", "attachment_count"] {
            let notnull: i64 = db
                .query_row(
                    "SELECT \"notnull\" FROM pragma_table_info('outbox') WHERE name = ?1",
                    [column],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(notnull, 0, "{column}");
        }
    }

    #[test]
    fn rich_drafts_migration_preserves_legacy_text_and_queued_mime() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(8)).unwrap();
        db.execute(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
             VALUES ('a', 1, 'Work', 'work@example.com', 's', 't', 't')", [],
        ).unwrap();
        let draft = "d".repeat(36);
        db.execute(
            "INSERT INTO drafts(id, account_id, kind, to_addresses, cc_addresses, bcc_addresses,
             subject, body_text, created_at, updated_at, client_mutation_id, create_canonical)
             VALUES (?1, 'a', 'new', '[]', '[]', '[]', 'old', ?2, 't', 't', ?3, '{}')",
            [&draft, "<literal>\n\n第二行", &"m".repeat(36)],
        )
        .unwrap();
        let mime = b"Content-Type: text/plain; charset=utf-8\r\n\r\nlegacy snapshot\r\n";
        db.execute(
            "INSERT INTO outbox(id, draft_id, account_id, client_mutation_id, queue_canonical, message_id,
             mime, envelope, subject, recipients_preview, recipient_count, state, not_before,
             first_queued_at, created_at, updated_at)
             VALUES (?1, ?2, 'a', ?3, '{}', '<old@example.com>', ?4, '{}', 'old', '[]', 1, 'queued', 't', 't', 't', 't')",
            rusqlite::params!["q".repeat(36), draft, "n".repeat(36), mime.as_slice()],
        ).unwrap();

        apply(&mut db, MIGRATIONS).unwrap();
        let (text, html, revision): (String, Option<String>, u32) = db
            .query_row(
                "SELECT body_text, body_html, revision FROM drafts",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(text, "<literal>\n\n第二行");
        assert_eq!(html, None);
        assert_eq!(revision, 1);
        assert_eq!(
            db.query_row("SELECT mime FROM outbox", [], |row| row
                .get::<_, Vec<u8>>(0))
                .unwrap(),
            mime
        );
        assert_eq!(
            db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
                .unwrap(),
            MIGRATIONS.last().unwrap().version
        );
    }

    #[test]
    fn image_proxy_dns_migration_keeps_existing_routes_restricted() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(9)).unwrap();
        db.execute(
            "INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at) VALUES ('a',1,'Work','work@example.com','s','t','t')",
            [],
        ).unwrap();
        db.execute(
            "INSERT INTO network_routes(account_id,revision,kind,proxy_kind,host,port,dns) VALUES ('a',1,'custom','socks5','127.0.0.1',1080,'proxy')",
            [],
        ).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        let (host, allowed): (String, bool) = db
            .query_row(
                "SELECT host,image_proxy_dns FROM network_routes WHERE account_id='a'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(host, "127.0.0.1");
        assert!(!allowed);
        assert!(
            db.execute("UPDATE network_routes SET image_proxy_dns=2", [])
                .is_err()
        );
    }

    #[test]
    fn account_removal_migration_preserves_v10_accounts_and_creation_requests() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(10)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id,
             created_at, updated_at) VALUES ('a', 3, 'Keep', 'local@example.test', 'source', 't', 't');
             INSERT INTO create_requests(request_id, account_id, canonical_config)
             VALUES ('create', 'a', 'existing');",
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(
            db.query_row("SELECT revision FROM accounts WHERE id = 'a'", [], |row| {
                row.get::<_, u32>(0)
            })
            .unwrap(),
            3
        );
        assert_eq!(
            db.query_row(
                "SELECT canonical_config FROM create_requests WHERE request_id = 'create'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "existing"
        );
        for table in ["account_removals", "removed_create_requests", "secret_gc"] {
            assert_eq!(
                db.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row
                    .get::<_, u32>(0))
                    .unwrap(),
                0
            );
        }
    }

    #[test]
    fn preview_state_migration_backfills_downloaded_bodies_and_constrains_values() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(15)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id,
             created_at, updated_at) VALUES ('a', 1, 'Keep', 'local@example.test', 'source', 't', 't');
             INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role, selectable,
             attributes, unread_count, total_count, synced_at)
             VALUES ('f', 'a', 'source', 'INBOX', 'Inbox', 'inbox', 1, '[]', 0, 2, 't');",
        )
        .unwrap();
        for (id, uid, body_state) in [("downloaded", 1, "ready"), ("pending", 2, "missing")] {
            db.execute(
                "INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                 subject, from_address, to_addresses, cc_addresses, reply_to_addresses, received_at,
                 is_read, is_flagged, flags, has_attachment, remote_state, updated_at, body_state)
                 VALUES (?1, 'a', 'source', 'f', 1, ?2, 's', 'x@example.test', '[]', '[]', '[]', 't',
                 0, 0, '[]', 0, 'present', 't', ?3)",
                rusqlite::params![id, uid, body_state],
            )
            .unwrap();
        }
        apply(&mut db, MIGRATIONS).unwrap();
        let state = |id: &str| -> String {
            db.query_row(
                "SELECT preview_state FROM messages WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(state("downloaded"), "ready");
        assert_eq!(state("pending"), "missing");
    }

    #[test]
    fn provider_icon_migration_enables_existing_accounts_and_constrains_the_flag() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(11)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id,
             created_at, updated_at) VALUES ('a', 3, 'Keep', 'local@example.test', 'source', 't', 't');",
        )
        .unwrap();

        apply(&mut db, MIGRATIONS).unwrap();
        let (revision, enabled): (u32, bool) = db
            .query_row(
                "SELECT revision, use_provider_icon FROM accounts WHERE id='a'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(revision, 3);
        assert!(enabled);
        db.execute("UPDATE accounts SET use_provider_icon=0", [])
            .unwrap();
        assert!(
            db.execute("UPDATE accounts SET use_provider_icon=2", [])
                .is_err()
        );
        assert!(
            db.execute("UPDATE accounts SET use_provider_icon=NULL", [])
                .is_err()
        );
    }

    #[test]
    fn attachment_origin_upgrade_preserves_rows_order_indexes_and_cascades() {
        let (_directory, mut db) = open_db();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        apply(&mut db, &manifest_up_to(22)).unwrap();
        let draft = "d".repeat(36);
        db.execute_batch(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
             VALUES ('a', 1, 'Work', 'work@example.invalid', 'source', 't', 't');",
        )
        .unwrap();
        db.execute(
            "INSERT INTO drafts(id, account_id, kind, to_addresses, cc_addresses, bcc_addresses,
             subject, body_text, body_html, created_at, updated_at, client_mutation_id, create_canonical)
             VALUES (?1, 'a', 'new', '[]', '[]', '[]', 'Test', '', '', 't', 't', ?2, '{}')",
            [&draft, &"m".repeat(36)],
        )
        .unwrap();
        let old_rows = [
            (5_i64, "user", 0, None),
            (8, "forwarded", 1, Some("inline@test")),
        ];
        for (rowid, origin, inline, cid) in old_rows {
            db.execute(
                "INSERT INTO draft_attachments
                 (rowid, draft_id, id, file_name, media_type, size, blob_hash, inline, content_id, origin, created_at)
                 VALUES (?1, ?2, ?3, ?4, 'text/plain', 9, ?5, ?6, ?7, ?8, 'created')",
                rusqlite::params![rowid, draft, rowid.to_string().repeat(36), format!("{rowid}.txt"), "b".repeat(64), inline, cid, origin],
            )
            .unwrap();
        }
        let snapshot = |db: &Connection| {
            db.prepare("SELECT json_array(rowid, draft_id, id, file_name, media_type, size, blob_hash, inline, content_id, origin, created_at)
                        FROM draft_attachments ORDER BY rowid")
                .unwrap()
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        let before = snapshot(&db);
        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(snapshot(&db), before);
        for (index, origin) in ["mcp", "ai"].into_iter().enumerate() {
            db.execute(
                "INSERT INTO draft_attachments(draft_id, id, file_name, media_type, size, blob_hash, origin, created_at)
                 VALUES (?1, ?2, 'new.txt', 'text/plain', 1, ?3, ?4, 't')",
                rusqlite::params![draft, char::from(b'x' + index as u8).to_string().repeat(36), "c".repeat(64), origin],
            ).unwrap();
        }
        assert!(
            db.execute("UPDATE draft_attachments SET origin = 'untrusted'", [])
                .is_err()
        );
        assert!(
            db.execute("UPDATE draft_attachments SET draft_id = 'missing'", [])
                .is_err()
        );
        assert!(db.execute("UPDATE draft_attachments SET inline = 1, content_id = 'inline@test' WHERE origin = 'mcp'", []).is_err());
        for name in [
            "draft_attachments_by_blob",
            "draft_attachments_inline_content_id",
        ] {
            assert!(
                db.query_row(
                    "SELECT 1 FROM sqlite_master WHERE type='index' AND name=?1",
                    [name],
                    |row| row.get::<_, i64>(0)
                )
                .is_ok()
            );
        }
        db.execute("DELETE FROM drafts WHERE id = ?1", [&draft])
            .unwrap();
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM draft_attachments", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn sent_identity_upgrade_preserves_v23_mail_and_marks_headers_for_refresh() {
        let (_directory, mut db) = open_db();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        apply(&mut db, &manifest_up_to(23)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
             VALUES ('a', 1, 'Work', 'work@example.invalid', 'source', 't', 't');
             INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role, selectable,
               attributes, unread_count, total_count, synced_at)
             VALUES ('f', 'a', 'source', 'Sent', 'Sent', 'sent', 1, '[]', 0, 1, 't');
             INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
               message_id_header, subject, from_address, to_addresses, cc_addresses, reply_to_addresses,
               received_at, is_read, is_flagged, flags, has_attachment, remote_state, updated_at, body_state, preview)
             VALUES ('m', 'a', 'source', 'f', 7, 42, 'server@example.invalid', 'Saved', 'work@example.invalid',
               '[]', '[]', '[]', 't', 1, 1, '[]', 0, 'present', 't', 'ready', 'preview');
             INSERT INTO message_bodies(message_id, raw_sha256, raw_size, plain_text, sanitizer_version,
               links, remote_images_blocked, truncated, fetched_at)
             VALUES ('m', 'hash', 12, 'cached body', 1, '[]', 0, 0, 't');",
        ).unwrap();
        let snapshot = |db: &Connection| -> String {
            db.query_row("SELECT json_array(m.id, m.uid, m.uid_validity, m.message_id_header,
                m.subject, m.is_read, m.is_flagged, m.body_state, m.preview, b.raw_sha256, b.plain_text)
                FROM messages m JOIN message_bodies b ON b.message_id = m.id", [], |row| row.get(0)).unwrap()
        };
        let before = snapshot(&db);
        apply(&mut db, MIGRATIONS).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(snapshot(&db), before);
        let identity: (Option<String>, String) = db
            .query_row(
                "SELECT original_message_id, sent_identity_policy FROM messages WHERE id = 'm'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(identity, (None, String::new()));
        assert!(
            db.execute("UPDATE messages SET sent_identity_policy = NULL", [])
                .is_err()
        );
        db.execute("DELETE FROM folders WHERE id = 'f'", [])
            .unwrap();
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM message_bodies", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn conversation_threading_migration_adds_columns_and_keeps_messages() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(26)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
             VALUES ('a', 1, 'Work', 'work@example.invalid', 'source', 't', 't');
             INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role, selectable,
               attributes, unread_count, total_count, synced_at)
             VALUES ('f', 'a', 'source', 'INBOX', 'Inbox', 'inbox', 1, '[]', 0, 1, 't');
             INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
               message_id_header, subject, from_address, to_addresses, cc_addresses, reply_to_addresses,
               received_at, is_read, is_flagged, flags, has_attachment, remote_state, updated_at)
             VALUES ('m', 'a', 'source', 'f', 7, 42, 'x@example.invalid', 'Hi', 'a@example.invalid',
               '[]', '[]', '[]', 't', 1, 1, '[]', 0, 'present', 't');",
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        let row: (Option<String>, Option<String>, Option<String>, String) = db
            .query_row(
                "SELECT in_reply_to, references_header, conversation_id, subject FROM messages WHERE id = 'm'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(row, (None, None, None, "Hi".into()));
        assert!(
            db.query_row(
                "SELECT 1 FROM sqlite_master WHERE name = 'messages_by_conversation'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .is_ok()
        );
    }

    #[test]
    fn conversation_rethread_migration_adds_version_and_clears_conversations() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(27)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
             VALUES ('a', 1, 'Work', 'work@example.invalid', 'source', 't', 't');
             INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role, selectable,
               attributes, unread_count, total_count, synced_at)
             VALUES ('f', 'a', 'source', 'INBOX', 'Inbox', 'inbox', 1, '[]', 0, 1, 't');
             INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
               message_id_header, subject, from_address, to_addresses, cc_addresses, reply_to_addresses,
               received_at, is_read, is_flagged, flags, has_attachment, remote_state, updated_at, conversation_id)
             VALUES ('m', 'a', 'source', 'f', 7, 42, 'x@example.invalid', 'Hi', 'a@example.invalid',
               '[]', '[]', '[]', 't', 1, 1, '[]', 0, 'present', 't', 'old');",
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        let row: (Option<String>, i64, String) = db
            .query_row(
                "SELECT conversation_id, threading_version, subject FROM messages WHERE id = 'm'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(row, (None, 0, "Hi".into()));
    }

    #[test]
    fn message_summaries_migration_adds_a_table_that_follows_its_message() {
        let (_directory, mut db) = open_db();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        apply(&mut db, &manifest_up_to(34)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
             VALUES ('a', 1, 'Work', 'work@example.invalid', 'source', 't', 't');
             INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role, selectable,
               attributes, unread_count, total_count, synced_at)
             VALUES ('f', 'a', 'source', 'INBOX', 'Inbox', 'inbox', 1, '[]', 0, 1, 't');
             INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
               message_id_header, subject, from_address, to_addresses, cc_addresses, reply_to_addresses,
               received_at, is_read, is_flagged, flags, has_attachment, remote_state, updated_at)
             VALUES ('m', 'a', 'source', 'f', 7, 42, 'x@example.invalid', 'Hi', 'a@example.invalid',
               '[]', '[]', '[]', 't', 1, 1, '[]', 0, 'present', 't');",
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        let insert = |message: &str| {
            db.execute(
                "INSERT INTO message_summaries(message_id, style, language, source_sha256,
                   prompt_version, text, created_at)
                 VALUES (?1, 'brief', 'en', 'h', 1, 'Short.', 't')",
                [message],
            )
        };
        insert("m").unwrap();
        assert!(insert("missing").is_err());
        db.execute("DELETE FROM messages WHERE id = 'm'", [])
            .unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM message_summaries", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn message_translations_migration_adds_a_table_that_follows_its_message() {
        let (_directory, mut db) = open_db();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        apply(&mut db, &manifest_up_to(28)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
             VALUES ('a', 1, 'Work', 'work@example.invalid', 'source', 't', 't');
             INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role, selectable,
               attributes, unread_count, total_count, synced_at)
             VALUES ('f', 'a', 'source', 'INBOX', 'Inbox', 'inbox', 1, '[]', 0, 1, 't');
             INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
               message_id_header, subject, from_address, to_addresses, cc_addresses, reply_to_addresses,
               received_at, is_read, is_flagged, flags, has_attachment, remote_state, updated_at)
             VALUES ('m', 'a', 'source', 'f', 7, 42, 'x@example.invalid', 'Hi', 'a@example.invalid',
               '[]', '[]', '[]', 't', 1, 1, '[]', 0, 'present', 't');",
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        let insert = |message: &str| {
            db.execute(
                "INSERT INTO message_translations(message_id, target_language, include_quotes, raw_sha256,
                   sanitizer_version, segmenter_version, provider, segments, partial, created_at)
                 VALUES (?1, 'en', 0, 'h', 1, 1, 'deepl', '[]', 0, 't')",
                [message],
            )
        };
        insert("m").unwrap();
        // Rows cannot outlive or precede their message.
        assert!(insert("missing").is_err());
        db.execute("DELETE FROM folders WHERE id = 'f'", [])
            .unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM message_translations", [], |row| row
                .get::<_, i64>(
                0
            ))
            .unwrap(),
            0
        );
    }

    #[test]
    fn ews_upgrade_preserves_existing_mail_connections_and_secret_references() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(31)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at)
             VALUES ('a',5,'Work','alice@example.test','original-source','t','t');
             INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json)
             VALUES ('p','a','password',1,4,'original-secret-ref','[]');
             INSERT INTO mail_connections(account_id,protocol,host,port,tls,username,auth_profile_id)
             VALUES ('a','imap','imap.example.test',993,'implicit','alice','p'),
                    ('a','smtp','smtp.example.test',587,'startTls','alice','p');
             INSERT INTO create_requests(request_id,account_id,canonical_config)
             VALUES ('request','a','original-canonical');"
        ).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        let account: (String, String, u32) = db
            .query_row(
                "SELECT mail_backend,mailbox_source_id,revision FROM accounts WHERE id='a'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(account, ("imapSmtp".into(), "original-source".into(), 5));
        assert_eq!(db.query_row("SELECT count(*) FROM mail_connections WHERE account_id='a' AND auth_profile_id='p'", [], |r| r.get::<_,i64>(0)).unwrap(), 2);
        assert_eq!(
            db.query_row(
                "SELECT secret_ref FROM auth_profiles WHERE id='p'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "original-secret-ref"
        );
        assert_eq!(
            db.query_row(
                "SELECT canonical_config FROM create_requests WHERE request_id='request'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "original-canonical"
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM ews_connections", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn ews_upgrade_preserves_main_chat_history_and_recipient_index() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(33)).unwrap();
        db.execute_batch(
            "INSERT INTO assistant_conversations(id,title,created_at,updated_at,message_count)
             VALUES ('chat','Keep this chat','t','t',1);
             INSERT INTO assistant_messages(conversation_id,seq,role,content,created_at)
             VALUES ('chat',0,'user','{\"text\":\"keep\"}','t');",
        )
        .unwrap();
        let history: Vec<(u32, String)> = db
            .prepare("SELECT version,checksum FROM schema_migrations ORDER BY version")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(
            db.query_row(
                "SELECT title FROM assistant_conversations WHERE id='chat'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "Keep this chat"
        );
        assert_eq!(
            db.query_row(
                "SELECT content FROM assistant_messages WHERE conversation_id='chat'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "{\"text\":\"keep\"}"
        );
        for (version, checksum) in history {
            let actual: String = db
                .query_row(
                    "SELECT checksum FROM schema_migrations WHERE version=?1",
                    [version],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(actual, checksum);
        }
        assert!(
            db.query_row(
                "SELECT 1 FROM sqlite_master WHERE name='messages_by_sender_name'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .optional()
            .unwrap()
            .is_some()
        );
        assert_eq!(
            db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
                .unwrap(),
            95
        );
    }

    #[test]
    fn history_sync_migration_preserves_existing_accounts_and_cursors() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(36)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at)
             VALUES ('a',1,'Work','a@example.test','src','t','t');
             INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,attributes,unread_count,total_count,synced_at)
             VALUES ('f','a','src','INBOX','INBOX','inbox',1,'[]',0,0,'t');
             INSERT INTO folder_sync_cursors(folder_id,uid_validity,window_start,window_capped,backfill_done,history_complete,highest_uid,updated_at)
             VALUES ('f',42,'2026-10-01',0,1,1,99,'t');",
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        let sync_window: Option<String> = db
            .query_row("SELECT sync_window FROM accounts WHERE id='a'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(sync_window.is_none());
        let cursor: (String, i64, String, Option<String>) = db
            .query_row(
                "SELECT window_start, history_fetched, history_state, history_covered_since FROM folder_sync_cursors WHERE folder_id='f'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(cursor, ("2026-10-01".into(), 0, "idle".into(), None));
    }

    #[test]
    fn connection_security_migration_keeps_connections_and_constrains_new_values() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(42)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at)
             VALUES ('a',1,'Work','alice@example.test','src','t','t');
             INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json)
             VALUES ('p','a','password',1,1,'ref','[]');
             INSERT INTO mail_connections(account_id,protocol,host,port,tls,username,auth_profile_id)
             VALUES ('a','imap','imap.example.test',993,'implicit','alice','p'),
                    ('a','smtp','smtp.example.test',587,'startTls','alice','p');",
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        let rows: Vec<(String, String, Option<String>)> = db
            .prepare(
                "SELECT protocol,tls,trusted_certificate FROM mail_connections ORDER BY protocol",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            rows,
            [
                ("imap".into(), "implicit".into(), None),
                ("smtp".into(), "startTls".into(), None)
            ]
        );
        let pin = "0123456789abcdef".repeat(4);
        let set = |tls: &str, pin: Option<&str>| {
            db.execute(
                "UPDATE mail_connections SET tls=?1, trusted_certificate=?2 WHERE protocol='imap'",
                rusqlite::params![tls, pin],
            )
        };
        assert!(set("none", None).is_ok());
        assert!(set("implicit", Some(&pin)).is_ok());
        assert!(set("none", Some(&pin)).is_err());
        assert!(set("implicit", Some(&pin.to_ascii_uppercase())).is_err());
        assert!(set("implicit", Some(&pin[..63])).is_err());
        assert!(set("plain", None).is_err());
    }

    #[test]
    fn ews_trusted_certificate_migration_keeps_rows_and_requires_https() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(43)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at,mail_backend)
             VALUES ('a',1,'Exchange','alice@example.test','src','t','t','ews');
             INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json)
             VALUES ('p','a','password',1,1,'ref','[]');
             INSERT INTO ews_connections(account_id,url,username,auth_profile_id)
             VALUES ('a','https://mail.example.test/EWS/Exchange.asmx','alice','p');",
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        let pin: Option<String> = db
            .query_row("SELECT trusted_certificate FROM ews_connections", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(pin, None);
        let fingerprint = "0123456789abcdef".repeat(4);
        let set = |url: &str, pin: Option<&str>| {
            db.execute(
                "UPDATE ews_connections SET url=?1, trusted_certificate=?2",
                rusqlite::params![url, pin],
            )
        };
        assert!(
            set(
                "https://mail.example.test/EWS/Exchange.asmx",
                Some(&fingerprint)
            )
            .is_ok()
        );
        assert!(
            set(
                "http://mail.example.test/EWS/Exchange.asmx",
                Some(&fingerprint)
            )
            .is_err()
        );
        assert!(set("http://mail.example.test/EWS/Exchange.asmx", None).is_ok());
        assert!(set("https://mail.example.test/EWS/Exchange.asmx", Some("ABC")).is_err());
    }

    #[test]
    fn signature_editor_mode_migration_defaults_existing_rows_and_constrains_values() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(52)).unwrap();
        db.execute(
            "INSERT INTO signatures (id, name, body_html, body_text, created_at, updated_at)
             VALUES ('s1', 'Work', '<p>Hi</p>', 'Hi', 't', 't')",
            [],
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        let mode: String = db
            .query_row(
                "SELECT editor_mode FROM signatures WHERE id = 's1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(mode, "visual");
        assert!(
            db.execute(
                "UPDATE signatures SET editor_mode = 'source' WHERE id = 's1'",
                [],
            )
            .is_ok()
        );
        assert!(
            db.execute(
                "UPDATE signatures SET editor_mode = 'markdown' WHERE id = 's1'",
                [],
            )
            .is_err()
        );
    }

    #[test]
    fn local_first_ownership_migration_preserves_ews_table_and_passes_repeated_open() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(53)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at, mail_backend)
             VALUES ('a1', 1, 'Work', 'work@example.test', 's1', 't', 't', 'ews');
             INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role, selectable, attributes, unread_count, total_count, synced_at)
             VALUES ('f1', 'a1', 's1', 'inbox-id', 'Inbox', 'inbox', 1, '[]', 0, 0, '');
             INSERT INTO ews_folder_state(folder_id, highest_uid) VALUES ('f1', 42);",
        )
        .unwrap();

        apply(&mut db, MIGRATIONS).unwrap();
        // Second consecutive open/apply check (`verify_required_schema` on all migrations).
        apply(&mut db, MIGRATIONS).unwrap();

        let protocol_kind: String = db
            .query_row(
                "SELECT protocol_kind FROM accounts WHERE id = 'a1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(protocol_kind, "ews");

        let (generation, highest_uid): (u32, u32) = db
            .query_row(
                "SELECT generation, highest_uid FROM folder_seq WHERE folder_id = 'f1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((generation, highest_uid), (1, 42));

        let retired_count: i64 = db
            .query_row("SELECT COUNT(*) FROM ews_folder_state", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(retired_count, 0);
    }

    #[test]
    fn search_docs_body_index_migration_creates_partial_index() {
        let (_directory, mut db) = open_db();
        apply(&mut db, MIGRATIONS).unwrap();
        let sql: String = db
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'search_docs_with_body'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(sql.contains("search_docs"));
        assert!(sql.contains("has_body = 1"));
    }

    #[test]
    fn pop3_migration_creates_both_tables_and_reapplies_cleanly() {
        let (_directory, mut db) = open_db();
        // Upgrade from the last schema that predates POP3, then start again on
        // the same file: the second run must see both tables and do nothing.
        apply(&mut db, &manifest_up_to(58)).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(MIGRATIONS.last().unwrap().version, 95);
        for table in ["pop3_connections", "pop3_uidl_state"] {
            assert!(
                db.query_row(
                    "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [table],
                    |row| row.get::<_, u32>(0),
                )
                .is_ok(),
                "{table} is missing"
            );
        }
        apply(&mut db, MIGRATIONS).unwrap();
        let pending: Option<String> = db
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'pop3_uidl_pending_delete'",
                [],
                |row| row.get(0),
            )
            .optional()
            .unwrap();
        assert!(pending.unwrap().contains("server_delete_after IS NOT NULL"));
    }

    #[test]
    fn pop3_connection_check_rejects_unsafe_rows() {
        let (_directory, mut db) = open_db();
        apply(&mut db, MIGRATIONS).unwrap();
        db.execute(
            "INSERT INTO accounts(id,revision,display_name,color,sender_name,use_provider_icon,
                sync_window,email_address,provider_id,mailbox_source_id,created_at,updated_at,
                mail_backend,protocol_kind)
             VALUES ('a',1,'A','#ffffff','A',0,'days30','a@example.com',NULL,'source','2026-01-01','2026-01-01','imapSmtp','pop3')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO auth_profiles(account_id,id,kind,config_version,generation,secret_ref,trusted_endpoints_json)
             VALUES ('a','p','password',1,1,'ref','[]')",
            [],
        )
        .unwrap();
        let insert = |columns: &str, values: &str| {
            let sql = format!(
                "INSERT INTO pop3_connections(account_id,host,port,tls,username,auth_profile_id{columns}) VALUES ('a','h',110,'none','u','p'{values})"
            );
            db.execute(&sql, [])
        };
        // Plain defaults are fine.
        insert("", "").unwrap();
        db.execute("DELETE FROM pop3_connections", []).unwrap();

        // `supports_uidl = 0` alone is legal: it is exactly the state a probe
        // leaves behind before any policy is chosen.
        insert(",supports_uidl", ",0").unwrap();
        db.execute("DELETE FROM pop3_connections", []).unwrap();
        // A server without UIDL may still be told to delete, because the
        // account and its mail belong to the user; the settings screen warns
        // about the fingerprint identity's limits instead of refusing.
        assert!(
            insert(
                ",supports_uidl,delete_on_server_when_deleted_locally",
                ",0,1"
            )
            .is_ok()
        );
        db.execute("DELETE FROM pop3_connections", []).unwrap();
        assert!(
            insert(
                ",supports_uidl,leave_on_server_policy",
                ",0,'deleteAfterFetch'"
            )
            .is_ok()
        );
        db.execute("DELETE FROM pop3_connections", []).unwrap();
        assert!(
            insert(
                ",supports_uidl,leave_on_server_policy,leave_on_server_days",
                ",0,'deleteAfterDays',14"
            )
            .is_ok()
        );
        db.execute("DELETE FROM pop3_connections", []).unwrap();
        // `deleteAfterDays` needs a day count in range; other policies forbid one.
        assert!(
            insert(
                ",supports_uidl,leave_on_server_policy",
                ",1,'deleteAfterDays'"
            )
            .is_err()
        );
        assert!(
            insert(
                ",supports_uidl,leave_on_server_policy,leave_on_server_days",
                ",1,'deleteAfterDays',0"
            )
            .is_err()
        );
        assert!(
            insert(
                ",supports_uidl,leave_on_server_policy,leave_on_server_days",
                ",1,'deleteAfterDays',30"
            )
            .is_ok()
        );
        db.execute("DELETE FROM pop3_connections", []).unwrap();
        assert!(insert(",supports_uidl,leave_on_server_days", ",1,7").is_err());
        // A pinned certificate requires TLS and lowercase hex. `tls` is in the
        // base column list, so these use the full statement.
        let pinned = |tls: &str, pin: &str| {
            db.execute(
                &format!(
                    "INSERT INTO pop3_connections(account_id,host,port,tls,username,
                        auth_profile_id,trusted_certificate)
                     VALUES ('a','h',110,'{tls}','u','p','{pin}')"
                ),
                [],
            )
        };
        let pin = "a".repeat(64);
        assert!(pinned("none", &pin).is_err());
        assert!(pinned("implicit", &pin).is_ok());
        db.execute("DELETE FROM pop3_connections", []).unwrap();
        assert!(pinned("implicit", &"A".repeat(64)).is_err());
        assert!(pinned("implicit", "abc").is_err());
        // An unknown TLS mode or port is rejected by the column CHECKs too.
        let endpoint = |port: i64, tls: &str| {
            db.execute(
                &format!(
                    "INSERT INTO pop3_connections(account_id,host,port,tls,username,auth_profile_id)
                     VALUES ('a','h',{port},'{tls}','u','p')"
                ),
                [],
            )
        };
        assert!(endpoint(0, "implicit").is_err());
        assert!(endpoint(65536, "implicit").is_err());
        assert!(endpoint(110, "ssl").is_err());
        assert!(endpoint(110, "implicit").is_ok());
    }

    #[test]
    fn deleting_a_pop3_account_cascades_both_tables() {
        let (_directory, mut db) = open_db();
        apply(&mut db, MIGRATIONS).unwrap();
        db.execute(
            "INSERT INTO accounts(id,revision,display_name,color,sender_name,use_provider_icon,
                sync_window,email_address,provider_id,mailbox_source_id,created_at,updated_at,
                mail_backend,protocol_kind)
             VALUES ('a',1,'A','#ffffff','A',0,'days30','a@example.com',NULL,'source','2026-01-01','2026-01-01','imapSmtp','pop3')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO auth_profiles(account_id,id,kind,config_version,generation,secret_ref,trusted_endpoints_json)
             VALUES ('a','p','password',1,1,'ref','[]')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO pop3_connections(account_id,host,port,tls,username,auth_profile_id)
             VALUES ('a','h',110,'none','u','p')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO pop3_uidl_state(id,account_id,mailbox_source_id,uidl,uidl_kind,state,
                first_seen_at,last_seen_at)
             VALUES ('u','a','source','uidl-1','uidl','seen','t','t')",
            [],
        )
        .unwrap();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        // `auth_profiles` predates cascade deletion and is pruned explicitly by
        // the account removal path. The two POP3 tables rely on the cascade as
        // their backstop, so both deletions run in one transaction with the
        // deferred check the removal path also uses.
        db.execute_batch(
            "BEGIN;
             PRAGMA defer_foreign_keys = ON;
             DELETE FROM auth_profiles WHERE account_id = 'a';
             DELETE FROM accounts WHERE id = 'a';
             COMMIT;",
        )
        .unwrap();
        for table in ["pop3_connections", "pop3_uidl_state"] {
            let rows: u32 = db
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(rows, 0, "{table} kept a row after the account went");
        }
    }

    #[test]
    fn openpgp_migration_cascades_addresses_and_sender_keys() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(66)).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(MIGRATIONS.last().unwrap().version, 95);
        db.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        db.execute(
            "INSERT INTO openpgp_keys(fingerprint, public_key, imported_at, updated_at)
             VALUES ('AB', x'00', '2026-12-08T00:00:00.000Z', '2026-12-08T00:00:00.000Z')",
            [],
        )
        .unwrap();
        // A secret key needs its secret reference, and the reverse.
        assert!(
            db.execute(
                "INSERT INTO openpgp_keys(fingerprint, public_key, secret_key, imported_at, updated_at)
                 VALUES ('CD', x'00', x'00', '2026-12-08T00:00:00.000Z', '2026-12-08T00:00:00.000Z')",
                [],
            )
            .is_err()
        );
        db.execute(
            "INSERT INTO openpgp_key_addresses(address, fingerprint) VALUES ('me@example.test', 'AB')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO openpgp_sender_keys(address, fingerprint, updated_at)
             VALUES ('me@example.test', 'AB', '2026-12-08T00:00:00.000Z')",
            [],
        )
        .unwrap();
        db.execute("DELETE FROM openpgp_keys WHERE fingerprint = 'AB'", [])
            .unwrap();
        for table in ["openpgp_key_addresses", "openpgp_sender_keys"] {
            let count: i64 = db
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(count, 0, "{table}");
        }
    }

    #[test]
    fn sender_rules_migration_adds_table_indexes_and_exclusion_check() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(60)).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(MIGRATIONS.last().unwrap().version, 95);
        db.execute(
            "INSERT INTO sender_rules(address, is_priority, is_blocked, updated_at)
             VALUES ('vip@example.test', 1, 0, '2026-12-07T00:00:00.000Z')",
            [],
        )
        .unwrap();
        assert!(
            db.execute(
                "INSERT INTO sender_rules(address, is_priority, is_blocked, updated_at)
                 VALUES ('both@example.test', 1, 1, '2026-12-07T00:00:00.000Z')",
                [],
            )
            .is_err(),
            "sender cannot be both priority and blocked"
        );
        for index in ["idx_sender_rules_priority", "idx_sender_rules_blocked"] {
            let count: i64 = db
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
                    [index],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(count, 1, "missing index {index}");
        }
        apply(&mut db, MIGRATIONS).unwrap();
    }

    #[test]
    fn migration_62_adds_mail_categories_and_backfills_messages() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(61)).unwrap();
        db.execute(
            "INSERT INTO accounts(id,revision,display_name,color,sender_name,use_provider_icon,
                sync_window,email_address,provider_id,mailbox_source_id,created_at,updated_at)
             VALUES ('a',1,'A','#ffffff','A',0,'days30','a@example.com',NULL,'source','2026-12-07','2026-12-07')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,
                attributes,unread_count,total_count,synced_at,origin)
             VALUES ('inbox','a','source','INBOX','INBOX','inbox',1,'[]',0,0,'2026-12-07','remote')",
            [],
        )
        .unwrap();
        let insert = |id: &str, uid: i64, from: &str, subject: &str| {
            db.execute(
                "INSERT INTO messages(id,account_id,mailbox_source_id,folder_id,uid_validity,uid,
                    subject,from_address,to_addresses,cc_addresses,reply_to_addresses,received_at,
                    is_read,is_flagged,flags,has_attachment,remote_state,updated_at)
                 VALUES (?1,'a','source','inbox',1,?2,?3,?4,'[]','[]','[]','2026-12-07T00:00:00.000Z',
                    0,0,'[]',0,'present','2026-12-07T00:00:00.000Z')",
                rusqlite::params![id, uid, subject, from],
            )
            .unwrap();
        };
        insert("m1", 1, "alice@example.com", "Lunch tomorrow?");
        insert("m2", 2, "notifications@github.com", "[MailX] PR #420");
        insert(
            "m3",
            3,
            "author@example.substack.com",
            "Weekly Engineering Digest",
        );
        insert("m4", 4, "auth@service.example", "Your login code is 123456");

        apply(&mut db, &manifest_up_to(62)).unwrap();
        assert_eq!(MIGRATIONS.last().unwrap().version, 95);

        let fetch = |id: &str| -> (String, i64) {
            db.query_row(
                "SELECT detected_category, is_code_candidate FROM messages WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
        };
        assert_eq!(fetch("m1"), ("personal".to_owned(), 0));
        assert_eq!(fetch("m2"), ("notifications".to_owned(), 0));
        assert_eq!(fetch("m3"), ("newsletters".to_owned(), 0));
        assert_eq!(fetch("m4"), ("notifications".to_owned(), 1));

        for index in ["sender_rules_categories", "messages_detected_category"] {
            let count: i64 = db
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
                    [index],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(count, 1, "missing index {index}");
        }

        // Invalid category value is rejected by CHECK constraint.
        assert!(
            db.execute(
                "INSERT INTO sender_rules(address, category_override, updated_at)
                 VALUES ('bad@example.com', 'invalid', '2026-12-07T00:00:00.000Z')",
                [],
            )
            .is_err()
        );
        apply(&mut db, MIGRATIONS).unwrap();
    }

    #[test]
    fn migration_63_adds_mail_tags_and_message_tags() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(62)).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(MIGRATIONS.last().unwrap().version, 95);
        db.execute(
            "INSERT INTO mail_tags(id, name, color, sort_order, created_at, updated_at)
             VALUES ('11111111-1111-4111-8111-111111111111', 'To reply', '#d97706', 0, '2026-12-08T00:00:00.000Z', '2026-12-08T00:00:00.000Z')",
            [],
        )
        .unwrap();
        assert!(
            db.execute(
                "INSERT INTO mail_tags(id, name, color, sort_order, created_at, updated_at)
                 VALUES ('22222222-2222-4222-8222-222222222222', 'Bad Color', 'red', 1, '2026-12-08T00:00:00.000Z', '2026-12-08T00:00:00.000Z')",
                [],
            )
            .is_err(),
            "color CHECK must reject non-hex colors"
        );
        apply(&mut db, MIGRATIONS).unwrap();
    }

    #[test]
    fn migration_64_adds_list_unsubscribe_column() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(63)).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(MIGRATIONS.last().unwrap().version, 95);
        let has_column: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name = 'list_unsubscribe')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(has_column);
        apply(&mut db, MIGRATIONS).unwrap();
    }

    #[test]
    fn migration_65_creates_e2ee_sync_tables() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(64)).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(MIGRATIONS.last().unwrap().version, 95);
        for table in [
            "e2ee_sync_state",
            "e2ee_sync_records",
            "e2ee_sync_passthrough",
            "e2ee_sync_pending",
            "e2ee_sync_blob_cache",
        ] {
            let exists: i64 = db
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [table],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(exists, 1, "missing table {table}");
        }
        apply(&mut db, MIGRATIONS).unwrap();
    }

    #[test]
    fn migration_80_preserves_existing_aggregation_rules_and_defaults_to_sender_mode() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(79)).unwrap();
        db.execute(
            "INSERT INTO contact_aggregations(address, sender_name_key, sender_name, custom_name, created_at)
             VALUES ('alice@example.test', 'alice', 'Alice', 'Custom', 't')",
            [],
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        let preserved: (String, String, String, String, String, bool) = db
            .query_row(
                "SELECT address, sender_name_key, sender_name, custom_name, created_at, group_by_subject
                 FROM contact_aggregations WHERE address = 'alice@example.test'",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            preserved,
            (
                "alice@example.test".into(),
                "alice".into(),
                "Alice".into(),
                "Custom".into(),
                "t".into(),
                false
            )
        );
        db.execute("UPDATE contact_aggregations SET group_by_subject = 1", [])
            .unwrap();
        assert!(
            db.execute("UPDATE contact_aggregations SET group_by_subject = 2", [])
                .is_err()
        );
        apply(&mut db, MIGRATIONS).unwrap();
        assert!(
            db.query_row(
                "SELECT group_by_subject FROM contact_aggregations",
                [],
                |row| { row.get::<_, bool>(0) }
            )
            .unwrap()
        );
    }

    #[test]
    fn migration_66_upgrades_contact_aggregations_with_scopes_and_custom_names() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(65)).unwrap();
        db.execute(
            "INSERT INTO contact_aggregations(address, created_at) VALUES ('alice@example.test', '2026-12-01T00:00:00.000Z')",
            [],
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(MIGRATIONS.last().unwrap().version, 95);
        let preserved: (String, String, Option<String>, Option<String>, String) = db
            .query_row(
                "SELECT address, sender_name_key, sender_name, custom_name, created_at
                 FROM contact_aggregations WHERE address = 'alice@example.test'",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            preserved,
            (
                "alice@example.test".into(),
                String::new(),
                None,
                None,
                "2026-12-01T00:00:00.000Z".into(),
            )
        );
        // Sub-sender row and custom name are accepted.
        db.execute(
            "INSERT INTO contact_aggregations(address, sender_name_key, sender_name, custom_name, created_at)
             VALUES ('notifications@github.com', 'dependabot[bot]', 'dependabot[bot]', 'Dependabot', '2026-12-02T00:00:00.000Z')",
            [],
        )
        .unwrap();
        // CHECK rejects non-null sender_name when sender_name_key is empty.
        assert!(
            db.execute(
                "INSERT INTO contact_aggregations(address, sender_name_key, sender_name, custom_name, created_at)
                 VALUES ('bad1@example.test', '', 'Alice', NULL, '2026-12-02T00:00:00.000Z')",
                [],
            )
            .is_err()
        );
        // CHECK rejects null sender_name when sender_name_key is non-empty.
        assert!(
            db.execute(
                "INSERT INTO contact_aggregations(address, sender_name_key, sender_name, custom_name, created_at)
                 VALUES ('bad2@example.test', 'alice', NULL, NULL, '2026-12-02T00:00:00.000Z')",
                [],
            )
            .is_err()
        );
        // CHECK rejects empty string custom_name.
        assert!(
            db.execute(
                "INSERT INTO contact_aggregations(address, sender_name_key, sender_name, custom_name, created_at)
                 VALUES ('bad3@example.test', '', NULL, '', '2026-12-02T00:00:00.000Z')",
                [],
            )
            .is_err()
        );
        apply(&mut db, MIGRATIONS).unwrap();
    }

    #[test]
    fn migration_68_upgrades_pre_network_direct_routes_and_preserves_custom_and_post_migration_direct()
     {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(67)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
             VALUES
               ('direct_acct', 4, 'Direct', 'direct@example.test', 'src-d', 't', 't'),
               ('custom_acct', 5, 'Custom', 'custom@example.test', 'src-c', 't', 't'),
               ('inherit_acct', 1, 'Inherit', 'inherit@example.test', 'src-i', 't', 't');
             INSERT INTO network_routes(account_id, revision, kind)
             VALUES
               ('direct_acct', 2, 'direct'),
               ('inherit_acct', 1, 'inherit');
             INSERT INTO network_routes(account_id, revision, kind, proxy_kind, host, port, dns, image_proxy_dns)
             VALUES ('custom_acct', 3, 'custom', 'socks5', '127.0.0.1', 1080, 'proxy', 1);
             INSERT INTO e2ee_sync_state(singleton, device_id, config_json, last_hlc)
             VALUES (1, 'dev-1', '{\"autoSync\":true,\"route\":{\"kind\":\"direct\"}}', '0');",
        )
        .unwrap();

        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(MIGRATIONS.last().unwrap().version, 95);

        let direct_route: (u32, String) = db
            .query_row(
                "SELECT revision, kind FROM network_routes WHERE account_id = 'direct_acct'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(direct_route, (2, "inherit".into()));
        let direct_acct_rev: u32 = db
            .query_row(
                "SELECT revision FROM accounts WHERE id = 'direct_acct'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(direct_acct_rev, 4);

        let custom_route: (u32, String, Option<String>, Option<u16>, i64) = db
            .query_row(
                "SELECT revision, kind, host, port, image_proxy_dns FROM network_routes WHERE account_id = 'custom_acct'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
            )
            .unwrap();
        assert_eq!(
            custom_route,
            (3, "custom".into(), Some("127.0.0.1".into()), Some(1080), 1)
        );

        let inherit_route: (u32, String) = db
            .query_row(
                "SELECT revision, kind FROM network_routes WHERE account_id = 'inherit_acct'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(inherit_route, (1, "inherit".into()));

        let sync_cfg: (String, i64) = db
            .query_row(
                "SELECT json_extract(config_json, '$.route.kind'), json_extract(config_json, '$.autoSync')
                 FROM e2ee_sync_state WHERE singleton = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(sync_cfg, ("inherit".into(), 1));

        // Explicit 'direct' selections saved after migration 68 must stay 'direct'.
        db.execute_batch(
            "UPDATE network_routes SET kind = 'direct' WHERE account_id = 'direct_acct';
             UPDATE e2ee_sync_state
             SET config_json = '{\"autoSync\":true,\"route\":{\"kind\":\"direct\"}}'
             WHERE singleton = 1;",
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        let after_acct: String = db
            .query_row(
                "SELECT kind FROM network_routes WHERE account_id = 'direct_acct'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(after_acct, "direct");
        let after_sync: String = db
            .query_row(
                "SELECT json_extract(config_json, '$.route.kind') FROM e2ee_sync_state WHERE singleton = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(after_sync, "direct");

        // A configured custom sync proxy in e2ee_sync_state is preserved untouched.
        let (_proxy_dir, mut proxy_db) = open_db();
        apply(&mut proxy_db, &manifest_up_to(67)).unwrap();
        proxy_db
            .execute(
                "INSERT INTO e2ee_sync_state(singleton, device_id, config_json, last_hlc)
                 VALUES (1, 'dev-2', '{\"route\":{\"kind\":\"proxy\",\"proxyKind\":\"socks5\",\"host\":\"127.0.0.1\",\"port\":1080,\"username\":\"\"}}', '0')",
                [],
            )
            .unwrap();
        apply(&mut proxy_db, MIGRATIONS).unwrap();
        let preserved_proxy: (String, i64) = proxy_db
            .query_row(
                "SELECT json_extract(config_json, '$.route.kind'), json_extract(config_json, '$.route.port')
                 FROM e2ee_sync_state WHERE singleton = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(preserved_proxy, ("proxy".into(), 1080));
    }

    #[test]
    fn partial_body_migration_upgrades_v69_schema() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(69)).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(MIGRATIONS.last().unwrap().version, 95);
        let (not_null, default): (bool, String) = db
            .query_row(
                "SELECT [notnull], dflt_value FROM pragma_table_info('message_bodies')
                 WHERE name = 'is_partial'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert!(not_null);
        assert_eq!(default, "0");
        for column in ["upgraded_from_sha256", "upgraded_from_size"] {
            let exists: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('message_bodies') WHERE name = ?1)",
                    [column],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(exists, "expected column {column} on message_bodies");
        }
        apply(&mut db, MIGRATIONS).unwrap();
    }

    #[test]
    fn folder_role_overrides_migration_upgrades_v70_schema() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(70)).unwrap();
        db.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        db.execute(
            "INSERT INTO accounts(
                id, revision, display_name, email_address, mailbox_source_id,
                created_at, updated_at
             ) VALUES (
                'acct-71', 1, 'Work', 'a@example.test', 'src-71',
                '2026-12-16T00:00:00.000Z', '2026-12-16T00:00:00.000Z'
             )",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO folders(
                id, account_id, mailbox_source_id, remote_name, name, role, selectable,
                attributes, unread_count, total_count, synced_at, origin
             ) VALUES (
                'f-arch', 'acct-71', 'src-71', 'Archive', 'Archive', 'archive', 1,
                '[\"\\\\Archive\"]', 0, 0, '2026-12-16T00:00:00.000Z', 'remote'
             )",
            [],
        )
        .unwrap();
        apply(&mut db, &manifest_up_to(71)).unwrap();
        let detected: Option<String> = db
            .query_row(
                "SELECT detected_role FROM folders WHERE id = 'f-arch'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(detected.as_deref(), Some("archive"));
        db.execute(
            "INSERT INTO account_folder_role_overrides(account_id, mailbox_source_id, role, folder_id, updated_at)
             VALUES ('acct-71', 'src-71', 'archive', 'f-arch', '2026-12-16T00:00:00.000Z')",
            [],
        )
        .unwrap();
        db.execute("DELETE FROM folders WHERE id = 'f-arch'", [])
            .unwrap();
        let remaining: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM account_folder_role_overrides WHERE account_id = 'acct-71'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 0);
        apply(&mut db, MIGRATIONS).unwrap();
    }

    #[test]
    fn folder_preferences_migration_upgrades_v71_schema() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(71)).unwrap();
        db.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        db.execute(
            "INSERT INTO accounts(
                id, revision, display_name, email_address, mailbox_source_id,
                created_at, updated_at
             ) VALUES (
                'acct-72', 1, 'Work', 'a@example.test', 'src-72',
                '2026-12-16T00:00:00.000Z', '2026-12-16T00:00:00.000Z'
             )",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO folders(
                id, account_id, mailbox_source_id, remote_name, name, role, selectable,
                attributes, unread_count, total_count, synced_at, origin, detected_role
             ) VALUES (
                'f-72', 'acct-72', 'src-72', 'Projects/Tech', 'Tech', 'other', 1,
                '[]', 0, 0, '2026-12-16T00:00:00.000Z', 'remote', 'other'
             )",
            [],
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(MIGRATIONS.last().unwrap().version, 95);
        db.execute(
            "INSERT INTO folder_preferences(folder_id, pinned_position, pinned_alias, hidden, sync_paused, sort_order, updated_at)
             VALUES ('f-72', 0, 'Tech', 1, 1, 2, '2026-12-16T00:00:00.000Z')",
            [],
        )
        .unwrap();
        // Empty alias is rejected by CHECK constraint.
        assert!(
            db.execute(
                "UPDATE folder_preferences SET pinned_alias = '   ' WHERE folder_id = 'f-72'",
                [],
            )
            .is_err()
        );
        // Deleting the folder cascades to folder_preferences.
        db.execute("DELETE FROM folders WHERE id = 'f-72'", [])
            .unwrap();
        let remaining: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM folder_preferences WHERE folder_id = 'f-72'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 0);
        // Re-applying migrations on an up-to-date schema is idempotent.
        apply(&mut db, MIGRATIONS).unwrap();
    }

    #[test]
    fn retry_oversize_bodies_migration_clears_only_imap_too_large_failures() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(78)).unwrap();
        db.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id,
                 created_at, updated_at, protocol_kind, mail_backend)
             VALUES ('acct-imap', 1, 'IMAP', 'a@example.test', 'src-imap', 't', 't', 'imapSmtp', 'imapSmtp'),
                    ('acct-ews', 1, 'EWS', 'b@example.test', 'src-ews', 't', 't', 'ews', 'ews');
             INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role, selectable,
                 attributes, unread_count, total_count, synced_at, origin, detected_role)
             VALUES ('f-imap', 'acct-imap', 'src-imap', 'INBOX', 'INBOX', 'inbox', 1,
                 '[]', 0, 0, 't', 'remote', 'inbox'),
                    ('f-ews', 'acct-ews', 'src-ews', 'INBOX', 'INBOX', 'inbox', 1,
                 '[]', 0, 0, 't', 'remote', 'inbox');
             INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                 subject, from_address, to_addresses, cc_addresses, reply_to_addresses, received_at,
                 is_read, is_flagged, flags, has_attachment, remote_state, updated_at,
                 body_state, body_failure)
             VALUES ('imap-too-large', 'acct-imap', 'src-imap', 'f-imap', 7, 1, 's', 'x@example.test',
                 '[]', '[]', '[]', 't', 0, 0, '[]', 0, 'present', 't', 'failed', 'tooLarge'),
                ('imap-corrupt', 'acct-imap', 'src-imap', 'f-imap', 7, 2, 's', 'x@example.test',
                 '[]', '[]', '[]', 't', 0, 0, '[]', 0, 'present', 't', 'failed', 'corrupt'),
                ('imap-network', 'acct-imap', 'src-imap', 'f-imap', 7, 3, 's', 'x@example.test',
                 '[]', '[]', '[]', 't', 0, 0, '[]', 0, 'present', 't', 'failed', 'network'),
                ('ews-too-large', 'acct-ews', 'src-ews', 'f-ews', 7, 1, 's', 'x@example.test',
                 '[]', '[]', '[]', 't', 0, 0, '[]', 0, 'present', 't', 'failed', 'tooLarge');",
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        db.execute_batch("PRAGMA foreign_keys = ON;").unwrap();

        let state_of = |id: &str| -> (String, Option<String>) {
            db.query_row(
                "SELECT body_state, body_failure FROM messages WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
        };
        // IMAP reads an oversize message through its partial plan, so the old
        // terminal marker is cleared and the reader retries it on demand.
        assert_eq!(state_of("imap-too-large"), ("missing".into(), None));
        // Everything else is left exactly as it was.
        assert_eq!(
            state_of("imap-corrupt"),
            ("failed".into(), Some("corrupt".into()))
        );
        assert_eq!(
            state_of("imap-network"),
            ("failed".into(), Some("network".into()))
        );
        assert_eq!(
            state_of("ews-too-large"),
            ("failed".into(), Some("tooLarge".into()))
        );

        // Re-applying migrations on an up-to-date schema is idempotent.
        apply(&mut db, MIGRATIONS).unwrap();
    }

    #[test]
    fn folder_offline_migration_adds_keep_offline_and_offline_failure() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(73)).unwrap();
        db.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        db.execute(
            "INSERT INTO accounts(
                id, revision, display_name, email_address, mailbox_source_id,
                created_at, updated_at
             ) VALUES (
                'acct-73', 1, 'Work', 'a@example.test', 'src-73',
                '2026-12-16T00:00:00.000Z', '2026-12-16T00:00:00.000Z'
             )",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO folders(
                id, account_id, mailbox_source_id, remote_name, name, role, selectable,
                attributes, unread_count, total_count, synced_at, origin, detected_role
             ) VALUES (
                'f-74', 'acct-73', 'src-73', 'Archive', 'Archive', 'other', 1,
                '[]', 0, 0, '2026-12-16T00:00:00.000Z', 'remote', 'other'
             )",
            [],
        )
        .unwrap();
        db.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        db.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        assert_eq!(MIGRATIONS.last().unwrap().version, 95);

        // keep_offline defaults to 0, accepts 1, and rejects other values.
        db.execute(
            "INSERT INTO folder_preferences(folder_id, updated_at) VALUES ('f-74', 't')",
            [],
        )
        .unwrap();
        let default_keep: i64 = db
            .query_row(
                "SELECT keep_offline FROM folder_preferences WHERE folder_id = 'f-74'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(default_keep, 0);
        db.execute(
            "UPDATE folder_preferences SET keep_offline = 1 WHERE folder_id = 'f-74'",
            [],
        )
        .unwrap();
        assert!(
            db.execute(
                "UPDATE folder_preferences SET keep_offline = 2 WHERE folder_id = 'f-74'",
                [],
            )
            .is_err()
        );

        // offline_failure accepts only controlled permanent skip codes.
        db.execute(
            "INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
             subject, from_address, to_addresses, cc_addresses, reply_to_addresses, received_at,
             is_read, is_flagged, flags, has_attachment, remote_state, updated_at, body_state)
             VALUES ('m-74', 'acct-73', 'src-73', 'f-74', 1, 1, 's', 'x@example.test',
             '[]', '[]', '[]', 't', 0, 0, '[]', 0, 'present', 't', 'missing')",
            [],
        )
        .unwrap();
        assert!(
            db.execute(
                "UPDATE messages SET offline_failure = 'network' WHERE id = 'm-74'",
                [],
            )
            .is_err()
        );
        db.execute(
            "UPDATE messages SET offline_failure = 'tooLarge' WHERE id = 'm-74'",
            [],
        )
        .unwrap();

        // Deleting the folder cascades to its preference row and messages.
        db.execute("DELETE FROM folders WHERE id = 'f-74'", [])
            .unwrap();
        let remaining: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM folder_preferences WHERE folder_id = 'f-74'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 0);
        let messages_left: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE id = 'm-74'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(messages_left, 0);
        // Re-applying migrations on an up-to-date schema is idempotent.
        apply(&mut db, MIGRATIONS).unwrap();
    }

    #[test]
    fn contacts_migration_upgrades_v71_schema_and_enforces_constraints() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(71)).unwrap();
        db.execute_batch("PRAGMA foreign_keys = ON;").unwrap();

        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(MIGRATIONS.last().unwrap().version, 95);

        // Default local address book is seeded.
        let book_kind: String = db
            .query_row(
                "SELECT kind FROM address_books WHERE id = 'local-default'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(book_kind, "local");

        // Remote book without account_id must fail CHECK constraint.
        assert!(
            db.execute(
                "INSERT INTO address_books(id, kind, account_id, name, read_only, created_at, updated_at)
                 VALUES ('bad-remote', 'carddav', NULL, 'iCloud', 0, '2026-12-17T00:00:00.000Z', '2026-12-17T00:00:00.000Z')",
                [],
            )
            .is_err()
        );

        // Insert a contact, email, and group; duplicate email in the same book is rejected.
        db.execute(
            "INSERT INTO contacts(id, book_id, uid, display_name, created_at, updated_at)
             VALUES ('c-1', 'local-default', 'c-1', 'Alice', '2026-12-17T00:00:00.000Z', '2026-12-17T00:00:00.000Z')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO contact_emails(contact_id, book_id, address, label, is_primary, position)
             VALUES ('c-1', 'local-default', 'alice@example.test', 'work', 1, 0)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO contacts(id, book_id, uid, display_name, created_at, updated_at)
             VALUES ('c-2', 'local-default', 'c-2', 'Alice Dup', '2026-12-17T00:00:00.000Z', '2026-12-17T00:00:00.000Z')",
            [],
        )
        .unwrap();
        assert!(
            db.execute(
                "INSERT INTO contact_emails(contact_id, book_id, address, label, is_primary, position)
                 VALUES ('c-2', 'local-default', 'alice@example.test', 'work', 1, 0)",
                [],
            )
            .is_err()
        );

        // Group membership cascades on contact delete.
        db.execute(
            "INSERT INTO contact_groups(id, book_id, name, sort_order, created_at, updated_at)
             VALUES ('g-1', 'local-default', 'Team', 0, '2026-12-17T00:00:00.000Z', '2026-12-17T00:00:00.000Z')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO contact_group_members(group_id, contact_id, book_id, added_at)
             VALUES ('g-1', 'c-1', 'local-default', '2026-12-17T00:00:00.000Z')",
            [],
        )
        .unwrap();
        db.execute("DELETE FROM contacts WHERE id = 'c-1'", [])
            .unwrap();
        let remaining_emails: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM contact_emails WHERE contact_id = 'c-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let remaining_members: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM contact_group_members WHERE contact_id = 'c-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(remaining_emails, 0);
        assert_eq!(remaining_members, 0);

        // Idempotent second run.
        apply(&mut db, MIGRATIONS).unwrap();
    }

    #[test]
    fn upstream_organization_repair_is_scheduled_only_once() {
        let mut db = Connection::open_in_memory().unwrap();
        apply(&mut db, &manifest_up_to(93)).unwrap();
        let pending = |db: &Connection| {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM organization_repair WHERE table_index=0)",
                [],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
        };
        assert!(db.prepare("SELECT * FROM label_header_barriers").is_err());
        apply(&mut db, MIGRATIONS).unwrap();
        assert!(pending(&db));
        db.execute("DELETE FROM organization_repair", []).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        assert!(!pending(&db));
    }

    #[test]
    fn mail_identity_upgrade_does_not_alter_strict_messages() {
        // SQLite checks every existing row with pragma_quick_check even for
        // ADD COLUMN ... DEFAULT 0 on a STRICT table. EQP misses this DDL.
        for migration in MIGRATIONS.iter().filter(|m| (94..=95).contains(&m.version)) {
            for sql in split_sql_statements(migration.sql) {
                let tokens = tokenize_sql(sql);
                let head: Vec<_> = tokens
                    .iter()
                    .take(3)
                    .map(|t| {
                        sql[t.start..t.end]
                            .trim_matches(['"', '`', '[', ']'])
                            .to_ascii_lowercase()
                    })
                    .collect();
                assert_ne!(
                    head,
                    ["alter", "table", "messages"],
                    "v{}: {sql}",
                    migration.version
                );
            }
        }
    }

    pub(in crate::storage) fn upstream_mailbox() -> (TempDir, Connection) {
        let (dir, mut db) = open_db();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        apply(&mut db, &manifest_up_to(93)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
             VALUES ('a', 1, 'Work', 'work@example.invalid', 'src', 't', 't');
             INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role, selectable,
               attributes, unread_count, total_count, synced_at) VALUES
               ('f', 'a', 'src', 'INBOX', 'Inbox', 'inbox', 1, '[]', 0, 2, 't'),
               ('g', 'a', 'src', 'Work', 'Work', 'other', 1, '[]', 0, 0, 't');
             INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
               subject, from_address, to_addresses, cc_addresses, reply_to_addresses,
               received_at, is_read, is_flagged, flags, has_attachment, remote_state, updated_at)
             SELECT 'm' || value, 'a', 'src', 'f', 7, value, 'Saved', 'work@example.invalid',
               '[]', '[]', '[]', 't', 1, 1, '[]', 0, 'present', 't' FROM json_each('[1,2,3]');
             INSERT INTO folder_sync_cursors(folder_id,uid_validity,window_start,window_capped,backfill_done,highest_uid,updated_at)
             SELECT id,7,'2026-01-01',0,1,3,'t' FROM folders;",
        ).unwrap();
        (dir, db)
    }

    fn assert_upstream_retryable(dir: &TempDir) {
        let mut db = Connection::open(dir.path().join("mailx.sqlite3")).unwrap();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        verify_existing_schema(&db).unwrap();
        assert!(
            db.query_row(
                "SELECT (SELECT user_version FROM pragma_user_version)=93
               AND (SELECT count(*) FROM schema_migrations)=93
               AND (SELECT count(*) FROM messages)=3
               AND NOT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='message_versions')
               AND NOT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
                [],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
        );
        apply(&mut db, MIGRATIONS).unwrap();
        verify_existing_schema(&db).unwrap();
        assert_eq!(
            db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "ok"
        );
    }

    #[test]
    fn upstream_upgrade_rolls_back_if_a_required_trigger_is_missing() {
        let (dir, mut db) = upstream_mailbox();
        let mut faulty = manifest_up_to(94);
        faulty.last_mut().unwrap().sql = concat!(
            include_str!("migrations/0094_mail_identity_and_content.sql"),
            "\nDROP TRIGGER move_recovery_taken;"
        );
        assert_eq!(
            apply(&mut db, &faulty).unwrap_err().code,
            ErrorCode::StorageIncompatible
        );
        drop(db);
        assert_upstream_retryable(&dir);
    }

    #[test]
    fn upstream_upgrade_rejects_a_missing_index_required_by_label_views() {
        let (_dir, mut db) = upstream_mailbox();
        db.execute_batch("DROP INDEX messages_by_message_id")
            .unwrap();
        assert_eq!(
            apply(&mut db, MIGRATIONS).unwrap_err().code,
            ErrorCode::StorageIncompatible
        );
        assert_eq!(
            db.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
                .unwrap(),
            93
        );
        assert!(
            db.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='message_versions')
                AND (SELECT count(*) FROM schema_migrations)=93
                AND (SELECT count(*) FROM messages)=3",
                [],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
        );
    }

    #[test]
    fn upstream_upgrade_can_retry_after_sqlite_full() {
        let (dir, mut db) = upstream_mailbox();
        let pages: u32 = db
            .pragma_query_value(None, "page_count", |r| r.get(0))
            .unwrap();
        db.pragma_update(None, "max_page_count", pages).unwrap();
        let cause = std::sync::Arc::new(std::sync::Mutex::new(None));
        let captured = cause.clone();
        let sink: crate::diagnostics::DiagnosticSink = std::sync::Arc::new(move |event| {
            if let crate::diagnostics::DiagnosticEvent::MigrationFailed { cause: reason, .. } =
                event
            {
                *captured.lock().unwrap() = reason;
            }
        });
        assert!(apply_with(&mut db, MIGRATIONS, Some(&sink), None).is_err());
        assert_eq!(
            *cause.lock().unwrap(),
            Some(crate::diagnostics::StorageDiagnosticCause::SqliteFull)
        );
        assert!(db.is_autocommit());
        drop(db);
        assert_upstream_retryable(&dir);
    }

    #[test]
    fn recorded_mail_identity_rejects_missing_guards_on_read_only_and_normal_open() {
        for damage in [
            "DROP TRIGGER release_deletion_label",
            "DROP VIEW message_object_links",
            "DROP INDEX messages_by_message_id",
            "DROP INDEX message_moves_target",
            "ALTER TABLE body_inflight RENAME COLUMN rebuilding TO other",
            "DELETE FROM flag_operation_clock",
        ] {
            let (dir, mut db) = upstream_mailbox();
            apply(&mut db, MIGRATIONS).unwrap();
            db.execute_batch(damage).unwrap();
            drop(db);
            let check = Connection::open_with_flags(
                dir.path().join("mailx.sqlite3"),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .unwrap();
            assert_eq!(
                verify_existing_schema(&check).unwrap_err().code,
                ErrorCode::StorageIncompatible,
                "{damage}"
            );
            drop(check);
            assert_eq!(
                crate::storage::Storage::open(dir.path())
                    .err()
                    .unwrap()
                    .code,
                ErrorCode::StorageIncompatible,
                "{damage}"
            );
        }
    }

    #[test]
    fn upstream_retry_time_does_not_override_a_later_user_selection_on_another_label() {
        use crate::storage::{Storage, flag_changes};
        let (dir, db) = upstream_mailbox();
        db.execute_batch(
            "UPDATE messages SET folder_id='g', is_flagged=0 WHERE id='m2';
             INSERT INTO flag_changes(message_id,flag,wanted,attempts,created_at,updated_at)
             VALUES ('m1','flagged',1,1,'08:00','08:02'),('m2','flagged',0,0,'07:00','08:01');",
        )
        .unwrap();
        drop(db);
        let mut store = Storage::open(dir.path()).unwrap();
        let tx = store.db.transaction().unwrap();
        tx.execute_batch(
            "INSERT INTO message_provider_identities(message_id,account_id,mailbox_source_id,kind,value)
             SELECT id,'a','src','gmail_message_id','42' FROM messages WHERE id IN ('m1','m2');",
        ).unwrap();
        flag_changes::reconcile_object_flags(&tx, &["m1", "m2"], "08:03").unwrap();
        tx.commit().unwrap();
        let pending = store.pending_changes("a", 10).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].message_id, "m2");
        assert!(!pending[0].wanted);
    }

    #[test]
    fn upstream_flag_queued_before_upgrade_cannot_supersede_a_newer_selection() {
        use crate::storage::{Flag, Storage, flag_changes};
        let (dir, db) = upstream_mailbox();
        db.execute_batch(
            "UPDATE messages SET folder_id='g' WHERE id='m2';
             UPDATE messages SET message_id_header='shared' WHERE id IN ('m1','m2');
             INSERT INTO flag_changes(message_id,flag,wanted,created_at,updated_at)
             VALUES ('m1','flagged',1,'a','a'),('m3','seen',1,'b','b');",
        )
        .unwrap();
        drop(db);
        let mut store = Storage::open(dir.path()).unwrap();
        store.set_message_flag("m2", Flag::Flagged, false).unwrap();
        let before = store.pending_changes("a", 10).unwrap();
        assert_eq!(before.len(), 3);
        // IMAP writeback claims the flags before requesting missing object numbers.
        let tx = store.db.transaction().unwrap();
        tx.execute_batch(
            "INSERT INTO message_provider_identities(message_id,account_id,mailbox_source_id,kind,value)
             SELECT id,'a','src','gmail_message_id','42' FROM messages WHERE id IN ('m1','m2');",
        ).unwrap();
        flag_changes::reconcile_object_flags(&tx, &["m1", "m2"], "c").unwrap();
        tx.commit().unwrap();
        drop(store);
        let store = Storage::open(dir.path()).unwrap();
        let after = store.pending_changes("a", 10).unwrap();
        assert_eq!(after.len(), 2);
        let selection = after.iter().find(|c| c.flag == Flag::Flagged).unwrap();
        assert_eq!(selection.message_id, "m2");
        assert!(!selection.wanted);
        let version = |id| {
            before
                .iter()
                .find(|c| c.message_id == id)
                .unwrap()
                .operation_version
        };
        assert!(
            0 < version("m1") && version("m1") < version("m3") && version("m3") < version("m2")
        );
        assert_eq!(
            store
                .db
                .query_row(
                    "SELECT sum(is_flagged) FROM messages WHERE id IN ('m1','m2')",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
    }

    #[test]
    fn backup_is_one_migration_from_the_last_mailbox_schema() {
        let (_root, mut db) = open_db();
        apply(&mut db, &manifest_up_to(94)).unwrap();
        let steps = std::cell::RefCell::new(Vec::new());
        let track = |m: MigrationProgress| {
            steps
                .borrow_mut()
                .push((m.from_version, m.to_version, m.current_version))
        };
        for _ in 0..2 {
            apply_with(&mut db, &manifest_up_to(95), None, Some(&track)).unwrap();
            verify_existing_schema(&db).unwrap();
        }
        assert_eq!(steps.into_inner(), [(94, 95, 95)]);
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM schema_migrations WHERE version>94",
                [],
                |r| r.get::<_, u32>(0)
            )
            .unwrap(),
            1
        );
    }

    #[test]
    fn backup_upgrade_rejects_incompatible_history_and_missing_tables() {
        let (_root, mut db) = open_db();
        apply(&mut db, MIGRATIONS).unwrap();
        for change in [
            "PRAGMA user_version=111",
            "PRAGMA user_version=131",
            "UPDATE schema_migrations SET checksum='unknown' WHERE version=94",
            "UPDATE schema_migrations SET checksum='unknown' WHERE version=95",
            "DELETE FROM schema_migrations WHERE version=94",
            "DROP TABLE mail_backup_held_moves",
        ] {
            db.execute_batch("SAVEPOINT test_change").unwrap();
            db.execute_batch(change).unwrap();
            assert_eq!(
                verify_existing_schema(&db).unwrap_err().code,
                ErrorCode::StorageIncompatible
            );
            assert_eq!(
                apply(&mut db, MIGRATIONS).unwrap_err().code,
                ErrorCode::StorageIncompatible
            );
            db.execute_batch("ROLLBACK TO test_change; RELEASE test_change")
                .unwrap();
        }
        apply(&mut db, MIGRATIONS).unwrap();
        verify_existing_schema(&db).unwrap();
    }
    #[test]
    fn legacy_mailbox_keeps_ownership_across_direct_and_staged_upgrades() {
        use crate::storage::bodies::BlobStore;
        let (snapshot, old) = upstream_mailbox();
        let raw = b"Subject: Saved\r\n\r\nSynthetic content\r\n";
        let blob = BlobStore::open(snapshot.path()).unwrap().put(raw).unwrap();
        old.execute_batch(
            "INSERT INTO message_moves(message_id, batch_id, account_id, mailbox_source_id, folder_id,
               uid_validity, uid, target_folder_id, due_at, started, created_at)
             SELECT id, 'b', 'a', 'src', 'f', 7, uid, 'g', 'later', uid=1, 't' FROM messages WHERE uid<3;
             UPDATE accounts SET offline_window='days7' WHERE id='a';
             INSERT INTO folder_preferences(folder_id,keep_offline,updated_at) VALUES('f',1,'t');
             INSERT INTO message_set_aside VALUES('a','src','i:m3','t');
             UPDATE messages SET body_state='ready',body_retention='pinned' WHERE id='m3';
             INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at,protocol_kind)
             VALUES('local',1,'Local','local@example.invalid','disk','t','t','local');
             INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,
                 attributes,unread_count,total_count,synced_at,origin)
             VALUES('saved','local','disk','local:saved','Inbox','other',1,'[]',0,1,'t','local');
             INSERT INTO messages(id,account_id,mailbox_source_id,folder_id,uid_validity,uid,
                 subject,from_address,to_addresses,cc_addresses,reply_to_addresses,
                 received_at,is_read,is_flagged,flags,has_attachment,remote_state,updated_at,
                 sync_link_state,body_retention,body_state)
             SELECT 'copy','local','disk','saved',1,1,subject,from_address,to_addresses,cc_addresses,
                 reply_to_addresses,received_at,is_read,is_flagged,flags,has_attachment,remote_state,
                 updated_at,'local_only','authoritative','ready' FROM messages WHERE id='m3';",
        ).unwrap();
        old.execute(
            "INSERT INTO message_bodies(message_id,raw_sha256,raw_size,sanitizer_version,
            links,remote_images_blocked,truncated,fetched_at)
            SELECT id,?1,?2,1,'[]',0,0,'t' FROM messages WHERE id IN ('m3','copy')",
            rusqlite::params![blob.sha256, i64::try_from(blob.size).unwrap()],
        )
        .unwrap();
        drop(old);
        for staged in [false, true] {
            let root = TempDir::new().unwrap();
            let path = root.path().join("mailx.sqlite3");
            std::fs::copy(snapshot.path().join("mailx.sqlite3"), &path).unwrap();
            let files = BlobStore::open(root.path()).unwrap();
            files.put(raw).unwrap();
            let mut db = Connection::open(&path).unwrap();
            db.pragma_update(None, "foreign_keys", true).unwrap();
            let baseline = if staged {
                apply(&mut db, &manifest_up_to(94)).unwrap();
                94
            } else {
                93
            };
            let mut broken = MIGRATIONS.to_vec();
            broken.push(Migration {
                version: MIGRATIONS.last().unwrap().version + 1,
                description: "fail at end of upgrade",
                required_tables: &[],
                sql: "CREATE TABLE unfinished(id INTEGER); INVALID;",
            });
            assert!(apply(&mut db, &broken).is_err());
            assert!(db.prepare("SELECT * FROM unfinished").is_err());
            assert_eq!(
                db.query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0))
                    .unwrap(),
                baseline
            );
            assert_eq!(
                db.query_row("SELECT count(*) FROM schema_migrations", [], |r| r
                    .get::<_, i32>(0))
                    .unwrap(),
                baseline
            );
            assert_eq!(files.read(&blob).unwrap(), raw);
            drop(db);
            for _ in 0..2 {
                let mut db = Connection::open(&path).unwrap();
                db.pragma_update(None, "foreign_keys", true).unwrap();
                apply(&mut db, MIGRATIONS).unwrap();
                verify_existing_schema(&db).unwrap();
                // Reopening an upgraded volume with either previous binary
                // must fail before touching the migration log or any files.
                assert_eq!(
                    apply(&mut db, &manifest_up_to(baseline as u32))
                        .unwrap_err()
                        .code,
                    ErrorCode::StorageIncompatible
                );
                assert!(db.query_row("SELECT
                    (SELECT count(*) FROM message_moves)=2
                    AND EXISTS(SELECT 1 FROM message_moves WHERE message_id='m1' AND step='unknown')
                    AND EXISTS(SELECT 1 FROM message_moves WHERE message_id='m2' AND step='unsent')
                    AND EXISTS(SELECT 1 FROM message_set_aside WHERE archive_key='i:m3')
                    AND EXISTS(SELECT 1 FROM folder_preferences WHERE folder_id='f' AND keep_offline)
                    AND EXISTS(SELECT 1 FROM accounts WHERE id='a' AND offline_window='days7')
                    AND (SELECT count(*) FROM messages m JOIN message_bodies b ON b.message_id=m.id
                         WHERE b.raw_sha256=?1 AND b.raw_size=?2 AND m.body_state='ready'
                         AND ((m.id='copy' AND m.body_retention='authoritative' AND m.folder_id='saved')
                         OR (m.id='m3' AND m.body_retention='pinned' AND m.folder_id='f')))=2
                    AND NOT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
                    rusqlite::params![blob.sha256, i64::try_from(blob.size).unwrap()], |r| r.get::<_,bool>(0)).unwrap());
                assert_eq!(files.read(&blob).unwrap(), raw);
            }
        }
    }

    #[test]
    fn move_receipt_upgrade_preserves_claims_and_counts_only_surviving_work() {
        let (dir, mut db) = upstream_mailbox();
        db.execute_batch(
            "INSERT INTO message_moves(message_id, batch_id, account_id, mailbox_source_id, folder_id,
               uid_validity, uid, target_folder_id, due_at, started, created_at)
             SELECT id, 'b', 'a', 'src', 'f', 7, uid, 'g', 'later', uid=1, 't' FROM messages WHERE uid<3;",
        ).unwrap();
        // A later failure rolls back the entire mail upgrade.
        let mut broken = manifest_up_to(94);
        broken.push(Migration {
            version: 95,
            description: "fault",
            required_tables: &[],
            sql: "INVALID;",
        });
        assert!(apply(&mut db, &broken).is_err());
        assert_eq!(
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0))
                .unwrap(),
            93
        );
        assert!(db.prepare("SELECT * FROM message_move_batches").is_err());
        drop(db);
        for _ in 0..2 {
            let mut db = Connection::open(dir.path().join("mailx.sqlite3")).unwrap();
            apply(&mut db, MIGRATIONS).unwrap();
            let valid: bool = db.query_row(
                "SELECT (SELECT count(*) FROM message_move_batches) = 1
                  AND EXISTS(SELECT 1 FROM message_move_batches WHERE batch_id='b' AND executing=2 AND total=2 AND result_version=1)
                  AND EXISTS(SELECT 1 FROM message_moves WHERE message_id='m1' AND started=1 AND step='unknown' AND attempt_id IS NULL)
                  AND EXISTS(SELECT 1 FROM message_moves WHERE message_id='m2' AND started=0 AND step='unsent' AND due_at='later')
                  AND NOT EXISTS(SELECT 1 FROM message_move_resolutions)
                  AND NOT EXISTS(SELECT 1 FROM message_versions)
                  AND NOT EXISTS(SELECT 1 FROM message_content_pending)
                  AND NOT EXISTS(SELECT 1 FROM pragma_foreign_key_check)", [], |r| r.get(0),
            ).unwrap();
            assert!(valid);
            assert!(
                db.execute("UPDATE message_move_batches SET confirmed=1", [])
                    .is_err()
            );
        }
    }

    #[test]
    fn deletion_proof_upgrade_rolls_back_and_never_invents_old_authorization() {
        let (_dir, mut db) = upstream_mailbox();
        db.execute("INSERT INTO message_deletions(message_id,batch_id,account_id,mailbox_source_id,folder_id,uid_validity,uid,permanent,due_at,created_at)
            VALUES('m3','batch','a','src','f',7,3,1,'due','created')",[]).unwrap();
        let mut faulty = manifest_up_to(94);
        faulty.push(Migration {
            version: 95,
            description: "fault",
            required_tables: &[],
            sql: "INVALID;",
        });
        assert!(apply(&mut db, &faulty).is_err());
        for table in [
            "numbered_record_keys",
            "exchange_observations",
            "saved_copy_deletions",
            "unverified_deletions",
        ] {
            assert!(db.prepare(&format!("SELECT * FROM {table}")).is_err());
        }
        apply(&mut db, MIGRATIONS).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(
            db.query_row("SELECT message_id FROM unverified_deletions", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
            "m3"
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM saved_copy_deletions", [], |r| r
                .get::<_, u32>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn upstream_deletion_batch_cannot_resume_on_another_account_after_restart() {
        use crate::storage::Storage;
        use chrono::Utc;
        let (dir, db) = upstream_mailbox();
        db.execute_batch(
            "INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at,protocol_kind)
             VALUES('b',1,'Personal','personal@example.invalid','other','t','t','pop3');
             UPDATE folders SET account_id='b',mailbox_source_id='other' WHERE id='g';
             UPDATE messages SET account_id='b',mailbox_source_id='other',folder_id='g' WHERE id='m2';
             INSERT INTO message_deletions(message_id,batch_id,account_id,mailbox_source_id,
               folder_id,uid_validity,uid,permanent,due_at,created_at)
             SELECT id,'both',account_id,mailbox_source_id,folder_id,uid_validity,uid,1,
               '2020-01-01T00:00:00Z','2020-01-01T00:00:00Z' FROM messages WHERE id IN ('m1','m2');",
        ).unwrap();
        drop(db);
        let mut store = Storage::open(dir.path()).unwrap();
        let (claimed, returned) = store.claim_due_deletions("a", Utc::now()).unwrap();
        assert!(claimed.is_empty());
        assert_eq!(returned, 1);
        drop(store);
        let mut store = Storage::open(dir.path()).unwrap();
        let report = store.execute_local_deletions("b", Utc::now()).unwrap();
        assert_eq!(
            (report.deleted, report.moved_to_trash, report.abandoned),
            (0, 0, 1)
        );
        assert!(
            store
                .db
                .query_row(
                    "SELECT (SELECT count(*) FROM messages WHERE remote_state='present')=3
               AND NOT EXISTS(SELECT 1 FROM message_deletions)
               AND NOT EXISTS(SELECT 1 FROM unverified_deletions)
               AND NOT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
                    [],
                    |r| r.get::<_, bool>(0),
                )
                .unwrap()
        );
    }

    #[test]
    fn upstream_deletions_can_be_undone_but_never_claimed_even_with_a_trash_receipt() {
        use crate::storage::Storage;
        use chrono::Utc;
        for pop3 in [false, true] {
            let (dir, db) = upstream_mailbox();
            if pop3 {
                db.execute("UPDATE accounts SET protocol_kind='pop3'", [])
                    .unwrap();
            }
            db.execute_batch(
                "UPDATE folders SET role='trash' WHERE id='g';
                 INSERT INTO message_deletions(message_id,batch_id,account_id,mailbox_source_id,
                   folder_id,uid_validity,uid,target_folder_id,permanent,due_at,created_at,started,trash_copy)
                 SELECT id,id,account_id,mailbox_source_id,folder_id,uid_validity,uid,'g',0,
                   '2020-01-01T00:00:00Z','2020-01-01T00:00:00Z',uid>1,uid-1 FROM messages;",
            ).unwrap();
            drop(db);
            let mut store = Storage::open(dir.path()).unwrap();
            assert_eq!(store.cancel_deletion("m1").unwrap(), ["a"]);
            assert!(store.cancel_deletion("m2").is_err());
            assert_eq!(store.db.query_row(
                "SELECT count(*) FROM unverified_deletions u JOIN message_deletions d USING(message_id)
                 WHERE d.started=1 AND d.trash_copy IN (1,2)", [], |r| r.get::<_, u32>(0),
            ).unwrap(), 2);
            drop(store);
            let mut store = Storage::open(dir.path()).unwrap();
            if pop3 {
                let report = store.execute_local_deletions("a", Utc::now()).unwrap();
                assert_eq!(
                    (report.deleted, report.moved_to_trash, report.abandoned),
                    (0, 0, 2)
                );
            } else {
                let (claims, returned) = store.claim_due_deletions("a", Utc::now()).unwrap();
                assert!(claims.is_empty());
                assert_eq!(returned, 2);
            }
            assert!(store.db.query_row(
                "SELECT (SELECT count(*) FROM messages WHERE remote_state='present' AND folder_id='f')=3
                   AND NOT EXISTS(SELECT 1 FROM message_deletions)
                   AND NOT EXISTS(SELECT 1 FROM unverified_deletions)
                   AND NOT EXISTS(SELECT 1 FROM pragma_foreign_key_check)", [], |r| r.get::<_, bool>(0),
            ).unwrap());
        }
    }

    #[test]
    fn trash_copy_migration_keeps_waiting_deletions_unsent() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(74)).unwrap();
        // Parents are irrelevant here; the row only needs to survive the
        // column being added.
        db.pragma_update(None, "foreign_keys", false).unwrap();
        db.execute(
            "INSERT INTO message_deletions(
                message_id, batch_id, account_id, mailbox_source_id, folder_id,
                uid_validity, uid, target_folder_id, permanent, due_at, started,
                attempts, created_at
             ) VALUES (
                'm-73', 'b-73', 'acct-73', 'src-73', 'f-73', 9, 4, 't-73', 0,
                '2026-12-17T00:00:00.000Z', 1, 2, '2026-12-17T00:00:00.000Z'
             )",
            [],
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(MIGRATIONS.last().unwrap().version, 95);
        let (trash_copy, attempts): (i64, i64) = db
            .query_row(
                "SELECT trash_copy, attempts FROM message_deletions WHERE message_id = 'm-73'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((trash_copy, attempts), (0, 2));
        db.execute(
            "UPDATE message_deletions SET trash_copy = 2 WHERE message_id = 'm-73'",
            [],
        )
        .unwrap();
        assert!(
            db.execute(
                "UPDATE message_deletions SET trash_copy = 3 WHERE message_id = 'm-73'",
                [],
            )
            .is_err()
        );
        apply(&mut db, MIGRATIONS).unwrap();
    }

    #[test]
    fn migration_77_creates_reply_dismissals_and_cascades_on_account_delete() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &MIGRATIONS[..76]).unwrap();
        db.execute(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
             VALUES ('acct-77', 1, 'Test', 'u@example.test', 'src-77', '2026-12-20T00:00:00.000Z', '2026-12-20T00:00:00.000Z')",
            [],
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(MIGRATIONS.last().unwrap().version, 95);
        db.execute(
            "INSERT INTO message_reply_dismissals(account_id, mailbox_source_id, archive_key, dismissed_at)
             VALUES ('acct-77', 'src-77', 'm:abc@example.test', '2026-12-20T01:00:00.000Z')",
            [],
        )
        .unwrap();
        // PK uniqueness enforced.
        assert!(
            db.execute(
                "INSERT INTO message_reply_dismissals(account_id, mailbox_source_id, archive_key, dismissed_at)
                 VALUES ('acct-77', 'src-77', 'm:abc@example.test', '2026-12-20T02:00:00.000Z')",
                [],
            )
            .is_err()
        );
        // Deleting the owning account cascades to reply dismissals.
        db.execute("DELETE FROM accounts WHERE id = 'acct-77'", [])
            .unwrap();
        let remaining: i64 = db
            .query_row("SELECT COUNT(*) FROM message_reply_dismissals", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(remaining, 0);
        // Re-applying migrations is idempotent.
        apply(&mut db, MIGRATIONS).unwrap();
    }

    #[test]
    fn migration_78_adds_template_and_draft_recipient_columns() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &MIGRATIONS[..77]).unwrap();
        let tpl_id = "11111111-1111-4111-8111-111111111178";
        let acct_id = "22222222-2222-4222-8222-222222222278";
        let src_id = "33333333-3333-4333-8333-333333333378";
        let draft_id = "44444444-4444-4444-8444-444444444478";
        let mut_id = "55555555-5555-4555-8555-555555555578";
        db.execute(
            "INSERT INTO templates(id, name, subject, body_html, body_text, sort_order, created_at, updated_at)
             VALUES (?1, 'Weekly', 'Report', '<p>Hi</p>', 'Hi', 0, '2026-12-20T00:00:00.000Z', '2026-12-20T00:00:00.000Z')",
            [tpl_id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
             VALUES (?1, 1, 'Test', 'u@example.test', ?2, '2026-12-20T00:00:00.000Z', '2026-12-20T00:00:00.000Z')",
            [acct_id, src_id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO drafts(id, account_id, kind, to_addresses, cc_addresses, bcc_addresses, subject, body_text, created_at, updated_at, revision, client_mutation_id, create_canonical)
             VALUES (?1, ?2, 'new', '[]', '[]', '[]', '', '', '2026-12-20T00:00:00.000Z', '2026-12-20T00:00:00.000Z', 1, ?3, '{}')",
            [draft_id, acct_id, mut_id],
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(MIGRATIONS.last().unwrap().version, 95);
        let (to, cc, bcc): (String, String, String) = db
            .query_row(
                "SELECT to_addresses, cc_addresses, bcc_addresses FROM templates WHERE id = ?1",
                [tpl_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!((to.as_str(), cc.as_str(), bcc.as_str()), ("[]", "[]", "[]"));
        let tpl_recips: String = db
            .query_row(
                "SELECT template_recipients FROM drafts WHERE id = ?1",
                [draft_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(tpl_recips, "{}");
        // Re-applying migrations is idempotent.
        apply(&mut db, MIGRATIONS).unwrap();
    }

    #[test]
    fn manifest_must_start_at_one_and_be_contiguous() {
        let (_directory, mut db) = open_db();
        let invalid = [Migration {
            version: 2,
            description: "invalid",
            required_tables: &[],
            sql: V1,
        }];
        assert_eq!(
            apply(&mut db, &invalid).unwrap_err().code,
            ErrorCode::StorageIncompatible
        );
    }

    #[test]
    fn apply_and_storage_open_enable_wal_with_synchronous_normal() {
        let (directory, mut db) = open_db();
        apply(&mut db, MIGRATIONS).unwrap();
        let journal_mode: String = db
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        let synchronous: i64 = db
            .pragma_query_value(None, "synchronous", |row| row.get(0))
            .unwrap();
        assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
        assert_eq!(synchronous, 1, "expected PRAGMA synchronous = NORMAL (1)");
        drop(db);

        let storage = crate::storage::Storage::open(directory.path()).unwrap();
        let open_sync: i64 = storage
            .db
            .pragma_query_value(None, "synchronous", |row| row.get(0))
            .unwrap();
        assert_eq!(open_sync, 1);
    }

    #[test]
    fn durable_synchronous_guard_elevates_to_full_and_restores_normal() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &test_manifest()).unwrap();
        let read_sync = |conn: &Connection| -> i64 {
            conn.pragma_query_value(None, "synchronous", |row| row.get(0))
                .unwrap()
        };
        assert_eq!(read_sync(&db), 1);

        let observed = with_durable_synchronous_ref(&db, |conn| Ok(read_sync(conn))).unwrap();
        assert_eq!(observed, 2, "expected FULL (2) inside durable ref barrier");
        assert_eq!(read_sync(&db), 1, "expected NORMAL (1) restored after Ok");

        let observed_mut =
            with_durable_synchronous_mut(&mut db, |conn| Ok(read_sync(conn))).unwrap();
        assert_eq!(
            observed_mut, 2,
            "expected FULL (2) inside durable mut barrier"
        );
        assert_eq!(
            read_sync(&db),
            1,
            "expected NORMAL (1) restored after mut Ok"
        );

        let err = with_durable_synchronous_ref::<()>(&db, |conn| {
            assert_eq!(read_sync(conn), 2);
            Err(AppError::new(ErrorCode::Conflict))
        })
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::Conflict);
        assert_eq!(read_sync(&db), 1, "expected NORMAL (1) restored after Err");

        let err_mut = with_durable_synchronous_mut::<()>(&mut db, |conn| {
            assert_eq!(read_sync(conn), 2);
            Err(AppError::new(ErrorCode::Conflict))
        })
        .unwrap_err();
        assert_eq!(err_mut.code, ErrorCode::Conflict);
        assert_eq!(
            read_sync(&db),
            1,
            "expected NORMAL (1) restored after mut Err"
        );

        // Nested autocommit re-entrancy must keep FULL until the outer guard drops.
        with_durable_synchronous_ref(&db, |outer| {
            assert_eq!(read_sync(outer), 2);
            with_durable_synchronous_ref(outer, |inner| {
                assert_eq!(read_sync(inner), 2);
                Ok(())
            })?;
            assert_eq!(
                read_sync(outer),
                2,
                "inner guard must not prematurely downgrade outer FULL barrier"
            );
            Ok(())
        })
        .unwrap();
        assert_eq!(read_sync(&db), 1);

        // Open transactions must be rejected rather than silently downgraded to NORMAL.
        let tx = db.transaction().unwrap();
        assert_eq!(
            with_durable_synchronous_ref(&tx, |_| Ok(()))
                .unwrap_err()
                .code,
            ErrorCode::Internal
        );
        tx.commit().unwrap();
        assert_eq!(read_sync(&db), 1);

        // Panic unwind (even with an unclosed raw SQL transaction) rolls back and restores NORMAL.
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = with_durable_synchronous_mut::<()>(&mut db, |conn| {
                assert_eq!(read_sync(conn), 2);
                conn.execute_batch("BEGIN IMMEDIATE").unwrap();
                panic!("synthetic panic inside durable barrier");
            });
        }));
        assert!(panicked.is_err());
        assert!(db.is_autocommit());
        assert_eq!(
            read_sync(&db),
            1,
            "expected NORMAL (1) restored after panic unwind"
        );
    }

    #[test]
    fn external_barriers_restore_synchronous_normal_after_completion() {
        let directory = TempDir::new().unwrap();
        let mut storage = crate::storage::Storage::open(directory.path()).unwrap();
        let read_sync = |conn: &Connection| -> i64 {
            conn.pragma_query_value(None, "synchronous", |row| row.get(0))
                .unwrap()
        };
        assert_eq!(read_sync(&storage.db), 1);

        assert_eq!(
            storage
                .mark_data_started("missing-outbox", chrono::Utc::now())
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        assert_eq!(read_sync(&storage.db), 1);

        assert_eq!(
            storage
                .remove_account(&crate::accounts::types::RemoveAccountRequest {
                    account_id: "00000000-0000-4000-8000-000000000001".into(),
                    expected_revision: 1,
                    confirm_authoritative_destroy: false,
                })
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
        assert_eq!(read_sync(&storage.db), 1);
    }

    #[test]
    fn migration_76_backfills_response_flags_and_expands_flag_changes() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(75)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at)
             VALUES ('a',1,'Work','me@example.test','src','t','t'),
                    ('b',1,'Other','other@example.test','src-b','t','t');
             INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,attributes,unread_count,total_count,synced_at)
             VALUES ('inbox','a','src','INBOX','INBOX','inbox',1,'[]',0,0,'t'),
                    ('sent','a','src','Sent','Sent','sent',1,'[]',0,0,'t'),
                    ('drafts','a','src','Drafts','Drafts','drafts',1,'[]',0,0,'t'),
                    ('sent-b','b','src-b','Sent','Sent','sent',1,'[]',0,0,'t');
             INSERT INTO messages(id,account_id,mailbox_source_id,folder_id,uid_validity,uid,message_id_header,subject,from_name,from_address,to_addresses,cc_addresses,reply_to_addresses,received_at,sent_at,size,is_read,is_flagged,flags,has_attachment,remote_state,updated_at)
             VALUES ('m-answered','a','src','inbox',1,1,'ans@example.test','One','Alice','alice@example.test','[]','[]','[]','2026-10-01T00:00:00.000Z',NULL,10,1,0,'[\"\\\\Seen\",\"\\\\answered\"]',0,'present','t'),
                    ('m-forwarded','a','src','inbox',1,2,'fwd@example.test','Two','Bob','bob@example.test','[]','[]','[]','2026-10-01T00:01:00.000Z',NULL,10,1,0,'[\"\\\\Seen\",\"$Forwarded\"]',0,'present','t'),
                    ('m-forwarded-plain','a','src','inbox',1,5,'fwd2@example.test','Two B','Bob','bob@example.test','[]','[]','[]','2026-10-01T00:01:30.000Z',NULL,10,1,0,'[\"\\\\Seen\",\"forwarded\"]',0,'present','t'),
                    ('m-sent-linked','a','src','inbox',1,3,'orig@example.test','Three','Cara','cara@example.test','[]','[]','[]','2026-10-01T00:02:00.000Z',NULL,10,1,0,'[\"\\\\Seen\"]',0,'present','t'),
                    ('m-plain','a','src','inbox',1,4,'plain@example.test','Four','Dan','dan@example.test','[]','[]','[]','2026-10-01T00:03:00.000Z',NULL,10,1,0,'[\"\\\\Seen\"]',0,'present','t'),
                    ('m-null-mid','a','src','inbox',1,6,NULL,'Null Mid','Eve','eve@example.test','[]','[]','[]','2026-10-01T00:03:10.000Z',NULL,10,1,0,'[\"\\\\Seen\"]',0,'present','t'),
                    ('m-empty-mid','a','src','inbox',1,7,'','Empty Mid','Eve','eve@example.test','[]','[]','[]','2026-10-01T00:03:20.000Z',NULL,10,1,0,'[\"\\\\Seen\"]',0,'present','t'),
                    ('m-deleted-reply-target','a','src','inbox',1,8,'del-target@example.test','Deleted Reply Target','Eve','eve@example.test','[]','[]','[]','2026-10-01T00:03:30.000Z',NULL,10,1,0,'[\"\\\\Seen\"]',0,'present','t'),
                    ('m-draft-reply-target','a','src','inbox',1,9,'draft-target@example.test','Draft Reply Target','Eve','eve@example.test','[]','[]','[]','2026-10-01T00:03:40.000Z',NULL,10,1,0,'[\"\\\\Seen\"]',0,'present','t');
             INSERT INTO messages(id,account_id,mailbox_source_id,folder_id,uid_validity,uid,message_id_header,in_reply_to,subject,from_name,from_address,to_addresses,cc_addresses,reply_to_addresses,received_at,sent_at,size,is_read,is_flagged,flags,has_attachment,remote_state,updated_at)
             VALUES ('m-reply','a','src','sent',1,10,'reply@example.test','orig@example.test','Re: Three','Me','me@example.test','[]','[]','[]','2026-10-01T00:05:00.000Z',NULL,10,1,0,'[\"\\\\Seen\"]',0,'present','t'),
                    ('m-reply-deleted','a','src','sent',1,11,'reply-del@example.test','del-target@example.test','Re: Del','Me','me@example.test','[]','[]','[]','2026-10-01T00:05:10.000Z',NULL,10,1,0,'[\"\\\\Seen\"]',0,'deleted','t'),
                    ('m-reply-draft','a','src','drafts',1,12,'reply-draft@example.test','draft-target@example.test','Re: Draft','Me','me@example.test','[]','[]','[]','2026-10-01T00:05:20.000Z',NULL,10,1,0,'[\"\\\\Seen\"]',0,'present','t'),
                    ('m-reply-empty-irt','a','src','sent',1,13,'reply-empty@example.test','','Empty IRT','Me','me@example.test','[]','[]','[]','2026-10-01T00:05:30.000Z',NULL,10,1,0,'[\"\\\\Seen\"]',0,'present','t'),
                    ('m-reply-other-account','b','src-b','sent-b',1,1,'reply-b@example.test','plain@example.test','Re: Cross Account','Other','other@example.test','[]','[]','[]','2026-10-01T00:05:40.000Z',NULL,10,1,0,'[\"\\\\Seen\"]',0,'present','t');
             INSERT INTO flag_changes(message_id,flag,wanted,state,attempts,created_at,updated_at)
             VALUES ('m-plain','seen',0,'pending',1,'t','t');",
        )
        .unwrap();

        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(MIGRATIONS.last().unwrap().version, 95);

        let flags_of = |id: &str| -> (bool, bool) {
            db.query_row(
                "SELECT is_replied, is_forwarded FROM messages WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
        };
        assert_eq!(flags_of("m-answered"), (true, false));
        assert_eq!(flags_of("m-forwarded"), (false, true));
        assert_eq!(flags_of("m-forwarded-plain"), (false, true));
        assert_eq!(flags_of("m-sent-linked"), (true, false));
        assert_eq!(flags_of("m-plain"), (false, false));
        assert_eq!(flags_of("m-null-mid"), (false, false));
        assert_eq!(flags_of("m-empty-mid"), (false, false));
        assert_eq!(flags_of("m-deleted-reply-target"), (false, false));
        assert_eq!(flags_of("m-draft-reply-target"), (false, false));

        let preserved: (String, i64, i64) = db
            .query_row(
                "SELECT flag, wanted, attempts FROM flag_changes WHERE message_id = 'm-plain'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(preserved, ("seen".into(), 0, 1));

        db.execute(
            "INSERT INTO flag_changes(message_id,flag,wanted,state,attempts,created_at,updated_at)
             VALUES ('m-plain','answered',1,'pending',0,'t','t'),
                    ('m-plain','forwarded',1,'pending',0,'t','t')",
            [],
        )
        .unwrap();
        assert!(
            db.execute(
                "INSERT INTO flag_changes(message_id,flag,wanted,state,attempts,created_at,updated_at)
                 VALUES ('m-plain','bogus',1,'pending',0,'t','t')",
                [],
            )
            .is_err()
        );
    }

    #[test]
    fn migration_76_accepts_v0_9_7_legacy_checksum_and_rejects_tampered_checksum() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(76)).unwrap();
        db.execute(
            "UPDATE schema_migrations SET checksum = ?1 WHERE version = 76",
            [LEGACY_0076_V0_9_7_CHECKSUM],
        )
        .unwrap();

        // Upgrades from v76 with the retired v0.9.7 checksum to latest without re-running 76.
        apply(&mut db, MIGRATIONS).unwrap();
        let user_version: u32 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(user_version, MIGRATIONS.last().unwrap().version);
        let saved: String = db
            .query_row(
                "SELECT checksum FROM schema_migrations WHERE version = 76",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(saved, LEGACY_0076_V0_9_7_CHECKSUM);

        // Re-opening at latest with the legacy v0.9.7 checksum succeeds as a no-op.
        apply(&mut db, MIGRATIONS).unwrap();

        // Any other checksum mismatch at version 76 is still rejected.
        db.execute(
            "UPDATE schema_migrations SET checksum = ?1 WHERE version = 76",
            ["0000000000000000000000000000000000000000000000000000000000000000"],
        )
        .unwrap();
        assert_eq!(
            apply(&mut db, MIGRATIONS).unwrap_err().code,
            ErrorCode::StorageIncompatible
        );
    }

    #[test]
    fn migration_76_sent_backfill_uses_folder_and_message_id_indexes() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(75)).unwrap();

        // Verify the SQLite query plan for the Sent In-Reply-To backfill uses
        // `messages_by_folder` and `messages_by_message_id` instead of an O(N^2)
        // correlated scan over `messages_by_account`.
        {
            let tx = db.transaction().unwrap();
            tx.execute_batch(
                "ALTER TABLE messages ADD COLUMN is_replied INTEGER NOT NULL DEFAULT 0 CHECK (is_replied IN (0, 1));",
            )
            .unwrap();
            let mut stmt = tx
                .prepare(
                    "EXPLAIN QUERY PLAN
                     WITH replied_targets(account_id, message_id_header) AS MATERIALIZED (
                         SELECT DISTINCT sent.account_id, sent.in_reply_to
                         FROM folders sf
                         CROSS JOIN messages sent
                           ON sent.folder_id = sf.id
                          AND sent.account_id = sf.account_id
                          AND sent.mailbox_source_id = sf.mailbox_source_id
                         WHERE sf.role = 'sent'
                           AND sent.remote_state = 'present'
                           AND COALESCE(sent.in_reply_to, '') <> ''
                     )
                     UPDATE messages
                     SET is_replied = 1
                     WHERE (account_id, message_id_header) IN (
                         SELECT account_id, message_id_header FROM replied_targets
                     )
                       AND is_replied = 0",
                )
                .unwrap();
            let details: Vec<String> = stmt
                .query_map([], |row| row.get::<_, String>(3))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            let plan = details.join("\n");
            assert!(
                plan.contains("messages_by_folder"),
                "expected messages_by_folder in query plan:\n{plan}"
            );
            assert!(
                plan.contains("messages_by_message_id"),
                "expected messages_by_message_id in query plan:\n{plan}"
            );
            assert!(
                !plan.contains("CORRELATED SCALAR SUBQUERY"),
                "unexpected correlated subquery in query plan:\n{plan}"
            );
            // Roll back the temporary column before running the real migration.
        }

        // Seed 5,000 inbox messages and 1,000 sent messages (200 replies) and confirm
        // migration 76 completes quickly and backfills the exact 200 targets.
        {
            let tx = db.transaction().unwrap();
            tx.execute_batch(
                "INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at)
                 VALUES ('a',1,'Work','me@example.test','src','t','t');
                 INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,attributes,unread_count,total_count,synced_at)
                 VALUES ('inbox','a','src','INBOX','INBOX','inbox',1,'[]',0,0,'t'),
                        ('sent','a','src','Sent','Sent','sent',1,'[]',0,0,'t');",
            )
            .unwrap();
            let mut insert_msg = tx
                .prepare(
                    "INSERT INTO messages(id,account_id,mailbox_source_id,folder_id,uid_validity,uid,message_id_header,in_reply_to,subject,from_name,from_address,to_addresses,cc_addresses,reply_to_addresses,received_at,sent_at,size,is_read,is_flagged,flags,has_attachment,remote_state,updated_at)
                     VALUES (?1,'a','src',?2,1,?3,?4,?5,'Subj','Sender','s@example.test','[]','[]','[]','2026-10-01T00:00:00.000Z',NULL,10,1,0,'[\"\\\\Seen\"]',0,'present','t')",
                )
                .unwrap();
            for i in 0..5_000i64 {
                insert_msg
                    .execute(rusqlite::params![
                        format!("in-{i}"),
                        "inbox",
                        i + 1,
                        format!("<in-{i}@example.test>"),
                        Option::<String>::None,
                    ])
                    .unwrap();
            }
            for i in 0..1_000i64 {
                let irt = (i < 200).then(|| format!("<in-{i}@example.test>"));
                insert_msg
                    .execute(rusqlite::params![
                        format!("sent-{i}"),
                        "sent",
                        i + 1,
                        format!("<sent-{i}@example.test>"),
                        irt,
                    ])
                    .unwrap();
            }
            drop(insert_msg);
            tx.commit().unwrap();
        }

        let started = std::time::Instant::now();
        apply(&mut db, &manifest_up_to(76)).unwrap();
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_secs(5),
            "migration 76 took too long on 6,000 messages: {elapsed:?}"
        );
        apply(&mut db, MIGRATIONS).unwrap();

        let replied_count: i64 = db
            .query_row(
                "SELECT count(*) FROM messages WHERE is_replied = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(replied_count, 200);
    }

    fn split_sql_statements(sql: &str) -> Vec<&str> {
        let bytes = sql.as_bytes();
        let len = bytes.len();
        let mut statements = Vec::new();
        let mut start = 0usize;
        let mut i = 0usize;
        let mut in_single = false;
        let mut in_double = false;
        let mut in_backtick = false;
        let mut in_bracket = false;
        let mut in_line_comment = false;
        let mut in_block_comment = false;
        let mut in_trigger_body = false;
        let mut case_depth = 0usize;

        let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
        let mut word_buf = String::new();
        let mut seen_create = false;
        let mut is_trigger_stmt = false;

        while i < len {
            let b = bytes[i];
            if in_line_comment {
                if b == b'\n' {
                    in_line_comment = false;
                }
                i += 1;
                continue;
            }
            if in_block_comment {
                if b == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    in_block_comment = false;
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            if in_single {
                if b == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                    } else {
                        in_single = false;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
                continue;
            }
            if in_double {
                if b == b'"' {
                    if i + 1 < len && bytes[i + 1] == b'"' {
                        i += 2;
                    } else {
                        in_double = false;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
                continue;
            }
            if in_backtick {
                if b == b'`' {
                    if i + 1 < len && bytes[i + 1] == b'`' {
                        i += 2;
                    } else {
                        in_backtick = false;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
                continue;
            }
            if in_bracket {
                if b == b']' {
                    in_bracket = false;
                }
                i += 1;
                continue;
            }

            if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
                in_line_comment = true;
                i += 2;
                continue;
            }
            if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                in_block_comment = true;
                i += 2;
                continue;
            }
            if b == b'\'' {
                in_single = true;
                i += 1;
                continue;
            }
            if b == b'"' {
                in_double = true;
                i += 1;
                continue;
            }
            if b == b'`' {
                in_backtick = true;
                i += 1;
                continue;
            }
            if b == b'[' {
                in_bracket = true;
                i += 1;
                continue;
            }

            if is_ident(b) {
                word_buf.clear();
                while i < len && is_ident(bytes[i]) {
                    word_buf.push((bytes[i] as char).to_ascii_uppercase());
                    i += 1;
                }
                match word_buf.as_str() {
                    "CREATE" if !in_trigger_body => seen_create = true,
                    "TRIGGER" if seen_create && !in_trigger_body => is_trigger_stmt = true,
                    "BEGIN" if is_trigger_stmt && !in_trigger_body => in_trigger_body = true,
                    "CASE" if in_trigger_body => case_depth += 1,
                    "END" if in_trigger_body => {
                        if case_depth > 0 {
                            case_depth -= 1;
                        } else {
                            in_trigger_body = false;
                        }
                    }
                    _ => {}
                }
                continue;
            }

            if b == b';' && !in_trigger_body {
                let slice = sql[start..=i].trim();
                if !slice.is_empty() {
                    statements.push(slice);
                }
                start = i + 1;
                seen_create = false;
                is_trigger_stmt = false;
                case_depth = 0;
            }
            i += 1;
        }
        let tail = sql[start..].trim();
        if !tail.is_empty() {
            statements.push(tail);
        }
        statements
    }

    fn strip_leading_sql_comments(mut sql: &str) -> &str {
        loop {
            sql = sql.trim_start();
            if let Some(rest) = sql.strip_prefix("--") {
                sql = rest.split_once('\n').map_or("", |(_, after)| after);
            } else if let Some(rest) = sql.strip_prefix("/*") {
                sql = rest.split_once("*/").map_or("", |(_, after)| after);
            } else {
                return sql;
            }
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum SqlTokenKind {
        Word(String),
        Ident(String),
        Punct(char),
        Other,
    }

    #[derive(Debug, Clone)]
    struct SqlToken {
        kind: SqlTokenKind,
        start: usize,
        end: usize,
    }

    fn tokenize_sql(sql: &str) -> Vec<SqlToken> {
        let bytes = sql.as_bytes();
        let len = bytes.len();
        let mut tokens = Vec::new();
        let mut i = 0usize;
        let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';

        while i < len {
            let b = bytes[i];
            if b.is_ascii_whitespace() {
                i += 1;
                continue;
            }
            if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
                i += 2;
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                i += 2;
                while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(len);
                continue;
            }
            if b == b'\'' {
                let start = i;
                i += 1;
                while i < len {
                    if bytes[i] == b'\'' {
                        if i + 1 < len && bytes[i + 1] == b'\'' {
                            i += 2;
                        } else {
                            i += 1;
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                tokens.push(SqlToken {
                    kind: SqlTokenKind::Other,
                    start,
                    end: i,
                });
                continue;
            }
            if b == b'"' || b == b'`' {
                let quote = b;
                let start = i;
                i += 1;
                let mut ident = String::new();
                while i < len {
                    if bytes[i] == quote {
                        if i + 1 < len && bytes[i + 1] == quote {
                            ident.push(quote as char);
                            i += 2;
                        } else {
                            i += 1;
                            break;
                        }
                    } else {
                        ident.push(bytes[i] as char);
                        i += 1;
                    }
                }
                tokens.push(SqlToken {
                    kind: SqlTokenKind::Ident(ident),
                    start,
                    end: i,
                });
                continue;
            }
            if b == b'[' {
                let start = i;
                i += 1;
                let mut ident = String::new();
                while i < len && bytes[i] != b']' {
                    ident.push(bytes[i] as char);
                    i += 1;
                }
                if i < len {
                    i += 1;
                }
                tokens.push(SqlToken {
                    kind: SqlTokenKind::Ident(ident),
                    start,
                    end: i,
                });
                continue;
            }
            if is_ident(b) {
                let start = i;
                let mut word = String::new();
                while i < len && is_ident(bytes[i]) {
                    word.push(bytes[i] as char);
                    i += 1;
                }
                tokens.push(SqlToken {
                    kind: SqlTokenKind::Word(word),
                    start,
                    end: i,
                });
                continue;
            }
            let start = i;
            i += 1;
            tokens.push(SqlToken {
                kind: SqlTokenKind::Punct(b as char),
                start,
                end: i,
            });
        }
        tokens
    }

    fn is_dml_statement(tokens: &[SqlToken]) -> bool {
        let Some(SqlTokenKind::Word(first)) = tokens.first().map(|t| &t.kind) else {
            return false;
        };
        match first.to_ascii_uppercase().as_str() {
            "UPDATE" | "DELETE" | "WITH" | "REPLACE" => true,
            "INSERT" => tokens.iter().skip(1).any(
                |t| matches!(&t.kind, SqlTokenKind::Word(w) if w.eq_ignore_ascii_case("SELECT")),
            ),
            _ => false,
        }
    }

    fn extract_trigger_body<'a>(sql: &'a str, tokens: &[SqlToken]) -> Option<&'a str> {
        let is_trigger = match (
            tokens.first().map(|t| &t.kind),
            tokens.get(1).map(|t| &t.kind),
            tokens.get(2).map(|t| &t.kind),
        ) {
            (Some(SqlTokenKind::Word(a)), Some(SqlTokenKind::Word(b)), _)
                if a.eq_ignore_ascii_case("CREATE") && b.eq_ignore_ascii_case("TRIGGER") =>
            {
                true
            }
            (
                Some(SqlTokenKind::Word(a)),
                Some(SqlTokenKind::Word(b)),
                Some(SqlTokenKind::Word(c)),
            ) if a.eq_ignore_ascii_case("CREATE")
                && (b.eq_ignore_ascii_case("TEMP") || b.eq_ignore_ascii_case("TEMPORARY"))
                && c.eq_ignore_ascii_case("TRIGGER") =>
            {
                true
            }
            _ => false,
        };
        if !is_trigger {
            return None;
        }
        let mut begin_end = None;
        let mut case_depth = 0usize;
        for token in tokens {
            let SqlTokenKind::Word(word) = &token.kind else {
                continue;
            };
            if begin_end.is_none() {
                if word.eq_ignore_ascii_case("BEGIN") {
                    begin_end = Some(token.end);
                }
            } else if word.eq_ignore_ascii_case("CASE") {
                case_depth += 1;
            } else if word.eq_ignore_ascii_case("END") {
                if case_depth > 0 {
                    case_depth -= 1;
                } else {
                    return begin_end.map(|start| &sql[start..token.start]);
                }
            }
        }
        None
    }

    fn replace_trigger_row_refs(sql: &str) -> String {
        let tokens = tokenize_sql(sql);
        let mut out = String::with_capacity(sql.len());
        let mut cursor = 0usize;
        let mut i = 0usize;
        while i + 2 < tokens.len() {
            let prev_is_dot = i > 0 && matches!(tokens[i - 1].kind, SqlTokenKind::Punct('.'));
            let is_row_ref = !prev_is_dot
                && matches!(
                    &tokens[i].kind,
                    SqlTokenKind::Word(w)
                        if w.eq_ignore_ascii_case("OLD") || w.eq_ignore_ascii_case("NEW")
                )
                && matches!(tokens[i + 1].kind, SqlTokenKind::Punct('.'))
                && matches!(
                    tokens[i + 2].kind,
                    SqlTokenKind::Word(_) | SqlTokenKind::Ident(_)
                );
            if is_row_ref {
                out.push_str(&sql[cursor..tokens[i].start]);
                out.push_str("NULL");
                cursor = tokens[i + 2].end;
                i += 3;
            } else {
                i += 1;
            }
        }
        out.push_str(&sql[cursor..]);
        out
    }

    fn extract_table_aliases(tokens: &[SqlToken]) -> std::collections::HashMap<String, String> {
        const CLAUSE_KEYWORDS: &[&str] = &[
            "AS",
            "CROSS",
            "EXCEPT",
            "FULL",
            "GROUP",
            "HAVING",
            "INDEXED",
            "INNER",
            "INTERSECT",
            "JOIN",
            "LEFT",
            "LIMIT",
            "NATURAL",
            "NOT",
            "ON",
            "ORDER",
            "OUTER",
            "RIGHT",
            "SELECT",
            "SET",
            "UNION",
            "USING",
            "VALUES",
            "WHERE",
            "WINDOW",
        ];

        fn ident_lower(token: &SqlToken) -> Option<String> {
            match &token.kind {
                SqlTokenKind::Word(w) | SqlTokenKind::Ident(w) => Some(w.to_ascii_lowercase()),
                _ => None,
            }
        }

        fn parse_table_ref(
            tokens: &[SqlToken],
            mut idx: usize,
            aliases: &mut std::collections::HashMap<String, String>,
        ) -> usize {
            let Some(mut table) = tokens.get(idx).and_then(ident_lower) else {
                return idx;
            };
            // Skip table-valued functions like `json_each(...)`.
            if matches!(
                tokens.get(idx + 1).map(|t| &t.kind),
                Some(SqlTokenKind::Punct('('))
            ) {
                return idx + 1;
            }
            // Handle optional `schema.table`.
            if matches!(
                tokens.get(idx + 1).map(|t| &t.kind),
                Some(SqlTokenKind::Punct('.'))
            ) && let Some(qualified_table) = tokens.get(idx + 2).and_then(ident_lower)
            {
                table = qualified_table;
                idx += 3;
            } else {
                idx += 1;
            }
            aliases.insert(table.clone(), table.clone());

            if matches!(
                tokens.get(idx).map(|t| &t.kind),
                Some(SqlTokenKind::Word(w)) if w.eq_ignore_ascii_case("AS")
            ) {
                if let Some(alias) = tokens.get(idx + 1).and_then(ident_lower) {
                    aliases.insert(alias, table);
                    return idx + 2;
                }
                return idx + 1;
            }
            if let Some(tok) = tokens.get(idx) {
                let is_clause_keyword = matches!(
                    &tok.kind,
                    SqlTokenKind::Word(w)
                        if CLAUSE_KEYWORDS.iter().any(|kw| w.eq_ignore_ascii_case(kw))
                );
                if !is_clause_keyword && let Some(alias) = ident_lower(tok) {
                    aliases.insert(alias, table);
                    return idx + 1;
                }
            }
            idx
        }

        let mut aliases = std::collections::HashMap::new();
        let mut i = 0usize;
        while i < tokens.len() {
            let SqlTokenKind::Word(word) = &tokens[i].kind else {
                i += 1;
                continue;
            };
            if word.eq_ignore_ascii_case("FROM") || word.eq_ignore_ascii_case("JOIN") {
                let mut next = parse_table_ref(tokens, i + 1, &mut aliases);
                if word.eq_ignore_ascii_case("FROM") {
                    while matches!(
                        tokens.get(next).map(|t| &t.kind),
                        Some(SqlTokenKind::Punct(','))
                    ) {
                        next = parse_table_ref(tokens, next + 1, &mut aliases);
                    }
                }
                i = next;
                continue;
            }
            if word.eq_ignore_ascii_case("UPDATE") {
                let mut target = i + 1;
                if matches!(
                    tokens.get(target).map(|t| &t.kind),
                    Some(SqlTokenKind::Word(w)) if w.eq_ignore_ascii_case("OR")
                ) {
                    target += 2;
                }
                i = parse_table_ref(tokens, target, &mut aliases);
                continue;
            }
            i += 1;
        }
        aliases
    }

    fn uses_broad_index(detail: &str, idx: &str) -> bool {
        for prefix in ["USING INDEX ", "USING COVERING INDEX "] {
            let needle = format!("{prefix}{idx}");
            if let Some(pos) = detail.find(&needle) {
                let after = &detail[pos + needle.len()..];
                if after.is_empty() || after.starts_with(' ') || after.starts_with('(') {
                    return true;
                }
            }
        }
        false
    }

    fn scanned_table_name(
        detail: &str,
        aliases: &std::collections::HashMap<String, String>,
    ) -> Option<String> {
        let rest = detail.strip_prefix("SCAN ")?;
        if rest.starts_with("SUBQUERY")
            || rest.starts_with("CONSTANT ROW")
            || rest.starts_with("CO-ROUTINE")
            || detail.contains("json_each")
        {
            return None;
        }
        let raw_ident = rest.split_whitespace().next()?;
        let normalized = raw_ident
            .trim_matches(|c| matches!(c, '"' | '`' | '[' | ']'))
            .to_ascii_lowercase();
        Some(aliases.get(&normalized).cloned().unwrap_or(normalized))
    }

    fn audit_single_dml_plan(
        tx: &rusqlite::Transaction<'_>,
        version: u32,
        sql: &str,
        explicitly_allowed: bool,
    ) -> Result<(), String> {
        const LARGE_TABLES: &[&str] = &[
            "messages",
            "message_bodies",
            "message_parts",
            "search_docs",
            "search_fts",
            "pop3_uidl_state",
        ];
        const BROAD_INDEXES: &[&str] = &[
            "messages_by_account",
            "messages_by_folder",
            "messages_detected_category",
            "messages_pending_rethread",
            "messages_starred_unread",
            "messages_by_sender",
            "messages_by_sender_name",
            "messages_by_sender_scope",
            "messages_unread_by_sender",
        ];

        let tokens = tokenize_sql(sql);
        if !is_dml_statement(&tokens) || explicitly_allowed {
            return Ok(());
        }
        let aliases = extract_table_aliases(&tokens);
        let touches_large_table = aliases
            .values()
            .any(|table| LARGE_TABLES.contains(&table.as_str()));
        if !touches_large_table {
            return Ok(());
        }

        let explain_sql = format!("EXPLAIN QUERY PLAN {sql}");
        let mut stmt = tx
            .prepare(&explain_sql)
            .map_err(|e| format!("v{version}: EXPLAIN QUERY PLAN failed: {e}\nSQL:\n{sql}"))?;
        let rows: Vec<(i64, i64, String)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(3)?)))
            .map_err(|e| format!("v{version}: explain query_map failed: {e}"))?
            .collect::<Result<_, _>>()
            .map_err(|e| format!("v{version}: explain collect failed: {e}"))?;

        let mut correlated_nodes = std::collections::HashSet::new();
        for (id, parent, detail) in &rows {
            if (detail.contains("CORRELATED ") && detail.contains("SUBQUERY"))
                || correlated_nodes.contains(parent)
            {
                correlated_nodes.insert(*id);
                if detail.contains("CORRELATED ") && detail.contains("SUBQUERY") {
                    continue;
                }
                let is_large_scan = scanned_table_name(detail, &aliases)
                    .is_some_and(|table| LARGE_TABLES.contains(&table.as_str()));
                let is_broad_index = BROAD_INDEXES
                    .iter()
                    .any(|idx| uses_broad_index(detail, idx));
                if is_large_scan || is_broad_index {
                    let plan = rows
                        .iter()
                        .map(|(id, parent, d)| format!("  ({id}, parent={parent}) {d}"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    return Err(format!(
                        "migration v{version} contains a correlated large-table scan:\n  offending step: {detail}\nplan:\n{plan}\nSQL:\n{sql}"
                    ));
                }
            }
        }
        Ok(())
    }

    fn audit_migration_dml_plans(
        db: &mut Connection,
        migrations: &[Migration],
    ) -> Result<(), String> {
        for migration in migrations {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| format!("v{}: failed to start tx: {e}", migration.version))?;
            for raw_stmt in split_sql_statements(migration.sql) {
                let trimmed = strip_leading_sql_comments(raw_stmt);
                let explicitly_allowed = raw_stmt.contains("-- mailx-allow-correlated-scan:");
                let tokens = tokenize_sql(trimmed);

                if let Some(body) = extract_trigger_body(trimmed, &tokens) {
                    for trigger_stmt in split_sql_statements(body) {
                        let inner_allowed = explicitly_allowed
                            || trigger_stmt.contains("-- mailx-allow-correlated-scan:");
                        let normalized =
                            replace_trigger_row_refs(strip_leading_sql_comments(trigger_stmt));
                        audit_single_dml_plan(&tx, migration.version, &normalized, inner_allowed)?;
                    }
                } else {
                    audit_single_dml_plan(&tx, migration.version, trimmed, explicitly_allowed)?;
                }

                tx.execute_batch(raw_stmt).map_err(|e| {
                    format!(
                        "v{}: execute_batch failed: {e}\nSQL:\n{raw_stmt}",
                        migration.version
                    )
                })?;
            }
            tx.execute(
                "INSERT INTO schema_migrations(version, checksum) VALUES (?1, ?2)",
                (migration.version, checksum(migration.sql)),
            )
            .map_err(|e| {
                format!(
                    "v{}: record schema_migrations failed: {e}",
                    migration.version
                )
            })?;
            tx.pragma_update(None, "user_version", migration.version)
                .map_err(|e| format!("v{}: update user_version failed: {e}", migration.version))?;
            tx.commit()
                .map_err(|e| format!("v{}: commit failed: {e}", migration.version))?;
        }
        Ok(())
    }

    #[test]
    fn production_migrations_dml_avoid_correlated_large_table_scans() {
        let (_directory, mut db) = open_db();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        if let Err(report) = audit_migration_dml_plans(&mut db, MIGRATIONS) {
            panic!("{report}");
        }

        // Negative control 1: verify the retired v0.9.7 O(N^2) correlated
        // EXISTS backfill is rejected by the audit with the offending index.
        let (_dir2, mut db2) = open_db();
        db2.pragma_update(None, "foreign_keys", true).unwrap();
        apply(&mut db2, &manifest_up_to(75)).unwrap();
        let bad_0076 = [Migration {
            version: 76,
            description: "retired v0.9.7 correlated exists backfill",
            required_tables: &["messages"],
            sql: "
                ALTER TABLE messages ADD COLUMN is_replied INTEGER NOT NULL DEFAULT 0 CHECK (is_replied IN (0, 1));
                UPDATE messages
                SET is_replied = 1
                WHERE is_replied = 0
                  AND COALESCE(message_id_header, '') <> ''
                  AND EXISTS (
                    SELECT 1 FROM messages sent
                    JOIN folders sf ON sf.id = sent.folder_id
                      AND sf.account_id = sent.account_id
                      AND sf.mailbox_source_id = sent.mailbox_source_id
                    WHERE sent.account_id = messages.account_id
                      AND sent.remote_state = 'present'
                      AND sf.role = 'sent'
                      AND sent.in_reply_to = messages.message_id_header
                  );
            ",
        }];
        let err = audit_migration_dml_plans(&mut db2, &bad_0076)
            .expect_err("retired v0.9.7 O(N^2) migration must be rejected");
        assert!(
            err.contains("messages_by_account"),
            "expected audit failure to cite messages_by_account, got:\n{err}"
        );

        // Negative control 2: correlated EXISTS using USING COVERING INDEX on a
        // broad index must also be rejected.
        let (_dir3, mut db3) = open_db();
        db3.pragma_update(None, "foreign_keys", true).unwrap();
        apply(&mut db3, MIGRATIONS).unwrap();
        let next_version = MIGRATIONS.last().unwrap().version + 1;
        let bad_covering = [Migration {
            version: next_version,
            description: "correlated exists over covering broad index",
            required_tables: &["messages"],
            sql: "
                UPDATE messages
                SET is_replied = 1
                WHERE is_replied = 0
                  AND EXISTS (
                    SELECT 1 FROM messages peer
                    WHERE peer.account_id = messages.account_id
                      AND peer.received_at > messages.received_at
                  );
            ",
        }];
        let err = audit_migration_dml_plans(&mut db3, &bad_covering)
            .expect_err("correlated covering-index scan over broad index must be rejected");
        assert!(
            err.contains("USING COVERING INDEX "),
            "expected audit failure to cite a USING COVERING INDEX broad scan, got:\n{err}"
        );

        // Positive control 1: correlated EXISTS scanning a small table (`folders`)
        // from a DML statement on `messages` must not false-positive.
        let (_dir4, mut db4) = open_db();
        db4.pragma_update(None, "foreign_keys", true).unwrap();
        apply(&mut db4, MIGRATIONS).unwrap();
        let safe_small_table_exists = [Migration {
            version: next_version,
            description: "small-table correlated exists on folders",
            required_tables: &["messages"],
            sql: "
                DELETE FROM messages
                WHERE is_replied = 99
                  AND EXISTS (
                    SELECT 1 FROM folders f
                    WHERE f.account_id = messages.account_id
                      AND f.role = 'sent'
                  );
            ",
        }];
        if let Err(report) = audit_migration_dml_plans(&mut db4, &safe_small_table_exists) {
            panic!("small-table correlated EXISTS should not false-positive:\n{report}");
        }

        // Positive control 2: trigger body with nested `CASE ... END;` must
        // stay one statement and pass auditing without mis-splitting.
        let trigger_sql = "
            CREATE TRIGGER test_case_trigger AFTER UPDATE ON messages
            BEGIN
                UPDATE folders
                SET unread_count = CASE
                    WHEN new.is_read = 1 THEN 0
                    ELSE 1
                END
                WHERE id = new.folder_id;
            END;
        ";
        assert_eq!(split_sql_statements(trigger_sql).len(), 1);
        let (_dir5, mut db5) = open_db();
        db5.pragma_update(None, "foreign_keys", true).unwrap();
        apply(&mut db5, MIGRATIONS).unwrap();
        let trigger_migration = [Migration {
            version: next_version,
            description: "trigger containing CASE END",
            required_tables: &["messages", "folders"],
            sql: trigger_sql,
        }];
        if let Err(report) = audit_migration_dml_plans(&mut db5, &trigger_migration) {
            panic!("trigger with CASE ... END should split and audit cleanly:\n{report}");
        }
    }

    #[test]
    fn large_mailbox_upgrade_completes_within_budget() {
        let (_directory, mut db) = open_db();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        apply(&mut db, &manifest_up_to(60)).unwrap();

        // Seed 20,000 inbox messages + 5,000 sent messages across 2 accounts,
        // plus rows in `contact_aggregations` and `flag_changes` so populated
        // table rebuilds (0066, 0076) and large-table migrations in 0061..=latest
        // are all exercised within the budget.
        {
            let tx = db.transaction().unwrap();
            tx.execute_batch(
                "INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at)
                 VALUES ('a1',1,'Work','me@example.test','src1','t','t'),
                        ('a2',1,'Personal','me2@example.test','src2','t','t');
                 INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,attributes,unread_count,total_count,synced_at)
                 VALUES ('in1','a1','src1','INBOX','INBOX','inbox',1,'[]',0,0,'t'),
                        ('sent1','a1','src1','Sent','Sent','sent',1,'[]',0,0,'t'),
                        ('in2','a2','src2','INBOX','INBOX','inbox',1,'[]',0,0,'t'),
                        ('sent2','a2','src2','Sent','Sent','sent',1,'[]',0,0,'t');
                 INSERT INTO contact_aggregations(address,created_at)
                 VALUES ('newsletter@news.test','t'),
                        ('colleague@company.test','t');",
            )
            .unwrap();
            let mut insert_msg = tx
                .prepare(
                    "INSERT INTO messages(id,account_id,mailbox_source_id,folder_id,uid_validity,uid,message_id_header,in_reply_to,subject,from_name,from_address,to_addresses,cc_addresses,reply_to_addresses,received_at,sent_at,size,is_read,is_flagged,flags,has_attachment,remote_state,updated_at)
                     VALUES (?1,?2,?3,?4,1,?5,?6,?7,?8,'Sender',?9,'[]','[]','[]','2026-10-01T00:00:00.000Z',NULL,10,1,0,?10,0,'present','t')",
                )
                .unwrap();
            for i in 0..20_000i64 {
                let (acc, src, folder) = if i < 16_000 {
                    ("a1", "src1", "in1")
                } else {
                    ("a2", "src2", "in2")
                };
                let (subj, from, flags) = if i % 200 == 0 {
                    (
                        "Your verification code is 123456",
                        "noreply@auth.test",
                        "[\"\\\\Seen\",\"\\\\Answered\"]",
                    )
                } else if i % 150 == 0 {
                    (
                        "Weekly digest newsletter",
                        "newsletter@news.test",
                        "[\"\\\\Seen\",\"$Forwarded\"]",
                    )
                } else {
                    ("Project update", "colleague@company.test", "[\"\\\\Seen\"]")
                };
                insert_msg
                    .execute(rusqlite::params![
                        format!("in-{i}"),
                        acc,
                        src,
                        folder,
                        i + 1,
                        format!("<in-{i}@example.test>"),
                        Option::<String>::None,
                        subj,
                        from,
                        flags,
                    ])
                    .unwrap();
            }
            for i in 0..5_000i64 {
                let (acc, src, folder) = if i < 4_000 {
                    ("a1", "src1", "sent1")
                } else {
                    ("a2", "src2", "sent2")
                };
                // 1,000 replies targeting a1's inbox messages that do not already carry \Answered.
                let irt = (i < 1_000).then(|| format!("<in-{}@example.test>", i * 10 + 1));
                insert_msg
                    .execute(rusqlite::params![
                        format!("sent-{i}"),
                        acc,
                        src,
                        folder,
                        i + 1,
                        format!("<sent-{i}@example.test>"),
                        irt,
                        "Re: Project update",
                        "me@example.test",
                        "[\"\\\\Seen\"]",
                    ])
                    .unwrap();
            }
            drop(insert_msg);
            tx.execute_batch(
                "INSERT INTO flag_changes(message_id,flag,wanted,state,attempts,created_at,updated_at)
                 VALUES ('in-0','seen',1,'pending',0,'t','t'),
                        ('in-1','flagged',1,'local',1,'t','t');",
            )
            .unwrap();
            tx.commit().unwrap();
        }

        let started = std::time::Instant::now();
        apply(&mut db, MIGRATIONS).unwrap();
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_secs(15),
            "upgrading 25,000 messages from v60 to latest exceeded 15s budget: {elapsed:?}"
        );

        let user_version: u32 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(user_version, MIGRATIONS.last().unwrap().version);

        // `synchronous` must return to NORMAL (1) once the upgrade commits.
        let synchronous: i64 = db
            .pragma_query_value(None, "synchronous", |row| row.get(0))
            .unwrap();
        assert_eq!(synchronous, 1);

        // 20_000 / 200 = 100 \Answered inbox rows + 1_000 Sent In-Reply-To targets = 1_100.
        let replied_count: i64 = db
            .query_row(
                "SELECT count(*) FROM messages WHERE is_replied = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(replied_count, 1_100);

        // 0..20_000 where i % 150 == 0 and i % 200 != 0 -> 134 - 34 = 100 forwarded rows.
        let forwarded_count: i64 = db
            .query_row(
                "SELECT count(*) FROM messages WHERE is_forwarded = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(forwarded_count, 100);

        let contact_agg_count: i64 = db
            .query_row("SELECT count(*) FROM contact_aggregations", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(contact_agg_count, 2);

        let flag_change_count: i64 = db
            .query_row("SELECT count(*) FROM flag_changes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(flag_change_count, 2);
    }

    #[test]
    fn migration_81_creates_mail_rules_tables_and_rule_category() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(80)).unwrap();
        apply(&mut db, &manifest_up_to(81)).unwrap();

        let version: u32 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 81);

        // Verify `messages.rule_category` exists and rejects invalid values.
        db.execute_batch(
            "INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at)
             VALUES ('a1',1,'Work','a1@example.test','src1','t','t');
             INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,attributes,unread_count,total_count,synced_at)
             VALUES ('f1','a1','src1','INBOX','INBOX','inbox',1,'[]',0,0,'t');
             INSERT INTO mail_tags(id,name,color,sort_order,created_at,updated_at)
             VALUES ('00000000-0000-4000-8000-000000000001','Finance','#2563eb',0,'t','t');
             INSERT INTO mail_rules(id,name,enabled,sort_order,account_id,match_mode,conditions_json,created_at,updated_at)
             VALUES ('00000000-0000-4000-8000-000000000002','Invoices',1,0,'a1','all','[]','t','t');
             INSERT INTO mail_rule_tags(rule_id,tag_id) VALUES ('00000000-0000-4000-8000-000000000002','00000000-0000-4000-8000-000000000001');
             INSERT INTO mail_rule_applied(account_id,mailbox_source_id,archive_key,applied_at)
             VALUES ('a1','src1','m:abc@test','t');",
        )
        .unwrap();

        // Deleting account cascades both `mail_rules` (and `mail_rule_tags`) and `mail_rule_applied`.
        db.execute("DELETE FROM accounts WHERE id = 'a1'", [])
            .unwrap();
        let rules_left: i64 = db
            .query_row("SELECT count(*) FROM mail_rules", [], |r| r.get(0))
            .unwrap();
        let rule_tags_left: i64 = db
            .query_row("SELECT count(*) FROM mail_rule_tags", [], |r| r.get(0))
            .unwrap();
        let applied_left: i64 = db
            .query_row("SELECT count(*) FROM mail_rule_applied", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rules_left, 0);
        assert_eq!(rule_tags_left, 0);
        assert_eq!(applied_left, 0);
    }

    #[test]
    fn migration_82_adds_preview_version_with_zero_default() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(81)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at)
             VALUES ('a1',1,'Work','a1@example.test','src1','t','t');
             INSERT INTO folders(id,account_id,mailbox_source_id,remote_name,name,role,selectable,attributes,unread_count,total_count,synced_at)
             VALUES ('f1','a1','src1','INBOX','INBOX','inbox',1,'[]',0,0,'t');
             INSERT INTO messages(id,account_id,mailbox_source_id,folder_id,uid_validity,uid,
                 subject,from_address,to_addresses,cc_addresses,reply_to_addresses,
                 received_at,is_read,is_flagged,flags,has_attachment,remote_state,updated_at)
             VALUES ('m1','a1','src1','f1',1,1,'S','a@b.test','[]','[]','[]','2026-01-01',0,0,'[]',0,'present','t');",
        )
        .unwrap();

        apply(&mut db, MIGRATIONS).unwrap();
        let version: u32 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 95);
        let preview_version: i64 = db
            .query_row(
                "SELECT preview_version FROM messages WHERE id = 'm1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(preview_version, 0);
    }

    #[test]
    fn migration_83_adds_conversation_v2_columns_index_and_threading_state() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(82)).unwrap();
        apply(&mut db, &manifest_up_to(83)).unwrap();

        let version: u32 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 83);

        let (generation, rule_ver, policy, done): (i64, i64, String, i64) = db
            .query_row(
                "SELECT generation, rule_version, policy, rebuild_done FROM threading_state WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            (generation, rule_ver, policy.as_str(), done),
            (2, 2, "keep", 0)
        );

        assert!(
            db.execute(
                "UPDATE threading_state SET policy = 'invalid' WHERE id = 1",
                []
            )
            .is_err()
        );
        let has_idx: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = 'outbox_by_conversation')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(has_idx);
    }

    #[test]
    fn migration_84_adds_account_sync_interval_check_constraint() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(83)).unwrap();
        db.execute(
            "INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at)
             VALUES ('a1',1,'Work','a1@example.test','src1','t','t')",
            [],
        )
        .unwrap();

        apply(&mut db, MIGRATIONS).unwrap();
        let version: u32 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 95);
        let interval: Option<String> = db
            .query_row(
                "SELECT sync_interval FROM accounts WHERE id = 'a1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(interval, None);

        for valid in [
            "seconds30",
            "minute1",
            "minutes3",
            "minutes5",
            "minutes15",
            "manual",
        ] {
            db.execute(
                "UPDATE accounts SET sync_interval = ?1 WHERE id = 'a1'",
                [valid],
            )
            .unwrap();
        }
        assert!(
            db.execute(
                "UPDATE accounts SET sync_interval = 'hourly' WHERE id = 'a1'",
                [],
            )
            .is_err()
        );
    }

    #[test]
    fn migration_85_adds_category_backfill_state() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(84)).unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        let version: u32 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 95);
        let (state_version, done, cursor): (i64, i64, String) = db
            .query_row(
                "SELECT version, done, cursor FROM category_backfill_state WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(state_version, 1);
        assert_eq!(done, 0);
        assert!(cursor.is_empty());
    }

    #[test]
    fn migration_86_adds_reply_signature_default_tables() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(85)).unwrap();
        db.execute(
            "INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at)
             VALUES ('a1',1,'Work','a1@example.test','src1','t','t')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO signatures(id,name,body_html,body_text,sort_order,is_default,editor_mode,created_at,updated_at)
             VALUES ('s1','New','<p>N</p>','N',0,1,'visual','t','t'),
                    ('s2','Reply','<p>R</p>','R',1,0,'visual','t','t')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO account_signatures(account_id,mode,signature_id) VALUES ('a1','specific','s1')",
            [],
        )
        .unwrap();

        apply(&mut db, MIGRATIONS).unwrap();
        let version: u32 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 95);

        db.execute(
            "INSERT INTO signature_reply_default(id,mode,signature_id) VALUES (1,'specific','s2')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO account_reply_signatures(account_id,mode,signature_id) VALUES ('a1','specific','s2')",
            [],
        )
        .unwrap();

        // Deleting s2 cascades ONLY reply tables and leaves account_signatures('a1','s1') intact.
        db.execute("DELETE FROM signatures WHERE id = 's2'", [])
            .unwrap();
        let global_reply_rows: i64 = db
            .query_row("SELECT COUNT(*) FROM signature_reply_default", [], |r| {
                r.get(0)
            })
            .unwrap();
        let acct_reply_rows: i64 = db
            .query_row("SELECT COUNT(*) FROM account_reply_signatures", [], |r| {
                r.get(0)
            })
            .unwrap();
        let acct_new_rows: i64 = db
            .query_row("SELECT COUNT(*) FROM account_signatures", [], |r| r.get(0))
            .unwrap();
        assert_eq!(global_reply_rows, 0);
        assert_eq!(acct_reply_rows, 0);
        assert_eq!(acct_new_rows, 1);
    }

    #[test]
    fn migration_87_adds_account_custom_icon_columns() {
        let mut db = Connection::open_in_memory().unwrap();
        let before: Vec<_> = MIGRATIONS
            .iter()
            .filter(|m| m.version < 87)
            .cloned()
            .collect();
        apply(&mut db, &before).unwrap();

        apply(&mut db, MIGRATIONS).unwrap();
        let version: u32 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 95);

        let cols: Vec<String> = db
            .prepare("SELECT name FROM pragma_table_info('accounts')")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for col in [
            "custom_icon",
            "icon_blob_hash",
            "icon_blob_mime",
            "icon_blob_size",
        ] {
            assert!(cols.iter().any(|c| c == col), "missing column {col}");
        }
    }

    #[test]
    fn migration_88_adds_reminder_tracking_and_reply_watches() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(87)).unwrap();
        db.execute(
            "INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at)
             VALUES ('a1',1,'Work','a1@example.test','src1','t','t')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO message_snoozes(account_id,mailbox_source_id,archive_key,snoozed_at,snoozed_until,awakened_at,reminder_dismissed)
             VALUES ('a1','src1','m:active','2026-10-01T00:00:00.000Z','2026-10-05T09:00:00.000Z',NULL,0),
                    ('a1','src1','m:awake','2026-10-01T00:00:00.000Z',NULL,'2026-10-02T09:00:00.000Z',0)",
            [],
        )
        .unwrap();

        apply(&mut db, MIGRATIONS).unwrap();
        let version: u32 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 95);

        let active_notified: Option<String> = db
            .query_row(
                "SELECT notified_at FROM message_snoozes WHERE archive_key = 'm:active'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let awake_notified: Option<String> = db
            .query_row(
                "SELECT notified_at FROM message_snoozes WHERE archive_key = 'm:awake'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(active_notified, None);
        assert_eq!(awake_notified.as_deref(), Some("2026-10-02T09:00:00.000Z"));

        db.execute(
            "INSERT INTO message_reply_watches(account_id,mailbox_source_id,archive_key,watched_at,due_at,overdue_at,notified_at,reminder_dismissed)
             VALUES ('a1','src1','m:sent-1','2026-10-01T00:00:00.000Z','2026-10-04T09:00:00.000Z',NULL,NULL,0)",
            [],
        )
        .unwrap();
        // Deleting account cascades message_reply_watches cleanly.
        db.execute("DELETE FROM accounts WHERE id = 'a1'", [])
            .unwrap();
        let count: i64 = db
            .query_row("SELECT COUNT(*) FROM message_reply_watches", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn migration_89_creates_message_set_aside_table() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(88)).unwrap();
        db.execute(
            "INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at)
             VALUES ('a1',1,'Work','a1@example.test','src1','t','t')",
            [],
        )
        .unwrap();

        apply(&mut db, MIGRATIONS).unwrap();
        let version: u32 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 95);

        let has_index: Option<i64> = db
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = 'message_set_aside_ordered'",
                [],
                |row| row.get(0),
            )
            .optional()
            .unwrap();
        assert_eq!(has_index, Some(1));

        db.execute(
            "INSERT INTO message_set_aside(account_id,mailbox_source_id,archive_key,set_aside_at)
             VALUES ('a1','src1','m:park-1','2026-12-04T08:00:00.000Z')",
            [],
        )
        .unwrap();
        // STRICT table rejects BLOB in TEXT column.
        assert!(
            db.execute(
                "INSERT INTO message_set_aside(account_id,mailbox_source_id,archive_key,set_aside_at)
                 VALUES ('a1','src1','m:park-2',X'0102')",
                [],
            )
            .is_err()
        );
        // Deleting account cascades message_set_aside cleanly.
        db.execute("DELETE FROM accounts WHERE id = 'a1'", [])
            .unwrap();
        let count: i64 = db
            .query_row("SELECT COUNT(*) FROM message_set_aside", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn migration_90_creates_custom_mail_categories_and_relaxes_rule_checks() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(89)).unwrap();
        db.execute_batch(
            "INSERT INTO accounts(id,revision,display_name,email_address,mailbox_source_id,created_at,updated_at)
             VALUES ('a1',1,'Work','a1@example.test','src1','t','t');
             INSERT INTO mail_tags(id,name,color,sort_order,created_at,updated_at)
             VALUES ('00000000-0000-4000-8000-000000000001','Finance','#2563eb',0,'t','t');
             INSERT INTO sender_rules(address,is_priority,is_blocked,category_override,show_in_main_list,updated_at)
             VALUES ('news@example.test',0,0,'newsletters',1,'t');
             INSERT INTO mail_rules(id,name,enabled,sort_order,account_id,match_mode,conditions_json,set_category,created_at,updated_at)
             VALUES ('00000000-0000-4000-8000-000000000002','Invoices',1,0,'a1','all','[]','notifications','t','t');
             INSERT INTO mail_rule_tags(rule_id,tag_id)
             VALUES ('00000000-0000-4000-8000-000000000002','00000000-0000-4000-8000-000000000001');",
        )
        .unwrap();

        apply(&mut db, MIGRATIONS).unwrap();
        let version: u32 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 95);

        // Built-in categories seeded with expected defaults.
        let seeded: Vec<(String, i64, i64, i64)> = {
            let mut stmt = db
                .prepare("SELECT id, is_builtin, enabled, fold_in_focused FROM mail_categories ORDER BY sort_order")
                .unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        assert_eq!(
            seeded,
            vec![
                ("personal".to_owned(), 1, 1, 0),
                ("notifications".to_owned(), 1, 1, 1),
                ("newsletters".to_owned(), 1, 1, 1),
            ]
        );

        // Existing sender_rules, mail_rules and mail_rule_tags rows survived rebuild intact.
        let rule_tag_count: i64 = db
            .query_row("SELECT COUNT(*) FROM mail_rule_tags", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rule_tag_count, 1);

        // Custom category IDs are accepted on mail_categories, sender_rules, mail_rules, overrides & assignments.
        let custom_id = "11111111-1111-4111-8111-111111111111";
        db.execute(
            "INSERT INTO mail_categories(id,is_builtin,name,icon,color,sort_order,enabled,fold_in_focused,mute_notifications,auto_rule_json,created_at,updated_at)
             VALUES (?1,0,'Research','academic','#7c3aed',30,1,1,0,NULL,'t','t')",
            [custom_id],
        )
        .unwrap();
        db.execute(
            "UPDATE sender_rules SET category_override = ?1 WHERE address = 'news@example.test'",
            [custom_id],
        )
        .unwrap();
        db.execute(
            "UPDATE mail_rules SET set_category = ?1 WHERE id = '00000000-0000-4000-8000-000000000002'",
            [custom_id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO message_category_overrides(account_id,mailbox_source_id,archive_key,category_id,updated_at)
             VALUES ('a1','src1','m:msg-1',?1,'t')",
            [custom_id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO message_assigned_categories(account_id,mailbox_source_id,archive_key,source,category_id,updated_at)
             VALUES ('a1','src1','m:msg-2','auto',?1,'t')",
            [custom_id],
        )
        .unwrap();

        // Deleting the custom category cascades overrides & assigned categories cleanly.
        db.execute("DELETE FROM mail_categories WHERE id = ?1", [custom_id])
            .unwrap();
        let override_count: i64 = db
            .query_row("SELECT COUNT(*) FROM message_category_overrides", [], |r| {
                r.get(0)
            })
            .unwrap();
        let assigned_count: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM message_assigned_categories",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(override_count, 0);
        assert_eq!(assigned_count, 0);

        // Built-in `personal` invariants are enforced by CHECK constraints.
        assert!(
            db.execute(
                "UPDATE mail_categories SET enabled = 0 WHERE id = 'personal'",
                []
            )
            .is_err()
        );
        assert!(
            db.execute(
                "UPDATE mail_categories SET fold_in_focused = 1 WHERE id = 'personal'",
                []
            )
            .is_err()
        );
    }

    #[test]
    fn migration_92_adds_exempt_flag_to_contact_aggregations() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(91)).unwrap();
        db.execute(
            "INSERT INTO contact_aggregations(address, sender_name_key, sender_name, custom_name, created_at, group_by_subject)
             VALUES ('alice@example.test', '', NULL, 'VIP', '2026-12-29T00:00:00.000Z', 1)",
            [],
        )
        .unwrap();

        apply(&mut db, MIGRATIONS).unwrap();
        let version: u32 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 95);

        let (custom_name, group_by_subject, exempt): (Option<String>, i64, i64) = db
            .query_row(
                "SELECT custom_name, group_by_subject, exempt
                 FROM contact_aggregations
                 WHERE address = 'alice@example.test' AND sender_name_key = ''",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(custom_name.as_deref(), Some("VIP"));
        assert_eq!(group_by_subject, 1);
        assert_eq!(exempt, 0);

        db.execute(
            "UPDATE contact_aggregations SET exempt = 1 WHERE address = 'alice@example.test'",
            [],
        )
        .unwrap();
        assert!(
            db.execute(
                "UPDATE contact_aggregations SET exempt = 2 WHERE address = 'alice@example.test'",
                [],
            )
            .is_err()
        );
    }

    #[test]
    fn migration_93_adds_account_offline_window_check_constraint() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(92)).unwrap();
        db.execute(
            "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
             VALUES ('a1', 1, 'Work', 'work@example.test', 'src-1', '2026-12-29T00:00:00.000Z', '2026-12-29T00:00:00.000Z')",
            [],
        )
        .unwrap();

        apply(&mut db, MIGRATIONS).unwrap();
        let version: u32 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 95);

        let initial: Option<String> = db
            .query_row(
                "SELECT offline_window FROM accounts WHERE id = 'a1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(initial, None);

        for valid in ["off", "days7", "days30", "days90", "year1", "all"] {
            db.execute(
                "UPDATE accounts SET offline_window = ?1 WHERE id = 'a1'",
                [valid],
            )
            .unwrap();
        }
        assert!(
            db.execute(
                "UPDATE accounts SET offline_window = 'forever' WHERE id = 'a1'",
                [],
            )
            .is_err()
        );
    }
}
