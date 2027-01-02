//! Compare only grouping edges touched by a bounded header or repair batch.
//! An isolated new number or a replay must not evict active cursors.
use super::{AppError, Connection, SyncTarget, URL_SAFE_NO_PAD, encode, params};
use base64::Engine;
use sha2::{Digest, Sha256};

pub(super) struct Snapshot {
    scope: [String; 3],
    pairs: Vec<(String, String)>,
}

pub(in crate::storage) const PREVIOUS: &str = "SELECT m.message_id_header,p.value
    FROM json_each(?1) j CROSS JOIN messages m
    ON m.folder_id=?2 AND m.uid_validity=?3 AND m.uid=j.value
    LEFT JOIN message_provider_identities p ON p.message_id=m.id AND p.kind='gmail_message_id'
    WHERE m.account_id=?4 AND m.mailbox_source_id=?5";

pub(in crate::storage) const PAIRS: &str = "SELECT m.id,l.id
    FROM messages m CROSS JOIN messages l ON l.id IN (SELECT sibling_id FROM label_display_links WHERE message_id=m.id)
    WHERE m.id IN (
        SELECT x.id FROM json_each(?1) j CROSS JOIN messages x ON x.folder_id=?2 AND x.uid_validity=?3 AND x.uid=j.value
        UNION ALL SELECT h.id FROM json_each(?4) j CROSS JOIN messages h INDEXED BY messages_by_message_id
             ON h.account_id=?5 AND h.message_id_header=j.value AND h.mailbox_source_id=?6 AND h.remote_state='present'
        UNION ALL SELECT p.message_id FROM json_each(?7) j CROSS JOIN message_provider_identities p
             ON p.account_id=?5 AND p.mailbox_source_id=?6 AND p.kind='gmail_message_id' AND p.value=j.value
    )";

fn pairs(
    db: &Connection,
    target: &SyncTarget,
    scope: &[String; 3],
) -> Result<Vec<(String, String)>, AppError> {
    let mut result: Vec<(String, String)> = db
        .prepare_cached(PAIRS)?
        .query_map(
            params![
                scope[0],
                target.folder_id,
                target.uid_validity,
                scope[1],
                target.account_id,
                target.mailbox_source_id,
                scope[2]
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?
        .collect::<rusqlite::Result<_>>()?;
    result.sort_unstable();
    Ok(result)
}

impl Snapshot {
    pub(super) fn capture<'a>(
        db: &Connection,
        target: &SyncTarget,
        enabled: bool,
        uids: impl Iterator<Item = u32>,
        records: &'a [crate::sync::headers::MessageRecord],
        values: impl Iterator<Item = &'a crate::mail::compatibility::ProviderIdentity>,
    ) -> Result<Option<Self>, AppError> {
        if !enabled {
            return Ok(None);
        }
        let uids = encode(&uids.collect::<Vec<_>>())?;
        // A new, differently numbered arrival can break a legacy header
        // group without joining any existing label. A duplicate in a folder
        // can likewise quarantine all positions that previously shared a key.
        let mut headers = records
            .iter()
            .filter_map(|r| r.message_id_header.as_deref())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect::<std::collections::BTreeSet<_>>();
        let mut numbers = values
            .chain(records.iter().filter_map(|r| r.provider_identity.as_ref()))
            .filter_map(|v| match v {
                crate::mail::compatibility::ProviderIdentity::Gmail(n) => Some(n.to_string()),
                _ => None,
            })
            .collect::<std::collections::BTreeSet<_>>();
        // A hidden position can suppress all legacy header links. A conflict
        // can also restore links among the *old* number's other positions.
        let mut previous = db.prepare_cached(PREVIOUS)?;
        let mut rows = previous.query(params![
            uids,
            target.folder_id,
            target.uid_validity,
            target.account_id,
            target.mailbox_source_id
        ])?;
        while let Some(row) = rows.next()? {
            if let Some(header) = row.get::<_, Option<String>>(0)?.filter(|s| !s.is_empty()) {
                headers.insert(header);
            }
            if let Some(number) = row.get::<_, Option<String>>(1)? {
                numbers.insert(number);
            }
        }
        let scope = [uids, encode(&headers)?, encode(&numbers)?];
        let pairs = pairs(db, target, &scope)?;
        Ok(Some(Self { scope, pairs }))
    }

    pub(super) fn finish(self, db: &Connection, target: &SyncTarget) -> Result<(), AppError> {
        if self.pairs != pairs(db, target, &self.scope)? {
            db.prepare_cached("INSERT INTO label_group_versions(account_id,mailbox_source_id,version)
                VALUES(?1,?2,1) ON CONFLICT(account_id,mailbox_source_id) DO UPDATE SET version=version+1")?
                .execute(params![target.account_id,target.mailbox_source_id])?;
        }
        Ok(())
    }
}

pub(in crate::storage) const SOURCES: &str = "SELECT a.id,a.mailbox_source_id,coalesce(v.version,0)
    FROM json_each(?1) j CROSS JOIN accounts a ON a.id=j.value
    LEFT JOIN label_group_versions v ON v.account_id=a.id AND v.mailbox_source_id=a.mailbox_source_id";

/// Only the sources of authorized folders contribute to the page stamp.
pub(super) fn stamp(db: &Connection, accounts: &[String]) -> Result<Option<String>, AppError> {
    if accounts.is_empty() {
        return Ok(None);
    }
    let scope = encode(&accounts)?;
    let mut sources = db
        .prepare_cached(SOURCES)?
        .query_map([&scope], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    sources.sort_unstable();
    Ok(Some(
        URL_SAFE_NO_PAD.encode(Sha256::digest(encode(&sources)?.as_bytes())),
    ))
}
