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
];

pub(crate) fn checksum(sql: &str) -> String {
    format!("{:x}", Sha256::digest(sql.as_bytes()))
}

/// Prepare a database using an explicit migration manifest.
///
/// The manifest is intentionally supplied as an argument so the storage tests
/// can exercise multi-step and failing migrations without changing the
/// production list. Production callers use [`MIGRATIONS`].
pub(crate) fn apply(db: &mut Connection, migrations: &[Migration]) -> Result<(), AppError> {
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
        verify_required_tables(db, user_version, migrations)?;
    }

    // These connection settings are part of the storage contract and are set
    // before migration work starts. The directory lock held by Storage::open
    // prevents another MailX process from racing this change.
    // Pending schema migrations run under FULL; steady-state operation uses
    // WAL + synchronous=NORMAL to avoid redundant per-commit WAL fsyncs while
    // irreversible external side-effect barriers elevate temporarily to FULL
    // via `with_durable_synchronous_ref` / `with_durable_synchronous_mut`.
    db.pragma_update(None, "journal_mode", "WAL")?;

    let applied = user_version;
    let has_pending = migrations
        .iter()
        .any(|migration| migration.version > applied);
    if has_pending {
        db.pragma_update(None, "synchronous", "FULL")?;
        for migration in migrations
            .iter()
            .filter(|migration| migration.version > applied)
        {
            apply_one(db, *migration)?;
        }
    }
    db.pragma_update(None, "synchronous", "NORMAL")?;
    Ok(())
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

fn verify_required_tables(
    db: &Connection,
    user_version: u32,
    migrations: &[Migration],
) -> Result<(), AppError> {
    for migration in migrations.iter().take(user_version as usize) {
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

fn apply_one(db: &mut Connection, migration: Migration) -> Result<(), AppError> {
    // IMMEDIATE obtains the write reservation at transaction start, so the SQL
    // body, history row, and user_version commit or roll back together.
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    execute_migration(&tx, migration)?;
    tx.commit()
        .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))
}

fn execute_migration(tx: &Transaction<'_>, migration: Migration) -> Result<(), AppError> {
    tx.execute_batch(migration.sql)
        .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    tx.execute(
        "INSERT INTO schema_migrations(version, checksum) VALUES (?1, ?2)",
        (migration.version, checksum(migration.sql)),
    )
    .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    tx.pragma_update(None, "user_version", migration.version)
        .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    Ok(())
}

#[cfg(test)]
mod tests {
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
    fn failing_step_rolls_back_only_that_step() {
        let (_directory, mut db) = open_db();
        let manifest = [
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
            apply(&mut db, &manifest).unwrap_err().code,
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
                "SELECT name FROM sqlite_master WHERE name='two'",
                [],
                |row| row.get::<_, String>(0)
            )
            .optional()
            .unwrap()
            .is_none()
        );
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
        assert_eq!(MIGRATIONS.last().unwrap().version, 79);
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
            79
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
        // Second consecutive open/apply check (`verify_required_tables` on all migrations).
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
        assert_eq!(MIGRATIONS.last().unwrap().version, 79);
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
        assert_eq!(MIGRATIONS.last().unwrap().version, 79);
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
        assert_eq!(MIGRATIONS.last().unwrap().version, 79);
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

        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(MIGRATIONS.last().unwrap().version, 79);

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
        assert_eq!(MIGRATIONS.last().unwrap().version, 79);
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
        assert_eq!(MIGRATIONS.last().unwrap().version, 79);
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
        assert_eq!(MIGRATIONS.last().unwrap().version, 79);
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
    fn migration_66_upgrades_contact_aggregations_with_scopes_and_custom_names() {
        let (_directory, mut db) = open_db();
        apply(&mut db, &manifest_up_to(65)).unwrap();
        db.execute(
            "INSERT INTO contact_aggregations(address, created_at) VALUES ('alice@example.test', '2026-12-01T00:00:00.000Z')",
            [],
        )
        .unwrap();
        apply(&mut db, MIGRATIONS).unwrap();
        assert_eq!(MIGRATIONS.last().unwrap().version, 79);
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
        assert_eq!(MIGRATIONS.last().unwrap().version, 79);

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
        assert_eq!(MIGRATIONS.last().unwrap().version, 79);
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
        assert_eq!(MIGRATIONS.last().unwrap().version, 79);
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
        assert_eq!(MIGRATIONS.last().unwrap().version, 79);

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
        assert_eq!(MIGRATIONS.last().unwrap().version, 79);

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
        assert_eq!(MIGRATIONS.last().unwrap().version, 79);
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
        assert_eq!(MIGRATIONS.last().unwrap().version, 79);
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
        assert_eq!(MIGRATIONS.last().unwrap().version, 79);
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
        assert_eq!(MIGRATIONS.last().unwrap().version, 79);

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
}
