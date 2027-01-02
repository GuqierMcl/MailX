use crate::{
    AppError, ErrorCode,
    accounts::{
        backend::{BackendCapabilities, MailBackend},
        model::*,
        types::*,
    },
};
use fs2::FileExt;
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    fs::{File, OpenOptions},
    path::Path,
    time::Duration,
};

pub(crate) mod action_items;
mod alias_smtp;
pub(crate) mod archives;
pub(crate) mod assistant_chats;
pub(crate) mod attachments;
pub(crate) mod bodies;
pub(crate) mod categories;
pub(crate) mod category_backfill;
pub(crate) mod contacts;
pub(crate) mod contacts_book;
pub(crate) mod contacts_context;
pub(crate) mod conversations;
pub(crate) mod deletions;
pub(crate) mod drafts;
pub(crate) mod e2ee_sync;
pub(crate) mod ews;
pub(crate) mod exchange;
mod flag_changes;
pub(crate) mod folder_seq;
pub(crate) mod folders;
pub(crate) mod graph;
pub(crate) mod identities;
mod identity_suggestions;
pub(crate) mod image_cache;
pub(crate) mod import_export;
pub(crate) mod local;
pub(crate) mod pop3;
mod profile;
pub(crate) mod subscriptions;
pub(crate) use flag_changes::{
    BatchFlagOutcome, Flag, LocalChange, MAX_ATTEMPTS as MAX_FLAG_ATTEMPTS, PendingChange,
};
pub use profile::{validate_profile_directory, validate_profile_maintenance};
pub(crate) mod message_identity;
pub(crate) mod messages;
mod migrations;
mod organization;
pub(crate) mod originals;
pub(crate) use migrations::with_durable_synchronous_mut;
pub use migrations::{MigrationProgress, verify_existing_schema};
pub(crate) mod moves;
pub(crate) mod offline;
pub(crate) mod openpgp;
pub(crate) mod outbox;
pub(crate) mod previews;
mod removal;
pub(crate) mod repair;
pub use repair::{DatabaseRepairReport, repair_profile_database};
pub(crate) mod reply_watches;
pub(crate) mod rules;
pub(crate) mod search_index;
pub(crate) mod sequenced;
pub(crate) mod set_aside;
pub(crate) mod signatures;
pub(crate) mod snoozes;
pub(crate) mod summaries;
pub(crate) mod tags;
pub(crate) mod templates;
pub(crate) mod translations;

#[cfg(test)]
mod perf_eqp_tests;
#[cfg(test)]
mod phase1_tests;
#[cfg(test)]
mod phase2_tests;
#[cfg(test)]
mod phase3_tests;
#[cfg(any(test, feature = "test-support"))]
mod test_template;

pub(crate) struct Storage {
    pub db: Connection,
    database_binding: Option<uuid::Uuid>,
    pub(crate) blobs: bodies::BlobStore,
    pub(crate) diagnostics: crate::diagnostics::SharedDiagnosticSink,
    pub(crate) startup_diagnostics: Vec<crate::diagnostics::DiagnosticEvent>,
    /// Message ids already reported as `LocalBodyUnavailable`, so a list that
    /// refetches does not append the same diagnostic line on every refresh.
    /// Shared across the writer and read-only WAL snapshot connections.
    reported_local_body_anomalies:
        std::sync::Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    /// Test-only overrides for accounts whose real column cannot express the
    /// backend yet (Phase 1 has no `accounts.protocol_kind`). Never populated
    /// outside `cfg(test)`.
    #[cfg(test)]
    pub(crate) test_backends:
        std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, AccountBackend>>>,
    _lock: Option<File>,
}

/// The effective backend and capability profile of one account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AccountBackend {
    pub backend: MailBackend,
    pub capabilities: BackendCapabilities,
}

pub(crate) fn encode<T: serde::Serialize>(value: &T) -> Result<String, AppError> {
    serde_json::to_string(value).map_err(|_| AppError::new(ErrorCode::Internal))
}
fn decode<T: serde::de::DeserializeOwned>(value: &str) -> Result<T, AppError> {
    serde_json::from_str(value).map_err(|_| AppError::new(ErrorCode::StorageIncompatible))
}

impl Storage {
    /// Ends any open read snapshot or interrupted write transaction.
    pub(crate) fn end_interrupted_transaction(&self) {
        if !self.db.is_autocommit() {
            let _ = match self.db.prepare_cached("ROLLBACK") {
                Ok(mut stmt) => stmt.execute([]).map(|_| ()),
                Err(_) => self.db.execute_batch("ROLLBACK"),
            };
        }
        if !self.is_read_only() {
            let _ = self.db.pragma_update(None, "synchronous", "NORMAL");
        }
    }

    pub(crate) fn begin_read_snapshot(&self) -> Result<(), AppError> {
        debug_assert!(self.is_read_only());
        self.db.prepare_cached("BEGIN DEFERRED")?.execute([])?;
        Ok(())
    }

    pub(crate) fn is_read_only(&self) -> bool {
        self._lock.is_none()
    }

    /// Best-effort durable WAL checkpoint invoked during clean application
    /// shutdown after background tasks have stopped, flushing pending WAL
    /// frames into the main database file before process exit or relaunch.
    pub(crate) fn checkpoint_for_shutdown(&self) {
        if self.is_read_only() {
            return;
        }
        self.end_interrupted_transaction();
        let _ = self.db.busy_timeout(Duration::from_millis(500));
        let _ = self.db.pragma_update(None, "synchronous", "FULL");
        let busy = self
            .db
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap_or(0);
        if busy != 0 {
            std::thread::sleep(Duration::from_millis(50));
            let _ = self
                .db
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
        }
        let _ = self.db.pragma_update(None, "synchronous", "NORMAL");
    }

