//! Local S/MIME certificate rows. Private keys are AES-256 PKCS#8 blobs; the
//! random key protecting each blob lives only in SecretStore.
use rusqlite::{Connection, OptionalExtension, params};

use crate::smime::LoadedCertificate;
use crate::{AppError, ErrorCode};

#[derive(Clone, Debug)]
pub(crate) struct SmimeCertificateRow {
    pub id: String,
    pub name: String,
    pub leaf_der: Vec<u8>,
    pub chain_der: Vec<Vec<u8>>,
    pub encrypted_private_key: Option<Vec<u8>>,
    pub private_key_ref: Option<String>,
    pub email_addresses: Vec<String>,
    pub trust_ca: bool,
    pub created_at: String,
}

impl SmimeCertificateRow {
    pub fn public(&self) -> Result<LoadedCertificate, AppError> {
        crate::smime::parse_der_chain(&self.leaf_der, &self.chain_der)
            .map_err(|_| AppError::new(ErrorCode::SmimeCertificateInvalid))
    }
}

pub(crate) fn encode_chain(chain: &[Vec<u8>]) -> Result<Vec<u8>, AppError> {
    serde_json::to_vec(chain).map_err(|_| AppError::new(ErrorCode::Internal))
}

fn decode_chain(bytes: &[u8]) -> Result<Vec<Vec<u8>>, AppError> {
    serde_json::from_slice(bytes).map_err(|_| AppError::new(ErrorCode::StorageIncompatible))
}

pub(crate) fn insert(db: &Connection, row: &SmimeCertificateRow) -> Result<(), AppError> {
    let addresses = serde_json::to_string(&row.email_addresses)
        .map_err(|_| AppError::new(ErrorCode::Internal))?;
    db.execute(
        "INSERT INTO smime_certificates(id,name,leaf_der,chain_der,encrypted_private_key,private_key_ref,email_addresses,trust_ca,created_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![
            row.id,
            row.name,
            row.leaf_der,
            encode_chain(&row.chain_der)?,
            row.encrypted_private_key,
            row.private_key_ref,
            addresses,
            row.trust_ca,
            row.created_at,
        ],
    )?;
    Ok(())
}

fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<SmimeCertificateRow> {
    Ok(SmimeCertificateRow {
        id: row.get(0)?,
        name: row.get(1)?,
        leaf_der: row.get(2)?,
        chain_der: decode_chain(&row.get::<_, Vec<u8>>(3)?).map_err(|_| {
            rusqlite::Error::InvalidColumnType(3, "BLOB".into(), rusqlite::types::Type::Blob)
        })?,
        encrypted_private_key: row.get(4)?,
        private_key_ref: row.get(5)?,
        email_addresses: serde_json::from_str::<Vec<String>>(&row.get::<_, String>(6)?).map_err(
            |_| rusqlite::Error::InvalidColumnType(6, "TEXT".into(), rusqlite::types::Type::Text),
        )?,
        trust_ca: row.get(7)?,
        created_at: row.get(8)?,
    })
}

const COLUMNS: &str = "id,name,leaf_der,chain_der,encrypted_private_key,private_key_ref,email_addresses,trust_ca,created_at";

pub(crate) fn list(db: &Connection) -> Result<Vec<SmimeCertificateRow>, AppError> {
    let mut statement = db.prepare(&format!(
        "SELECT {COLUMNS} FROM smime_certificates ORDER BY trust_ca DESC, created_at DESC"
    ))?;
    let rows = statement.query_map([], read)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub(crate) fn get(db: &Connection, id: &str) -> Result<Option<SmimeCertificateRow>, AppError> {
    Ok(db
        .prepare(&format!(
            "SELECT {COLUMNS} FROM smime_certificates WHERE id=?1"
        ))?
        .query_row([id], read)
        .optional()?)
}

pub(crate) fn delete(db: &Connection, id: &str) -> Result<Option<String>, AppError> {
    let reference = db
        .query_row(
            "SELECT private_key_ref FROM smime_certificates WHERE id=?1",
            [id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?;
    let Some(reference) = reference else {
        return Ok(None);
    };
    db.execute("DELETE FROM smime_certificates WHERE id=?1", [id])?;
    // An existing public certificate has no secret. Preserve row existence
    // separately from the optional SecretStore reference.
    Ok(Some(reference.unwrap_or_default()))
}

pub(crate) fn trust_anchors(db: &Connection) -> Result<Vec<Vec<u8>>, AppError> {
    let mut statement =
        db.prepare("SELECT leaf_der,chain_der FROM smime_certificates WHERE trust_ca=1")?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?))
    })?;
    let mut anchors = Vec::new();
    for row in rows {
        let (leaf, chain) = row?;
        anchors.push(leaf);
        anchors.extend(decode_chain(&chain)?);
    }
    Ok(anchors)
}

pub(crate) fn identities(db: &Connection) -> Result<Vec<SmimeCertificateRow>, AppError> {
    Ok(db.prepare(&format!("SELECT {COLUMNS} FROM smime_certificates WHERE trust_ca=0 AND private_key_ref IS NOT NULL ORDER BY created_at DESC"))?
        .query_map([], read)?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

pub(crate) fn for_addresses(
    db: &Connection,
    addresses: &[String],
) -> Result<Vec<SmimeCertificateRow>, AppError> {
    if addresses.is_empty() {
        return Ok(Vec::new());
    }
    // Email addresses are stored as a JSON array. Keep this bounded and parse
    // in Rust rather than relying on non-portable JSON1 SQL functions.
    list(db).map(|rows| {
        rows.into_iter()
            .filter(|row| {
                !row.trust_ca
                    && row.email_addresses.iter().any(|known| {
                        addresses
                            .iter()
                            .any(|wanted| known.eq_ignore_ascii_case(wanted))
                    })
            })
            .collect()
    })
}
