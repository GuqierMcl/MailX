use super::{Storage, decode, encode, enum_name};
use crate::{
    AppError, ErrorCode,
    accounts::{
        backend::MailBackend,
        model::{AliasSmtpSnapshot, AuthRecord, Journal},
        types::ConnectionConfig,
    },
};
use rusqlite::{Connection, OptionalExtension, params};

type EndpointRow = (String, ConnectionConfig, AuthRecord);

const SELECT_ENDPOINT: &str = "SELECT s.identity_id, s.host, s.port, s.tls, s.username,
    s.trusted_certificate, p.id, p.generation, p.secret_ref, p.trusted_endpoints_json, p.kind
    FROM identity_smtp s LEFT JOIN auth_profiles p ON p.id=s.auth_profile_id AND p.account_id=s.account_id";

fn read_endpoint(row: &rusqlite::Row<'_>) -> Result<EndpointRow, AppError> {
    if row.get::<_, String>(10)? != "password" {
        return Err(AppError::new(ErrorCode::StorageIncompatible));
    }
    Ok((
        row.get(0)?,
        ConnectionConfig {
            host: row.get(1)?,
            port: row.get(2)?,
            tls: decode(&format!("\"{}\"", row.get::<_, String>(3)?))?,
            username: row.get(4)?,
            trusted_certificate: row.get(5)?,
        },
        AuthRecord {
            id: row.get(6)?,
            generation: row.get(7)?,
            secret_ref: row.get(8)?,
            trusted_endpoints: decode(&row.get::<_, String>(9)?)?,
            oauth: None,
        },
    ))
}

impl Storage {
    pub(crate) fn alias_smtp(
        &self,
        identity_id: &str,
    ) -> Result<Option<(ConnectionConfig, AuthRecord)>, AppError> {
        let mut stmt = self
            .db
            .prepare(&format!("{SELECT_ENDPOINT} WHERE s.identity_id=?1"))?;
        let mut rows = stmt.query([identity_id])?;
        rows.next()?
            .map(read_endpoint)
            .transpose()
            .map(|row| row.map(|(_, smtp, profile)| (smtp, profile)))
    }

    pub(crate) fn all_alias_smtp(&self) -> Result<Vec<EndpointRow>, AppError> {
        let mut stmt = self.db.prepare(SELECT_ENDPOINT)?;
        stmt.query([])?.and_then(read_endpoint).collect()
    }

    pub(super) fn apply_alias_smtp(
        &mut self,
        journal: &Journal,
        alias: &AliasSmtpSnapshot,
    ) -> Result<(), AppError> {
        super::migrations::with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction()?;
            let backend = match Self::account_backend_in(&tx, &alias.account_id) {
                Ok(profile) => Some(profile.backend),
                Err(error) if error.code == ErrorCode::NotFound => None,
                Err(error) => return Err(error),
            };
            if backend != Some(MailBackend::ImapSmtp) {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            let revision: Option<u32> = tx
                .query_row(
                    "SELECT revision FROM accounts WHERE id=?1",
                    [&alias.account_id],
                    |row| row.get(0),
                )
                .optional()?;
            if revision.is_none() || revision != journal.expected_revision {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            let profile = &alias.profile;
            tx.execute(
            "INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json)
             VALUES (?1,?2,'password',1,?3,?4,?5)
             ON CONFLICT(id) DO UPDATE SET generation=excluded.generation,secret_ref=excluded.secret_ref,
             trusted_endpoints_json=excluded.trusted_endpoints_json",
            params![profile.id, alias.account_id, profile.generation, profile.secret_ref, encode(&profile.trusted_endpoints)?],
        )?;
            let smtp = &alias.smtp;
            tx.execute(
            "INSERT INTO identity_smtp(identity_id,account_id,host,port,tls,username,trusted_certificate,auth_profile_id)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
             ON CONFLICT(identity_id) DO UPDATE SET host=excluded.host, port=excluded.port, tls=excluded.tls,
             username=excluded.username,trusted_certificate=excluded.trusted_certificate,auth_profile_id=excluded.auth_profile_id",
            params![alias.identity_id, alias.account_id, smtp.host, smtp.port, enum_name(&smtp.tls)?,
                smtp.username, smtp.trusted_certificate, profile.id],
        )?;
            tx.execute(
                "UPDATE credential_journal SET applied=1 WHERE id=?1",
                [&journal.id],
            )?;
            tx.commit()?;
            Ok(())
        })
    }

    pub(crate) fn remove_alias_smtp(&mut self, identity_id: &str) -> Result<(), AppError> {
        super::migrations::with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction()?;
            Self::retire_alias_smtp(&tx, identity_id)?;
            tx.commit()?;
            Ok(())
        })
    }

    /// Transfer the active key and any interrupted rotation to the GC queue
    /// before deleting the endpoint. No keychain access is needed to remove it.
    pub(crate) fn retire_alias_smtp(tx: &Connection, id: &str) -> Result<(), AppError> {
        tx.execute(
            "INSERT OR IGNORE INTO secret_gc(account_id,secret_ref)
             SELECT j.account_id,k.value FROM credential_journal j,json_each(j.new_refs_json) k
             WHERE json_extract(j.snapshot_json,'$.identity_id')=?1
             UNION SELECT j.account_id,k.value FROM credential_journal j,json_each(j.retired_refs_json) k
             WHERE json_extract(j.snapshot_json,'$.identity_id')=?1",
            [id],
        )?;
        tx.execute(
            "DELETE FROM credential_journal WHERE json_extract(snapshot_json,'$.identity_id')=?1",
            [id],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO secret_gc(account_id,secret_ref)
             SELECT p.account_id,p.secret_ref FROM auth_profiles p JOIN identity_smtp s ON p.id=s.auth_profile_id WHERE s.identity_id=?1",
            [id],
        )?;
        tx.execute("DELETE FROM auth_profiles WHERE id=(SELECT auth_profile_id FROM identity_smtp WHERE identity_id=?1)", [id])?;
        tx.execute("DELETE FROM identity_smtp WHERE identity_id=?1", [id])?;
        Ok(())
    }
}
