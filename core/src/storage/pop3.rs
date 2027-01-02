//! POP3 account side table: the receive endpoint, the server-delete policy
//! and the UIDL ledger.
//!
//! The resolved backend still comes from `COALESCE(protocol_kind, mail_backend)`;
//! this module never compares `mail_backend` itself. SMTP, when configured,
//! stays a `mail_connections(protocol = 'smtp')` row.

use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use super::Storage;
use crate::AppError;
use crate::accounts::model::TrustEndpoint;
use crate::accounts::types::{ConnectionConfig, Pop3Connection, TlsMode};
use crate::error::ErrorCode;
use crate::mail::{FolderOrigin, FolderRole, PROXY_GENERATION};

/// What CAPA said about the server. `None` means "not probed yet".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Pop3ServerCapabilities {
    pub supports_uidl: Option<bool>,
    pub supports_top: Option<bool>,
}

/// The account-level server-delete policy as stored. It is the same type the
/// user chooses in settings, so nothing here can quietly reinterpret a choice.
use crate::accounts::types::LeaveOnServerPolicy;

/// The persisted policy, without the endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pop3Policy {
    pub supports_uidl: Option<bool>,
    pub leave_on_server: LeaveOnServerPolicy,
    pub leave_on_server_days: Option<u16>,
    pub delete_on_server_when_deleted_locally: bool,
    pub mark_history_read_on_first_sync: bool,
    /// Whether a complete round has already happened. The completion stamp is
    /// not the setting; it is what makes the option one-time, and it survives
    /// every settings save.
    pub initial_sync_completed: bool,
}

/// The receive endpoint and optional outgoing endpoint of one account.
pub(crate) struct StoredPop3Connection {
    pub pop3: Pop3Connection,
    pub pop3_profile_id: String,
    pub smtp: Option<(ConnectionConfig, String)>,
}

impl StoredPop3Connection {
    /// The POP3 endpoint a credential is confirmed for.
    pub(crate) fn receive_endpoint(&self) -> TrustEndpoint {
        TrustEndpoint::pop3(&self.pop3)
    }
}

/// What the last CAPA probe found, kept across a connection rewrite.
pub(crate) type Pop3Probe = (Option<bool>, Option<bool>);

/// What a saved account carries across a connection rewrite: facts about the
/// server and its sync history rather than anything the settings produce, so
/// they survive a save unchanged.
pub(crate) struct Pop3Carried<'a> {
    /// The stored `UIDL`/`TOP` verdict.
    pub probe: Option<Pop3Probe>,
    /// When the first complete round finished; `None` while it has not.
    pub initial_sync_completed_at: Option<&'a str>,
}

/// The policy columns of one `pop3_connections` row, in select order.
type Pop3PolicyRow = (Option<bool>, String, Option<i64>, bool, String, bool);

/// One `pop3_connections` row, as the driver returns it.
struct Pop3Row {
    host: String,
    port: u16,
    tls: String,
    username: String,
    auth_profile_id: String,
    trusted_certificate: Option<String>,
    policy: String,
    days: Option<i64>,
    delete_locally: bool,
    supports_uidl: Option<bool>,
    supports_top: Option<bool>,
    mark_history_read: bool,
    initial_sync_completed_at: Option<String>,
}

