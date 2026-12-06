//! POP3 account side table: the receive endpoint, the server-delete policy
//! and the UIDL ledger.
//!
//! The resolved backend still comes from `COALESCE(protocol_kind, mail_backend)`;
//! this module never compares `mail_backend` itself. SMTP, when configured,
//! stays a `mail_connections(protocol = 'smtp')` row.

use rusqlite::{Connection, OptionalExtension, params};

use super::Storage;
use crate::AppError;
use crate::accounts::model::TrustEndpoint;
use crate::accounts::types::{ConnectionConfig, Pop3Connection, TlsMode};
use crate::error::ErrorCode;

/// What CAPA said about the server. `None` means "not probed yet".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Pop3ServerCapabilities {
    pub supports_uidl: Option<bool>,
    pub supports_top: Option<bool>,
}

/// The account-level server-delete policy. `keepForever` is the default and
/// the only value a server without UIDL may use. Reading it is the next
/// slice's job; the table CHECK already enforces it.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LeaveOnServerPolicy {
    KeepForever,
    DeleteAfterFetch,
    DeleteAfterDays,
}

impl LeaveOnServerPolicy {
    #[allow(dead_code)]
    pub(crate) fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "keepForever" => Some(Self::KeepForever),
            "deleteAfterFetch" => Some(Self::DeleteAfterFetch),
            "deleteAfterDays" => Some(Self::DeleteAfterDays),
            _ => None,
        }
    }
}

/// The persisted policy, without the endpoint.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pop3Policy {
    pub supports_uidl: Option<bool>,
    pub leave_on_server: LeaveOnServerPolicy,
    pub delete_on_server_when_deleted_locally: bool,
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

impl Storage {
    pub(crate) fn pop3_connection_in(
        conn: &Connection,
        account_id: &str,
    ) -> Result<Option<StoredPop3Connection>, AppError> {
        let row: Option<(String, u16, String, String, String, Option<String>)> = conn
            .query_row(
                "SELECT host,port,tls,username,auth_profile_id,trusted_certificate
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
        let Some((host, port, tls, username, pop3_profile_id, trusted_certificate)) = row else {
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
            },
            pop3_profile_id,
            smtp,
        }))
    }

    /// The policy row, without the endpoint. The message work reads it; the
    /// CAPA reset keeps the table consistent until then.
    #[allow(dead_code)]
    pub(crate) fn pop3_policy_in(
        conn: &Connection,
        account_id: &str,
    ) -> Result<Option<Pop3Policy>, AppError> {
        let row: Option<(Option<bool>, String, bool)> = conn
            .query_row(
                "SELECT supports_uidl, leave_on_server_policy,
                        delete_on_server_when_deleted_locally
                 FROM pop3_connections WHERE account_id = ?1",
                [account_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        row.map(|(supports_uidl, policy, delete_locally)| {
            Ok(Pop3Policy {
                supports_uidl,
                leave_on_server: LeaveOnServerPolicy::from_db_str(&policy)
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?,
                delete_on_server_when_deleted_locally: delete_locally,
            })
        })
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

    /// Records what CAPA reported. When UIDL support first becomes `0`, the
    /// policy is reset to the only value the table's CHECK allows in the same
    /// statement: SQLite validates the row CHECK immediately.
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
                 supports_top = COALESCE(?3, supports_top),
                 leave_on_server_policy = CASE
                     WHEN ?2 = 0 THEN 'keepForever' ELSE leave_on_server_policy END,
                 leave_on_server_days = CASE
                     WHEN ?2 = 0 THEN NULL ELSE leave_on_server_days END,
                 delete_on_server_when_deleted_locally = CASE
                     WHEN ?2 = 0 THEN 0 ELSE delete_on_server_when_deleted_locally END
             WHERE account_id = ?1",
            params![account_id, supports_uidl, supports_top],
        )?;
        Ok(())
    }

    /// Writes the endpoint rows of a POP3 account. Profile ids come from the
    /// authentication summary the caller is committing in the same journal.
    pub(crate) fn write_pop3_connection(
        tx: &rusqlite::Transaction<'_>,
        account_id: &str,
        pop3: &Pop3Connection,
        smtp: Option<&ConnectionConfig>,
        pop3_profile_id: &str,
        smtp_profile_id: Option<&str>,
    ) -> Result<(), AppError> {
        tx.execute(
            "INSERT INTO pop3_connections(
                account_id,host,port,tls,username,auth_profile_id,trusted_certificate)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                account_id,
                pop3.host,
                pop3.port,
                super::enum_name(&pop3.tls)?,
                pop3.username,
                pop3_profile_id,
                pop3.trusted_certificate,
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

fn decode_tls(value: &str) -> Result<TlsMode, AppError> {
    serde_json::from_str(&format!("\"{value}\""))
        .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))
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
    fn a_server_without_uidl_resets_the_policy_in_the_same_statement() {
        let (_directory, db) = database();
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
            (Some(false), Some(true), "keepForever".into(), None, false),
            "a no-UIDL server may never delete on the server"
        );
        // A later probe cannot revive the policy by itself; only the user can.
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
            (Some(true), Some(true), "keepForever".into(), None, false)
        );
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
}