    /// Opens an additional `PRAGMA query_only = ON` connection against an
    /// already-locked, WAL-initialized profile directory so read queries can
    /// execute on independent WAL snapshots while a background sync transaction
    /// holds the single writer lock.
    pub(crate) fn open_read_only_sibling(&self, directory: &Path) -> Result<Self, AppError> {
        let db = open_profile_database(directory, self.database_binding)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "foreign_keys", true)?;
        db.pragma_update(None, "query_only", true)?;
        db.pragma_update(None, "temp_store", "MEMORY")?;
        db.pragma_update(None, "cache_size", -32_000i64)?;
        #[cfg(not(windows))]
        let _ = db.pragma_update(None, "mmap_size", 268_435_456i64);
        Ok(Self {
            db,
            database_binding: self.database_binding,
            blobs: self.blobs.clone(),
            diagnostics: self.diagnostics.clone(),
            startup_diagnostics: Vec::new(),
            reported_local_body_anomalies: self.reported_local_body_anomalies.clone(),
            #[cfg(test)]
            test_backends: self.test_backends.clone(),
            _lock: None,
        })
    }

    #[cfg(test)]
    pub fn open(directory: &Path) -> Result<Self, AppError> {
        Self::open_with(directory, None, None, None)
    }

    pub(crate) fn open_with(
        directory: &Path,
        database_binding: Option<uuid::Uuid>,
        diagnostics: Option<crate::diagnostics::DiagnosticSink>,
        on_migration_progress: Option<&dyn Fn(migrations::MigrationProgress)>,
    ) -> Result<Self, AppError> {
        use crate::diagnostics::{DiagnosticEvent, StartupFailureStage, StorageDiagnosticCause};

        let report_app_err = |stage: StartupFailureStage, err: &AppError| {
            if let Some(sink) = diagnostics.as_ref() {
                sink(DiagnosticEvent::StartupStageFailure {
                    stage,
                    code: err.code,
                    cause: Some(StorageDiagnosticCause::from_app_error(err)),
                    sqlite_extended_code: None,
                });
            }
        };
        let report_sql_err = |stage: StartupFailureStage, err: rusqlite::Error| -> AppError {
            let (cause, sqlite_extended_code) = StorageDiagnosticCause::from_rusqlite(&err);
            let app_err = AppError::from(err);
            if let Some(sink) = diagnostics.as_ref() {
                sink(DiagnosticEvent::StartupStageFailure {
                    stage,
                    code: app_err.code,
                    cause: Some(cause),
                    sqlite_extended_code,
                });
            }
            app_err
        };

        profile::check_layout(directory, database_binding)
            .inspect_err(|err| report_app_err(StartupFailureStage::CheckLayout, err))?;
        std::fs::create_dir_all(directory).map_err(|io_err| {
            let app_err = AppError::new(ErrorCode::StorageUnavailable);
            if let Some(sink) = diagnostics.as_ref() {
                sink(DiagnosticEvent::StartupStageFailure {
                    stage: StartupFailureStage::CreateDir,
                    code: app_err.code,
                    cause: Some(StorageDiagnosticCause::from_io(&io_err)),
                    sqlite_extended_code: None,
                });
            }
            app_err
        })?;
        let lock = lock_profile(directory)
            .inspect_err(|err| report_app_err(StartupFailureStage::LockProfile, err))?
            .file;
        profile::check_layout(directory, database_binding)
            .inspect_err(|err| report_app_err(StartupFailureStage::CheckLayout, err))?;
        #[cfg(any(test, feature = "test-support"))]
        if database_binding.is_none() {
            test_template::seed(directory);
        }
        let mut db = open_profile_database(directory, database_binding)
            .inspect_err(|err| report_app_err(StartupFailureStage::OpenDatabase, err))?;
        db.busy_timeout(Duration::from_secs(5))
            .map_err(|err| report_sql_err(StartupFailureStage::ConfigureDatabase, err))?;
        db.pragma_update(None, "foreign_keys", true)
            .map_err(|err| report_sql_err(StartupFailureStage::ConfigureDatabase, err))?;
        db.pragma_update(None, "temp_store", "MEMORY")
            .map_err(|err| report_sql_err(StartupFailureStage::ConfigureDatabase, err))?;
        db.pragma_update(None, "cache_size", -32_000i64)
            .map_err(|err| report_sql_err(StartupFailureStage::ConfigureDatabase, err))?;
        migrations::apply_with(
            &mut db,
            migrations::MIGRATIONS,
            diagnostics.as_ref(),
            on_migration_progress,
        )
        .inspect_err(|err| report_app_err(StartupFailureStage::SchemaMigrations, err))?;
        let blobs = bodies::BlobStore::open(directory)
            .inspect_err(|err| report_app_err(StartupFailureStage::OpenBlobStore, err))?;
        let shared_diagnostics = crate::diagnostics::SharedDiagnosticSink::default();
        shared_diagnostics.set(diagnostics.clone());
        let mut storage = Self {
            db,
            database_binding,
            blobs,
            diagnostics: shared_diagnostics,
            startup_diagnostics: Vec::new(),
            reported_local_body_anomalies: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashSet::new(),
            )),
            #[cfg(test)]
            test_backends: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
            _lock: Some(lock),
        };
        storage
            .migrate_outbox_snapshots()
            .inspect_err(|err| report_app_err(StartupFailureStage::MigrateOutboxSnapshots, err))?;
        storage
            .backfill_outbox_list_fields()
            .inspect_err(|err| report_app_err(StartupFailureStage::BackfillOutboxFields, err))?;
        storage
            .recover_inflight_bodies()
            .inspect_err(|err| report_app_err(StartupFailureStage::RecoverInflightBodies, err))?;
        let _ = storage
            .recover_blobs_at(chrono::Utc::now())
            .inspect_err(|err| report_app_err(StartupFailureStage::RecoverBlobs, err))?;
        storage
            .ensure_search_index_version()
            .inspect_err(|err| report_app_err(StartupFailureStage::EnsureSearchIndex, err))?;
        storage
            .ensure_category_backfill_version()
            .inspect_err(|err| report_app_err(StartupFailureStage::EnsureCategoryBackfill, err))?;
        storage
            .reconcile_cached_sent_copies()
            .inspect_err(|err| report_app_err(StartupFailureStage::ReconcileSentCopies, err))?;
        Ok(storage)
    }

    pub(crate) fn emit_diagnostic(&self, event: crate::diagnostics::DiagnosticEvent) {
        if let Some(sink) = self.diagnostics.get() {
            sink(event);
        }
    }

    /// Reports a `local_only` row without a ready body, once per message id.
    pub(crate) fn emit_local_body_unavailable(&self, message_id: &str) {
        let first_time = self
            .reported_local_body_anomalies
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(message_id.to_owned());
        if first_time {
            self.emit_diagnostic(crate::diagnostics::DiagnosticEvent::LocalBodyUnavailable);
        }
    }

    pub(crate) fn set_diagnostics(&mut self, sink: Option<crate::diagnostics::DiagnosticSink>) {
        if let Some(active) = &sink {
            for event in self.startup_diagnostics.drain(..) {
                active(event);
            }
        }
        self.diagnostics.set(sink);
    }

    pub fn account_ids(&self) -> Result<Vec<String>, AppError> {
        let mut statement = self
            .db
            .prepare("SELECT id FROM accounts ORDER BY created_at, id")?;
        Ok(statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    /// The single point that resolves an account's effective backend.
    ///
    /// Reads `protocol_kind` with `mail_backend` as legacy fallback
    /// (`COALESCE(protocol_kind, mail_backend)`).
    pub(crate) fn account_backend_in(
        conn: &Connection,
        account_id: &str,
    ) -> Result<AccountBackend, AppError> {
        let (protocol_kind, legacy): (Option<String>, String) = conn
            .query_row(
                "SELECT protocol_kind, mail_backend FROM accounts WHERE id = ?1",
                [account_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let backend = MailBackend::resolve_db(protocol_kind.as_deref(), &legacy)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        // POP3's ability to send depends on the account, not the protocol: the
        // optional SMTP row is the only evidence. `supports_server_delete`
        // stays off even though a POP3 account may delete from its maildrop:
        // that deletion is the serial worker's own two-phase `DELE` over the
        // UIDL ledger, never an IMAP/EWS write-back plan, so telling the
        // write-back loop it could delete would be wrong.
        let capabilities = match backend {
            MailBackend::Pop3 => {
                let has_smtp: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM mail_connections
                       WHERE account_id = ?1 AND protocol = 'smtp')",
                    [account_id],
                    |row| row.get(0),
                )?;
                BackendCapabilities::for_pop3(has_smtp, false)
            }
            MailBackend::ImapSmtp | MailBackend::Graph => {
                let mut caps = backend.capabilities();
                let oauth_json: Option<String> = conn
                    .query_row(
                        "SELECT oauth_binding_json FROM auth_profiles
                         WHERE account_id = ?1 AND oauth_binding_json IS NOT NULL
                         LIMIT 1",
                        [account_id],
                        |row| row.get(0),
                    )
                    .optional()?
                    .flatten();
                if let Some(raw) = oauth_json
                    && let Ok(binding) = decode::<crate::auth::GrantBinding>(&raw)
                {
                    let grant_caps = crate::providers::oauth::grant_capabilities_for(
                        &binding.provider_id,
                        &binding.client_registration_id,
                    );
                    if !grant_caps.can_send {
                        caps.supports_send = false;
                    }
                    if !grant_caps.can_write {
                        caps.supports_flag_writeback = false;
                        caps.supports_server_move = false;
                        caps.supports_server_delete = false;
                    }
                }
                caps
            }
            _ => backend.capabilities(),
        };
        Ok(AccountBackend {
            backend,
            capabilities,
        })
    }

    /// The local container's account id, if one exists. Finding it reads the
    /// accounts table's backend columns, so the lookup stays beside the
    /// persistence adapter and callers only see the resolved backend.
    pub(crate) fn local_container_account(conn: &Connection) -> Result<Option<String>, AppError> {
        let mut statement = conn.prepare(
            "SELECT id, protocol_kind, mail_backend FROM accounts ORDER BY created_at, id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (id, protocol_kind, legacy) = row?;
            if MailBackend::resolve_db(protocol_kind.as_deref(), &legacy)
                == Some(MailBackend::Local)
            {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    /// Creates the local container's account row: no credentials, routes or
    /// server identity, only the display name and the backend columns.
    pub(crate) fn insert_local_container_account(
        tx: &rusqlite::Transaction<'_>,
        id: &str,
        timestamp: &str,
    ) -> Result<(), AppError> {
        tx.execute(
            "INSERT INTO accounts(id,revision,display_name,color,sender_name,use_provider_icon,sync_window,email_address,provider_id,mailbox_source_id,created_at,updated_at,mail_backend,protocol_kind)
             VALUES (?1,1,'Local Folders',NULL,NULL,0,NULL,'',NULL,'local',?2,?2,'imapSmtp','local')",
            params![id, timestamp],
        )?;
        Ok(())
    }

    /// Upserts a remote account row during E2EE sync/backup restore while
    /// preserving any existing local `mailbox_source_id` so cached mail and
    /// local folders are never orphaned or destroyed.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn upsert_synced_account_row(
        tx: &rusqlite::Transaction<'_>,
        id: &str,
        display_name: &str,
        color: Option<&str>,
        sender_name: Option<&str>,
        use_provider_icon: bool,
        icon: Option<&AccountIcon>,
        icon_blob_size: Option<u64>,
        sync_window: Option<&str>,
        sync_interval: Option<&str>,
        email_address: &str,
        provider_id: Option<&str>,
        mailbox_source_id: &str,
        reply_to: Option<&str>,
        bcc_json: &str,
        backend: MailBackend,
        now: &str,
    ) -> Result<(), AppError> {
        let existing: Option<(u32, Option<String>)> = tx
            .query_row(
                "SELECT revision, icon_blob_hash FROM accounts WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (custom_icon, icon_blob_hash, icon_blob_mime, icon_blob_size_i64) =
            crate::accounts::icon::encode_icon_columns(icon, icon_blob_size);
        if let Some((rev, previous_blob_hash)) = existing {
            tx.execute(
                "UPDATE accounts
                 SET revision = ?2, display_name = ?3, color = ?4, sender_name = ?5,
                     use_provider_icon = ?6, sync_window = ?7, sync_interval = ?8,
                     email_address = ?9, provider_id = ?10, mailbox_source_id = ?11,
                     reply_to = ?12, bcc = ?13, updated_at = ?14, mail_backend = ?15,
                     protocol_kind = ?16, custom_icon = ?17, icon_blob_hash = ?18,
                     icon_blob_mime = ?19, icon_blob_size = ?20
                 WHERE id = ?1",
                params![
                    id,
                    rev.saturating_add(1),
                    display_name,
                    color,
                    sender_name,
                    use_provider_icon,
                    sync_window,
                    sync_interval,
                    email_address,
                    provider_id,
                    mailbox_source_id,
                    reply_to,
                    bcc_json,
                    now,
                    backend.legacy_db_str(),
                    backend.as_db_str(),
                    custom_icon,
                    icon_blob_hash,
                    icon_blob_mime,
                    icon_blob_size_i64,
                ],
            )?;
            if let Some(prev) = previous_blob_hash
                && icon_blob_hash.as_deref() != Some(prev.as_str())
            {
                tx.execute(
                    "INSERT OR IGNORE INTO blob_retirements (raw_sha256, reason, retired_at)
                     VALUES (?1, 'account_icon', ?2)",
                    params![prev, now],
                )?;
            }
        } else {
            tx.execute(
                "INSERT INTO accounts(
                     id, revision, display_name, color, sender_name, use_provider_icon,
                     sync_window, sync_interval, email_address, provider_id, mailbox_source_id,
                     created_at, updated_at, reply_to, bcc, mail_backend, protocol_kind,
                     custom_icon, icon_blob_hash, icon_blob_mime, icon_blob_size
                 ) VALUES (?1, 1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
                params![
                    id,
                    display_name,
                    color,
                    sender_name,
                    use_provider_icon,
                    sync_window,
                    sync_interval,
                    email_address,
                    provider_id,
                    mailbox_source_id,
                    now,
                    reply_to,
                    bcc_json,
                    backend.legacy_db_str(),
                    backend.as_db_str(),
                    custom_icon,
                    icon_blob_hash,
                    icon_blob_mime,
                    icon_blob_size_i64,
                ],
            )?;
        }
        Ok(())
    }

    pub(crate) fn account_backend(&self, account_id: &str) -> Result<AccountBackend, AppError> {
        #[cfg(test)]
        if let Some(backend) = self
            .test_backends
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(account_id)
            .copied()
        {
            return Ok(backend);
        }
        Self::account_backend_in(&self.db, account_id)
    }

    pub(crate) fn account_capabilities(
        &self,
        account_id: &str,
    ) -> Result<BackendCapabilities, AppError> {
        Ok(self.account_backend(account_id)?.capabilities)
    }

    /// Every account's effective profile, for multi-account reads that need
    /// to decide completeness per account inside one snapshot.
    pub(crate) fn account_backend_map(
        &self,
    ) -> Result<std::collections::HashMap<String, AccountBackend>, AppError> {
        let mut map = std::collections::HashMap::new();
        for id in self.account_ids()? {
            let profile = self.account_backend(&id)?;
            map.insert(id, profile);
        }
        Ok(map)
    }

    /// Tests use this to model a `Local` or custom-capability account before
    /// Phase 2 can persist `protocol_kind`.
    #[cfg(test)]
    pub(crate) fn set_test_backend(&mut self, account_id: &str, backend: MailBackend) {
        let _ = self.db.execute(
            "UPDATE accounts SET protocol_kind = ?2, mail_backend = ?3 WHERE id = ?1",
            params![account_id, backend.as_db_str(), backend.legacy_db_str()],
        );
        self.test_backends
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                account_id.to_owned(),
                AccountBackend {
                    backend,
                    capabilities: backend.capabilities(),
                },
            );
    }

    #[cfg(test)]
    pub(crate) fn set_test_capabilities(
        &mut self,
        account_id: &str,
        capabilities: BackendCapabilities,
    ) {
        let mut map = self
            .test_backends
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let backend = map
            .get(account_id)
            .map(|profile| profile.backend)
            .unwrap_or(MailBackend::ImapSmtp);
        map.insert(
            account_id.to_owned(),
            AccountBackend {
                backend,
                capabilities,
            },
        );
    }

    pub(crate) fn account_identities(&self) -> Result<Vec<AccountIdentity>, AppError> {
        let rows: Vec<(String, String, String)> = {
            let mut statement = self.db.prepare(
                "SELECT id, display_name, email_address FROM accounts ORDER BY created_at, id",
            )?;
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<Result<Vec<_>, _>>()?
        };
        let mut identities = Vec::with_capacity(rows.len());
        for (id, display_name, email_address) in rows {
            let can_send = self.account_capabilities(&id)?.supports_send;
            identities.push(AccountIdentity {
                id,
                display_name,
                email_address,
                can_send,
            });
        }
        Ok(identities)
    }

    pub(crate) fn account_revision(&self, id: &str) -> Result<u32, AppError> {
        self.db
            .query_row("SELECT revision FROM accounts WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))
    }

    pub fn load(&self, id: &str) -> Result<Snapshot, AppError> {
        let backend = self.account_backend(id)?.backend;
        let basic = self.db.query_row("SELECT revision,display_name,email_address,provider_id,mailbox_source_id,created_at,updated_at,color,sender_name,use_provider_icon,sync_window,sync_interval,offline_window,custom_icon,icon_blob_hash,icon_blob_mime FROM accounts WHERE id=?1", [id], |r| {
            Ok((r.get::<_, u32>(0)?,r.get::<_, String>(1)?,r.get::<_, String>(2)?,r.get::<_, Option<String>>(3)?,r.get::<_, String>(4)?,r.get::<_, String>(5)?,r.get::<_, String>(6)?,r.get::<_, Option<String>>(7)?,r.get::<_, Option<String>>(8)?,r.get::<_, bool>(9)?,r.get::<_, Option<String>>(10)?,r.get::<_, Option<String>>(11)?,r.get::<_, Option<String>>(12)?,r.get::<_, Option<String>>(13)?,r.get::<_, Option<String>>(14)?,r.get::<_, Option<String>>(15)?))
        }).optional()?.ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let icon = crate::accounts::icon::decode_icon_columns(
            basic.13.as_deref(),
            basic.14.as_deref(),
            basic.15.as_deref(),
        );
        let sync_window = basic
            .10
            .as_deref()
            .map(|value| {
                crate::settings::SyncWindow::from_db_str(value)
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))
            })
            .transpose()?;
        let sync_interval = basic
            .11
            .as_deref()
            .map(|value| {
                crate::settings::SyncInterval::from_db_str(value)
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))
            })
            .transpose()?;
        let offline_window = basic
            .12
            .as_deref()
            .map(|value| {
                crate::settings::OfflineWindow::from_db_str(value)
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))
            })
            .transpose()?;
        let mut profile_statement = self.db.prepare("SELECT id,generation,secret_ref,trusted_endpoints_json,oauth_binding_json FROM auth_profiles WHERE account_id=?1 AND id NOT IN (SELECT auth_profile_id FROM identity_smtp WHERE account_id=?1)")?;
        let records = profile_statement
            .query_map([id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u32>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut profiles: Vec<AuthRecord> = records
            .into_iter()
            .map(|(id, generation, secret_ref, trust, oauth)| {
                Ok(AuthRecord {
                    id,
                    generation,
                    secret_ref,
                    trusted_endpoints: decode(&trust)?,
                    oauth: oauth.map(|value| decode(&value)).transpose()?,
                })
            })
            .collect::<Result<_, AppError>>()?;
        let connection = |protocol: &str| -> Result<(ConnectionConfig, String), AppError> {
            let (host,port,tls,username,auth,trusted_certificate) = self.db.query_row("SELECT host,port,tls,username,auth_profile_id,trusted_certificate FROM mail_connections WHERE account_id=?1 AND protocol=?2", params![id,protocol], |r| Ok((r.get(0)?,r.get(1)?,r.get::<_, String>(2)?,r.get(3)?,r.get(4)?,r.get(5)?)))?;
            Ok((
                ConnectionConfig {
                    host,
                    port,
                    tls: decode(&format!("\"{tls}\""))?,
                    username,
                    trusted_certificate,
                },
                auth,
            ))
        };
        let mut graph_base_url: Option<String> = None;
        let (mail_connection, authentication, imap_id, smtp_id) = match backend {
            MailBackend::Ews => {
                let (url, username, auth_id, trusted_certificate): (
                    String,
                    String,
                    String,
                    Option<String>,
                ) = self.db.query_row(
                    "SELECT url,username,auth_profile_id,trusted_certificate FROM ews_connections WHERE account_id=?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )?;
                let config = EwsConnectionConfig {
                    url,
                    username,
                    trusted_certificate,
                };
                let profile = profiles
                    .iter()
                    .find(|p| p.id == auth_id && p.oauth.is_none())
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
                let authentication =
                    AccountAuthenticationSummary::EwsNtlm(EwsAuthenticationSummary {
                        credential: profile.summary(&TrustEndpoint::ews(&config)?),
                    });
                (
                    MailConnection::Ews {
                        backend: EwsBackend::Ews,
                        ews: config,
                    },
                    authentication,
                    auth_id.clone(),
                    auth_id,
                )
            }
            MailBackend::ImapSmtp => {
                let (imap, imap_id) = connection("imap")?;
                let (smtp, smtp_id) = connection("smtp")?;
                let find = |profile_id: &str,
                            protocol: &str,
                            connection: &ConnectionConfig|
                 -> Result<AuthenticationSummary, AppError> {
                    Ok(profiles
                        .iter()
                        .find(|p| p.id == profile_id)
                        .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?
                        .summary(&TrustEndpoint::mail(protocol, connection)))
                };
                let authentication =
                    AccountAuthenticationSummary::Password(PasswordAuthenticationSummary {
                        mode: if imap_id == smtp_id {
                            AuthenticationMode::Shared
                        } else {
                            AuthenticationMode::Separate
                        },
                        imap: find(&imap_id, "imap", &imap)?,
                        smtp: find(&smtp_id, "smtp", &smtp)?,
                    });
                (
                    MailConnection::ImapSmtp { imap, smtp },
                    authentication,
                    imap_id,
                    smtp_id,
                )
            }
            MailBackend::Graph => {
                let (stored_base_url, auth_id): (String, String) = self.db.query_row(
                    "SELECT base_url, auth_profile_id FROM graph_connections WHERE account_id=?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                let _stored_parsed = url::Url::parse(&stored_base_url)
                    .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
                let profile = profiles
                    .iter_mut()
                    .find(|p| p.id == auth_id && p.oauth.is_some())
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
                let authoritative_url = profile
                    .oauth
                    .as_ref()
                    .and_then(crate::providers::oauth::authoritative_graph_base_url);
                let base_url = if stored_base_url == crate::providers::microsoft::GRAPH_BASE_URL {
                    authoritative_url.clone().unwrap_or(stored_base_url)
                } else {
                    stored_base_url
                };
                let parsed_url = url::Url::parse(&base_url)
                    .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
                let endpoint = TrustEndpoint::graph(&parsed_url, &basic.2);
                if authoritative_url.as_deref() == Some(base_url.as_str())
                    && base_url != crate::providers::microsoft::GRAPH_BASE_URL
                {
                    let global_default_url =
                        url::Url::parse(crate::providers::microsoft::GRAPH_BASE_URL)
                            .expect("static Microsoft Graph base URL");
                    let stale_global_endpoint = TrustEndpoint::graph(&global_default_url, &basic.2);
                    if profile.trusted_endpoints.contains(&stale_global_endpoint)
                        && !profile.trusted_endpoints.contains(&endpoint)
                    {
                        for ep in &mut profile.trusted_endpoints {
                            if *ep == stale_global_endpoint {
                                *ep = endpoint.clone();
                            }
                        }
                    }
                }
                let binding = profile
                    .oauth
                    .as_ref()
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
                let proto = profile.protocol_summary(&endpoint);
                let grant_caps = crate::providers::oauth::grant_capabilities_for(
                    &binding.provider_id,
                    &binding.client_registration_id,
                );
                let authentication =
                    AccountAuthenticationSummary::OAuth2(OAuthAuthenticationSummary {
                        configuration: OAuth2Configuration {
                            provider_id: binding.provider_id.clone(),
                            issuer: binding.issuer.clone(),
                            client_registration_id: binding.client_registration_id.clone(),
                            custom_client_id: grant_caps
                                .has_custom_client_id
                                .then(|| binding.client_id.clone()),
                            authorization_subject: Some(binding.subject.clone()),
                            target_mailbox_resource: Some(binding.mailbox.clone()),
                            reauthorization: grant_caps.reauthorization,
                            can_send: grant_caps.can_send,
                            can_write: grant_caps.can_write,
                        },
                        state: OAuthAuthenticationState::Connected,
                        imap: proto.clone(),
                        smtp: proto,
                    });
                graph_base_url = Some(base_url);
                (
                    MailConnection::Graph {
                        backend: GraphBackend::Graph,
                    },
                    authentication,
                    auth_id.clone(),
                    auth_id,
                )
            }
            MailBackend::Local => (
                MailConnection::Local {
                    backend: LocalBackend::Local,
                },
                AccountAuthenticationSummary::Local,
                String::new(),
                String::new(),
            ),
            MailBackend::Pop3 => {
                let stored = Storage::pop3_connection_in(&self.db, id)?
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
                let profile = profiles
                    .iter()
                    .find(|p| p.id == stored.pop3_profile_id && p.oauth.is_none())
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
                let smtp_summary = match &stored.smtp {
                    Some((config, profile_id)) => {
                        let profile = profiles
                            .iter()
                            .find(|p| &p.id == profile_id && p.oauth.is_none())
                            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
                        Some(profile.protocol_summary(&TrustEndpoint::mail("smtp", config)))
                    }
                    None => None,
                };
                let authentication =
                    AccountAuthenticationSummary::Pop3(Pop3AuthenticationSummary {
                        pop3: profile.protocol_summary(&stored.receive_endpoint()),
                        smtp: smtp_summary,
                    });
                let smtp_id = stored
                    .smtp
                    .as_ref()
                    .map(|(_, profile_id)| profile_id.clone())
                    .unwrap_or_default();
                (
                    MailConnection::Pop3 {
                        backend: Pop3Backend::Pop3,
                        pop3: stored.pop3,
                        smtp: stored.smtp.map(|(config, _)| config),
                    },
                    authentication,
                    stored.pop3_profile_id,
                    smtp_id,
                )
            }
        };
        // The local container has no proxy or server route of its own; keep it
        // on the inherited global route instead of storing a fake network row.
        let (route_revision, route, proxy_secret) = if backend == MailBackend::Local {
            (1, RouteConfig::Inherit, None)
        } else {
            self.load_route(id)?
        };
        let mut snapshot = Snapshot {
            account: Account {
                id: id.into(),
                revision: basic.0,
                display_name: basic.1,
                color: basic.7,
                sender_name: basic.8,
                use_provider_icon: basic.9,
                icon,
                sync_window,
                sync_interval,
                offline_window,
                email_address: basic.2,
                provider_id: basic.3,
                mailbox_source_id: basic.4,
                created_at: basic.5,
                updated_at: basic.6,
                connection: mail_connection,
                authentication,
                default_route_revision: if matches!(route, RouteConfig::Inherit) {
                    Some(1)
                } else {
                    None
                },
                route,
                route_revision,
                connection_status: ConnectionStatus::Unverified,
            },
            profiles,
            proxy_secret,
            graph_base_url,
            local_folder_source_policy: LocalFolderSourcePolicy::default(),
            confirm_authoritative_destroy: false,
        };
        if backend != MailBackend::Graph
            && let Some(binding) = snapshot.profiles.iter().find_map(|p| p.oauth.as_ref())
        {
            let imap = snapshot
                .profile(&imap_id)
                .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
            let smtp = snapshot
                .profile(&smtp_id)
                .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
            snapshot.account.authentication =
                crate::accounts::oauth::summary(binding, imap, smtp, &snapshot.account)?;
        }
        Ok(snapshot)
    }

    fn load_route(&self, id: &str) -> Result<(u32, RouteConfig, Option<ProxySecret>), AppError> {
        self.db.query_row("SELECT revision,kind,proxy_kind,host,port,username,secret_ref,generation,trusted_endpoint_json,image_proxy_dns FROM network_routes WHERE account_id=?1", [id], |r| {
            let revision = r.get(0)?;
            let kind: String = r.get(1)?;
            if kind == "direct" { return Ok(Ok((revision,RouteConfig::Direct,None))); }
            if kind == "inherit" { return Ok(Ok((revision,RouteConfig::Inherit,None))); }
            let parse = || -> Result<_, AppError> {
                let proxy_kind: ProxyKind = decode(&format!("\"{}\"",r.get::<_,String>(2)?))?;
                let host: String = r.get(3)?;
                let port = r.get(4)?;
                let username: Option<String> = r.get(5)?;
                let secret_ref: Option<String> = r.get(6)?;
                let secret = if let Some(secret_ref) = secret_ref { Some(ProxySecret {
                    secret_ref,generation:r.get(7)?,trusted_endpoint:decode(&r.get::<_,String>(8)?)?
                }) } else { None };
                let authentication = username.map(|username| {
                    let endpoint = proxy_endpoint(proxy_kind,&host,port,&username);
                    ProxyAuthenticationSummary { username,password_configured:secret.is_some(),trust: if secret.as_ref().is_some_and(|s|s.trusted_endpoint == endpoint) {CredentialTrust::Trusted} else {CredentialTrust::NeedsConfirmation} }
                });
                Ok((revision,RouteConfig::Custom {proxy_kind,host,port,dns:DnsPolicy::Proxy,image_proxy_dns:r.get(9)?,authentication},secret))
            };
            Ok(parse())
        })?
    }

    pub fn create_request(&self, request_id: &str) -> Result<Option<(String, String)>, AppError> {
        Ok(self
            .db
            .query_row(
                "SELECT account_id,canonical_config FROM create_requests WHERE request_id=?1",
                [request_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    pub fn prepare(&self, journal: &Journal) -> Result<(), AppError> {
        migrations::with_durable_synchronous_ref(&self.db, |db| {
            db.execute("INSERT INTO credential_journal(id,account_id,expected_revision,snapshot_json,new_refs_json,retired_refs_json,create_request_json,applied) VALUES (?1,?2,?3,?4,?5,?6,?7,0)", params![journal.id,journal.snapshot.account_id(),journal.expected_revision,encode(&journal.snapshot)?,encode(&journal.new_refs)?,encode(&journal.retired_refs)?,journal.create_request.as_ref().map(encode).transpose()?])?;
            Ok(())
        })
    }

    pub fn journals(&self) -> Result<Vec<Journal>, AppError> {
        let mut statement = self.db.prepare("SELECT id,expected_revision,snapshot_json,new_refs_json,retired_refs_json,create_request_json,applied FROM credential_journal ORDER BY rowid")?;
        let rows = statement
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<u32>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, bool>(6)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(
                |(id, expected_revision, snapshot, new_refs, retired_refs, request, applied)| {
                    Ok(Journal {
                        id,
                        expected_revision,
                        snapshot: decode(&snapshot)?,
                        new_refs: decode(&new_refs)?,
                        retired_refs: decode(&retired_refs)?,
                        create_request: request.map(|r| decode(&r)).transpose()?,
                        applied,
                    })
                },
            )
            .collect()
    }

    pub fn remove_journal(&self, id: &str) -> Result<(), AppError> {
        self.db
            .execute("DELETE FROM credential_journal WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn is_referenced(&self, key: &str) -> Result<bool, AppError> {
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM auth_profiles WHERE secret_ref=?1 UNION ALL SELECT 1 FROM network_routes WHERE secret_ref=?1)",[key],|r| r.get(0))?)
    }

    /// Writes only profile columns; `revision` and connection rows are untouched.
    pub fn update_profile(
        &self,
        id: &str,
        profile: &AccountProfileInput,
        updated_at: &str,
    ) -> Result<(), AppError> {
        let sync_window = profile
            .sync_window
            .map(crate::settings::SyncWindow::as_db_str);
        let sync_interval = profile
            .sync_interval
            .map(crate::settings::SyncInterval::as_db_str);
        let offline_window = profile
            .offline_window
            .map(crate::settings::OfflineWindow::as_db_str);
        let changed = self.db.execute(
            "UPDATE accounts SET display_name=?2,color=?3,sender_name=?5,use_provider_icon=?6,sync_window=?7,sync_interval=?8,offline_window=?9,updated_at=?4 WHERE id=?1",
            params![
                id,
                profile.display_name,
                profile.color,
                updated_at,
                profile.sender_name,
                profile.use_provider_icon,
                sync_window,
                sync_interval,
                offline_window
            ],
        )?;
        if changed == 0 {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        Ok(())
    }

    /// Updates only an account's per-account offline download window override.
    /// Returns `Ok(false)` when no account with `id` exists locally.
    pub(crate) fn set_account_offline_window(
        &self,
        id: &str,
        window: Option<crate::settings::OfflineWindow>,
        updated_at: &str,
    ) -> Result<bool, AppError> {
        let value = window.map(crate::settings::OfflineWindow::as_db_str);
        let changed = self.db.execute(
            "UPDATE accounts SET offline_window = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, value, updated_at],
        )?;
        Ok(changed > 0)
    }

    /// Resets every account whose per-account offline window override is active
    /// (`days7`..`all`) back to `NULL` (follow global `Off`) while preserving
    /// explicit `off` overrides. Returns the reset account IDs.
    pub(crate) fn reset_enabled_account_offline_windows(
        &self,
        updated_at: &str,
    ) -> Result<Vec<String>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT id FROM accounts
             WHERE offline_window IS NOT NULL AND offline_window <> 'off'
             ORDER BY id",
        )?;
        let ids: Vec<String> = stmt
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        if !ids.is_empty() {
            self.db.execute(
                "UPDATE accounts SET offline_window = NULL, updated_at = ?1
                 WHERE offline_window IS NOT NULL AND offline_window <> 'off'",
                [updated_at],
            )?;
        }
        Ok(ids)
    }

    /// Updates only the account's custom icon columns and retires any replaced blob hash.
    pub fn set_account_icon(
        &mut self,
        id: &str,
        icon: Option<&AccountIcon>,
        blob_size: Option<u64>,
        updated_at: &str,
    ) -> Result<(), AppError> {
        let tx = self.db.transaction()?;
        let previous: Option<Option<String>> = tx
            .query_row(
                "SELECT icon_blob_hash FROM accounts WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(previous_blob_hash) = previous else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        let (custom_icon, icon_blob_hash, icon_blob_mime, icon_blob_size_i64) =
            crate::accounts::icon::encode_icon_columns(icon, blob_size);
        tx.execute(
            "UPDATE accounts
             SET custom_icon = ?2, icon_blob_hash = ?3, icon_blob_mime = ?4,
                 icon_blob_size = ?5, updated_at = ?6
             WHERE id = ?1",
            params![
                id,
                custom_icon,
                icon_blob_hash,
                icon_blob_mime,
                icon_blob_size_i64,
                updated_at,
            ],
        )?;
        if let Some(prev) = previous_blob_hash
            && icon_blob_hash.as_deref() != Some(prev.as_str())
        {
            tx.execute(
                "INSERT OR IGNORE INTO blob_retirements (raw_sha256, reason, retired_at)
                 VALUES (?1, 'account_icon', ?2)",
                params![prev, updated_at],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Loads the custom uploaded icon bytes from `BlobStore` for an account, if any.
    pub fn get_account_icon(&self, id: &str) -> Result<Option<AccountCustomIconData>, AppError> {
        struct StoredIconRow {
            custom_icon: Option<String>,
            blob_hash: Option<String>,
            blob_mime: Option<String>,
            blob_size: Option<i64>,
        }
        let row = self
            .db
            .query_row(
                "SELECT custom_icon, icon_blob_hash, icon_blob_mime, icon_blob_size
                 FROM accounts WHERE id = ?1",
                [id],
                |r| {
                    Ok(StoredIconRow {
                        custom_icon: r.get(0)?,
                        blob_hash: r.get(1)?,
                        blob_mime: r.get(2)?,
                        blob_size: r.get(3)?,
                    })
                },
            )
            .optional()?;
        let Some(StoredIconRow {
            custom_icon,
            blob_hash: Some(sha256),
            blob_mime: Some(mime_type),
            blob_size: Some(size_i64),
        }) = row
        else {
            return Ok(None);
        };
        if custom_icon.as_deref() != Some("blob") {
            return Ok(None);
        }
        let Ok(size) = u64::try_from(size_i64) else {
            return Ok(None);
        };
        let Ok(raw) = self.blobs.read(&bodies::StoredBlob {
            sha256: sha256.clone(),
            size,
        }) else {
            return Ok(None);
        };
        use base64::Engine as _;
        Ok(Some(AccountCustomIconData {
            hash: sha256,
            mime_type,
            data: base64::engine::general_purpose::STANDARD.encode(raw),
        }))
    }

    pub(crate) fn check_source_switch_guard(
        &self,
        account_id: &str,
        previous_source: &str,
        policy: LocalFolderSourcePolicy,
        confirm_destroy: bool,
    ) -> Result<(), AppError> {
        Self::check_source_switch_guard_in(
            &self.db,
            account_id,
            previous_source,
            policy,
            confirm_destroy,
        )
    }

    fn check_source_switch_guard_in(
        conn: &Connection,
        account_id: &str,
        previous_source: &str,
        policy: LocalFolderSourcePolicy,
        confirm_destroy: bool,
    ) -> Result<(), AppError> {
        let non_migratable: u32 = conn.query_row(
            "SELECT COUNT(*) FROM messages m
             JOIN folders f ON f.id = m.folder_id
             WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2
               AND (m.id IN (SELECT message_id FROM message_move_resolutions) OR (f.origin = 'remote' AND m.body_retention = 'authoritative'
               AND m.remote_state <> 'deleted'))",
            params![account_id, previous_source],
            |row| row.get(0),
        )?;
        // Everything in a local folder exists only on this device, whether or not
        // it is marked `authoritative`; `Reject` discards those folders.
        let local_messages: u32 = conn.query_row(
            "SELECT COUNT(*) FROM messages m
             JOIN folders f ON f.id = m.folder_id
             WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2
               AND f.origin = 'local' AND f.move_retention=0 AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND m.remote_state <> 'deleted'",
            params![account_id, previous_source],
            |row| row.get(0),
        )?;
        match policy {
            LocalFolderSourcePolicy::MigrateLocalFolders => {
                if non_migratable > 0 && !confirm_destroy {
                    return Err(AppError::authoritative_destroy_confirmation_required(
                        non_migratable,
                    ));
                }
            }
            LocalFolderSourcePolicy::Reject => {
                let at_stake = non_migratable.saturating_add(local_messages);
                if at_stake > 0 && !confirm_destroy {
                    return Err(AppError::authoritative_destroy_confirmation_required(
                        at_stake,
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn apply(&mut self, journal: &Journal) -> Result<(), AppError> {
        let snapshot = match &journal.snapshot {
            CredentialSnapshot::Alias(alias) => return self.apply_alias_smtp(journal, alias),
            CredentialSnapshot::Account(account) => account,
        };
        let account = &snapshot.account;
        migrations::with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction()?;
            let existing: Option<(u32, String)> = tx
                .query_row(
                    "SELECT revision, mailbox_source_id FROM accounts WHERE id=?1",
                    [&account.id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let current = existing.as_ref().map(|(revision, _)| *revision);
            if current != journal.expected_revision {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            // Whether this save moves the account to another mailbox source, which
            // decides below what of the previous mailbox's history still applies.
            let source_changed = existing
                .as_ref()
                .is_some_and(|(_, previous)| previous != &account.mailbox_source_id);
            if current.is_none() {
                let sync_window = account
                    .sync_window
                    .map(crate::settings::SyncWindow::as_db_str);
                let sync_interval = account
                    .sync_interval
                    .map(crate::settings::SyncInterval::as_db_str);
                let offline_window = account
                    .offline_window
                    .map(crate::settings::OfflineWindow::as_db_str);
                let backend = account.connection.backend();
                tx.execute("INSERT INTO accounts(id,revision,display_name,color,sender_name,use_provider_icon,sync_window,sync_interval,offline_window,email_address,provider_id,mailbox_source_id,created_at,updated_at,mail_backend,protocol_kind) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",params![account.id,account.revision,account.display_name,account.color,account.sender_name,account.use_provider_icon,sync_window,sync_interval,offline_window,account.email_address,account.provider_id,account.mailbox_source_id,account.created_at,account.updated_at,backend.legacy_db_str(),backend.as_db_str()])?;
            } else {
                let previous_source = &existing.as_ref().unwrap().1;
                if source_changed {
                    Self::check_source_switch_guard_in(
                        &tx,
                        &account.id,
                        previous_source,
                        snapshot.local_folder_source_policy,
                        snapshot.confirm_authoritative_destroy,
                    )?;
                    if snapshot.local_folder_source_policy
                        == LocalFolderSourcePolicy::MigrateLocalFolders
                    {
                        // `messages` holds a composite FK `(folder_id, account_id, mailbox_source_id)`
                        // referencing `folders(id, account_id, mailbox_source_id)` without
                        // `ON UPDATE CASCADE`. Defer FK enforcement to `COMMIT` so all four
                        // tables transition atomically inside this write transaction.
                        tx.execute_batch("PRAGMA defer_foreign_keys = ON")?;
                    }
                }
                // A connection commit never writes the profile; those fields
                // have their own update and must not be reverted by a replayed journal.
                let backend = account.connection.backend();
                tx.execute("UPDATE accounts SET revision=?2,email_address=?3,provider_id=?4,mailbox_source_id=?5,updated_at=?6,mail_backend=?7,protocol_kind=?8 WHERE id=?1",params![account.id,account.revision,account.email_address,account.provider_id,account.mailbox_source_id,account.updated_at,backend.legacy_db_str(),backend.as_db_str()])?;
                if source_changed {
                    match snapshot.local_folder_source_policy {
                        LocalFolderSourcePolicy::MigrateLocalFolders => {
                            tx.execute(
                                "UPDATE folders SET mailbox_source_id = ?3
                             WHERE account_id = ?1 AND mailbox_source_id = ?2 AND origin = 'local' AND move_retention=0",
                                params![account.id, previous_source, account.mailbox_source_id],
                            )?;
                            tx.execute(
                            "UPDATE messages SET mailbox_source_id = ?3
                             WHERE account_id = ?1 AND mailbox_source_id = ?2
                               AND folder_id IN (
                                   SELECT id FROM folders
                                   WHERE account_id = ?1 AND mailbox_source_id = ?3 AND origin = 'local' AND move_retention=0
                               )",
                            params![account.id, previous_source, account.mailbox_source_id],
                        )?;
                            tx.execute(
                            "UPDATE message_deletions SET mailbox_source_id = ?3
                             WHERE account_id = ?1 AND mailbox_source_id = ?2
                               AND folder_id IN (
                                   SELECT id FROM folders
                                   WHERE account_id = ?1 AND mailbox_source_id = ?3 AND origin = 'local' AND move_retention=0
                               )",
                            params![account.id, previous_source, account.mailbox_source_id],
                        )?;
                            tx.execute(
                            "UPDATE message_moves SET mailbox_source_id = ?3
                             WHERE account_id = ?1 AND mailbox_source_id = ?2
                               AND folder_id IN (
                                   SELECT id FROM folders
                                   WHERE account_id = ?1 AND mailbox_source_id = ?3 AND origin = 'local' AND move_retention=0
                               )
                               AND target_folder_id IN (
                                   SELECT id FROM folders
                                   WHERE account_id = ?1 AND mailbox_source_id = ?3 AND origin = 'local' AND move_retention=0
                               )",
                            params![account.id, previous_source, account.mailbox_source_id],
                        )?;
                            bodies::retire_folder_blobs_where(
                                &tx,
                                "f.account_id = ?1 AND f.mailbox_source_id = ?2 AND (f.origin = 'remote' OR f.move_retention=1)",
                                params![account.id, previous_source],
                                "source_switch_remote",
                                &account.updated_at,
                            )?;
                            tx.execute(
                            "DELETE FROM folders
                             WHERE account_id = ?1 AND mailbox_source_id = ?2 AND (origin = 'remote' OR move_retention=1)",
                            params![account.id, previous_source],
                        )?;
                        }
                        LocalFolderSourcePolicy::Reject => {
                            bodies::retire_folder_blobs_where(
                                &tx,
                                "f.account_id = ?1 AND f.mailbox_source_id = ?2",
                                params![account.id, previous_source],
                                "source_switch_destroy",
                                &account.updated_at,
                            )?;
                            tx.execute(
                                "DELETE FROM folders
                             WHERE account_id = ?1 AND mailbox_source_id = ?2",
                                params![account.id, previous_source],
                            )?;
                        }
                    }
                    tx.execute(
                        "DELETE FROM move_recovery_copies WHERE account_id=?1 AND mailbox_source_id=?2",
                        params![account.id, previous_source],
                    )?;
                    tx.execute(
                        "DELETE FROM message_move_batches WHERE account_id=?1 AND mailbox_source_id=?2",
                        params![account.id, previous_source],
                    )?;
                    // A ledger entry identifies one message on one server. Nothing
                    // it says is true of the server the account now points at, so
                    // the old server's records leave with it rather than growing
                    // without bound.
                    tx.execute(
                        "DELETE FROM pop3_uidl_state
                     WHERE account_id = ?1 AND mailbox_source_id = ?2",
                        params![account.id, previous_source],
                    )?;
                }
            }
            // A UIDL/TOP probe describes the server, not the settings the user
            // just saved, so it survives the rewrite of the connection rows below.
            // The first-sync stamp belongs to this mailbox's history and survives
            // too; moving to another server starts a new mailbox, where the
            // one-time option may apply again.
            let pop3_probe = Storage::pop3_probe_in(&tx, &account.id)?;
            let pop3_initial_sync = if source_changed {
                None
            } else {
                Storage::pop3_initial_sync_completed_at_in(&tx, &account.id)?
            };
            let pop3_carried = crate::storage::pop3::Pop3Carried {
                probe: pop3_probe,
                initial_sync_completed_at: pop3_initial_sync.as_deref(),
            };
            tx.execute(
                "DELETE FROM mail_connections WHERE account_id=?1",
                [&account.id],
            )?;
            tx.execute(
                "DELETE FROM ews_connections WHERE account_id=?1",
                [&account.id],
            )?;
            tx.execute(
                "DELETE FROM pop3_connections WHERE account_id=?1",
                [&account.id],
            )?;
            tx.execute(
                "DELETE FROM graph_connections WHERE account_id=?1",
                [&account.id],
            )?;
            tx.execute(
            "DELETE FROM auth_profiles WHERE account_id=?1 AND id NOT IN (SELECT auth_profile_id FROM identity_smtp WHERE account_id=?1)",
            [&account.id],
        )?;
            for profile in &snapshot.profiles {
                tx.execute("INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json,oauth_binding_json) VALUES (?1,?2,?6,1,?3,?4,?5,?7)",params![profile.id,account.id,profile.generation,profile.secret_ref,encode(&profile.trusted_endpoints)?,if profile.oauth.is_some() { "oauth2" } else { "password" },profile.oauth.as_ref().map(encode).transpose()?])?;
            }
            match &account.connection {
                MailConnection::ImapSmtp { imap, smtp } => {
                    for (protocol, config, auth_id) in [
                        ("imap", imap, account.authentication.receive().id),
                        ("smtp", smtp, account.authentication.submit().id),
                    ] {
                        tx.execute("INSERT INTO mail_connections(account_id,protocol,host,port,tls,username,auth_profile_id,trusted_certificate) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",params![account.id,protocol,config.host,config.port,enum_name(&config.tls)?,config.username,auth_id,config.trusted_certificate])?;
                    }
                }
                MailConnection::Ews { ews, .. } => {
                    tx.execute("INSERT INTO ews_connections(account_id,url,username,auth_profile_id,trusted_certificate) VALUES (?1,?2,?3,?4,?5)",params![account.id,ews.url,ews.username,account.authentication.receive().id,ews.trusted_certificate])?;
                }
                MailConnection::Pop3 { pop3, smtp, .. } => {
                    let smtp_profile = smtp.as_ref().map(|_| account.authentication.submit().id);
                    Storage::write_pop3_connection(
                        &tx,
                        &account.id,
                        pop3,
                        smtp.as_ref(),
                        &account.authentication.receive().id,
                        smtp_profile.as_deref(),
                        pop3_carried,
                    )?;
                    // POP3 has no folder commands: the account's Inbox, Sent and
                    // Trash are created here, in the same transaction, and are
                    // recreated under the new source after a server change.
                    Storage::ensure_pop3_folders(&tx, &account.id, &account.mailbox_source_id)?;
                }
                MailConnection::Graph { .. } => {
                    let authoritative_base_url = snapshot
                        .profiles
                        .iter()
                        .find_map(|p| p.oauth.as_ref())
                        .and_then(crate::providers::oauth::authoritative_graph_base_url);
                    let base_url = match snapshot.graph_base_url.as_deref() {
                        Some(stored) if stored != crate::providers::microsoft::GRAPH_BASE_URL => {
                            stored
                        }
                        stored => authoritative_base_url
                            .as_deref()
                            .or(stored)
                            .unwrap_or(crate::providers::microsoft::GRAPH_BASE_URL),
                    };
                    tx.execute(
                        "INSERT INTO graph_connections(account_id,base_url,auth_profile_id) VALUES (?1,?2,?3)",
                        params![account.id, base_url, account.authentication.receive().id],
                    )?;
                }
                MailConnection::Local { .. } => {
                    // The local container has no server connection rows.
                }
            }
            tx.execute(
                "DELETE FROM network_routes WHERE account_id=?1",
                [&account.id],
            )?;
            match &account.route {
                RouteConfig::Direct | RouteConfig::Inherit => {
                    tx.execute(
                        "INSERT INTO network_routes(account_id,revision,kind) VALUES (?1,?2,?3)",
                        params![
                            account.id,
                            account.route_revision,
                            if matches!(account.route, RouteConfig::Direct) {
                                "direct"
                            } else {
                                "inherit"
                            }
                        ],
                    )?;
                }
                RouteConfig::Custom {
                    proxy_kind,
                    host,
                    port,
                    dns: _,
                    image_proxy_dns,
                    authentication,
                } => {
                    tx.execute("INSERT INTO network_routes(account_id,revision,kind,proxy_kind,host,port,dns,username,secret_ref,generation,trusted_endpoint_json,image_proxy_dns) VALUES (?1,?2,'custom',?3,?4,?5,'proxy',?6,?7,?8,?9,?10)",params![account.id,account.route_revision,enum_name(proxy_kind)?,host,port,authentication.as_ref().map(|a|&a.username),snapshot.proxy_secret.as_ref().map(|s|&s.secret_ref),snapshot.proxy_secret.as_ref().map(|s|s.generation),snapshot.proxy_secret.as_ref().map(|s|encode(&s.trusted_endpoint)).transpose()?,image_proxy_dns])?;
                }
            }
            if let Some((request_id, canonical)) = &journal.create_request {
                tx.execute("INSERT INTO create_requests(request_id,account_id,canonical_config) VALUES (?1,?2,?3)",params![request_id,account.id,canonical])?;
            }
            tx.execute(
                "UPDATE credential_journal SET applied=1 WHERE id=?1",
                [&journal.id],
            )?;
            tx.commit()?;
            Ok(())
        })
    }
}

pub(crate) fn proxy_endpoint(
    kind: ProxyKind,
    host: &str,
    port: u16,
    username: &str,
) -> TrustEndpoint {
    TrustEndpoint {
        protocol: match kind {
            ProxyKind::Socks5 => "socks5",
            ProxyKind::HttpConnect => "httpConnect",
        }
        .into(),
        host: host.into(),
        port,
        tls: None,
        username: username.into(),
        path: None,
    }
}
fn enum_name(value: &impl serde::Serialize) -> Result<String, AppError> {
    let encoded = serde_json::to_value(value).map_err(|_| AppError::new(ErrorCode::Internal))?;
    encoded
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| AppError::new(ErrorCode::Internal))
}

/// Exclusive handle to a data directory's `mailx.lock` file.
pub struct DataDirLock {
    file: File,
    path: std::path::PathBuf,
}

impl DataDirLock {
    /// Drops the open OS file handle first (required on Windows before removal)
    /// and removes the lock file best-effort.
    pub fn unlock_and_remove(self) {
        let path = self.path;
        drop(self.file);
        let _ = std::fs::remove_file(path);
    }
}

/// Acquires an exclusive lock on `<directory>/mailx.lock`.
/// Returns `ErrorCode::AlreadyOpen` when another process holds the lock.
pub fn try_lock_data_dir(directory: &Path) -> Result<DataDirLock, AppError> {
    validate_profile_maintenance(directory)?;
    lock_profile(directory)
}

fn lock_profile(directory: &Path) -> Result<DataDirLock, AppError> {
    let path = directory.join("mailx.lock");
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    FileExt::try_lock_exclusive(&file).map_err(|error| {
        let contended = error.raw_os_error().is_some()
            && error.raw_os_error() == fs2::lock_contended_error().raw_os_error();
        AppError::new(if contended {
            ErrorCode::AlreadyOpen
        } else {
            ErrorCode::StorageUnavailable
        })
    })?;
    Ok(DataDirLock { file, path })
}

/// Returns available bytes on the filesystem containing `path` (walking up to
/// the nearest existing ancestor when `path` does not exist yet).
pub fn available_disk_space(path: &Path) -> Result<u64, AppError> {
    for candidate in path.ancestors() {
        if candidate.exists() {
            return fs2::available_space(candidate)
                .map_err(|_| AppError::new(ErrorCode::StorageUnavailable));
        }
    }
    Err(AppError::new(ErrorCode::StorageUnavailable))
}

/// A host-bound profile has its own database and SQLite journal filenames.
/// An incremental WAL can contain no pages that identify the original database.
pub fn bound_database_name(binding: uuid::Uuid) -> String {
    format!("mailx-{binding}.sqlite3")
}

// SQLITE_OPEN_NOFOLLOW also checks parent directories, including /var on macOS.
#[cfg(test)]
fn bound_test_dir() -> tempfile::TempDir {
    let parent = tempfile::env::temp_dir();
    #[cfg(unix)]
    let parent = parent.canonicalize().expect("resolve temporary directory");
    tempfile::tempdir_in(parent).expect("create bound database directory")
}

fn open_profile_database(
    directory: &Path,
    binding: Option<uuid::Uuid>,
) -> Result<Connection, AppError> {
    use rusqlite::OpenFlags;
    let Some(id) = binding else {
        let db = Connection::open(directory.join("mailx.sqlite3"))?;
        profile::require_unbound(&db)?;
        search_index::register_functions(&db)?;
        return Ok(db);
    };
    let db = Connection::open_with_flags(
        directory.join(bound_database_name(id)),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    verify_database_binding(&db, id)?;
    search_index::register_functions(&db)?;
    Ok(db)
}

/// Prepare a new host-bound database in a private, empty staging file. The
/// host publishes this file only after both the schema and binding are durable.
/// Normal profiles use the regular open path and have no host binding.
pub fn initialize_bound_database(path: &Path, binding: uuid::Uuid) -> Result<(), AppError> {
    use rusqlite::OpenFlags;
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    if !metadata.is_file() || metadata.len() != 0 {
        return Err(AppError::new(ErrorCode::StorageIncompatible));
    }
    // Exercise the normal verification and binding steps on the same empty
    // schema used by Storage::open in parallel integration tests.
    #[cfg(any(test, feature = "test-support"))]
    if let Some(template) = test_template::template() {
        std::fs::write(path, template).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    }
    let mut db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.pragma_update(None, "foreign_keys", true)?;
    migrations::apply_with(&mut db, migrations::MIGRATIONS, None, None)?;
    // Fold all schema changes into the single file before it is published.
    db.pragma_update(None, "journal_mode", "DELETE")?;
    db.pragma_update(None, "synchronous", "FULL")?;
    let tx = db.transaction()?;
    tx.execute_batch(
        "CREATE TABLE host_binding (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        binding BLOB NOT NULL CHECK (length(binding) = 16)
    )",
    )?;
    tx.execute(
        "INSERT INTO host_binding VALUES (1, ?1)",
        [binding.as_bytes().as_slice()],
    )?;
    tx.commit()?;
    Ok(())
}

/// Verify the host binding in the caller's SQLite snapshot before opening the mailbox.
pub fn verify_database_binding(db: &Connection, expected: uuid::Uuid) -> Result<(), AppError> {
    let matched: bool = db.query_row(
        "SELECT binding = ?1 FROM host_binding WHERE id = 1",
        [expected.as_bytes().as_slice()],
        |row| row.get(0),
    )?;
    if !matched {
        return Err(AppError::new(ErrorCode::StorageIncompatible));
    }
    Ok(())
}

/// Exports a self-contained, WAL-folded SQLite snapshot from `<source_dir>/mailx.sqlite3`
/// into `target_db_path` via `VACUUM INTO` and verifies it with `PRAGMA quick_check(1)`.
pub fn export_database_snapshot(source_dir: &Path, target_db_path: &Path) -> Result<(), AppError> {
    let source_db = source_dir.join("mailx.sqlite3");
    if !source_db.is_file() {
        return Err(AppError::new(ErrorCode::StorageUnavailable));
    }
    if target_db_path.exists() {
        let _ = std::fs::remove_file(target_db_path);
    }
    let target_str = target_db_path
        .to_str()
        .ok_or_else(|| AppError::new(ErrorCode::StorageUnavailable))?;
    let source = Connection::open(&source_db)?;
    source.busy_timeout(Duration::from_secs(5))?;
    source.execute("VACUUM INTO ?1", [target_str])?;
    drop(source);
    verify_database_integrity(target_db_path)
}

/// Opens `db_path` read-only and verifies `PRAGMA quick_check(1)` returns `"ok"`.
pub fn verify_database_integrity(db_path: &Path) -> Result<(), AppError> {
    use rusqlite::OpenFlags;
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let check = Connection::open_with_flags(db_path, flags)?;
    let result: String = check.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
    if result.eq_ignore_ascii_case("ok") {
        Ok(())
    } else {
        Err(AppError::new(ErrorCode::StorageCorrupt))
    }
}

/// Validates that `db_path` is a non-empty, intact, schema-compatible MailX
/// SQLite database without mutating user data. Opens read-write (without
/// `CREATE`) with `PRAGMA query_only = ON` so uncheckpointed WAL databases can
/// map `-shm`/`-wal`, falling back to read-only if the directory is read-only.
pub fn validate_candidate_database(db_path: &Path) -> Result<(), AppError> {
    use rusqlite::OpenFlags;
    let meta =
        std::fs::metadata(db_path).map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
    if !meta.is_file() || meta.len() == 0 {
        return Err(AppError::new(ErrorCode::StorageIncompatible));
    }
    let rw_flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let ro_flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let has_hot_journal = db_path.with_extension("sqlite3-journal").exists();
    let conn = if has_hot_journal {
        Connection::open_with_flags(db_path, ro_flags)
    } else {
        Connection::open_with_flags(db_path, rw_flags)
            .or_else(|_| Connection::open_with_flags(db_path, ro_flags))
    }
    .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
    // Prevent `sqlite3_close` from running an automatic passive WAL checkpoint
    // and unlinking `-wal`/`-shm` when probing an unbacked-up or browsed DB.
    let _ = conn.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    );
    let _ = conn.busy_timeout(Duration::from_secs(2));
    conn.pragma_update(None, "query_only", true)
        .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
    let quick: String = conn
        .query_row("PRAGMA quick_check(1)", [], |row| row.get(0))
        .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
    if !quick.eq_ignore_ascii_case("ok") {
        return Err(AppError::new(ErrorCode::StorageIncompatible));
    }
    profile::require_unbound(&conn)?;
    migrations::verify_existing_schema(&conn)
}

#[cfg(test)]
mod snapshot_helpers_tests {
    use super::*;

    #[test]
    fn export_database_snapshot_folds_wal_and_passes_quick_check() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        {
            let storage = Storage::open(src.path()).unwrap();
            storage
                .db
                .execute(
                    "CREATE TABLE IF NOT EXISTS _snapshot_probe (id INTEGER PRIMARY KEY, body TEXT)",
                    [],
                )
                .unwrap();
            storage
                .db
                .execute(
                    "INSERT INTO _snapshot_probe(id, body) VALUES (1, 'hello')",
                    [],
                )
                .unwrap();
            // Candidate validation succeeds even with an active uncheckpointed WAL.
            validate_candidate_database(&src.path().join("mailx.sqlite3")).unwrap();
        }
        let target_db = dst.path().join("mailx.sqlite3");
        export_database_snapshot(src.path(), &target_db).unwrap();
        assert!(target_db.is_file());
        verify_database_integrity(&target_db).unwrap();
        validate_candidate_database(&target_db).unwrap();
        let opened = Connection::open(&target_db).unwrap();
        let body: String = opened
            .query_row("SELECT body FROM _snapshot_probe WHERE id = 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(body, "hello");
    }

    #[test]
    fn validate_candidate_database_rejects_empty_corrupt_unversioned_and_future_dbs() {
        let dir = tempfile::tempdir().unwrap();

        let empty = dir.path().join("empty.sqlite3");
        std::fs::write(&empty, b"").unwrap();
        assert_eq!(
            validate_candidate_database(&empty).unwrap_err().code,
            ErrorCode::StorageIncompatible
        );

        let garbage = dir.path().join("garbage.sqlite3");
        std::fs::write(&garbage, b"sqlite").unwrap();
        assert_eq!(
            validate_candidate_database(&garbage).unwrap_err().code,
            ErrorCode::StorageIncompatible
        );

        let foreign = dir.path().join("foreign.sqlite3");
        {
            let db = Connection::open(&foreign).unwrap();
            db.execute("CREATE TABLE other (id INTEGER)", []).unwrap();
        }
        assert_eq!(
            validate_candidate_database(&foreign).unwrap_err().code,
            ErrorCode::StorageIncompatible
        );

        let future = dir.path().join("future.sqlite3");
        {
            let db = Connection::open(&future).unwrap();
            db.execute(
                "CREATE TABLE schema_migrations (version INTEGER, checksum TEXT)",
                [],
            )
            .unwrap();
            db.pragma_update(None, "user_version", 99_999u32).unwrap();
        }
        assert_eq!(
            validate_candidate_database(&future).unwrap_err().code,
            ErrorCode::StorageIncompatible
        );
    }

    #[test]
    fn data_dir_lock_and_available_disk_space_work() {
        let dir = tempfile::tempdir().unwrap();
        let lock = try_lock_data_dir(dir.path()).unwrap();
        let contended = try_lock_data_dir(dir.path());
        assert_eq!(contended.err().unwrap().code, ErrorCode::AlreadyOpen);
        lock.unlock_and_remove();
        assert!(!dir.path().join("mailx.lock").exists());

        let nested = dir.path().join("does-not-exist").join("MailX");
        assert!(available_disk_space(&nested).unwrap() > 0);
    }

    #[test]
    fn validate_candidate_database_preserves_uncheckpointed_wal_without_checkpointing() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("mailx.sqlite3");
        {
            let _storage = Storage::open(dir.path()).unwrap();
        }
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.set_db_config(
                rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
                true,
            )
            .unwrap();
            conn.pragma_update(None, "journal_mode", "WAL").unwrap();
            conn.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
            conn.execute(
                "INSERT INTO contact_suggestion_suppressions (address, created_at) VALUES ('wal@probe.test', '2026-12-28T00:00:00.000Z')",
                [],
            )
            .unwrap();
        }
        let wal_path = dir.path().join("mailx.sqlite3-wal");
        let wal_before = std::fs::metadata(&wal_path).unwrap().len();
        assert!(wal_before > 0);

        validate_candidate_database(&db_path).unwrap();

        let wal_after = std::fs::metadata(&wal_path).unwrap().len();
        assert_eq!(wal_after, wal_before);
    }
}
