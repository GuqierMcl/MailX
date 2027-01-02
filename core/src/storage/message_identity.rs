//! Local delivery, shared object and shared bytes are three different scopes.
//! Callers supply the authorized account/source before any reverse lookup.
use crate::{
    AppError, ErrorCode, accounts::backend::MailBackend, mail::compatibility::ProviderIdentity,
};
use rusqlite::{Connection, params};
use std::collections::HashMap;

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Evidence {
    Imap(ProviderIdentity),
    Mapped {
        item: String,
        version: Option<String>,
    },
    Delivery,
    Conflict,
    Unmapped,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Position {
    pub account: String,
    pub source: String,
    pub id: String,
    pub folder: String,
    pub generation: u32,
    pub uid: u32,
    pub position_version: i64,
    pub content_version: i64,
    pub pending: bool,
    pub backend: MailBackend,
    pub evidence: Evidence,
    pub linked: bool,
    pub can_fetch: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Relation {
    Object,
    Content,
    Unknown,
    Conflict,
}

pub(crate) fn resolve_message_identity(a: &Position, b: &Position) -> Relation {
    if a.account != b.account || a.source != b.source || a.backend != b.backend {
        return Relation::Unknown;
    }
    if a.id == b.id {
        return if a.position_version == b.position_version
            && a.content_version == b.content_version
            && a.evidence == b.evidence
        {
            Relation::Object
        } else {
            Relation::Unknown
        };
    }
    match (&a.evidence, &b.evidence) {
        (Evidence::Conflict, _) | (_, Evidence::Conflict) => Relation::Conflict,
        (
            Evidence::Imap(ProviderIdentity::Gmail(x)),
            Evidence::Imap(ProviderIdentity::Gmail(y)),
        ) => {
            if x == y {
                Relation::Object
            } else {
                Relation::Conflict
            }
        }
        (
            Evidence::Imap(ProviderIdentity::EmailId(x)),
            Evidence::Imap(ProviderIdentity::EmailId(y)),
        ) => {
            if x == y {
                Relation::Content
            } else {
                Relation::Conflict
            }
        }
        _ => Relation::Unknown,
    }
}

pub(super) const POSITIONS:&str="SELECT m.id,m.folder_id,m.uid_validity,m.uid,coalesce(mv.position_version,0),coalesce(mv.content_version,0),m.id IN (SELECT message_id FROM message_content_pending),
        m.sync_link_state='linked' AND f.origin='remote' AND m.remote_state='present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
        AND c.uid_validity IS m.uid_validity AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id=m.id),
        p.kind,p.value,CASE WHEN p.message_id IS NOT NULL AND EXISTS(
            SELECT 1 FROM mail_backup_move_conflicts x JOIN mail_backup_sources s ON s.id=x.source_id
            WHERE x.message_id=p.message_id AND x.content_version=coalesce(mv.content_version,0)
              AND s.account_id=?2 AND s.mailbox_source_id=?3 AND s.detached_at IS NULL)
            THEN 1 ELSE p.conflicted END, g.item_id,g.change_key,e.item_id,e.change_key
    FROM json_each(?1) ids CROSS JOIN messages m ON m.id=ids.value LEFT JOIN message_versions mv ON mv.message_id=m.id
    JOIN accounts a ON a.id=m.account_id AND a.mailbox_source_id=m.mailbox_source_id
    JOIN folders f ON f.id=m.folder_id AND f.selectable=1
    LEFT JOIN folder_sync_cursors c ON c.folder_id=m.folder_id
    LEFT JOIN message_provider_identities p ON p.message_id=m.id AND p.account_id=?2 AND p.mailbox_source_id=?3
    LEFT JOIN graph_items g ON ?4='graph' AND g.folder_id=m.folder_id AND g.uid=m.uid AND g.account_id=?2 AND g.mailbox_source_id=?3
    LEFT JOIN ews_items e ON ?4='ews' AND e.folder_id=m.folder_id AND e.uid=m.uid AND e.account_id=?2 AND e.mailbox_source_id=?3
    WHERE m.account_id=?2 AND m.mailbox_source_id=?3 AND ((m.remote_state='present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)) OR (?5 AND m.id IN (SELECT message_id FROM message_move_resolutions)))";

pub(crate) fn positions(
    db: &Connection,
    account: &str,
    source: &str,
    ids: &[&str],
    include_held: bool,
) -> Result<HashMap<String, Position>, AppError> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let profile = super::Storage::account_backend_in(db, account)?;
    let backend = profile.backend;
    let gmail = backend == MailBackend::ImapSmtp
        && super::folders::account_uses_overlapping_label_folders(db, account)?;
    let mut stmt = db.prepare_cached(POSITIONS)?;
    let mut rows = stmt.query(params![
        super::encode(&ids)?,
        account,
        source,
        backend.as_db_str(),
        include_held
    ])?;
    let mut out = HashMap::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let linked: bool = row.get(7)?;
        let generation: u32 = row.get(2)?;
        let evidence = match backend {
            MailBackend::Graph | MailBackend::Ews if linked => {
                let i = if backend == MailBackend::Graph {
                    11
                } else {
                    13
                };
                match row.get::<_, Option<String>>(i)?.filter(|s| !s.is_empty()) {
                    Some(item) if generation == crate::mail::PROXY_GENERATION.get() => {
                        Evidence::Mapped {
                            item,
                            version: row.get(i + 1)?,
                        }
                    }
                    _ => Evidence::Unmapped,
                }
            }
            MailBackend::ImapSmtp if (linked || include_held) && generation != 0 => {
                match (
                    row.get::<_, Option<String>>(8)?.as_deref(),
                    row.get::<_, Option<bool>>(10)?,
                ) {
                    (_, Some(true)) => Evidence::Conflict,
                    (Some("gmail_message_id"), _) if gmail => {
                        Evidence::Imap(ProviderIdentity::Gmail(
                            row.get::<_, String>(9)?
                                .parse()
                                .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?,
                        ))
                    }
                    (Some("imap_emailid"), _) => {
                        Evidence::Imap(ProviderIdentity::EmailId(row.get(9)?))
                    }
                    _ => Evidence::Delivery,
                }
            }
            _ => Evidence::Delivery,
        };
        out.insert(
            id.clone(),
            Position {
                account: account.to_owned(),
                source: source.to_owned(),
                id,
                folder: row.get(1)?,
                generation,
                uid: row.get(3)?,
                position_version: row.get(4)?,
                content_version: row.get(5)?,
                pending: row.get(6)?,
                backend,
                linked,
                can_fetch: linked
                    && profile.capabilities.supports_on_demand_body
                    && evidence != Evidence::Unmapped,
                evidence,
            },
        );
    }
    Ok(out)
}

pub(super) const RELATED:&str="SELECT message_id FROM message_provider_identities
    WHERE account_id=?1 AND mailbox_source_id=?2 AND kind=?3 AND value=?4 AND conflicted=0 ORDER BY message_id";

pub(crate) fn find_related_messages(
    db: &Connection,
    position: &Position,
) -> Result<Vec<Position>, AppError> {
    let Evidence::Imap(value) = &position.evidence else {
        return Ok(vec![]);
    };
    let (kind, text) = value.parts();
    let ids = db
        .prepare_cached(RELATED)?
        .query_map(
            params![position.account, position.source, kind, text],
            |r| r.get::<_, String>(0),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let refs = ids.iter().map(String::as_str).collect::<Vec<_>>();
    Ok(
        positions(db, &position.account, &position.source, &refs, false)?
            .into_values()
            .filter(|p| p.linked && p.evidence == position.evidence)
            .collect(),
    )
}

/// A missing selection can never be substituted by a sibling. Duplicate object
/// UIDs in a single folder suspend propagation for the whole group.
pub(crate) struct Targets {
    pub local: Vec<String>,
    pub remote: Option<String>,
    pub content: Vec<Position>,
}

pub(crate) fn resolve_message_targets(
    db: &Connection,
    selected: &Position,
) -> Result<Targets, AppError> {
    let mut local = vec![selected.id.clone()];
    let remote = (selected.linked
        && selected.backend.capabilities().supports_flag_writeback
        && selected.evidence != Evidence::Unmapped)
        .then(|| selected.id.clone());
    let mut content = Vec::new();
    if selected.linked && matches!(selected.evidence, Evidence::Imap(_)) {
        let related = find_related_messages(db, selected)?;
        let mut folders = std::collections::HashSet::new();
        let ambiguous = matches!(
            selected.evidence,
            Evidence::Imap(ProviderIdentity::Gmail(_))
        ) && !related.iter().all(|p| folders.insert(&p.folder));
        if !ambiguous {
            for member in related {
                if member.id == selected.id {
                    continue;
                }
                let relation = resolve_message_identity(selected, &member);
                if relation == Relation::Object {
                    local.push(member.id.clone());
                }
                if matches!(relation, Relation::Object | Relation::Content) {
                    content.push(member);
                }
            }
        }
    }
    Ok(Targets {
        local,
        remote,
        content,
    })
}

/// Only the move verifier may look up a held original. A conflicting target
/// vetoes a COPY cleanup even when the server returned a usable UID mapping.
pub(crate) fn move_source(
    db: &Connection,
    row: &super::moves::PendingMove,
) -> Result<Option<Position>, AppError> {
    let progress = &row.progress;
    Ok(positions(
        db,
        &progress.account_id,
        &progress.source_id,
        &[&row.message_id],
        true,
    )?
    .remove(&row.message_id))
}

pub(crate) fn move_conflict(
    db: &Connection,
    row: &super::moves::PendingMove,
    uid: u32,
) -> Result<bool, AppError> {
    use rusqlite::OptionalExtension;
    let Some(source) = move_source(db, row)? else {
        return Ok(true);
    };
    if source.evidence == Evidence::Conflict {
        return Ok(true);
    }
    let dest: Option<String> = db
        .prepare_cached(
            "SELECT id FROM messages WHERE folder_id=?1 AND uid_validity=?2 AND uid=?3",
        )?
        .query_row(
            params![row.target_folder_id, row.target_uid_validity, uid],
            |r| r.get(0),
        )
        .optional()?;
    let Some(other) = dest else {
        return Ok(false);
    };
    let mut positions = positions(db, &source.account, &source.source, &[&other], false)?;
    let Some(target) = positions.remove(&other) else {
        return Ok(true);
    };
    let relation = resolve_message_identity(&source, &target);
    if !target.linked || relation == Relation::Conflict {
        return Ok(true);
    }
    if source.linked && matches!(relation, Relation::Object | Relation::Content) {
        let targets = resolve_message_targets(db, &source)?;
        return Ok(targets.remote.as_ref() != Some(&source.id)
            || !targets.content.iter().any(|p| p.id == other)
            || (relation == Relation::Object && !targets.local.contains(&other)));
    }
    Ok(false)
}