impl Storage {
    /// The stored probe result for an account, if it has a POP3 row.
    pub(crate) fn pop3_probe_in(
        conn: &Connection,
        account_id: &str,
    ) -> Result<Option<Pop3Probe>, AppError> {
        conn.query_row(
            "SELECT supports_uidl, supports_top FROM pop3_connections WHERE account_id = ?1",
            [account_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(AppError::from)
    }

    pub(crate) fn pop3_connection(
        &self,
        account_id: &str,
    ) -> Result<Option<StoredPop3Connection>, AppError> {
        Self::pop3_connection_in(&self.db, account_id)
    }

    pub(crate) fn pop3_connection_in(
        conn: &Connection,
        account_id: &str,
    ) -> Result<Option<StoredPop3Connection>, AppError> {
        let row: Option<Pop3Row> = conn
            .query_row(
                "SELECT host,port,tls,username,auth_profile_id,trusted_certificate,
                        leave_on_server_policy,leave_on_server_days,
                        delete_on_server_when_deleted_locally,supports_uidl,supports_top,
                        mark_history_read_on_first_sync,initial_sync_completed_at
                 FROM pop3_connections WHERE account_id = ?1",
                [account_id],
                |row| {
                    Ok(Pop3Row {
                        host: row.get(0)?,
                        port: row.get(1)?,
                        tls: row.get(2)?,
                        username: row.get(3)?,
                        auth_profile_id: row.get(4)?,
                        trusted_certificate: row.get(5)?,
                        policy: row.get(6)?,
                        days: row.get(7)?,
                        delete_locally: row.get(8)?,
                        supports_uidl: row.get(9)?,
                        supports_top: row.get(10)?,
                        mark_history_read: row.get(11)?,
                        initial_sync_completed_at: row.get(12)?,
                    })
                },
            )
            .optional()?;
        let Some(Pop3Row {
            host,
            port,
            tls,
            username,
            auth_profile_id: pop3_profile_id,
            trusted_certificate,
            policy,
            days,
            delete_locally,
            supports_uidl,
            supports_top,
            mark_history_read,
            initial_sync_completed_at,
        }) = row
        else {
            return Ok(None);
        };
        let smtp: Option<(String, u16, String, String, String, Option<String>)> = conn
            .query_row(
                "SELECT host,port,tls,username,auth_profile_id,trusted_certificate
                 FROM mail_connections WHERE account_id = ?1 AND protocol = 'smtp'",
                [account_id],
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
            .optional()?;
        let smtp = smtp
            .map(
                |(host, port, tls, username, profile, trusted_certificate)| {
                    Ok::<_, AppError>((
                        ConnectionConfig {
                            host,
                            port,
                            tls: decode_tls(&tls)?,
                            username,
                            trusted_certificate,
                        },
                        profile,
                    ))
                },
            )
            .transpose()?;
        Ok(Some(StoredPop3Connection {
            pop3: Pop3Connection {
                host,
                port,
                tls: decode_tls(&tls)?,
                username,
                trusted_certificate,
                leave_on_server: LeaveOnServerPolicy::from_db_str(&policy)
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?,
                leave_on_server_days: days.and_then(|days| u16::try_from(days).ok()),
                delete_on_server_when_deleted_locally: delete_locally,
                mark_history_read_on_first_sync: mark_history_read,
                initial_sync_completed_at,
                supports_uidl,
                supports_top,
            },
            pop3_profile_id,
            smtp,
        }))
    }

    /// The policy row, without the endpoint. The round reads it to decide
    /// whether anything on the server may ever be deleted.
    pub(crate) fn pop3_policy(&self, account_id: &str) -> Result<Option<Pop3Policy>, AppError> {
        Self::pop3_policy_in(&self.db, account_id)
    }

    pub(crate) fn pop3_policy_in(
        conn: &Connection,
        account_id: &str,
    ) -> Result<Option<Pop3Policy>, AppError> {
        let row: Option<Pop3PolicyRow> = conn
            .query_row(
                "SELECT supports_uidl, leave_on_server_policy, leave_on_server_days,
                        delete_on_server_when_deleted_locally,
                        COALESCE(initial_sync_completed_at, ''),
                        mark_history_read_on_first_sync
                 FROM pop3_connections WHERE account_id = ?1",
                [account_id],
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
            .optional()?;
        row.map(
            |(supports_uidl, policy, days, delete_locally, completed_at, mark_history_read)| {
                Ok(Pop3Policy {
                    supports_uidl,
                    leave_on_server: LeaveOnServerPolicy::from_db_str(&policy)
                        .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?,
                    leave_on_server_days: days.and_then(|days| u16::try_from(days).ok()),
                    delete_on_server_when_deleted_locally: delete_locally,
                    mark_history_read_on_first_sync: mark_history_read,
                    initial_sync_completed: !completed_at.is_empty(),
                })
            },
        )
        .transpose()
    }

    /// Records what CAPA reported for a saved account.
    pub(crate) fn record_pop3_capabilities(
        &self,
        account_id: &str,
        capabilities: Pop3ServerCapabilities,
    ) -> Result<(), AppError> {
        Self::record_pop3_capabilities_in(&self.db, account_id, capabilities)
    }

    /// Records what CAPA reported and nothing else. The user's delete policy
    /// is theirs: probing a server must never silently change what happens to
    /// its mail, so a server without UIDL keeps whatever policy the account
    /// already had (the settings screen warns before one that deletes is
    /// chosen). This also means an old database with no probe yet keeps its
    /// default `keepForever`.
    pub(crate) fn record_pop3_capabilities_in(
        conn: &Connection,
        account_id: &str,
        capabilities: Pop3ServerCapabilities,
    ) -> Result<(), AppError> {
        let supports_uidl = capabilities.supports_uidl.map(i64::from);
        let supports_top = capabilities.supports_top.map(i64::from);
        conn.execute(
            "UPDATE pop3_connections
             SET supports_uidl = COALESCE(?2, supports_uidl),
                 supports_top = COALESCE(?3, supports_top)
             WHERE account_id = ?1",
            params![account_id, supports_uidl, supports_top],
        )?;
        Ok(())
    }

    /// Writes the endpoint rows of a POP3 account. Profile ids come from the
    /// authentication summary the caller is committing in the same journal.
    /// `carried` holds what belongs to the server and the sync history rather
    /// than to the settings being saved.
    pub(crate) fn write_pop3_connection(
        tx: &rusqlite::Transaction<'_>,
        account_id: &str,
        pop3: &Pop3Connection,
        smtp: Option<&ConnectionConfig>,
        pop3_profile_id: &str,
        smtp_profile_id: Option<&str>,
        carried: Pop3Carried<'_>,
    ) -> Result<(), AppError> {
        let (supports_uidl, supports_top) = carried.probe.unwrap_or((None, None));
        tx.execute(
            "INSERT INTO pop3_connections(
                account_id,host,port,tls,username,auth_profile_id,trusted_certificate,
                leave_on_server_policy,leave_on_server_days,
                delete_on_server_when_deleted_locally,mark_history_read_on_first_sync,
                supports_uidl,supports_top,initial_sync_completed_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            params![
                account_id,
                pop3.host,
                pop3.port,
                super::enum_name(&pop3.tls)?,
                pop3.username,
                pop3_profile_id,
                pop3.trusted_certificate,
                pop3.leave_on_server.as_db_str(),
                pop3.leave_on_server_days.map(i64::from),
                pop3.delete_on_server_when_deleted_locally,
                pop3.mark_history_read_on_first_sync,
                supports_uidl.map(i64::from),
                supports_top.map(i64::from),
                carried.initial_sync_completed_at,
            ],
        )?;
        if let (Some(smtp), Some(profile)) = (smtp, smtp_profile_id) {
            tx.execute(
                "INSERT INTO mail_connections(
                    account_id,protocol,host,port,tls,username,auth_profile_id,trusted_certificate)
                 VALUES (?1,'smtp',?2,?3,?4,?5,?6,?7)",
                params![
                    account_id,
                    smtp.host,
                    smtp.port,
                    super::enum_name(&smtp.tls)?,
                    smtp.username,
                    profile,
                    smtp.trusted_certificate,
                ],
            )?;
        } else if smtp.is_some() {
            return Err(AppError::new(ErrorCode::StorageIncompatible));
        }
        Ok(())
    }
}

/// One row of the UIDL ledger: what the server has offered and what MailX did
/// with it. `state` moves only along the transitions in the architecture note.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pop3LedgerRow {
    pub id: String,
    pub uidl: String,
    pub uidl_kind: String,
    pub size: Option<u64>,
    pub message_id_header: Option<String>,
    pub message_id: Option<String>,
    pub state: Pop3LedgerState,
    pub first_seen_at: String,
    pub delete_issued_at: Option<String>,
    /// Set when the user moved this mail into a local folder; the row then
    /// stops the server copy from being fetched back into Inbox.
    pub deleted_locally_at: Option<String>,
}

/// The ledger's state machine. `delete_issued` is deliberately not `deleted`:
/// RFC 1939 applies `DELE` only when the session ends with `QUIT`, so a
/// deletion is confirmed by the next `UIDL` listing, not by its own reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pop3LedgerState {
    Seen,
    Fetched,
    BodySkipped,
    DeletePending,
    DeleteIssued,
    Deleted,
    Gone,
}

impl Pop3LedgerState {
    pub(crate) fn as_db_str(self) -> &'static str {
        match self {
            Self::Seen => "seen",
            Self::Fetched => "fetched",
            Self::BodySkipped => "body_skipped",
            Self::DeletePending => "delete_pending",
            Self::DeleteIssued => "delete_issued",
            Self::Deleted => "deleted",
            Self::Gone => "gone",
        }
    }

    fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "seen" => Some(Self::Seen),
            "fetched" => Some(Self::Fetched),
            "body_skipped" => Some(Self::BodySkipped),
            "delete_pending" => Some(Self::DeletePending),
            "delete_issued" => Some(Self::DeleteIssued),
            "deleted" => Some(Self::Deleted),
            "gone" => Some(Self::Gone),
            _ => None,
        }
    }
}

/// One server message the round may delete from the maildrop now: the ledger
/// row, and the identity the server listed it under. The message number is
/// deliberately absent: it belongs to one session and is resolved there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pop3DueDeletion {
    pub ledger_id: String,
    pub uidl: String,
    pub uidl_kind: String,
}

/// The outcome of one reconciliation: how many issued deletions the server
/// confirmed, how many it rolled back, and how many messages left the server
/// without MailX deleting them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Pop3DeletionConfirmation {
    pub confirmed: u32,
    pub reverted: u32,
    pub gone: u32,
}

/// What to write for one fetched message: its server identity and where it
/// landed. Nothing here is server text.
pub(crate) struct Pop3MessageStore {
    /// The ledger row this message merged into, when a UIDL drifted.
    pub ledger_id: Option<String>,
    pub uidl: String,
    /// `uidl` or `fingerprint`.
    pub uidl_kind: &'static str,
    pub size: Option<u64>,
    pub message_id_header: Option<String>,
    /// `fetched`, or `body_skipped` when only the header could be stored.
    pub state: Pop3LedgerState,
}

impl Storage {
    /// The account's remote Inbox, which is where a POP3 round stores mail.
    /// `None` means the account or its container is gone; the caller stops.
    /// The account's remote Inbox, which is where a POP3 round stores mail.
    /// `None` means the account or its container is gone; the caller stops.
    pub(crate) fn pop3_inbox(
        &self,
        account_id: &str,
        source_id: &str,
    ) -> Result<Option<String>, AppError> {
        Self::pop3_inbox_in(&self.db, account_id, source_id)
    }

