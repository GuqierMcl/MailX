//! Index-only planning for full RFC 5322 payloads. Files are verified on use.
use super::{
    Storage,
    bodies::{BodyIdentity, StoredBlob},
    encode,
    message_identity::{self, Evidence, Position},
};
use crate::{
    AppError, ErrorCode,
    mail::{BodyFailureCode, compatibility::ProviderIdentity},
};
use rusqlite::{Connection, params};
use std::collections::{HashMap, HashSet};

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct ContentKey {
    account: String,
    source: String,
    value: ProviderIdentity,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Original {
    pub position: Position,
    pub raw: StoredBlob,
}

impl ContentKey {
    pub(super) fn same_delivery(&self) -> bool {
        matches!(self.value, ProviderIdentity::Gmail(_))
    }
}

pub(crate) struct Plan {
    pub key: Option<ContentKey>,
    pub local: Option<Original>,
    pub failure: Option<BodyFailureCode>,
}

/// One indexed reverse lookup per distinct number, scoped before any blob lookup.
pub(super) const MEMBERS:&str="SELECT p.message_id FROM json_each(?1) j
    CROSS JOIN message_provider_identities p ON p.account_id=?2 AND p.mailbox_source_id=?3
        AND p.kind=json_extract(j.value,'$[0]') AND p.value=json_extract(j.value,'$[1]') AND p.conflicted=0";
pub(super) const REFERENCES:&str="SELECT m.id,b.raw_sha256,b.raw_size FROM json_each(?1) j
    CROSS JOIN messages m ON m.id=j.value CROSS JOIN message_bodies b ON b.message_id=m.id
    WHERE m.account_id=?2 AND m.mailbox_source_id=?3 AND m.id NOT IN (SELECT message_id FROM message_content_pending) AND m.body_state='ready'
    AND b.is_partial=0 AND NOT EXISTS(SELECT 1 FROM message_deletions WHERE message_id=m.id)";

#[derive(Default)]
struct Group {
    folders: HashSet<String>,
    original: Option<Original>,
    ambiguous: bool,
}

pub(crate) fn plans(
    db: &Connection,
    account: &str,
    source: &str,
    ids: &[&str],
) -> Result<HashMap<String, Plan>, AppError> {
    let selected = message_identity::positions(db, account, source, ids, false)?;
    let numbers = selected
        .values()
        .filter_map(|p| match &p.evidence {
            Evidence::Imap(v) if p.linked => Some(v.parts()),
            _ => None,
        })
        .collect::<HashSet<_>>();
    let mut groups: HashMap<ProviderIdentity, Group> = HashMap::new();
    let mut members = Vec::new();
    if !numbers.is_empty() {
        members = db
            .prepare_cached(MEMBERS)?
            .query_map(params![encode(&numbers)?, account, source], |r| {
                r.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
    }
    let mut all = members.iter().map(String::as_str).collect::<Vec<_>>();
    let related = message_identity::positions(db, account, source, &all, false)?;
    all.extend_from_slice(ids);
    let mut refs = db
        .prepare_cached(REFERENCES)?
        .query_map(params![encode(&all)?, account, source], |r| {
            Ok((
                r.get::<_, String>(0)?,
                StoredBlob {
                    sha256: r.get(1)?,
                    size: u64::from(r.get::<_, u32>(2)?),
                },
            ))
        })?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    for p in related.into_values() {
        let Evidence::Imap(v) = &p.evidence else {
            continue;
        };
        if !p.linked || p.pending {
            continue;
        }
        let g = groups.entry(v.clone()).or_default();
        if matches!(v, ProviderIdentity::Gmail(_)) && !g.folders.insert(p.folder.clone()) {
            g.ambiguous = true;
        }
        if let Some(raw) = refs.get(&p.id) {
            if g.original.as_ref().is_some_and(|other| other.raw != *raw) {
                g.ambiguous = true;
            }
            if g.original
                .as_ref()
                .is_none_or(|other| p.id < other.position.id)
            {
                g.original = Some(Original {
                    position: p,
                    raw: raw.clone(),
                });
            }
        }
    }
    Ok(selected
        .into_iter()
        .map(|(id, p)| {
            let mut key = None;
            let mut local = refs.remove(&id).map(|raw| Original {
                position: p.clone(),
                raw,
            });
            if let Evidence::Imap(value) = &p.evidence
                && p.linked
                && !p.pending
                && let Some(g) = groups.get(value)
                && !g.ambiguous
            {
                key = Some(ContentKey {
                    account: account.into(),
                    source: source.into(),
                    value: value.clone(),
                });
                if local.is_none() {
                    local = g.original.clone();
                }
            }
            let failure = (local.is_none() && !p.can_fetch).then_some(BodyFailureCode::Stale);
            (
                id,
                Plan {
                    key,
                    local,
                    failure,
                },
            )
        })
        .collect())
}

impl Storage {
    pub(crate) fn original_plan(&self, identity: &BodyIdentity) -> Result<Plan, AppError> {
        if !super::bodies::current(&self.db, identity)? {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        plans(
            &self.db,
            &identity.account_id,
            &identity.mailbox_source_id,
            &[&identity.message_id],
        )?
        .remove(&identity.message_id)
        .ok_or_else(|| AppError::new(ErrorCode::NotFound))
    }
}

impl Storage {
    /// The server returned incompatible bytes for an immutable number.
    /// Preserve the existing original, but no longer trust this membership.
    pub(crate) fn isolate_original(&mut self, identity: &BodyIdentity) -> Result<(), AppError> {
        let tx = self.db.transaction()?;
        if !super::bodies::current(&tx, identity)? {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        isolate_in(
            &tx,
            &identity.message_id,
            &identity.account_id,
            &identity.mailbox_source_id,
        )?;
        tx.commit()?;
        Ok(())
    }
}

/// Call only after the caller has checked this position's ownership.
pub(super) fn isolate_in(
    db: &Connection,
    message: &str,
    account: &str,
    source: &str,
) -> Result<(), AppError> {
    let grouped: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM grouped_label_positions WHERE id=?1)",
        [message],
        |row| row.get(0),
    )?;
    let changed = db.execute(
        "UPDATE message_provider_identities SET conflicted=1 WHERE message_id=?1 AND conflicted=0
         AND account_id=?2 AND mailbox_source_id=?3",
        [message, account, source],
    )?;
    if changed > 0 && grouped {
        db.execute(
            "INSERT INTO label_group_versions(account_id,mailbox_source_id,version) VALUES(?1,?2,1)
                ON CONFLICT(account_id,mailbox_source_id) DO UPDATE SET version=version+1",
            params![account, source],
        )?;
    }
    Ok(())
}