    pub(crate) fn pop3_inbox_in(
        conn: &Connection,
        account_id: &str,
        source_id: &str,
    ) -> Result<Option<String>, AppError> {
        Ok(conn
            .query_row(
                "SELECT f.id FROM folders f
                 JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                 WHERE f.account_id = ?1 AND f.mailbox_source_id = ?2
                   AND f.origin = 'remote' AND f.role = 'inbox' AND f.selectable = 1
                 LIMIT 1",
                params![account_id, source_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Every ledger row of the account's current server.
    pub(crate) fn pop3_ledger(
        &self,
        account_id: &str,
        source_id: &str,
    ) -> Result<Vec<Pop3LedgerRow>, AppError> {
        Self::pop3_ledger_in(&self.db, account_id, source_id)
    }

    pub(crate) fn pop3_ledger_in(
        conn: &Connection,
        account_id: &str,
        source_id: &str,
    ) -> Result<Vec<Pop3LedgerRow>, AppError> {
        let mut statement = conn.prepare(
            "SELECT id, uidl, uidl_kind, size, message_id_header, message_id, state,
                    first_seen_at, delete_issued_at, deleted_locally_at
             FROM pop3_uidl_state
             WHERE account_id = ?1 AND mailbox_source_id = ?2",
        )?;
        let rows = statement
            .query_map(params![account_id, source_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, Option<String>>(9)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(
                |(
                    id,
                    uidl,
                    uidl_kind,
                    size,
                    message_id_header,
                    message_id,
                    state,
                    first_seen_at,
                    delete_issued_at,
                    deleted_locally_at,
                )| {
                    Ok(Pop3LedgerRow {
                        id,
                        uidl,
                        uidl_kind,
                        size: size.and_then(|size| u64::try_from(size).ok()),
                        message_id_header,
                        message_id,
                        state: Pop3LedgerState::from_db_str(&state)
                            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?,
                        first_seen_at,
                        delete_issued_at,
                        deleted_locally_at,
                    })
                },
            )
            .collect()
    }

    /// Stores one fetched message and its ledger row in one transaction, so a
    /// crash can never leave a `fetched` row pointing at a message that was
    /// never written, nor a stored message the next round fetches again.
    pub(crate) fn store_pop3_message(
        &mut self,
        account_id: &str,
        source_id: &str,
        folder_id: &str,
        store: Pop3MessageStore,
        message: super::sequenced::SequencedMessage,
        now: &str,
    ) -> Result<Vec<u32>, AppError> {
        let tx = self.db.transaction()?;
        let defaults = super::sequenced::BatchDefaults {
            sync_link_state: crate::mail::SyncLinkState::Linked,
            body_retention: crate::mail::BodyRetention::Authoritative,
        };
        let uids = Self::store_sequenced_batch_in(
            &tx,
            account_id,
            source_id,
            folder_id,
            defaults,
            std::slice::from_ref(&message),
            now,
        )?;
        if uids.is_empty() {
            // The folder left with the account; writing a ledger row would
            // record mail that no longer exists anywhere.
            return Ok(uids);
        }
        Self::write_ledger_row(
            &tx,
            account_id,
            source_id,
            &store,
            Some(&message.message_id),
            now,
        )?;
        let registered =
            super::backup::increment::receive(&tx, folder_id, PROXY_GENERATION.get(), &uids)?;
        tx.commit()?;
        if registered {
            self.backup_notify.notify_one();
        }
        self.thread_stored(folder_id, PROXY_GENERATION.get(), &uids);
        Ok(uids)
    }

    /// Records a message the round could not store at all — a body over the
    /// limit on a server without `TOP`. The ledger row keeps it from being
    /// fetched again every round while nothing local refers to it.
    pub(crate) fn record_pop3_skipped(
        &mut self,
        account_id: &str,
        source_id: &str,
        store: Pop3MessageStore,
        now: &str,
    ) -> Result<(), AppError> {
        let tx = self.db.transaction()?;
        Self::write_ledger_row(&tx, account_id, source_id, &store, None, now)?;
        tx.execute(
            "INSERT INTO pop3_skipped_deliveries(ledger_id,account_id,mailbox_source_id)
             SELECT id,account_id,mailbox_source_id FROM pop3_uidl_state
             WHERE account_id=?1 AND mailbox_source_id=?2 AND uidl=?3 AND state='body_skipped'
               AND message_id IS NULL ON CONFLICT DO NOTHING",
            params![account_id, source_id, store.uidl],
        )?;
        let registered = super::backup::increment::skip(&tx, account_id, source_id, &store.uidl)?;
        tx.commit()?;
        if registered {
            self.backup_notify.notify_one();
        }
        Ok(())
    }

    /// Inserts or updates the ledger row of one server message. `message_id`
    /// is `None` when nothing local was stored for it.
    fn write_ledger_row(
        tx: &rusqlite::Connection,
        account_id: &str,
        source_id: &str,
        store: &Pop3MessageStore,
        message_id: Option<&str>,
        now: &str,
    ) -> Result<(), AppError> {
        let size = store.size.and_then(|size| i64::try_from(size).ok());
        // A fingerprint identity is always written with its own prefix, and
        // only a fingerprint is ever stored as one. That keeps a session's
        // message number from reaching the unique key by accident.
        if store.uidl_kind == "fingerprint" && !crate::pop3::identity::is_fingerprint(&store.uidl) {
            return Err(AppError::new(ErrorCode::StorageIncompatible));
        }
        match store.ledger_id.as_deref() {
            Some(id) => tx.execute(
                "UPDATE pop3_uidl_state SET
                    uidl = ?2, size = ?3, message_id_header = ?4,
                    message_id = COALESCE(?5, message_id),
                    state = ?6, last_seen_at = ?7, fetched_at = ?7, last_error = NULL
                 WHERE id = ?1",
                params![
                    id,
                    store.uidl,
                    size,
                    store.message_id_header,
                    message_id,
                    store.state.as_db_str(),
                    now,
                ],
            )?,
            None => tx.execute(
                "INSERT INTO pop3_uidl_state(
                    id, account_id, mailbox_source_id, uidl, uidl_kind, size,
                    message_id_header, message_id, state, first_seen_at, last_seen_at, fetched_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?10)",
                params![
                    Uuid::new_v4().to_string(),
                    account_id,
                    source_id,
                    store.uidl,
                    store.uidl_kind,
                    size,
                    store.message_id_header,
                    message_id,
                    store.state.as_db_str(),
                    now,
                ],
            )?,
        };
        Ok(())
    }

    /// Reconciles the ledger with one round's server listing.
    ///
    /// A `delete_issued` row the server no longer lists is `deleted` and its
    /// message is detached from the server; one the server still lists was
    /// rolled back by a failed `QUIT` and returns to `delete_pending`. Any
    /// other row that was present before and is gone now was removed by
    /// something other than MailX: it becomes `gone` and its local copy is
    /// detached, so it is neither fetched back nor treated as still on the
    /// server.
    ///
    /// A row the user deleted locally is not "gone" when it disappears — its
    /// copy lives in a local folder and the server's copy may simply have been
    /// deleted there too. A `delete_issued` row still takes part in the
    /// confirmation, because MailX issued that deletion itself.
    ///
    /// Only rows of the same identity kind take part: a `UIDL` listing says
    /// nothing about rows keyed by a fingerprint, and vice versa.
    pub(crate) fn pop3_reconcile_absences(
        &mut self,
        account_id: &str,
        source_id: &str,
        uidl_kind: &str,
        present: &std::collections::HashSet<String>,
        now: &str,
    ) -> Result<Pop3DeletionConfirmation, AppError> {
        let tx = self.db.transaction()?;
        let known: Vec<(String, String, String, Option<String>)> = tx
            .prepare(
                "SELECT id, uidl, state, message_id FROM pop3_uidl_state
                 WHERE account_id = ?1 AND mailbox_source_id = ?2 AND uidl_kind = ?3
                   AND state IN ('seen', 'fetched', 'body_skipped',
                                 'delete_pending', 'delete_issued')
                   AND (deleted_locally_at IS NULL
                        OR state IN ('delete_pending', 'delete_issued'))",
            )?
            .query_map(params![account_id, source_id, uidl_kind], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<_, _>>()?;
        let mut reconciliation = Pop3DeletionConfirmation::default();
        let mut detached = Vec::new();
        for (id, uidl, state, message_id) in known {
            if present.contains(&uidl) {
                if state == "delete_issued" {
                    // The server still has it: `QUIT` never committed the DELE.
                    tx.execute(
                        "UPDATE pop3_uidl_state SET state = 'delete_pending',
                            delete_issued_at = NULL
                         WHERE id = ?1",
                        [&id],
                    )?;
                    reconciliation.reverted = reconciliation.reverted.saturating_add(1);
                }
                continue;
            }
            match state.as_str() {
                "delete_issued" => {
                    tx.execute(
                        "UPDATE pop3_uidl_state SET state = 'deleted', server_deleted_at = ?2,
                            last_seen_at = ?2 WHERE id = ?1",
                        params![id, now],
                    )?;
                    reconciliation.confirmed = reconciliation.confirmed.saturating_add(1);
                }
                // Never fetch it again, and never hold the local copy as if the
                // server still had it.
                _ => {
                    tx.execute(
                        "UPDATE pop3_uidl_state SET state = 'gone', last_seen_at = ?2
                         WHERE id = ?1",
                        params![id, now],
                    )?;
                    reconciliation.gone = reconciliation.gone.saturating_add(1);
                }
            }
            if let Some(message_id) = message_id {
                detached.push(message_id);
            }
        }
        for message_id in &detached {
            tx.execute(
                "UPDATE messages SET sync_link_state = 'detached', updated_at = ?2
                 WHERE id = ?1 AND sync_link_state = 'linked'",
                params![message_id, now],
            )?;
        }
        tx.commit()?;
        Ok(reconciliation)
    }

    /// Selects the server messages the account may delete now and records
    /// them as `delete_pending`, so a crash before `DELE` cannot lose the
    /// intent. A POP3 account has no folder cursor: the ledger row, the
    /// account policy and the stored body are the whole address.
    ///
    /// A message whose body never landed locally (`body_skipped`, or a body
    /// that failed to render) is never selected — "never delete what is not
    /// fully stored here". `deleteAfterDays` is counted from the first
    /// complete fetch (`fetched_at`) using the *current* days setting, so
    /// changing the setting takes effect without a second clock. That anchor
    /// is still provisional: the product has not confirmed whether it should
    /// be the fetch date or the message's `Date` header (Phase 4 plan §5 Q3).
    pub(crate) fn claim_due_pop3_deletions(
        &mut self,
        account_id: &str,
        source_id: &str,
        now: &str,
    ) -> Result<Vec<Pop3DueDeletion>, AppError> {
        let Some(policy) = Self::pop3_policy_in(&self.db, account_id)? else {
            return Ok(Vec::new());
        };
        // `keepForever` never deletes on the server, whatever else the row
        // says. New saves refuse the contradiction, but a row written by an
        // older build (or by hand) must still keep every server copy.
        if !policy.leave_on_server.deletes_on_server() {
            return Ok(Vec::new());
        }
        let now = parse_timestamp(now)?;
        super::migrations::with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction()?;
            type CandidateRow = (
                String,
                String,
                String,
                String,
                Option<String>,
                Option<String>,
                bool,
            );
            let rows: Vec<CandidateRow> = {
                let mut statement = tx.prepare(
                    "SELECT s.id, s.uidl, s.uidl_kind, s.state, s.fetched_at,
                        s.deleted_locally_at, COALESCE(m.body_state = 'ready', 0)
                 FROM pop3_uidl_state s
                 LEFT JOIN messages m ON m.id = s.message_id
                 WHERE s.account_id = ?1 AND s.mailbox_source_id = ?2
                   AND s.state IN ('fetched', 'delete_pending')
                 ORDER BY s.fetched_at, s.uidl",
                )?;
                statement
                    .query_map(params![account_id, source_id], |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                            row.get(5)?,
                            row.get(6)?,
                        ))
                    })?
                    .collect::<Result<_, _>>()?
            };
            let mut due = Vec::new();
            for (id, uidl, uidl_kind, state, fetched_at, deleted_locally_at, body_ready) in rows {
                // Later rounds may find a permanent local delete already removed
                // the body. Requiring it again would leave a deletion the account
                // committed to sitting on the server for ever.
                if state == "fetched" && !body_ready {
                    continue;
                }
                let due_by_policy = match policy.leave_on_server {
                    LeaveOnServerPolicy::KeepForever => false,
                    LeaveOnServerPolicy::DeleteAfterFetch => true,
                    LeaveOnServerPolicy::DeleteAfterDays => {
                        match (policy.leave_on_server_days, fetched_at.as_deref()) {
                            (Some(days), Some(fetched_at)) if days > 0 => {
                                let Ok(fetched_at) = parse_timestamp(fetched_at) else {
                                    continue;
                                };
                                fetched_at + chrono::Duration::days(i64::from(days)) <= now
                            }
                            _ => false,
                        }
                    }
                };
                let due_by_local_delete = policy.delete_on_server_when_deleted_locally
                    && policy.supports_uidl == Some(true)
                    && deleted_locally_at.is_some();
                if !(due_by_policy || due_by_local_delete) {
                    continue;
                }
                // Include already-`delete_pending` rows so any non-empty claim dirties
                // the B-tree page and forces the FULL commit to fsync all preceding
                // NORMAL WAL frames (including fetched bodies) before `DELE` is sent.
                tx.execute(
                    "UPDATE pop3_uidl_state SET state = 'delete_pending'
                 WHERE id = ?1 AND state IN ('fetched', 'delete_pending')",
                    [&id],
                )?;
                due.push(Pop3DueDeletion {
                    ledger_id: id,
                    uidl,
                    uidl_kind,
                });
            }
            tx.commit()?;
            Ok(due)
        })
    }

    /// Records that `DELE` was accepted for these rows. The server applies it
    /// only when the session ends with `QUIT`, so this is not a deletion: the
    /// next listing says whether it happened.
    pub(crate) fn pop3_mark_delete_issued(
        &mut self,
        ids: &[String],
        now: &str,
    ) -> Result<(), AppError> {
        if ids.is_empty() {
            return Ok(());
        }
        super::migrations::with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction()?;
            {
                let mut statement = tx.prepare(
                    "UPDATE pop3_uidl_state SET state = 'delete_issued', delete_issued_at = ?2
                     WHERE id = ?1 AND state = 'delete_pending'",
                )?;
                for id in ids {
                    statement.execute(params![id, now])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Records that the user removed this message's local copy. The row stops
    /// the server copy from being fetched back into Inbox, and when the
    /// account asks for the server copy to go too, a UIDL-capable server has
    /// the deletion advanced to `delete_pending` at once.
    ///
    /// `body_ready` keeps the data-safety rule: a message whose body never
    /// landed here is never queued for deletion on the server. A server
    /// without UIDL is not advanced (its identity cannot be re-confirmed
    /// across rounds); the round's claim still reaches it when the fingerprint
    /// is matched in the same session.
    pub(crate) fn pop3_mark_deleted_locally_in(
        tx: &rusqlite::Transaction<'_>,
        account_id: &str,
        message_id: &str,
        body_ready: bool,
        now: &str,
    ) -> Result<(), AppError> {
        let advance = match Self::pop3_policy_in(tx, account_id)? {
            Some(policy) => {
                policy.leave_on_server.deletes_on_server()
                    && policy.delete_on_server_when_deleted_locally
                    && policy.supports_uidl == Some(true)
                    && body_ready
            }
            None => false,
        };
        tx.execute(
            "UPDATE pop3_uidl_state SET
                deleted_locally_at = COALESCE(deleted_locally_at, ?3),
                state = CASE WHEN ?4 AND state = 'fetched' THEN 'delete_pending' ELSE state END
             WHERE account_id = ?1 AND message_id = ?2
               AND state IN ('seen', 'fetched', 'body_skipped', 'delete_pending')",
            params![account_id, message_id, now, advance],
        )?;
        Ok(())
    }

    /// Gives a drifted message its new server identity. The row keeps its
    /// `first_seen_at`, fetched state and delete clock: to the user it is the
    /// same mail, and a server renumbering its maildrop must not cause a
    /// second download of it.
    pub(crate) fn pop3_relabel_uidl(
        &mut self,
        id: &str,
        uidl: &str,
        size: Option<u64>,
        message_id_header: Option<&str>,
        now: &str,
    ) -> Result<(), AppError> {
        self.db.execute(
            "UPDATE pop3_uidl_state SET
                uidl = ?2, size = ?3,
                message_id_header = COALESCE(?4, message_id_header),
                last_seen_at = ?5
             WHERE id = ?1",
            params![
                id,
                uidl,
                size.and_then(|size| i64::try_from(size).ok()),
                message_id_header,
                now,
            ],
        )?;
        Ok(())
    }

    /// Records that the round saw these identities again.
    pub(crate) fn touch_pop3_ledger(
        &mut self,
        account_id: &str,
        source_id: &str,
        uidls: &[String],
        now: &str,
    ) -> Result<(), AppError> {
        if uidls.is_empty() {
            return Ok(());
        }
        let tx = self.db.transaction()?;
        {
            let mut statement = tx.prepare(
                "UPDATE pop3_uidl_state SET last_seen_at = ?4
                 WHERE account_id = ?1 AND mailbox_source_id = ?2 AND uidl = ?3",
            )?;
            for uidl in uidls {
                statement.execute(params![account_id, source_id, uidl, now])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// When this account's first complete round finished, if it has. Read
    /// back on a settings save so the stamp survives the connection rewrite.
    pub(crate) fn pop3_initial_sync_completed_at_in(
        conn: &Connection,
        account_id: &str,
    ) -> Result<Option<String>, AppError> {
        conn.query_row(
            "SELECT initial_sync_completed_at FROM pop3_connections WHERE account_id = ?1",
            [account_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(AppError::from)
        .map(Option::flatten)
    }

    /// Records when the first complete sync round finished. A stamp already
    /// there is left alone: the option has exactly one chance, and a later
    /// round is never a first one.
    pub(crate) fn mark_pop3_initial_sync_completed(
        &mut self,
        account_id: &str,
        now: &str,
    ) -> Result<(), AppError> {
        self.db.execute(
            "UPDATE pop3_connections SET initial_sync_completed_at = ?2
             WHERE account_id = ?1 AND initial_sync_completed_at IS NULL",
            params![account_id, now],
        )?;
        Ok(())
    }

    /// Drops tombstones older than `cutoff`, so the ledger stays bounded.
    /// Rows still on the server, or still pending a deletion, are never
    /// touched.
    pub(crate) fn cleanup_pop3_tombstones(
        &mut self,
        account_id: &str,
        source_id: &str,
        cutoff: &str,
    ) -> Result<usize, AppError> {
        Ok(self.db.execute(
            "DELETE FROM pop3_uidl_state
             WHERE account_id = ?1 AND mailbox_source_id = ?2
               AND state IN ('deleted', 'gone') AND last_seen_at < ?3",
            params![account_id, source_id, cutoff],
        )?)
    }
}

impl Storage {
    /// The three folders every POP3 account has: the server's Inbox and the
    /// account's own Sent and Trash.
    ///
    /// POP3 has no folder commands, so Sent and Trash exist only on this
    /// device; they still belong to the account's mailbox source so a server
    /// change moves or discards them with everything else. Running this again
    /// after a change is safe: an existing folder of the same role and origin
    /// is left exactly as it is.
    pub(crate) fn ensure_pop3_folders(
        conn: &Connection,
        account_id: &str,
        source_id: &str,
    ) -> Result<(), AppError> {
        for (role, origin, name) in [
            (FolderRole::Inbox, FolderOrigin::Remote, "INBOX"),
            (FolderRole::Sent, FolderOrigin::Local, "Sent"),
            (FolderRole::Trash, FolderOrigin::Local, "Trash"),
        ] {
            Self::ensure_pop3_folder(conn, account_id, source_id, role, origin, name)?;
        }
        Ok(())
    }

    fn ensure_pop3_folder(
        conn: &Connection,
        account_id: &str,
        source_id: &str,
        role: FolderRole,
        origin: FolderOrigin,
        name: &str,
    ) -> Result<(), AppError> {
        let existing: Option<String> = conn
            .query_row(
                "SELECT id FROM folders
                 WHERE account_id = ?1 AND mailbox_source_id = ?2
                   AND origin = ?3 AND role = ?4
                 LIMIT 1",
                params![account_id, source_id, origin.as_db_str(), role.as_db_str()],
                |row| row.get(0),
            )
            .optional()?;
        if existing.is_some() {
            return Ok(());
        }
        let folder_id = Uuid::new_v4().to_string();
        // The server Inbox is addressed as `INBOX` (RFC 1939 has no names);
        // the local folders keep a synthetic name nothing addresses remotely.
        let remote_name = match origin {
            FolderOrigin::Remote => "INBOX".to_owned(),
            FolderOrigin::Local => format!("local:{folder_id}"),
        };
        // The Inbox has no counts until a round stores mail in it; the local
        // folders know theirs from the rows they hold.
        let timestamp = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let synced_at = match origin {
            FolderOrigin::Remote => "",
            FolderOrigin::Local => timestamp.as_str(),
        };
        conn.execute(
            "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, parent_id,
                name, delimiter, role, selectable, attributes, unread_count, total_count,
                uid_next, uid_validity, synced_at, origin)
             VALUES (?1,?2,?3,?4,NULL,?5,NULL,?6,1,'[]',0,0,NULL,?7,?8,?9)",
            params![
                folder_id,
                account_id,
                source_id,
                remote_name,
                name,
                role.as_db_str(),
                PROXY_GENERATION.get(),
                synced_at,
                origin.as_db_str(),
            ],
        )?;
        conn.execute(
            "INSERT INTO folder_seq (folder_id, generation, highest_uid) VALUES (?1, ?2, 0)",
            params![folder_id, PROXY_GENERATION.get()],
        )?;
        Ok(())
    }

    /// Gives every stored POP3 account its folders. Accounts created before
    /// the container existed, or left behind by an interrupted upgrade, are
    /// repaired here before any worker runs.
    ///
    /// The backend is resolved through the same helper every other caller
    /// uses, so this never compares the backend columns itself.
    pub(crate) fn ensure_pop3_containers(&mut self) -> Result<(), AppError> {
        let mut accounts = Vec::new();
        for account_id in self.account_ids()? {
            let backend = Self::account_backend_in(&self.db, &account_id)?;
            if backend.backend != crate::accounts::backend::MailBackend::Pop3 {
                continue;
            }
            let source_id: Option<String> = self
                .db
                .query_row(
                    "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
                    [&account_id],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(source_id) = source_id {
                accounts.push((account_id, source_id));
            }
        }
        if accounts.is_empty() {
            return Ok(());
        }
        let tx = self.db.transaction()?;
        for (account_id, source_id) in accounts {
            Self::ensure_pop3_folders(&tx, &account_id, &source_id)?;
        }
        tx.commit()?;
        Ok(())
    }
}

fn decode_tls(value: &str) -> Result<TlsMode, AppError> {
    serde_json::from_str(&format!("\"{value}\""))
        .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))
}

fn parse_timestamp(value: &str) -> Result<chrono::DateTime<chrono::Utc>, AppError> {
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|at| at.with_timezone(&chrono::Utc))
        .map_err(|_| AppError::new(ErrorCode::Internal))
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;
    use tempfile::TempDir;

    use super::*;
    use crate::storage::migrations::{self, MIGRATIONS};

    /// A migrated database holding one POP3 account whose policy still allows
    /// server deletion, which only a UIDL-capable server may keep.
    fn database() -> (TempDir, Connection) {
        let directory = TempDir::new().unwrap();
        let mut db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
        migrations::apply(&mut db, MIGRATIONS).unwrap();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        db.execute(
            "INSERT INTO accounts(id,revision,display_name,color,sender_name,use_provider_icon,
                sync_window,email_address,provider_id,mailbox_source_id,created_at,updated_at,
                mail_backend,protocol_kind)
             VALUES ('a',1,'A','#ffffff','A',0,'days30','a@example.com',NULL,'source',
                     '2026-01-01','2026-01-01','imapSmtp','pop3')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO auth_profiles(account_id,id,kind,config_version,generation,secret_ref,
                trusted_endpoints_json)
             VALUES ('a','p','password',1,1,'ref','[]')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO pop3_connections(account_id,host,port,tls,username,auth_profile_id,
                supports_uidl,supports_top,leave_on_server_policy,leave_on_server_days,
                delete_on_server_when_deleted_locally)
             VALUES ('a','h',995,'implicit','u','p',1,0,'deleteAfterDays',30,1)",
            [],
        )
        .unwrap();
        (directory, db)
    }

    fn row(db: &Connection) -> (Option<bool>, Option<bool>, String, Option<i64>, bool) {
        db.query_row(
            "SELECT supports_uidl,supports_top,leave_on_server_policy,leave_on_server_days,
                    delete_on_server_when_deleted_locally
             FROM pop3_connections WHERE account_id = 'a'",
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
        .unwrap()
    }

    #[test]
    fn a_server_without_uidl_keeps_the_policy_the_user_chose() {
        let (_directory, db) = database();
        // The row starts with the user's explicit `deleteAfterDays`.
        Storage::record_pop3_capabilities_in(
            &db,
            "a",
            Pop3ServerCapabilities {
                supports_uidl: Some(false),
                supports_top: Some(true),
            },
        )
        .unwrap();
        assert_eq!(
            row(&db),
            (
                Some(false),
                Some(true),
                "deleteAfterDays".into(),
                Some(30),
                true
            ),
            "a probe must never rewrite the delete policy"
        );
        // A later probe records its own result and leaves the policy alone too.
        Storage::record_pop3_capabilities_in(
            &db,
            "a",
            Pop3ServerCapabilities {
                supports_uidl: Some(true),
                supports_top: None,
            },
        )
        .unwrap();
        assert_eq!(
            row(&db),
            (
                Some(true),
                Some(true),
                "deleteAfterDays".into(),
                Some(30),
                true
            )
        );
    }

    #[test]
    fn a_server_without_uidl_can_still_delete_when_the_user_asks() {
        let (_directory, db) = database();
        // The table records what is stored rather than what a save may choose:
        // the account API refuses `keepForever` together with the local-delete
        // linkage, but a row written by an older build (or by hand) must still
        // be readable, and the worker must still honour `keepForever`. That is
        // why every combination here stays writeable.
        for (policy, days) in [
            ("keepForever", None),
            ("deleteAfterFetch", None),
            ("deleteAfterDays", Some(7)),
        ] {
            db.execute(
                "UPDATE pop3_connections SET supports_uidl = 0,
                    leave_on_server_policy = ?1, leave_on_server_days = ?2,
                    delete_on_server_when_deleted_locally = 1
                 WHERE account_id = 'a'",
                rusqlite::params![policy, days.map(i64::from)],
            )
            .unwrap_or_else(|error| panic!("{policy} was refused: {error}"));
            let policy_read: String = db
                .query_row(
                    "SELECT leave_on_server_policy FROM pop3_connections WHERE account_id = 'a'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(policy_read, policy);
            let stored = Storage::pop3_connection_in(&db, "a").unwrap().unwrap();
            assert_eq!(stored.pop3.leave_on_server_days, days);
            assert!(stored.pop3.delete_on_server_when_deleted_locally);
        }
    }

    #[test]
    fn an_absent_capa_answer_changes_nothing() {
        let (_directory, db) = database();
        Storage::record_pop3_capabilities_in(&db, "a", Pop3ServerCapabilities::default()).unwrap();
        assert_eq!(
            row(&db),
            (
                Some(true),
                Some(false),
                "deleteAfterDays".into(),
                Some(30),
                true
            )
        );
        // A server that answers CAPA but only lists TOP keeps the UIDL verdict.
        Storage::record_pop3_capabilities_in(
            &db,
            "a",
            Pop3ServerCapabilities {
                supports_uidl: None,
                supports_top: Some(true),
            },
        )
        .unwrap();
        assert_eq!(
            row(&db),
            (
                Some(true),
                Some(true),
                "deleteAfterDays".into(),
                Some(30),
                true
            )
        );
    }

    #[test]
    fn a_pop3_account_gets_an_inbox_and_local_sent_and_trash() {
        let (_directory, db) = database();
        Storage::ensure_pop3_folders(&db, "a", "source").unwrap();
        let mut statement = db
            .prepare(
                "SELECT role, origin, remote_name, selectable, synced_at
                 FROM folders WHERE account_id = 'a' ORDER BY role",
            )
            .unwrap();
        let rows: Vec<(String, String, String, bool, String)> = statement
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            rows.iter()
                .map(|(role, origin, ..)| (role.as_str(), origin.as_str()))
                .collect::<Vec<_>>(),
            vec![("inbox", "remote"), ("sent", "local"), ("trash", "local")]
        );
        // The server Inbox is the only addressable folder; POP3 has no names.
        assert_eq!(rows[0].2, "INBOX");
        assert!(rows[1].2.starts_with("local:") && rows[2].2.starts_with("local:"));
        assert!(rows.iter().all(|(.., selectable, _)| *selectable));
        // Local folders know their (zero) counts; the Inbox does not until a
        // round stores mail in it.
        assert_eq!(rows[0].4, "");
        assert_ne!(rows[1].4, "");

        // Each folder has its own allocator at the shared proxy generation.
        let allocators: Vec<(u32, u32)> = db
            .prepare(
                "SELECT s.generation, s.highest_uid FROM folder_seq s
                 JOIN folders f ON f.id = s.folder_id WHERE f.account_id = 'a'",
            )
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(allocators.len(), 3);
        assert!(
            allocators
                .iter()
                .all(|(generation, uid)| *generation == 1 && *uid == 0)
        );
    }

    #[test]
    fn ensuring_the_container_again_keeps_the_same_folders() {
        let (_directory, db) = database();
        Storage::ensure_pop3_folders(&db, "a", "source").unwrap();
        let ids = |db: &Connection| -> Vec<String> {
            db.prepare("SELECT id FROM folders WHERE account_id = 'a' ORDER BY role")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let first = ids(&db);
        // A second startup and a repeated connection commit must both be no-ops.
        Storage::ensure_pop3_folders(&db, "a", "source").unwrap();
        assert_eq!(ids(&db), first);
        assert_eq!(first.len(), 3);
    }

    #[test]
    fn a_new_mailbox_source_gets_its_own_inbox() {
        let (_directory, db) = database();
        Storage::ensure_pop3_folders(&db, "a", "source").unwrap();
        // Local Sent and Trash move with the source switch; the Inbox does not.
        db.execute(
            "UPDATE folders SET mailbox_source_id = 'next'
             WHERE account_id = 'a' AND origin = 'local'",
            [],
        )
        .unwrap();
        db.execute(
            "DELETE FROM folders WHERE account_id = 'a' AND origin = 'remote'",
            [],
        )
        .unwrap();
        Storage::ensure_pop3_folders(&db, "a", "next").unwrap();
        let rows: Vec<(String, String)> = db
            .prepare(
                "SELECT role, origin FROM folders
                 WHERE account_id = 'a' AND mailbox_source_id = 'next' ORDER BY role",
            )
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![
                ("inbox".to_owned(), "remote".to_owned()),
                ("sent".to_owned(), "local".to_owned()),
                ("trash".to_owned(), "local".to_owned()),
            ]
        );
    }

    #[test]
    fn the_stored_connection_round_trips_endpoints_and_profiles() {
        let (_directory, db) = database();
        db.execute(
            "INSERT INTO mail_connections(account_id,protocol,host,port,tls,username,
                auth_profile_id,trusted_certificate)
             VALUES ('a','smtp','smtp.example.com',587,'startTls','out','p',NULL)",
            [],
        )
        .unwrap();
        let stored = Storage::pop3_connection_in(&db, "a").unwrap().unwrap();
        assert_eq!(stored.pop3.username, "u");
        assert_eq!(stored.pop3.tls, TlsMode::Implicit);
        assert_eq!(stored.pop3_profile_id, "p");
        let (smtp, profile) = stored.smtp.as_ref().unwrap();
        assert_eq!(smtp.username, "out");
        assert_eq!(smtp.tls, TlsMode::StartTls);
        assert_eq!(profile, "p");
        assert_eq!(stored.receive_endpoint().protocol, "pop3");
        assert!(
            Storage::pop3_connection_in(&db, "missing")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn claim_due_pop3_deletions_touches_preexisting_delete_pending_rows_for_wal_fsync() {
        let directory = TempDir::new().unwrap();
        let mut storage = Storage::open(directory.path()).unwrap();
        storage
            .db
            .execute(
                "INSERT INTO accounts(id,revision,display_name,color,sender_name,use_provider_icon,
                    sync_window,email_address,provider_id,mailbox_source_id,created_at,updated_at,
                    mail_backend,protocol_kind)
                 VALUES ('a',1,'A','#ffffff','A',0,'days30','a@example.com',NULL,'source',
                         '2026-01-01','2026-01-01','imapSmtp','pop3')",
                [],
            )
            .unwrap();
        storage
            .db
            .execute(
                "INSERT INTO auth_profiles(account_id,id,kind,config_version,generation,secret_ref,
                    trusted_endpoints_json)
                 VALUES ('a','p','password',1,1,'ref','[]')",
                [],
            )
            .unwrap();
        storage
            .db
            .execute(
                "INSERT INTO pop3_connections(account_id,host,port,tls,username,auth_profile_id,
                    supports_uidl,supports_top,leave_on_server_policy,leave_on_server_days,
                    delete_on_server_when_deleted_locally)
                 VALUES ('a','h',995,'implicit','u','p',1,0,'deleteAfterDays',30,1)",
                [],
            )
            .unwrap();
        storage
            .db
            .execute(
                "INSERT INTO pop3_uidl_state(
                    id, account_id, mailbox_source_id, uidl, uidl_kind, state,
                    fetched_at, first_seen_at, last_seen_at, deleted_locally_at
                 ) VALUES (
                    'l1', 'a', 'source', 'u1', 'uidl', 'delete_pending',
                    '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z',
                    '2026-01-02T00:00:00Z'
                 )",
                [],
            )
            .unwrap();

        let changes_before = storage.db.total_changes();
        let due = storage
            .claim_due_pop3_deletions("a", "source", "2026-01-03T00:00:00Z")
            .unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].ledger_id, "l1");
        assert!(
            storage.db.total_changes() > changes_before,
            "pre-existing delete_pending rows must still dirty a WAL page so FULL commit fsyncs before DELE"
        );
        let synchronous: i64 = storage
            .db
            .pragma_query_value(None, "synchronous", |row| row.get(0))
            .unwrap();
        assert_eq!(synchronous, 1, "expected NORMAL (1) restored after claim");
    }
}
