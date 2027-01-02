//! Folder list cache. Rows are scoped to the account's current mailbox source,
//! so a server change never shows folders that belong to the old server.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use uuid::Uuid;

use super::local::{cancel_unstarted_message_work, ensure_no_active_folder_work};
use super::messages::{
    archived_sql, blocked_sql, set_aside_sql, snoozed_sql, verification_code_cutoff,
};
use super::{Storage, decode, encode};
use crate::accounts::backend::MailBackend;
use crate::error::{AppError, ErrorCode};
use crate::mail::{
    AccountFolderRoles, DeleteFolderStrategy, Folder, FolderDeletion, FolderEmptyOutcome,
    FolderOrigin, FolderPreferencePatch, FolderRole, FolderRoleEntry, PROXY_GENERATION,
};
use crate::providers;
use crate::sync::folders::FolderRecord;

const MAX_REMOTE_FOLDER_NAME_CHARS: usize = 120;
const MAX_REMOTE_FOLDER_DEPTH: i64 = 16;

const OVERRIDABLE_ROLES: [FolderRole; 5] = [
    FolderRole::Archive,
    FolderRole::Sent,
    FolderRole::Drafts,
    FolderRole::Junk,
    FolderRole::Trash,
];

fn is_overridable_role(role: FolderRole) -> bool {
    OVERRIDABLE_ROLES.contains(&role)
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// SQL predicate matching folders tagged by IMAP SPECIAL-USE / XLIST as
/// virtual mirror views (`\Flagged`, `\Starred`, `\Important`). These folders
/// are skipped by automatic background polling and cross-folder queries, and
/// synced on demand when opened directly.
macro_rules! virtual_mirror_folder_sql {
    ($alias:expr) => {
        concat!(
            "EXISTS (SELECT 1 FROM json_each(",
            $alias,
            ".attributes) WHERE lower(value) IN ('\\flagged', '\\starred', '\\important'))"
        )
    };
}
pub(super) use virtual_mirror_folder_sql;

/// SQL predicate matching remote folders whose automatic background polling
/// and history backfill were paused by the user (`folder_preferences.sync_paused = 1`).
/// `inbox` is never paused.
macro_rules! user_paused_sync_folder_sql {
    ($alias:expr) => {
        concat!(
            "(",
            $alias,
            ".role <> 'inbox' AND EXISTS (SELECT 1 FROM folder_preferences fp WHERE fp.folder_id = ",
            $alias,
            ".id AND fp.sync_paused = 1))"
        )
    };
}
pub(super) use user_paused_sync_folder_sql;

/// SQL predicate matching all remote folders skipped by automatic background
/// polling and history backfill, and synced on demand when opened directly:
/// server virtual mirrors (`\Flagged`, `\Starred`, `\Important`) plus user-paused folders.
macro_rules! on_demand_sync_folder_sql {
    ($alias:expr) => {
        concat!(
            "(",
            crate::storage::folders::virtual_mirror_folder_sql!($alias),
            " OR ",
            crate::storage::folders::user_paused_sync_folder_sql!($alias),
            ")"
        )
    };
}
pub(super) use on_demand_sync_folder_sql;

/// SQL predicate matching folders tagged as `\All` / `\AllMail`.
macro_rules! all_mail_folder_sql {
    ($alias:expr) => {
        concat!(
            "EXISTS (SELECT 1 FROM json_each(",
            $alias,
            ".attributes) WHERE lower(value) IN ('\\all', '\\allmail'))"
        )
    };
}
pub(super) use all_mail_folder_sql;

/// SQL predicate matching all virtual summary folders (`\All`, `\AllMail`,
/// `\Flagged`, `\Starred`, `\Important`) whose unread counts mirror other
/// folders and must not inflate parent or account unread totals.
macro_rules! virtual_summary_folder_sql {
    ($alias:expr) => {
        concat!(
            "EXISTS (SELECT 1 FROM json_each(",
            $alias,
            ".attributes) WHERE lower(value) IN ('\\all', '\\allmail', '\\flagged', '\\starred', '\\important'))"
        )
    };
}
pub(super) use virtual_summary_folder_sql;

fn has_no_inferiors_attr(attributes_json: &str) -> bool {
    decode::<Vec<String>>(attributes_json)
        .unwrap_or_default()
        .iter()
        .any(|attr| attr.eq_ignore_ascii_case("\\Noinferiors"))
}

pub(super) fn has_virtual_mirror_attr(attributes_json: &str) -> bool {
    decode::<Vec<String>>(attributes_json)
        .unwrap_or_default()
        .iter()
        .any(|attr| {
            attr.eq_ignore_ascii_case("\\Flagged")
                || attr.eq_ignore_ascii_case("\\Starred")
                || attr.eq_ignore_ascii_case("\\Important")
        })
}

pub(super) fn has_all_mail_attr(attributes_json: &str) -> bool {
    decode::<Vec<String>>(attributes_json)
        .unwrap_or_default()
        .iter()
        .any(|attr| attr.eq_ignore_ascii_case("\\All") || attr.eq_ignore_ascii_case("\\AllMail"))
}

pub(super) fn has_virtual_summary_attr(attributes_json: &str) -> bool {
    decode::<Vec<String>>(attributes_json)
        .unwrap_or_default()
        .iter()
        .any(|attr| {
            attr.eq_ignore_ascii_case("\\All")
                || attr.eq_ignore_ascii_case("\\AllMail")
                || attr.eq_ignore_ascii_case("\\Flagged")
                || attr.eq_ignore_ascii_case("\\Starred")
                || attr.eq_ignore_ascii_case("\\Important")
        })
}

fn has_server_special_use_attr(attributes_json: &str) -> bool {
    decode::<Vec<String>>(attributes_json)
        .unwrap_or_default()
        .iter()
        .any(|attr| {
            matches!(
                attr.to_ascii_lowercase().as_str(),
                "\\sent"
                    | "\\drafts"
                    | "\\trash"
                    | "\\junk"
                    | "\\spam"
                    | "\\archive"
                    | "\\all"
                    | "\\allmail"
                    | "\\flagged"
                    | "\\starred"
                    | "\\important"
            )
        })
}

#[allow(clippy::too_many_arguments)]
fn compute_folder_flags(
    backend: Option<MailBackend>,
    origin: FolderOrigin,
    role: FolderRole,
    detected_role: FolderRole,
    remote_name: &str,
    delimiter: Option<&str>,
    attributes_json: &str,
    imap_host: Option<&str>,
) -> (bool, bool, bool, bool) {
    let protected_namespace = origin == FolderOrigin::Remote
        && backend == Some(MailBackend::ImapSmtp)
        && providers::for_imap_host(imap_host.unwrap_or(""))
            .is_protected_namespace_folder(remote_name);
    let virtual_summary =
        origin == FolderOrigin::Remote && has_virtual_summary_attr(attributes_json);
    let on_demand_sync = origin == FolderOrigin::Remote && has_virtual_mirror_attr(attributes_json);
    let distinguished_remote = origin == FolderOrigin::Remote
        && (remote_name.eq_ignore_ascii_case("INBOX")
            || detected_role == FolderRole::Inbox
            || (matches!(backend, Some(MailBackend::Ews | MailBackend::Graph))
                && detected_role != FolderRole::Other)
            || (backend == Some(MailBackend::ImapSmtp)
                && has_server_special_use_attr(attributes_json)));
    let system_protected = protected_namespace || virtual_summary || distinguished_remote;
    let no_inferiors = match origin {
        FolderOrigin::Local => role == FolderRole::Trash || backend == Some(MailBackend::Pop3),
        FolderOrigin::Remote => match backend {
            Some(MailBackend::Pop3) => true,
            Some(MailBackend::Ews | MailBackend::Graph) => role == FolderRole::Trash,
            Some(MailBackend::ImapSmtp) => {
                role == FolderRole::Trash
                    || delimiter.is_none()
                    || has_no_inferiors_attr(attributes_json)
                    || protected_namespace
            }
            Some(MailBackend::Local) | None => role == FolderRole::Trash,
        },
    };
    (
        no_inferiors,
        system_protected,
        virtual_summary,
        on_demand_sync,
    )
}

pub(super) fn imap_host_for_account(
    conn: &Connection,
    account_id: &str,
) -> Result<Option<String>, AppError> {
    Ok(conn
        .prepare_cached(
            "SELECT host FROM mail_connections WHERE account_id = ?1 AND protocol = 'imap'",
        )?
        .query_row([account_id], |row| row.get(0))
        .optional()?)
}

/// Whether `account_id` connects to an IMAP server whose folders represent
/// overlapping labels over a single underlying message store.
pub(super) fn account_uses_overlapping_label_folders(
    conn: &Connection,
    account_id: &str,
) -> Result<bool, AppError> {
    let backend = match Storage::account_backend_in(conn, account_id) {
        Ok(profile) => profile.backend,
        Err(error) if error.code == ErrorCode::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if backend != MailBackend::ImapSmtp {
        return Ok(false);
    }
    let host = imap_host_for_account(conn, account_id)?;
    Ok(host.is_some_and(|h| providers::for_imap_host(&h).uses_overlapping_label_folders()))
}

/// Whether `account_id` connects to an IMAP server whose `\All` / `\AllMail`
/// folder serves as the server-archive destination when no explicit Archive
/// folder is present (for example Gmail).
pub(super) fn account_uses_all_mail_for_archive(
    conn: &Connection,
    account_id: &str,
) -> Result<bool, AppError> {
    let backend = match Storage::account_backend_in(conn, account_id) {
        Ok(profile) => profile.backend,
        Err(error) if error.code == ErrorCode::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if backend != MailBackend::ImapSmtp {
        return Ok(false);
    }
    let host = imap_host_for_account(conn, account_id)?;
    Ok(host.is_some_and(|h| providers::for_imap_host(&h).uses_all_mail_for_archive()))
}

impl Storage {
    /// Resolves an account's active selectable server-archive target folder.
    ///
    /// Returns `Some((folder_id, is_all_mail))`:
    /// 1. First prefers an active selectable remote folder with `role = 'archive'`
    ///    (which already incorporates any user override in `account_folder_role_overrides`).
    /// 2. Otherwise, when the account's IMAP provider uses `\All` / `\AllMail` for
    ///    archiving (e.g. Gmail), returns the active selectable remote `\All` folder.
    /// 3. Returns `None` for backends without server move support (POP3, Local) or
    ///    when neither folder exists.
    pub(crate) fn resolve_server_archive_folder_in(
        conn: &Connection,
        account_id: &str,
    ) -> Result<Option<(String, bool)>, AppError> {
        let profile = match Storage::account_backend_in(conn, account_id) {
            Ok(profile) => profile,
            Err(error) if error.code == ErrorCode::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !profile.capabilities.supports_server_move {
            return Ok(None);
        }
        let archive_folder: Option<(String, String)> = conn
            .prepare_cached(
                "SELECT f.id, f.attributes
                 FROM folders f
                 JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                 WHERE f.account_id = ?1
                   AND f.origin = 'remote'
                   AND f.selectable = 1
                   AND f.move_retention = 0
                   AND f.role = 'archive'
                 ORDER BY f.id
                 LIMIT 1",
            )?
            .query_row([account_id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        if let Some((id, attrs)) = archive_folder {
            return Ok(Some((id, has_all_mail_attr(&attrs))));
        }
        if account_uses_all_mail_for_archive(conn, account_id)? {
            let all_mail_folder: Option<String> = conn
                .prepare_cached(&format!(
                    "SELECT f.id
                     FROM folders f
                     JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                     WHERE f.account_id = ?1
                       AND f.origin = 'remote'
                       AND f.selectable = 1
                       AND f.move_retention = 0
                       AND f.role = 'other'
                       AND {}
                     ORDER BY f.id
                     LIMIT 1",
                    all_mail_folder_sql!("f"),
                ))?
                .query_row([account_id], |row| row.get(0))
                .optional()?;
            if let Some(id) = all_mail_folder {
                return Ok(Some((id, true)));
            }
        }
        Ok(None)
    }

    /// Resolves an account's active selectable remote `INBOX` folder id.
    pub(crate) fn resolve_remote_inbox_folder_in(
        conn: &Connection,
        account_id: &str,
    ) -> Result<Option<String>, AppError> {
        conn.prepare_cached(
            "SELECT f.id
             FROM folders f
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             WHERE f.account_id = ?1
               AND f.origin = 'remote'
               AND f.selectable = 1
               AND f.move_retention = 0
               AND f.role = 'inbox'
             ORDER BY f.id
             LIMIT 1",
        )?
        .query_row([account_id], |row| row.get(0))
        .optional()
        .map_err(AppError::from)
    }
}

/// Validates a single folder display name segment for remote folder creation
/// or renaming. Rejects empty, overly long, or control-character names with
/// `folder.name`, and names containing the server hierarchy delimiter with
/// `folder.delimiter`.
pub(crate) fn validate_folder_segment_name(
    name: &str,
    delimiter: Option<&str>,
) -> Result<String, AppError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > MAX_REMOTE_FOLDER_NAME_CHARS
        || trimmed.chars().any(char::is_control)
    {
        return Err(AppError::validation("folder.name"));
    }
    if let Some(delim) = delimiter
        && !delim.is_empty()
        && trimmed.contains(delim)
    {
        return Err(AppError::validation("folder.delimiter"));
    }
    Ok(trimmed.to_owned())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FolderLocation {
    pub account_id: String,
    pub mailbox_source_id: String,
    pub origin: FolderOrigin,
    pub backend: MailBackend,
    pub role: FolderRole,
    pub selectable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RemoteFolderCreatePlan {
    pub account_id: String,
    pub mailbox_source_id: String,
    pub backend: MailBackend,
    pub display_name: String,
    pub parent_id: Option<String>,
    pub parent_remote_name: Option<String>,
    pub delimiter: Option<String>,
    pub all_remote_under_inbox_prefix: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RemoteFolderRenamePlan {
    pub account_id: String,
    pub mailbox_source_id: String,
    pub backend: MailBackend,
    pub folder_id: String,
    pub parent_id: Option<String>,
    pub current_remote_name: String,
    pub current_display_name: String,
    pub new_remote_name: String,
    pub new_display_name: String,
    pub delimiter: Option<String>,
    pub selectable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RemoteFolderDeleteNode {
    pub id: String,
    pub remote_name: String,
    pub selectable: bool,
    pub depth: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RemoteFolderDeletePlan {
    pub account_id: String,
    pub mailbox_source_id: String,
    pub backend: MailBackend,
    pub folder_id: String,
    pub strategy: DeleteFolderStrategy,
    /// Subtree ordered deepest-first (`depth DESC`) so IMAP leaf children are
    /// removed before their parent containers.
    pub subtree: Vec<RemoteFolderDeleteNode>,
    pub trash_folder_id: Option<String>,
    pub trash_remote_name: Option<String>,
    pub imap_host: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RemoteFolderEmptyPlan {
    pub account_id: String,
    pub mailbox_source_id: String,
    pub backend: MailBackend,
    pub folder_id: String,
    pub remote_name: String,
    pub role: FolderRole,
}

fn role_text(role: FolderRole) -> &'static str {
    match role {
        FolderRole::Inbox => "inbox",
        FolderRole::Sent => "sent",
        FolderRole::Drafts => "drafts",
        FolderRole::Archive => "archive",
        FolderRole::Junk => "junk",
        FolderRole::Trash => "trash",
        FolderRole::Other => "other",
    }
}

pub(super) fn role_from_text(text: &str) -> FolderRole {
    match text {
        "inbox" => FolderRole::Inbox,
        "sent" => FolderRole::Sent,
        "drafts" => FolderRole::Drafts,
        "archive" => FolderRole::Archive,
        "junk" => FolderRole::Junk,
        "trash" => FolderRole::Trash,
        _ => FolderRole::Other,
    }
}

impl Storage {
    /// Replaces an account's folder list with a fresh server listing.
    ///
    /// Folders keep their local id across syncs when the server name is
    /// unchanged. Returns `None` and writes nothing when the account is gone
    /// or now points at a different server than the listing came from.
    pub fn replace_folders(
        &mut self,
        account_id: &str,
        mailbox_source_id: &str,
        records: &[FolderRecord],
        synced_at: &str,
    ) -> Result<Option<super::moves::FolderMoveChanges>, AppError> {
        let tx = self.db.transaction()?;
        let current: Option<String> = tx
            .query_row(
                "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
                [account_id],
                |row| row.get(0),
            )
            .optional()?;
        if current.as_deref() != Some(mailbox_source_id) {
            return Ok(None);
        }

        let mut ids: HashMap<String, String> = {
            let mut query = tx.prepare(
                "SELECT remote_name, id FROM folders
                 WHERE account_id = ?1 AND mailbox_source_id = ?2 AND origin = 'remote'",
            )?;
            query
                .query_map([account_id, mailbox_source_id], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?
                .collect::<Result<_, _>>()?
        };
        for record in records {
            ids.entry(record.remote_name.clone())
                .or_insert_with(|| Uuid::new_v4().to_string());
        }

        super::bodies::retire_folder_blobs_where(
            &tx,
            "f.account_id = ?1 AND f.mailbox_source_id <> ?2 AND f.origin = 'remote'",
            params![account_id, mailbox_source_id],
            "replace_folders_source",
            synced_at,
        )?;
        tx.execute(
            "DELETE FROM folders WHERE account_id = ?1 AND mailbox_source_id <> ?2 AND origin = 'remote'",
            [account_id, mailbox_source_id],
        )?;
        // Resolve the complete set first. A target can disappear in the same
        // listing as its source, in either order.
        let listed: HashMap<_, _> = records
            .iter()
            .map(|r| (r.remote_name.as_str(), r))
            .collect();
        let stale: HashSet<_> = ids
            .iter()
            .filter(|(name, _)| !listed.contains_key(name.as_str()))
            .map(|(_, id)| id.as_str())
            .collect();
        let moves = super::moves::protect_folders(
            &tx,
            account_id,
            mailbox_source_id,
            &stale,
            &listed,
            synced_at,
        )?;
        for id in stale {
            super::bodies::retire_folder_blobs_where(
                &tx,
                "f.id = ?1",
                [id],
                "replace_folders_removed",
                synced_at,
            )?;
            tx.execute("DELETE FROM folders WHERE id=?1 AND origin='remote'", [id])?;
        }

        let mut upsert = tx.prepare(
            "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, parent_id, name, delimiter, role, detected_role, selectable, attributes, unread_count, total_count, uid_next, uid_validity, synced_at, origin)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, 'remote')
             ON CONFLICT (account_id, mailbox_source_id, remote_name) DO UPDATE SET
               parent_id = excluded.parent_id, name = excluded.name, delimiter = excluded.delimiter,
               role = excluded.role, detected_role = excluded.detected_role,
               selectable = excluded.selectable, attributes = excluded.attributes,
               unread_count = CASE WHEN ?16 THEN excluded.unread_count ELSE folders.unread_count END,
               total_count = CASE WHEN ?16 THEN excluded.total_count ELSE folders.total_count END,
               uid_next = CASE WHEN ?16 THEN excluded.uid_next ELSE folders.uid_next END,
               uid_validity = CASE WHEN ?16 THEN excluded.uid_validity ELSE folders.uid_validity END,
               synced_at = CASE WHEN ?16 THEN excluded.synced_at ELSE folders.synced_at END
             WHERE folders.origin = 'remote'",
        )?;
        for record in records {
            let status = record.status.filter(|_| record.selectable);
            upsert.execute(params![
                ids[&record.remote_name],
                account_id,
                mailbox_source_id,
                record.remote_name,
                record
                    .parent_remote_name
                    .as_ref()
                    .map(|parent| &ids[parent]),
                record.name,
                record.delimiter,
                role_text(record.role),
                record.selectable,
                encode(&record.attributes)?,
                status.map_or(0, |status| status.unseen),
                status.map_or(0, |status| status.messages),
                status.and_then(|status| status.uid_next),
                status.and_then(|status| status.uid_validity),
                // `synced_at` is the last successful counts observation. An
                // empty value marks LIST-only discoveries whose zero storage
                // defaults are not verified server counts. Existing versions
                // only stored selectable folders after STATUS had succeeded.
                if status.is_some() { synced_at } else { "" },
                status.is_some(),
            ])?;
        }
        drop(upsert);
        let backend = Storage::account_backend_in(&tx, account_id)
            .ok()
            .map(|row| row.backend);
        let imap_host = if backend == Some(MailBackend::ImapSmtp) {
            imap_host_for_account(&tx, account_id)?
        } else {
            None
        };
        recompute_effective_folder_roles(
            &tx,
            account_id,
            mailbox_source_id,
            backend,
            imap_host.as_deref(),
        )?;
        tx.commit()?;
        Ok(Some(moves))
    }

    /// Folders cached for the account's current server, in no particular order.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn mail_folders(&self, account_id: &str) -> Result<Vec<Folder>, AppError> {
        self.mail_folders_with_options(account_id, false)
    }

    /// Like [`Self::mail_folders`]; when `main_list_only` is true, Inbox
    /// `unread_count` excludes folded non-main-list messages.
    pub fn mail_folders_with_options(
        &self,
        account_id: &str,
        main_list_only: bool,
    ) -> Result<Vec<Folder>, AppError> {
        self.folder_counts(account_id, main_list_only, false)
    }

    pub(crate) fn badge_inboxes(
        &self,
        account_id: &str,
        main_list_only: bool,
    ) -> Result<Vec<Folder>, AppError> {
        self.folder_counts(account_id, main_list_only, true)
    }

    /// Returns the subset of `email_ids` that are still locally unread and
    /// effectively visible in a selectable Inbox folder (not deleted, not
    /// moved out of Inbox, not locally archived or snoozed, and not from a
    /// blocked sender).
    pub(crate) fn unread_inbox_email_ids(
        &self,
        email_ids: &[String],
    ) -> Result<HashSet<String>, AppError> {
        if email_ids.is_empty() {
            return Ok(HashSet::new());
        }
        let mut stmt = self.db.prepare_cached(&format!(
            "SELECT 1
             FROM messages m
             JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
             JOIN folders f ON f.id = COALESCE((SELECT v.target_folder_id FROM message_moves v WHERE v.message_id = m.id), m.folder_id)
                  AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
             WHERE m.id = ?1
               AND m.is_read = 0
               AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
               AND f.role = 'inbox'
               AND f.selectable = 1
               AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
               AND NOT {}
               AND NOT {}
               AND NOT {}
               AND NOT {}",
            archived_sql!(),
            snoozed_sql!(),
            set_aside_sql!(),
            blocked_sql!(),
        ))?;
        let mut remaining = HashSet::new();
        for id in email_ids {
            if stmt
                .query_row([id.as_str()], |_| Ok(()))
                .optional()?
                .is_some()
            {
                remaining.insert(id.clone());
            }
        }
        Ok(remaining)
    }

    pub(crate) fn has_remote_folders(
        &self,
        account_id: &str,
        mailbox_source_id: &str,
    ) -> Result<bool, AppError> {
        let exists: bool = self.db.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM folders
                WHERE account_id = ?1 AND mailbox_source_id = ?2 AND origin = 'remote'
            )",
            params![account_id, mailbox_source_id],
            |row| row.get(0),
        )?;
        Ok(exists)
    }

    fn folder_counts(
        &self,
        account_id: &str,
        main_list_only: bool,
        badge_only: bool,
    ) -> Result<Vec<Folder>, AppError> {
        let mut query = self.db.prepare_cached(
            "SELECT f.id, f.parent_id, f.name, f.role, f.selectable, f.unread_count, f.total_count,
             (f.selectable = 1 AND (f.origin = 'local' OR f.synced_at <> '')),
             a.mailbox_source_id,
             f.origin,
             f.remote_name,
             f.delimiter,
             f.attributes,
             EXISTS (
               SELECT 1 FROM account_folder_role_overrides o
               WHERE o.account_id = f.account_id
                 AND o.mailbox_source_id = f.mailbox_source_id
                 AND o.folder_id = f.id
             ),
             COALESCE(f.detected_role, f.role),
             fp.pinned_position,
             fp.pinned_alias,
             COALESCE(fp.hidden, 0),
             COALESCE(fp.sync_paused, 0),
             fp.sort_order,
             COALESCE(fp.keep_offline, 0)
             FROM folders f
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             LEFT JOIN folder_preferences fp ON fp.folder_id = f.id
             WHERE f.account_id = ?1 AND f.move_retention=0
               AND (NOT ?2 OR (f.role = 'inbox' AND f.selectable = 1 AND f.unread_count > 0
                    AND (f.origin = 'local' OR f.synced_at <> '')))",
        )?;
        let mut backend_host: Option<(Option<MailBackend>, bool, Option<String>)> = None;
        let mut raw_rows = query.query(params![account_id, badge_only])?;
        let mut rows: Vec<(Folder, String)> = Vec::new();
        while let Some(row) = raw_rows.next()? {
            let (backend, _supports_server_move, imap_host) = match &backend_host {
                Some((backend, supports_move, host)) => (*backend, *supports_move, host.as_deref()),
                None => {
                    let profile = self.account_backend(account_id).ok();
                    let backend = profile.map(|row| row.backend);
                    let supports_move =
                        profile.is_some_and(|row| row.capabilities.supports_server_move);
                    let host = if backend == Some(MailBackend::ImapSmtp) {
                        imap_host_for_account(&self.db, account_id)?
                    } else {
                        None
                    };
                    let (_, _, host_ref) = backend_host.insert((backend, supports_move, host));
                    (backend, supports_move, host_ref.as_deref())
                }
            };
            let role = role_from_text(&row.get::<_, String>(3)?);
            let selectable: bool = row.get(4)?;
            let origin = FolderOrigin::from_db_str(&row.get::<_, String>(9)?)
                .unwrap_or(FolderOrigin::Remote);
            let remote_name: String = row.get(10)?;
            let delimiter: Option<String> = row.get(11)?;
            let attributes_json: String = row.get(12)?;
            let all_mail = origin == FolderOrigin::Remote && has_all_mail_attr(&attributes_json);
            let role_overridden: bool = row.get(13)?;
            let detected_role = role_from_text(&row.get::<_, String>(14)?);
            let raw_pinned_position: Option<u32> = row.get(15)?;
            let raw_pinned_alias: Option<String> = row.get(16)?;
            let raw_hidden: bool = row.get(17)?;
            let raw_sync_paused: bool = row.get(18)?;
            let sort_order: Option<u32> = row.get(19)?;
            let raw_keep_offline: bool = row.get(20)?;
            let (no_inferiors, system_protected, virtual_summary, on_demand_sync) =
                compute_folder_flags(
                    backend,
                    origin,
                    role,
                    detected_role,
                    &remote_name,
                    delimiter.as_deref(),
                    &attributes_json,
                    imap_host,
                );
            let pinned_position = if selectable {
                raw_pinned_position
            } else {
                None
            };
            let pinned_alias = if pinned_position.is_some() {
                raw_pinned_alias
            } else {
                None
            };
            let hidden = role != FolderRole::Inbox && raw_hidden;
            let sync_paused = origin == FolderOrigin::Remote
                && selectable
                && role != FolderRole::Inbox
                && !on_demand_sync
                && raw_sync_paused;
            let keep_offline =
                origin == FolderOrigin::Remote && selectable && !on_demand_sync && raw_keep_offline;
            rows.push((
                Folder {
                    id: row.get(0)?,
                    account_id: account_id.to_owned(),
                    parent_id: row.get(1)?,
                    name: row.get(2)?,
                    role,
                    selectable,
                    unread_count: row.get(5)?,
                    total_count: row.get(6)?,
                    counts_known: row.get(7)?,
                    archived_count: 0,
                    archived_unread_count: 0,
                    snoozed_count: None,
                    snoozed_unread_count: None,
                    set_aside_count: None,
                    set_aside_unread_count: None,
                    origin,
                    no_inferiors,
                    system_protected,
                    virtual_summary,
                    all_mail,
                    server_archive_target: false,
                    on_demand_sync,
                    role_overridden,
                    pinned_position,
                    pinned_alias,
                    hidden,
                    sync_paused,
                    keep_offline,
                    sort_order,
                },
                row.get(8)?,
            ));
        }
        drop(raw_rows);
        drop(query);
        // Mark the single resolved server-archive target folder in memory (zero extra queries).
        if !badge_only
            && let Some((backend, supports_move, imap_host)) = &backend_host
            && *supports_move
        {
            let archive_id = rows
                .iter()
                .filter(|(f, _)| {
                    f.origin == FolderOrigin::Remote
                        && f.selectable
                        && f.role == FolderRole::Archive
                })
                .map(|(f, _)| f.id.as_str())
                .min()
                .map(str::to_owned);
            let target_id = archive_id.or_else(|| {
                let uses_all_mail = *backend == Some(MailBackend::ImapSmtp)
                    && imap_host
                        .as_deref()
                        .is_some_and(|h| providers::for_imap_host(h).uses_all_mail_for_archive());
                if uses_all_mail {
                    rows.iter()
                        .filter(|(f, _)| {
                            f.origin == FolderOrigin::Remote
                                && f.selectable
                                && f.role == FolderRole::Other
                                && f.all_mail
                        })
                        .map(|(f, _)| f.id.as_str())
                        .min()
                        .map(str::to_owned)
                } else {
                    None
                }
            });
            if let Some(target_id) = target_id
                && let Some((folder, _)) = rows.iter_mut().find(|(f, _)| f.id == target_id)
            {
                folder.server_archive_target = true;
            }
        }
        // All subsequent adjustments only subtract from the stored unread count.
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let has_archives = match rows.first() {
            Some((_, source_id)) => self
                .db
                .prepare_cached(
                    "SELECT EXISTS (SELECT 1 FROM message_archives WHERE account_id = ?1 AND mailbox_source_id = ?2)",
                )?
                .query_row(params![account_id, source_id], |row| row.get::<_, bool>(0))?,
            None => false,
        };
        let has_snoozes = match rows.first() {
            Some((_, source_id)) => self
                .db
                .prepare_cached(
                    "SELECT EXISTS (SELECT 1 FROM message_snoozes WHERE account_id = ?1 AND mailbox_source_id = ?2 AND snoozed_until IS NOT NULL)",
                )?
                .query_row(params![account_id, source_id], |row| row.get::<_, bool>(0))?,
            None => false,
        };
        let has_set_aside = match rows.first() {
            Some((_, source_id)) => self
                .db
                .prepare_cached(
                    "SELECT EXISTS (SELECT 1 FROM message_set_aside WHERE account_id = ?1 AND mailbox_source_id = ?2)",
                )?
                .query_row(params![account_id, source_id], |row| row.get::<_, bool>(0))?,
            None => false,
        };
        let has_blocked: bool = self
            .db
            .prepare_cached("SELECT EXISTS (SELECT 1 FROM sender_rules WHERE is_blocked = 1)")?
            .query_row([], |row| row.get(0))?;
        if !has_archives && !has_snoozes && !has_set_aside && !has_blocked && !main_list_only {
            return Ok(rows.into_iter().map(|(folder, _)| folder).collect());
        }
        let mut archived_counts = if has_archives {
            Some(self.db.prepare_cached(
                "SELECT COUNT(*), COALESCE(SUM(CASE WHEN is_read = 0 THEN 1 ELSE 0 END), 0) FROM (
                   SELECT m.is_read
                   FROM message_archives r
                   CROSS JOIN organization_objects obj ON obj.account_id=r.account_id
             AND obj.mailbox_source_id=r.mailbox_source_id AND obj.kind='gmail_message_id'
             AND obj.value=substr(r.archive_key,20)
         CROSS JOIN messages m ON m.id=obj.message_id
                   WHERE r.account_id = ?1 AND r.mailbox_source_id = ?2
                     AND r.archive_key GLOB 'p:gmail_message_id:*'
                     AND m.mailbox_source_id = r.mailbox_source_id
                     AND m.folder_id = ?3 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
                     AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                     AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)
                     AND NOT EXISTS (SELECT 1 FROM sender_rules sr WHERE sr.address = lower(m.from_address) AND sr.is_blocked = 1)
                   UNION ALL
                   SELECT m.is_read
                   FROM message_archives r
                   CROSS JOIN messages m ON m.id = substr(r.archive_key, 3)
                   WHERE r.account_id = ?1 AND r.mailbox_source_id = ?2
                     AND r.archive_key GLOB 'i:*'
                     AND m.account_id = r.account_id AND m.mailbox_source_id = r.mailbox_source_id
                     AND m.folder_id = ?3 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
                     AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                     AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)
                     AND NOT EXISTS (SELECT 1 FROM sender_rules sr WHERE sr.address = lower(m.from_address) AND sr.is_blocked = 1)
                 )",
            )?)
        } else {
            None
        };
        let mut snoozed_counts = if has_snoozes {
            Some(self.db.prepare_cached(
                "SELECT COUNT(*), COALESCE(SUM(CASE WHEN is_read = 0 THEN 1 ELSE 0 END), 0) FROM (
                   SELECT m.is_read
                   FROM message_snoozes s
                   CROSS JOIN organization_objects obj ON obj.account_id=s.account_id
             AND obj.mailbox_source_id=s.mailbox_source_id AND obj.kind='gmail_message_id'
             AND obj.value=substr(s.archive_key,20)
         CROSS JOIN messages m ON m.id=obj.message_id
                   WHERE s.account_id = ?1 AND s.mailbox_source_id = ?2
                     AND s.snoozed_until IS NOT NULL
                     AND s.archive_key GLOB 'p:gmail_message_id:*'
                     AND m.mailbox_source_id = s.mailbox_source_id
                     AND m.folder_id = ?3 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
                     AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                     AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)
                     AND NOT EXISTS (SELECT 1 FROM sender_rules sr WHERE sr.address = lower(m.from_address) AND sr.is_blocked = 1)
                   UNION ALL
                   SELECT m.is_read
                   FROM message_snoozes s
                   CROSS JOIN messages m ON m.id = substr(s.archive_key, 3)
                   WHERE s.account_id = ?1 AND s.mailbox_source_id = ?2
                     AND s.snoozed_until IS NOT NULL
                     AND s.archive_key GLOB 'i:*'
                     AND m.account_id = s.account_id AND m.mailbox_source_id = s.mailbox_source_id
                     AND m.folder_id = ?3 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
                     AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                     AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)
                     AND NOT EXISTS (SELECT 1 FROM sender_rules sr WHERE sr.address = lower(m.from_address) AND sr.is_blocked = 1)
                 )",
            )?)
        } else {
            None
        };
        let mut set_aside_counts = if has_set_aside {
            Some(self.db.prepare_cached(
                "SELECT COUNT(*), COALESCE(SUM(CASE WHEN is_read = 0 THEN 1 ELSE 0 END), 0) FROM (
                   SELECT m.is_read
                   FROM message_set_aside sa
                   CROSS JOIN organization_objects obj ON obj.account_id=sa.account_id
             AND obj.mailbox_source_id=sa.mailbox_source_id AND obj.kind='gmail_message_id'
             AND obj.value=substr(sa.archive_key,20)
         CROSS JOIN messages m ON m.id=obj.message_id
                   WHERE sa.account_id = ?1 AND sa.mailbox_source_id = ?2
                     AND sa.archive_key GLOB 'p:gmail_message_id:*'
                     AND m.mailbox_source_id = sa.mailbox_source_id
                     AND m.folder_id = ?3 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
                     AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                     AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)
                     AND NOT EXISTS (SELECT 1 FROM sender_rules sr WHERE sr.address = lower(m.from_address) AND sr.is_blocked = 1)
                   UNION ALL
                   SELECT m.is_read
                   FROM message_set_aside sa
                   CROSS JOIN messages m ON m.id = substr(sa.archive_key, 3)
                   WHERE sa.account_id = ?1 AND sa.mailbox_source_id = ?2
                     AND sa.archive_key GLOB 'i:*'
                     AND m.account_id = sa.account_id AND m.mailbox_source_id = sa.mailbox_source_id
                     AND m.folder_id = ?3 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
                     AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                     AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)
                     AND NOT EXISTS (SELECT 1 FROM sender_rules sr WHERE sr.address = lower(m.from_address) AND sr.is_blocked = 1)
                 )",
            )?)
        } else {
            None
        };
        let has_moves: bool = self
            .db
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM message_moves)")?
            .query_row([], |row| row.get(0))?;
        let has_deletions: bool = self
            .db
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM message_deletions)")?
            .query_row([], |row| row.get(0))?;
        let del_guard = if has_deletions {
            " AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)"
        } else {
            ""
        };
        let move_guard = if has_moves {
            " AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)"
        } else {
            ""
        };
        let mut blocked_unread_stationary_stmt = if has_blocked {
            Some(self.db.prepare_cached(&format!(
                "SELECT COUNT(*)
                 FROM sender_rules sr
                 CROSS JOIN messages m INDEXED BY messages_unread_by_sender
                   ON m.folder_id = ?3 AND lower(m.from_address) = +sr.address
                 WHERE sr.is_blocked = 1
                   AND m.account_id = ?1 AND m.mailbox_source_id = ?2
                   AND m.is_read = 0 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions){del_guard}{move_guard}"
            ))?)
        } else {
            None
        };
        let mut blocked_unread_moving_stmt = if has_blocked && has_moves {
            Some(self.db.prepare_cached(&format!(
                "SELECT COUNT(*)
                 FROM message_moves mv INDEXED BY message_moves_target
                 CROSS JOIN messages m ON m.id = mv.message_id
                 WHERE mv.target_folder_id = ?3
                   AND m.account_id = ?1 AND m.mailbox_source_id = ?2
                   AND m.is_read = 0 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions){del_guard}
                   AND EXISTS (SELECT 1 FROM sender_rules sr WHERE sr.address = lower(m.from_address) AND sr.is_blocked = 1)"
            ))?)
        } else {
            None
        };
        let code_cutoff = main_list_only.then(verification_code_cutoff);
        let (mut folded_unread_stationary_stmt, mut folded_unread_moving_stmt) = if main_list_only {
            let cat_plan = super::messages::CategoryQueryPlan::load(&self.db)?;
            let in_main = cat_plan.in_main_list_sql("m", "f");
            let mut extra_guards = String::new();
            if has_archives {
                extra_guards.push_str(&format!(" AND NOT {}", archived_sql!()));
            }
            if has_snoozes {
                extra_guards.push_str(&format!(" AND NOT {}", snoozed_sql!()));
            }
            if has_set_aside {
                extra_guards.push_str(&format!(" AND NOT {}", set_aside_sql!()));
            }
            if has_blocked {
                extra_guards.push_str(&format!(" AND NOT {}", blocked_sql!()));
            }
            let stationary = self.db.prepare_cached(&format!(
                "SELECT COUNT(*)
                 FROM messages m INDEXED BY messages_unread_by_sender
                 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
                 WHERE m.account_id = ?1 AND m.mailbox_source_id = ?2
                   AND m.folder_id = ?3 AND m.is_read = 0 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
                   AND f.selectable = 1 AND f.role = 'inbox'{del_guard}{move_guard}{extra_guards}
                   AND NOT {in_main}"
            ))?;
            let moving = if has_moves {
                Some(self.db.prepare_cached(&format!(
                    "SELECT COUNT(*)
                     FROM message_moves mv INDEXED BY message_moves_target
                     CROSS JOIN messages m ON m.id = mv.message_id
                     JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                     JOIN folders f ON f.id = mv.target_folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
                     WHERE mv.target_folder_id = ?3
                       AND m.account_id = ?1 AND m.mailbox_source_id = ?2
                       AND m.is_read = 0 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
                       AND f.selectable = 1 AND f.role = 'inbox'{del_guard}{extra_guards}
                       AND NOT {in_main}"
                ))?)
            } else {
                None
            };
            (Some(stationary), moving)
        } else {
            (None, None)
        };
        let mut folders = Vec::with_capacity(rows.len());
        for (mut folder, source_id) in rows {
            if folder.role == FolderRole::Inbox {
                if let Some(stmt) = archived_counts.as_mut() {
                    let (archived_count, archived_unread): (u32, u32) = stmt
                        .query_row(params![account_id, source_id, folder.id], |row| {
                            Ok((row.get(0)?, row.get(1)?))
                        })?;
                    folder.archived_count = archived_count;
                    folder.archived_unread_count = archived_unread;
                    folder.unread_count = folder.unread_count.saturating_sub(archived_unread);
                }
                if let Some(stmt) = snoozed_counts.as_mut() {
                    let (snoozed_count, snoozed_unread): (u32, u32) = stmt
                        .query_row(params![account_id, source_id, folder.id], |row| {
                            Ok((row.get(0)?, row.get(1)?))
                        })?;
                    folder.snoozed_count = (snoozed_count > 0).then_some(snoozed_count);
                    folder.snoozed_unread_count = (snoozed_unread > 0).then_some(snoozed_unread);
                    folder.unread_count = folder.unread_count.saturating_sub(snoozed_unread);
                }
                if let Some(stmt) = set_aside_counts.as_mut() {
                    let (set_aside_count, set_aside_unread): (u32, u32) = stmt
                        .query_row(params![account_id, source_id, folder.id], |row| {
                            Ok((row.get(0)?, row.get(1)?))
                        })?;
                    folder.set_aside_count = (set_aside_count > 0).then_some(set_aside_count);
                    folder.set_aside_unread_count =
                        (set_aside_unread > 0).then_some(set_aside_unread);
                    folder.unread_count = folder.unread_count.saturating_sub(set_aside_unread);
                }
            }
            if matches!(
                folder.role,
                FolderRole::Inbox | FolderRole::Archive | FolderRole::Other
            ) && let Some(stmt) = blocked_unread_stationary_stmt.as_mut()
            {
                let mut blocked_unread: u32 =
                    stmt.query_row(params![account_id, source_id, folder.id], |row| row.get(0))?;
                if let Some(mstmt) = blocked_unread_moving_stmt.as_mut() {
                    let moving: u32 = mstmt
                        .query_row(params![account_id, source_id, folder.id], |row| row.get(0))?;
                    blocked_unread = blocked_unread.saturating_add(moving);
                }
                folder.unread_count = folder.unread_count.saturating_sub(blocked_unread);
            }
            if folder.role == FolderRole::Inbox
                && let (Some(stmt), Some(cutoff)) =
                    (folded_unread_stationary_stmt.as_mut(), &code_cutoff)
            {
                let mut folded_unread: u32 = stmt
                    .query_row(params![account_id, source_id, folder.id, cutoff], |row| {
                        row.get(0)
                    })?;
                if let Some(mstmt) = folded_unread_moving_stmt.as_mut() {
                    let moving: u32 = mstmt
                        .query_row(params![account_id, source_id, folder.id, cutoff], |row| {
                            row.get(0)
                        })?;
                    folded_unread = folded_unread.saturating_add(moving);
                }
                folder.unread_count = folder.unread_count.saturating_sub(folded_unread);
            }
            folders.push(folder);
        }
        Ok(folders)
    }

    /// Resolves the owning account, backend, origin, role, and selectability of
    /// a folder in the account's current mailbox source.
    pub(crate) fn folder_location(&self, folder_id: &str) -> Result<FolderLocation, AppError> {
        let row: Option<(String, String, String, String, bool)> = self
            .db
            .query_row(
                "SELECT f.account_id, f.mailbox_source_id, f.origin, f.role, f.selectable
                 FROM folders f
                 JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                 WHERE f.id = ?1 AND f.move_retention=0",
                [folder_id],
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
            .optional()?;
        let Some((account_id, mailbox_source_id, origin_str, role_str, selectable)) = row else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        let backend = self.account_backend(&account_id)?.backend;
        Ok(FolderLocation {
            account_id,
            mailbox_source_id,
            origin: FolderOrigin::from_db_str(&origin_str).unwrap_or(FolderOrigin::Remote),
            backend,
            role: role_from_text(&role_str),
            selectable,
        })
    }

    /// Validates a remote folder creation request against cached folder state
    /// before touching the server.
    pub(crate) fn prepare_remote_folder_create(
        &self,
        account_id: &str,
        name: &str,
        parent_id: Option<&str>,
    ) -> Result<RemoteFolderCreatePlan, AppError> {
        let account_backend = self.account_backend(account_id)?;
        let backend = account_backend.backend;
        if !matches!(
            backend,
            MailBackend::ImapSmtp | MailBackend::Ews | MailBackend::Graph
        ) || !account_backend.capabilities.supports_server_move
        {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let mailbox_source_id: String = self
            .db
            .query_row(
                "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
                [account_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let imap_host = if backend == MailBackend::ImapSmtp {
            imap_host_for_account(&self.db, account_id)?
        } else {
            None
        };
        let compat = providers::for_imap_host(imap_host.as_deref().unwrap_or(""));

        let (parent_remote_name, delimiter, all_remote_under_inbox_prefix) =
            if let Some(pid) = parent_id {
                let parent: Option<(String, Option<String>, String, String, String)> = self
                .db
                .query_row(
                    "SELECT remote_name, delimiter, role, COALESCE(detected_role, role), attributes
                         FROM folders
                         WHERE id = ?1 AND account_id = ?2 AND mailbox_source_id = ?3
                           AND origin = 'remote'",
                    params![pid, account_id, mailbox_source_id],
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
                .optional()?;
                let Some((remote_name, delim, role_str, detected_role_str, attrs)) = parent else {
                    return Err(AppError::new(ErrorCode::NotFound));
                };
                let depth = folder_depth(&self.db, pid)?;
                if depth + 1 >= MAX_REMOTE_FOLDER_DEPTH {
                    return Err(AppError::validation("folder.name"));
                }
                let role = role_from_text(&role_str);
                let detected_role = role_from_text(&detected_role_str);
                let (no_inferiors, _, _, _) = compute_folder_flags(
                    Some(backend),
                    FolderOrigin::Remote,
                    role,
                    detected_role,
                    &remote_name,
                    delim.as_deref(),
                    &attrs,
                    imap_host.as_deref(),
                );
                if no_inferiors {
                    return Err(AppError::new(ErrorCode::Unsupported));
                }
                (Some(remote_name), delim, false)
            } else {
                let delim: Option<String> = if backend == MailBackend::ImapSmtp {
                    self.db
                        .query_row(
                            "SELECT delimiter FROM folders
                             WHERE account_id = ?1 AND mailbox_source_id = ?2
                               AND origin = 'remote' AND delimiter IS NOT NULL
                             LIMIT 1",
                            params![account_id, mailbox_source_id],
                            |row| row.get(0),
                        )
                        .optional()?
                        .flatten()
                } else {
                    None
                };
                let under_inbox = if backend == MailBackend::ImapSmtp
                    && let Some(ref d) = delim
                {
                    let mut stmt = self.db.prepare(
                        "SELECT remote_name FROM folders
                         WHERE account_id = ?1 AND mailbox_source_id = ?2
                           AND origin = 'remote' AND UPPER(remote_name) <> 'INBOX'",
                    )?;
                    let names: Vec<String> = stmt
                        .query_map(params![account_id, mailbox_source_id], |row| row.get(0))?
                        .collect::<Result<_, _>>()?;
                    let prefix_lower = format!("inbox{}", d.to_ascii_lowercase());
                    !names.is_empty()
                        && names
                            .iter()
                            .all(|n| n.to_ascii_lowercase().starts_with(&prefix_lower))
                } else {
                    false
                };
                (None, delim, under_inbox)
            };

        let check_delim = if backend == MailBackend::ImapSmtp {
            delimiter.as_deref()
        } else {
            None
        };
        let display_name = validate_folder_segment_name(name, check_delim)?;

        if parent_id.is_none() && backend == MailBackend::ImapSmtp {
            if display_name.eq_ignore_ascii_case("INBOX") {
                return Err(AppError::new(ErrorCode::FolderAlreadyExists));
            }
            if compat.is_protected_namespace_folder(&display_name) {
                return Err(AppError::new(ErrorCode::Unsupported));
            }
        }

        let duplicate: bool = self.db.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM folders
                WHERE account_id = ?1 AND mailbox_source_id = ?2 AND origin = 'remote'
                  AND COALESCE(parent_id, '') = COALESCE(?3, '')
                  AND name = ?4 COLLATE NOCASE
            )",
            params![account_id, mailbox_source_id, parent_id, display_name],
            |row| row.get(0),
        )?;
        if duplicate {
            return Err(AppError::new(ErrorCode::FolderAlreadyExists));
        }

        Ok(RemoteFolderCreatePlan {
            account_id: account_id.to_owned(),
            mailbox_source_id,
            backend,
            display_name,
            parent_id: parent_id.map(str::to_owned),
            parent_remote_name,
            delimiter,
            all_remote_under_inbox_prefix,
        })
    }

    /// Commits a newly created remote folder into local storage after the
    /// server has confirmed `CREATE` / `CreateFolder`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn commit_created_remote_folder(
        &mut self,
        account_id: &str,
        mailbox_source_id: &str,
        parent_id: Option<&str>,
        remote_name: &str,
        display_name: &str,
        delimiter: Option<&str>,
        backend: MailBackend,
    ) -> Result<Folder, AppError> {
        let imap_host = if backend == MailBackend::ImapSmtp {
            imap_host_for_account(&self.db, account_id)?
        } else {
            None
        };
        let tx = self.db.transaction()?;
        let current_source: Option<String> = tx
            .query_row(
                "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
                [account_id],
                |row| row.get(0),
            )
            .optional()?;
        if current_source.as_deref() != Some(mailbox_source_id) {
            return Err(AppError::new(ErrorCode::NotFound));
        }

        // A concurrent LIST sync may already have inserted this remote folder.
        let existing_id: Option<String> = tx
            .query_row(
                "SELECT id FROM folders
                 WHERE account_id = ?1 AND mailbox_source_id = ?2
                   AND remote_name = ?3 AND origin = 'remote'",
                params![account_id, mailbox_source_id, remote_name],
                |row| row.get(0),
            )
            .optional()?;
        let folder_id = if let Some(id) = existing_id {
            id
        } else {
            let resolved_parent: Option<String> = if let Some(pid) = parent_id {
                Some(pid.to_owned())
            } else if backend == MailBackend::ImapSmtp
                && let Some(d) = delimiter
                && remote_name
                    .to_ascii_lowercase()
                    .starts_with(&format!("inbox{}", d.to_ascii_lowercase()))
            {
                tx.query_row(
                    "SELECT id FROM folders
                     WHERE account_id = ?1 AND mailbox_source_id = ?2
                       AND origin = 'remote' AND UPPER(remote_name) = 'INBOX'
                     LIMIT 1",
                    params![account_id, mailbox_source_id],
                    |row| row.get(0),
                )
                .optional()?
            } else {
                None
            };
            let id = Uuid::new_v4().to_string();
            let timestamp = now();
            tx.execute(
                "INSERT INTO folders (
                    id, account_id, mailbox_source_id, remote_name, parent_id, name,
                    delimiter, role, detected_role, selectable, attributes, unread_count, total_count,
                    uid_next, uid_validity, synced_at, origin
                 )
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'other', 'other', 1, '[]', 0, 0, NULL, NULL, ?8, 'remote')",
                params![
                    id,
                    account_id,
                    mailbox_source_id,
                    remote_name,
                    resolved_parent,
                    display_name,
                    delimiter,
                    timestamp,
                ],
            )?;
            if matches!(backend, MailBackend::Ews | MailBackend::Graph) {
                tx.execute(
                    "INSERT OR IGNORE INTO folder_seq (folder_id, generation, highest_uid)
                     VALUES (?1, ?2, 0)",
                    params![id, PROXY_GENERATION.get()],
                )?;
            }
            id
        };
        let folder = read_remote_folder(&tx, &folder_id, backend, imap_host.as_deref())?;
        tx.commit()?;
        Ok(folder)
    }

    /// Validates a remote folder rename against cached folder state and
    /// computes the target server mailbox path.
    pub(crate) fn prepare_remote_folder_rename(
        &self,
        folder_id: &str,
        new_name: &str,
    ) -> Result<RemoteFolderRenamePlan, AppError> {
        struct RenameFolderRow {
            account_id: String,
            mailbox_source_id: String,
            parent_id: Option<String>,
            current_remote_name: String,
            current_display_name: String,
            stored_delimiter: Option<String>,
            role_str: String,
            detected_role_str: String,
            attributes_json: String,
            selectable: bool,
        }
        let row: Option<RenameFolderRow> = self
            .db
            .query_row(
                "SELECT f.account_id, f.mailbox_source_id, f.parent_id, f.remote_name, f.name,
                        f.delimiter, f.role, COALESCE(f.detected_role, f.role), f.attributes,
                        f.selectable
                 FROM folders f
                 JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                 WHERE f.id = ?1 AND f.origin = 'remote'",
                [folder_id],
                |row| {
                    Ok(RenameFolderRow {
                        account_id: row.get(0)?,
                        mailbox_source_id: row.get(1)?,
                        parent_id: row.get(2)?,
                        current_remote_name: row.get(3)?,
                        current_display_name: row.get(4)?,
                        stored_delimiter: row.get(5)?,
                        role_str: row.get(6)?,
                        detected_role_str: row.get(7)?,
                        attributes_json: row.get(8)?,
                        selectable: row.get(9)?,
                    })
                },
            )
            .optional()?;
        let Some(RenameFolderRow {
            account_id,
            mailbox_source_id,
            parent_id,
            current_remote_name,
            current_display_name,
            stored_delimiter,
            role_str,
            detected_role_str,
            attributes_json,
            selectable,
        }) = row
        else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        let account_backend = self.account_backend(&account_id)?;
        let backend = account_backend.backend;
        if !matches!(
            backend,
            MailBackend::ImapSmtp | MailBackend::Ews | MailBackend::Graph
        ) || !account_backend.capabilities.supports_server_move
        {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let role = role_from_text(&role_str);
        let detected_role = role_from_text(&detected_role_str);
        let imap_host = if backend == MailBackend::ImapSmtp {
            imap_host_for_account(&self.db, &account_id)?
        } else {
            None
        };
        let compat = providers::for_imap_host(imap_host.as_deref().unwrap_or(""));
        let (_, system_protected, _, _) = compute_folder_flags(
            Some(backend),
            FolderOrigin::Remote,
            role,
            detected_role,
            &current_remote_name,
            stored_delimiter.as_deref(),
            &attributes_json,
            imap_host.as_deref(),
        );
        if role != FolderRole::Other || system_protected {
            return Err(AppError::new(ErrorCode::Unsupported));
        }

        let effective_delimiter = if backend == MailBackend::ImapSmtp {
            if stored_delimiter.is_some() {
                stored_delimiter
            } else {
                self.db
                    .query_row(
                        "SELECT delimiter FROM folders
                         WHERE account_id = ?1 AND mailbox_source_id = ?2
                           AND origin = 'remote' AND delimiter IS NOT NULL
                         LIMIT 1",
                        params![account_id, mailbox_source_id],
                        |row| row.get(0),
                    )
                    .optional()?
                    .flatten()
            }
        } else {
            None
        };

        let new_display_name =
            validate_folder_segment_name(new_name, effective_delimiter.as_deref())?;

        let duplicate: bool = self.db.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM folders
                WHERE account_id = ?1 AND mailbox_source_id = ?2 AND origin = 'remote'
                  AND COALESCE(parent_id, '') = COALESCE(?3, '')
                  AND name = ?4 COLLATE NOCASE
                  AND id <> ?5
            )",
            params![
                account_id,
                mailbox_source_id,
                parent_id,
                new_display_name,
                folder_id,
            ],
            |row| row.get(0),
        )?;
        if duplicate {
            return Err(AppError::new(ErrorCode::FolderAlreadyExists));
        }

        let new_remote_name = match backend {
            MailBackend::Ews | MailBackend::Graph => current_remote_name.clone(),
            MailBackend::ImapSmtp => {
                let encoded_segment = crate::imap::utf7::encode(&new_display_name);
                let candidate = match effective_delimiter.as_deref() {
                    Some(d) if !d.is_empty() => match current_remote_name.rfind(d) {
                        Some(idx) => {
                            format!("{}{d}{encoded_segment}", &current_remote_name[..idx])
                        }
                        None => encoded_segment,
                    },
                    _ => encoded_segment,
                };
                if candidate.eq_ignore_ascii_case("INBOX") {
                    return Err(AppError::new(ErrorCode::FolderAlreadyExists));
                }
                if compat.is_protected_namespace_folder(&candidate) {
                    return Err(AppError::new(ErrorCode::Unsupported));
                }
                let path_clash: bool = self.db.query_row(
                    "SELECT EXISTS(
                        SELECT 1 FROM folders
                        WHERE account_id = ?1 AND mailbox_source_id = ?2 AND origin = 'remote'
                          AND remote_name = ?3 AND id <> ?4
                    )",
                    params![account_id, mailbox_source_id, candidate, folder_id],
                    |row| row.get(0),
                )?;
                if path_clash {
                    return Err(AppError::new(ErrorCode::FolderAlreadyExists));
                }
                candidate
            }
            _ => return Err(AppError::new(ErrorCode::Unsupported)),
        };

        let subtree = remote_subtree_ids(&self.db, folder_id)?;
        ensure_no_active_folder_work(&self.db, &subtree)?;

        Ok(RemoteFolderRenamePlan {
            account_id,
            mailbox_source_id,
            backend,
            folder_id: folder_id.to_owned(),
            parent_id,
            current_remote_name,
            current_display_name,
            new_remote_name,
            new_display_name,
            delimiter: effective_delimiter,
            selectable,
        })
    }

    /// Commits a server-confirmed remote folder rename in place, preserving
    /// `folders.id` and rewriting descendant IMAP `remote_name` prefixes.
    pub(crate) fn commit_renamed_remote_folder(
        &mut self,
        plan: &RemoteFolderRenamePlan,
        observed_uid_validity: Option<u32>,
    ) -> Result<Folder, AppError> {
        let imap_host = if plan.backend == MailBackend::ImapSmtp {
            imap_host_for_account(&self.db, &plan.account_id)?
        } else {
            None
        };
        let tx = self.db.transaction()?;
        let current_source: Option<String> = tx
            .query_row(
                "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
                [&plan.account_id],
                |row| row.get(0),
            )
            .optional()?;
        if current_source.as_deref() != Some(plan.mailbox_source_id.as_str()) {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let changed = tx.execute(
            "UPDATE folders SET name = ?2, remote_name = ?3
             WHERE id = ?1 AND account_id = ?4 AND mailbox_source_id = ?5 AND origin = 'remote'",
            params![
                plan.folder_id,
                plan.new_display_name,
                plan.new_remote_name,
                plan.account_id,
                plan.mailbox_source_id,
            ],
        )?;
        if changed != 1 {
            return Err(AppError::new(ErrorCode::NotFound));
        }

        if plan.backend == MailBackend::ImapSmtp
            && plan.current_remote_name != plan.new_remote_name
            && let Some(ref d) = plan.delimiter
            && !d.is_empty()
        {
            let old_prefix = format!("{}{d}", plan.current_remote_name);
            let new_prefix = format!("{}{d}", plan.new_remote_name);
            let descendants: Vec<(String, String)> = {
                let mut stmt = tx.prepare(
                    "SELECT id, remote_name FROM folders
                     WHERE account_id = ?1 AND mailbox_source_id = ?2
                       AND origin = 'remote' AND id <> ?3",
                )?;
                stmt.query_map(
                    params![plan.account_id, plan.mailbox_source_id, plan.folder_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?
                .collect::<Result<_, _>>()?
            };
            let mut update = tx.prepare("UPDATE folders SET remote_name = ?2 WHERE id = ?1")?;
            for (child_id, child_remote) in descendants {
                if let Some(rest) = child_remote.strip_prefix(&old_prefix) {
                    let updated_remote = format!("{new_prefix}{rest}");
                    update.execute(params![child_id, updated_remote])?;
                }
            }
        }

        if let Some(new_uv) = observed_uid_validity {
            let stored_uv: Option<u32> = tx
                .query_row(
                    "SELECT uid_validity FROM folder_sync_cursors WHERE folder_id = ?1",
                    [&plan.folder_id],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(old_uv) = stored_uv
                && old_uv != new_uv
            {
                let timestamp = now();
                super::search_index::remove_folder(&tx, &plan.folder_id)?;
                tx.execute(
                    "UPDATE messages SET remote_state = 'stale', updated_at = ?1
                     WHERE folder_id = ?2 AND remote_state = 'present' AND sync_link_state <> 'local_only'",
                    params![timestamp, plan.folder_id],
                )?;
                tx.execute(
                    "UPDATE folder_sync_cursors
                     SET uid_validity = ?1, window_capped = 0, backfill_done = 0,
                         history_complete = 0, highest_uid = 0,
                         history_target_date = NULL, history_covered_since = NULL,
                         history_cursor_before = NULL, history_fetched = 0,
                         history_total = NULL, history_state = 'idle',
                         history_failure_code = NULL, updated_at = ?2
                     WHERE folder_id = ?3",
                    params![new_uv, timestamp, plan.folder_id],
                )?;
                tx.execute(
                    "UPDATE folders SET uid_validity = ?1 WHERE id = ?2",
                    params![new_uv, plan.folder_id],
                )?;
            }
        }

        let folder = read_remote_folder(&tx, &plan.folder_id, plan.backend, imap_host.as_deref())?;
        tx.commit()?;
        Ok(folder)
    }

    /// Prepares a remote folder subtree deletion plan (deepest children first).
    pub(crate) fn prepare_remote_folder_delete(
        &self,
        folder_id: &str,
        strategy: DeleteFolderStrategy,
    ) -> Result<RemoteFolderDeletePlan, AppError> {
        let root: Option<(String, String)> = self
            .db
            .query_row(
                "SELECT f.account_id, f.mailbox_source_id
                 FROM folders f
                 JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                 WHERE f.id = ?1 AND f.origin = 'remote'",
                [folder_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((account_id, mailbox_source_id)) = root else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        let account_backend = self.account_backend(&account_id)?;
        let backend = account_backend.backend;
        if !matches!(
            backend,
            MailBackend::ImapSmtp | MailBackend::Ews | MailBackend::Graph
        ) || !account_backend.capabilities.supports_server_move
        {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let imap_host = if backend == MailBackend::ImapSmtp {
            imap_host_for_account(&self.db, &account_id)?
        } else {
            None
        };
        let compat = providers::for_imap_host(imap_host.as_deref().unwrap_or(""));

        struct DeleteNodeRow {
            id: String,
            remote_name: String,
            role_str: String,
            detected_role_str: String,
            delimiter: Option<String>,
            attributes_json: String,
            selectable: bool,
            depth: u32,
        }
        let raw_nodes: Vec<DeleteNodeRow> = {
            let mut stmt = self.db.prepare(
                "WITH RECURSIVE sub(id, depth) AS (
                    SELECT ?1, 0
                    UNION ALL
                    SELECT f.id, sub.depth + 1
                    FROM folders f
                    JOIN sub ON f.parent_id = sub.id
                    WHERE f.account_id = ?2 AND f.mailbox_source_id = ?3
                      AND f.origin = 'remote' AND sub.depth < ?4
                 )
                 SELECT f.id, f.remote_name, f.role, COALESCE(f.detected_role, f.role),
                        f.delimiter, f.attributes, f.selectable, sub.depth
                 FROM sub JOIN folders f ON f.id = sub.id
                 ORDER BY sub.depth DESC, f.id ASC",
            )?;
            stmt.query_map(
                params![
                    folder_id,
                    account_id,
                    mailbox_source_id,
                    MAX_REMOTE_FOLDER_DEPTH,
                ],
                |row| {
                    Ok(DeleteNodeRow {
                        id: row.get(0)?,
                        remote_name: row.get(1)?,
                        role_str: row.get(2)?,
                        detected_role_str: row.get(3)?,
                        delimiter: row.get(4)?,
                        attributes_json: row.get(5)?,
                        selectable: row.get(6)?,
                        depth: row.get(7)?,
                    })
                },
            )?
            .collect::<Result<_, _>>()?
        };
        if raw_nodes.is_empty() {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let mut subtree = Vec::with_capacity(raw_nodes.len());
        let mut subtree_ids = Vec::with_capacity(raw_nodes.len());
        for node in raw_nodes {
            let role = role_from_text(&node.role_str);
            let detected_role = role_from_text(&node.detected_role_str);
            let (_, system_protected, _, _) = compute_folder_flags(
                Some(backend),
                FolderOrigin::Remote,
                role,
                detected_role,
                &node.remote_name,
                node.delimiter.as_deref(),
                &node.attributes_json,
                imap_host.as_deref(),
            );
            if role != FolderRole::Other || system_protected {
                return Err(AppError::new(ErrorCode::Unsupported));
            }
            subtree_ids.push(node.id.clone());
            subtree.push(RemoteFolderDeleteNode {
                id: node.id,
                remote_name: node.remote_name,
                selectable: node.selectable,
                depth: node.depth,
            });
        }
        ensure_no_active_folder_work(&self.db, &subtree_ids)?;

        let trash: Option<(String, String)> = match strategy {
            DeleteFolderStrategy::MoveToTrash => self
                .db
                .query_row(
                    "SELECT id, remote_name FROM folders
                     WHERE account_id = ?1 AND mailbox_source_id = ?2
                       AND origin = 'remote' AND role = 'trash' AND selectable = 1
                     LIMIT 1",
                    params![account_id, mailbox_source_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?,
            DeleteFolderStrategy::Permanent => None,
        };
        if strategy == DeleteFolderStrategy::MoveToTrash
            && ((backend == MailBackend::ImapSmtp && !compat.folder_delete_preserves_messages())
                || backend == MailBackend::Graph)
            && trash.is_none()
        {
            return Err(AppError::new(ErrorCode::FolderUnavailable));
        }
        let (trash_folder_id, trash_remote_name) = match trash {
            Some((id, remote_name)) => (Some(id), Some(remote_name)),
            None => (None, None),
        };

        Ok(RemoteFolderDeletePlan {
            account_id,
            mailbox_source_id,
            backend,
            folder_id: folder_id.to_owned(),
            strategy,
            subtree,
            trash_folder_id,
            trash_remote_name,
            imap_host,
        })
    }

    /// Durably removes a deleted remote folder subtree from local storage and
    /// retires its cached body blobs.
    pub(crate) fn commit_deleted_remote_folder_subtree(
        &mut self,
        plan: &RemoteFolderDeletePlan,
        moved_messages: u32,
    ) -> Result<FolderDeletion, AppError> {
        let timestamp = now();
        super::migrations::with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction()?;
            let current_source: Option<String> = tx
                .query_row(
                    "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
                    [&plan.account_id],
                    |row| row.get(0),
                )
                .optional()?;
            if current_source.as_deref() != Some(plan.mailbox_source_id.as_str()) {
                return Err(AppError::new(ErrorCode::NotFound));
            }
            let deleted_ids: Vec<String> =
                plan.subtree.iter().map(|node| node.id.clone()).collect();
            ensure_no_active_folder_work(&tx, &deleted_ids)?;
            for id in &deleted_ids {
                super::bodies::retire_folder_blobs_where(
                    &tx,
                    "f.id = ?1",
                    [id],
                    "remote_folder_deleted",
                    &timestamp,
                )?;
                super::search_index::remove_folder(&tx, id)?;
                tx.execute(
                    "UPDATE mail_rules SET move_to_folder_id = NULL, move_to_folder_remote_name = NULL WHERE move_to_folder_id = ?1",
                    [id],
                )?;
                tx.execute("DELETE FROM folders WHERE id = ?1", [id])?;
            }

            tx.commit()?;
            Ok(FolderDeletion {
                folder_id: plan.folder_id.clone(),
                deleted_folder_ids: deleted_ids,
                moved_messages,
                trash_folder_id: plan.trash_folder_id.clone(),
            })
        })
    }

    /// Validates a remote Trash / Junk empty operation before touching the server.
    pub(crate) fn prepare_remote_folder_empty(
        &self,
        folder_id: &str,
    ) -> Result<RemoteFolderEmptyPlan, AppError> {
        let row: Option<(String, String, String, String, bool)> = self
            .db
            .query_row(
                "SELECT f.account_id, f.mailbox_source_id, f.remote_name, f.role, f.selectable
                 FROM folders f
                 JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                 WHERE f.id = ?1 AND f.origin = 'remote'",
                [folder_id],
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
            .optional()?;
        let Some((account_id, mailbox_source_id, remote_name, role_str, selectable)) = row else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        let account_backend = self.account_backend(&account_id)?;
        let backend = account_backend.backend;
        if !matches!(
            backend,
            MailBackend::ImapSmtp | MailBackend::Ews | MailBackend::Graph
        ) || !account_backend.capabilities.supports_server_move
        {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let role = role_from_text(&role_str);
        if !selectable || !matches!(role, FolderRole::Trash | FolderRole::Junk) {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let scope = vec![folder_id.to_owned()];
        ensure_no_active_folder_work(&self.db, &scope)?;
        Ok(RemoteFolderEmptyPlan {
            account_id,
            mailbox_source_id,
            backend,
            folder_id: folder_id.to_owned(),
            remote_name,
            role,
        })
    }

    /// Durably clears local cached messages, bodies, and search index entries
    /// after the server has emptied a remote Trash / Junk folder.
    ///
    /// Keeps `ews_items` rows intact so local EWS UIDs are never reused.
    pub(crate) fn commit_emptied_remote_folder(
        &mut self,
        plan: &RemoteFolderEmptyPlan,
        server_deleted_count: u32,
    ) -> Result<FolderEmptyOutcome, AppError> {
        let timestamp = now();
        super::migrations::with_durable_synchronous_mut(&mut self.db, |db| {
            let tx = db.transaction()?;
            let current_source: Option<String> = tx
                .query_row(
                    "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
                    [&plan.account_id],
                    |row| row.get(0),
                )
                .optional()?;
            if current_source.as_deref() != Some(plan.mailbox_source_id.as_str()) {
                return Err(AppError::new(ErrorCode::NotFound));
            }
            let scope = vec![plan.folder_id.clone()];
            ensure_no_active_folder_work(&tx, &scope)?;

            let messages: Vec<(String, bool)> = {
                let mut stmt = tx.prepare(
                    "SELECT id, is_read = 0 FROM messages
                     WHERE folder_id = ?1 AND remote_state = 'present' AND id NOT IN (SELECT message_id FROM message_move_resolutions)",
                )?;
                stmt.query_map([&plan.folder_id], |row| Ok((row.get(0)?, row.get(1)?)))?
                    .collect::<Result<_, _>>()?
            };
            super::bodies::retire_folder_blobs_where(
                &tx,
                "f.id = ?1",
                [&plan.folder_id],
                "remote_folder_empty",
                &timestamp,
            )?;

            let local_deleted_count = messages.len() as u32;
            for (message_id, unread) in messages {
                cancel_unstarted_message_work(&tx, &message_id, unread)?;
                tx.execute(
                    "DELETE FROM message_bodies WHERE message_id = ?1",
                    [&message_id],
                )?;
                tx.execute(
                    "DELETE FROM message_parts WHERE message_id = ?1",
                    [&message_id],
                )?;
                tx.execute(
                    "DELETE FROM flag_changes WHERE message_id = ?1",
                    [&message_id],
                )?;
                super::moves::clear_archive(&tx, &message_id)?;
                super::snoozes::clear_orphaned_for_message(&tx, &message_id)?;
                super::set_aside::clear_orphaned_for_message(&tx, &message_id)?;
            }
            tx.execute(
                "UPDATE messages SET remote_state = 'deleted', updated_at = ?2
                 WHERE folder_id = ?1 AND remote_state = 'present' AND id NOT IN (SELECT message_id FROM message_move_resolutions)",
                params![plan.folder_id, timestamp],
            )?;
            super::search_index::remove_folder(&tx, &plan.folder_id)?;
            tx.execute(
                "UPDATE folders SET total_count = 0, unread_count = 0, synced_at = ?2
                 WHERE id = ?1",
                params![plan.folder_id, timestamp],
            )?;
            if plan.backend == MailBackend::Graph {
                tx.execute(
                    "UPDATE graph_folder_cursors SET delta_link = NULL, next_link = NULL, updated_at = ?2
                     WHERE folder_id = ?1",
                    params![plan.folder_id, timestamp],
                )?;
            }
            tx.commit()?;
            Ok(FolderEmptyOutcome {
                folder_id: plan.folder_id.clone(),
                deleted_count: server_deleted_count.max(local_deleted_count),
            })
        })
    }

    /// Reads the per-account special-role mapping table (overridable roles:
    /// Archive, Sent, Drafts, Junk, Trash) showing each role's auto-detected,
    /// manually overridden, and effective folder id.
    pub(crate) fn folder_role_overrides(
        &self,
        account_id: &str,
    ) -> Result<AccountFolderRoles, AppError> {
        let profile = self.account_backend(account_id)?;
        if !profile.capabilities.supports_server_folders {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let mailbox_source_id: String = self
            .db
            .query_row(
                "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
                [account_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        read_account_folder_roles(&self.db, account_id, &mailbox_source_id)
    }

    /// Sets or clears a manual special-role folder override for an account and
    /// immediately recomputes effective `folders.role` values offline.
    pub(crate) fn set_folder_role_override(
        &mut self,
        account_id: &str,
        role: FolderRole,
        folder_id: Option<&str>,
    ) -> Result<AccountFolderRoles, AppError> {
        if !is_overridable_role(role) {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let profile = self.account_backend(account_id)?;
        if !profile.capabilities.supports_server_folders {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let backend = profile.backend;
        let imap_host = if backend == MailBackend::ImapSmtp {
            imap_host_for_account(&self.db, account_id)?
        } else {
            None
        };
        let timestamp = now();
        let tx = self.db.transaction()?;
        let mailbox_source_id: String = tx
            .query_row(
                "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
                [account_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;

        let role_str = role_text(role);
        if let Some(target_folder_id) = folder_id {
            struct OverrideTargetRow {
                origin: String,
                selectable: bool,
                remote_name: String,
                role_str: String,
                detected_role_str: String,
                delimiter: Option<String>,
                attributes: String,
            }
            let folder_row: Option<OverrideTargetRow> = tx
                .query_row(
                    "SELECT origin, selectable, remote_name, role, COALESCE(detected_role, role),
                            delimiter, attributes
                     FROM folders
                     WHERE id = ?1 AND account_id = ?2 AND mailbox_source_id = ?3",
                    params![target_folder_id, account_id, mailbox_source_id],
                    |row| {
                        Ok(OverrideTargetRow {
                            origin: row.get(0)?,
                            selectable: row.get(1)?,
                            remote_name: row.get(2)?,
                            role_str: row.get(3)?,
                            detected_role_str: row.get(4)?,
                            delimiter: row.get(5)?,
                            attributes: row.get(6)?,
                        })
                    },
                )
                .optional()?;
            let Some(target) = folder_row else {
                return Err(AppError::new(ErrorCode::NotFound));
            };
            let target_role = role_from_text(&target.role_str);
            let target_detected = role_from_text(&target.detected_role_str);
            let (_, system_protected, virtual_summary, on_demand_sync) = compute_folder_flags(
                Some(backend),
                FolderOrigin::from_db_str(&target.origin).unwrap_or(FolderOrigin::Remote),
                target_role,
                target_detected,
                &target.remote_name,
                target.delimiter.as_deref(),
                &target.attributes,
                imap_host.as_deref(),
            );
            if target.origin != "remote"
                || !target.selectable
                || system_protected
                || virtual_summary
                || on_demand_sync
            {
                return Err(AppError::new(ErrorCode::Unsupported));
            }
            // A folder can hold at most one manual role override at a time.
            tx.execute(
                "DELETE FROM account_folder_role_overrides
                 WHERE account_id = ?1 AND mailbox_source_id = ?2
                   AND folder_id = ?3 AND role <> ?4",
                params![account_id, mailbox_source_id, target_folder_id, role_str],
            )?;
            tx.execute(
                "INSERT INTO account_folder_role_overrides (account_id, mailbox_source_id, role, folder_id, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (account_id, mailbox_source_id, role) DO UPDATE SET
                   folder_id = excluded.folder_id,
                   updated_at = excluded.updated_at",
                params![
                    account_id,
                    mailbox_source_id,
                    role_str,
                    target_folder_id,
                    timestamp,
                ],
            )?;
        } else {
            tx.execute(
                "DELETE FROM account_folder_role_overrides
                 WHERE account_id = ?1 AND mailbox_source_id = ?2 AND role = ?3",
                params![account_id, mailbox_source_id, role_str],
            )?;
        }

        recompute_effective_folder_roles(
            &tx,
            account_id,
            &mailbox_source_id,
            Some(backend),
            imap_host.as_deref(),
        )?;
        let roles = read_account_folder_roles(&tx, account_id, &mailbox_source_id)?;
        tx.commit()?;
        Ok(roles)
    }

    /// Updates local sidebar preferences (`pinned`, `pinned_alias`, `hidden`,
    /// `sync_paused`) for one folder on its account's active mailbox source.
    /// Returns the updated [`Folder`], `true` when `sync_paused` transitioned
    /// from `true` to `false` so the caller can wake background sync, and any
    /// account IDs whose pinned positions shifted due to unpin compaction.
    pub(crate) fn set_folder_preferences(
        &mut self,
        patch: &FolderPreferencePatch,
    ) -> Result<(Folder, bool, Vec<String>), AppError> {
        let target: Option<(String, String, String, String, bool, String)> = self
            .db
            .query_row(
                "SELECT f.account_id, f.mailbox_source_id, f.origin, f.role, f.selectable, f.attributes
                 FROM folders f
                 JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                 WHERE f.id = ?1 AND f.move_retention=0",
                [&patch.folder_id],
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
        let Some((
            account_id,
            mailbox_source_id,
            origin_str,
            role_str,
            selectable,
            attributes_json,
        )) = target
        else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        let origin = FolderOrigin::from_db_str(&origin_str).unwrap_or(FolderOrigin::Remote);
        let role = role_from_text(&role_str);
        let backend_row = self.account_backend(&account_id)?;
        let backend = backend_row.backend;
        let capabilities = backend_row.capabilities;
        let imap_host = if backend == MailBackend::ImapSmtp {
            imap_host_for_account(&self.db, &account_id)?
        } else {
            None
        };

        struct FolderPreferenceRow {
            pinned_position: Option<i64>,
            pinned_alias: Option<String>,
            hidden: bool,
            sync_paused: bool,
            sort_order: Option<i64>,
            keep_offline: bool,
        }

        let tx = self.db.transaction()?;
        let existing = tx
            .query_row(
                "SELECT pinned_position, pinned_alias, hidden, sync_paused, sort_order, keep_offline
                 FROM folder_preferences
                 WHERE folder_id = ?1",
                [&patch.folder_id],
                |row| {
                    Ok(FolderPreferenceRow {
                        pinned_position: row.get(0)?,
                        pinned_alias: row.get(1)?,
                        hidden: row.get(2)?,
                        sync_paused: row.get(3)?,
                        sort_order: row.get(4)?,
                        keep_offline: row.get(5)?,
                    })
                },
            )
            .optional()?;

        let FolderPreferenceRow {
            mut pinned_position,
            mut pinned_alias,
            mut hidden,
            mut sync_paused,
            sort_order,
            mut keep_offline,
        } = existing.unwrap_or(FolderPreferenceRow {
            pinned_position: None,
            pinned_alias: None,
            hidden: false,
            sync_paused: false,
            sort_order: None,
            keep_offline: false,
        });
        let was_sync_paused = sync_paused;
        let mut unpinned = false;

        if let Some(wanted_pinned) = patch.pinned {
            if wanted_pinned {
                if !selectable {
                    return Err(AppError::new(ErrorCode::Unsupported));
                }
                if pinned_position.is_none() {
                    let next_pos: i64 = tx.query_row(
                        "SELECT COALESCE(MAX(fp.pinned_position) + 1, 0)
                         FROM folder_preferences fp
                         JOIN folders f ON f.id = fp.folder_id
                         JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                         WHERE fp.pinned_position IS NOT NULL",
                        [],
                        |row| row.get(0),
                    )?;
                    pinned_position = Some(next_pos);
                }
            } else if pinned_position.is_some() || pinned_alias.is_some() {
                pinned_position = None;
                pinned_alias = None;
                unpinned = true;
            }
        }

        if let Some(raw_alias) = &patch.pinned_alias {
            let trimmed = raw_alias.trim();
            if trimmed.is_empty() {
                pinned_alias = None;
            } else {
                if trimmed.chars().count() > MAX_REMOTE_FOLDER_NAME_CHARS
                    || trimmed.chars().any(char::is_control)
                {
                    return Err(AppError::validation("folder.name"));
                }
                if !selectable {
                    return Err(AppError::new(ErrorCode::Unsupported));
                }
                if pinned_position.is_none() {
                    return Err(AppError::validation("folder.pinned"));
                }
                pinned_alias = Some(trimmed.to_owned());
            }
        }

        if let Some(wanted_hidden) = patch.hidden {
            if wanted_hidden {
                if role == FolderRole::Inbox
                    || subtree_contains_inbox(
                        &tx,
                        &patch.folder_id,
                        &account_id,
                        &mailbox_source_id,
                    )?
                {
                    return Err(AppError::new(ErrorCode::Unsupported));
                }
                hidden = true;
            } else {
                hidden = false;
            }
        }

        if let Some(wanted_paused) = patch.sync_paused {
            if wanted_paused {
                if origin != FolderOrigin::Remote
                    || !selectable
                    || role == FolderRole::Inbox
                    || has_virtual_mirror_attr(&attributes_json)
                    || !capabilities.supports_sync
                {
                    return Err(AppError::new(ErrorCode::Unsupported));
                }
                sync_paused = true;
            } else {
                sync_paused = false;
            }
        }

        if let Some(wanted_offline) = patch.keep_offline {
            if wanted_offline {
                if origin != FolderOrigin::Remote
                    || !selectable
                    || has_virtual_mirror_attr(&attributes_json)
                    || !capabilities.supports_on_demand_body
                {
                    return Err(AppError::new(ErrorCode::Unsupported));
                }
                keep_offline = true;
            } else {
                keep_offline = false;
            }
        }

        let timestamp = now();
        if pinned_position.is_none()
            && pinned_alias.is_none()
            && !hidden
            && !sync_paused
            && !keep_offline
            && sort_order.is_none()
        {
            tx.execute(
                "DELETE FROM folder_preferences WHERE folder_id = ?1",
                [&patch.folder_id],
            )?;
        } else {
            tx.execute(
                "INSERT INTO folder_preferences(
                    folder_id, pinned_position, pinned_alias, hidden, sync_paused, sort_order, keep_offline, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(folder_id) DO UPDATE SET
                   pinned_position = excluded.pinned_position,
                   pinned_alias = excluded.pinned_alias,
                   hidden = excluded.hidden,
                   sync_paused = excluded.sync_paused,
                   sort_order = excluded.sort_order,
                   keep_offline = excluded.keep_offline,
                   updated_at = excluded.updated_at",
                params![
                    patch.folder_id,
                    pinned_position,
                    pinned_alias,
                    hidden,
                    sync_paused,
                    sort_order,
                    keep_offline,
                    timestamp,
                ],
            )?;
        }

        let compacted_accounts = if unpinned {
            compact_pinned_positions(&tx, &timestamp)?
        } else {
            Vec::new()
        };

        let folder = match origin {
            FolderOrigin::Remote => {
                read_remote_folder(&tx, &patch.folder_id, backend, imap_host.as_deref())?
            }
            FolderOrigin::Local => super::local::read_local_folder(&tx, &patch.folder_id)?,
        };
        tx.commit()?;
        Ok((folder, was_sync_paused && !sync_paused, compacted_accounts))
    }

    /// Reorders pinned folders in place while preserving the slots of any
    /// pinned folders omitted from `folder_ids` (such as folders outside the
    /// active account profile). Returns the affected account ids.
    pub(crate) fn reorder_pinned_folders(
        &mut self,
        folder_ids: &[String],
    ) -> Result<Vec<String>, AppError> {
        let mut seen = HashSet::with_capacity(folder_ids.len());
        for id in folder_ids {
            if !seen.insert(id.as_str()) {
                return Err(AppError::validation("folderIds"));
            }
        }
        if folder_ids.is_empty() {
            return Ok(Vec::new());
        }
        let tx = self.db.transaction()?;
        let all_pinned: Vec<(String, String)> = {
            let mut stmt = tx.prepare(
                "SELECT f.id, f.account_id
                 FROM folder_preferences fp
                 JOIN folders f ON f.id = fp.folder_id
                 JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                 WHERE fp.pinned_position IS NOT NULL AND f.selectable = 1
                 ORDER BY fp.pinned_position ASC, f.id ASC",
            )?;
            stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?
        };
        let pinned_accounts: HashMap<&str, &str> = all_pinned
            .iter()
            .map(|(id, acct)| (id.as_str(), acct.as_str()))
            .collect();
        for id in folder_ids {
            if !pinned_accounts.contains_key(id.as_str()) {
                return Err(AppError::validation("folderIds"));
            }
        }
        let mut reordered: Vec<String> = all_pinned.iter().map(|(id, _)| id.clone()).collect();
        let mut iter = folder_ids.iter();
        for slot in &mut reordered {
            if seen.contains(slot.as_str())
                && let Some(next_id) = iter.next()
            {
                *slot = next_id.clone();
            }
        }
        let timestamp = now();
        for (idx, folder_id) in reordered.iter().enumerate() {
            tx.execute(
                "UPDATE folder_preferences
                 SET pinned_position = ?2, updated_at = ?3
                 WHERE folder_id = ?1",
                params![folder_id, idx as i64, timestamp],
            )?;
        }
        let mut affected: Vec<String> = folder_ids
            .iter()
            .filter_map(|id| pinned_accounts.get(id.as_str()).map(|s| (*s).to_owned()))
            .collect();
        affected.sort();
        affected.dedup();
        tx.commit()?;
        Ok(affected)
    }

    /// Reorders sibling folders under `parent_id` (`None` = top level) on an
    /// account's active mailbox source. Siblings omitted from `folder_ids`
    /// (such as hidden siblings) keep their relative slots.
    pub(crate) fn reorder_folders(
        &mut self,
        account_id: &str,
        parent_id: Option<&str>,
        folder_ids: &[String],
    ) -> Result<(), AppError> {
        let mut seen = HashSet::with_capacity(folder_ids.len());
        for id in folder_ids {
            if !seen.insert(id.as_str()) {
                return Err(AppError::validation("folderIds"));
            }
        }
        let tx = self.db.transaction()?;
        let mailbox_source_id: String = tx
            .query_row(
                "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
                [account_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        struct SiblingFolderRow {
            id: String,
            parent_id: Option<String>,
            name: String,
            role_str: String,
            sort_order: Option<i64>,
        }

        let rows: Vec<SiblingFolderRow> = {
            let mut stmt = tx.prepare(
                "SELECT f.id, f.parent_id, f.name, f.role, fp.sort_order
                 FROM folders f
                 LEFT JOIN folder_preferences fp ON fp.folder_id = f.id
                 WHERE f.account_id = ?1 AND f.mailbox_source_id = ?2 AND f.move_retention=0",
            )?;
            stmt.query_map(params![account_id, mailbox_source_id], |row| {
                Ok(SiblingFolderRow {
                    id: row.get(0)?,
                    parent_id: row.get(1)?,
                    name: row.get(2)?,
                    role_str: row.get(3)?,
                    sort_order: row.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?
        };
        let all_ids: HashSet<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        if let Some(pid) = parent_id
            && !all_ids.contains(pid)
        {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        if folder_ids.is_empty() {
            return Ok(());
        }
        let mut siblings: Vec<(String, String, FolderRole, Option<i64>)> = rows
            .iter()
            .filter_map(|row| {
                let effective_parent = row
                    .parent_id
                    .as_deref()
                    .filter(|parent| all_ids.contains(*parent));
                if effective_parent == parent_id {
                    Some((
                        row.id.clone(),
                        row.name.clone(),
                        role_from_text(&row.role_str),
                        row.sort_order,
                    ))
                } else {
                    None
                }
            })
            .collect();
        let sibling_set: HashSet<&str> = siblings.iter().map(|(id, ..)| id.as_str()).collect();
        for id in folder_ids {
            if !sibling_set.contains(id.as_str()) {
                return Err(AppError::validation("folderIds"));
            }
        }
        siblings.sort_by(|a, b| match (a.3, b.3) {
            (Some(sa), Some(sb)) if sa != sb => sa.cmp(&sb),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            _ => default_role_rank(a.2)
                .cmp(&default_role_rank(b.2))
                .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.0.cmp(&b.0)),
        });
        let mut reordered: Vec<String> = siblings.into_iter().map(|(id, ..)| id).collect();
        let mut iter = folder_ids.iter();
        for slot in &mut reordered {
            if seen.contains(slot.as_str())
                && let Some(next_id) = iter.next()
            {
                *slot = next_id.clone();
            }
        }
        let timestamp = now();
        for (idx, folder_id) in reordered.iter().enumerate() {
            tx.execute(
                "INSERT INTO folder_preferences(folder_id, sort_order, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(folder_id) DO UPDATE SET
                   sort_order = excluded.sort_order,
                   updated_at = excluded.updated_at",
                params![folder_id, idx as i64, timestamp],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Clears custom local sibling sort order for an account (or for one parent
    /// folder's children when `parent_id` is `Some`).
    pub(crate) fn reset_folder_order(
        &mut self,
        account_id: &str,
        parent_id: Option<&str>,
    ) -> Result<(), AppError> {
        let tx = self.db.transaction()?;
        let mailbox_source_id: String = tx
            .query_row(
                "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
                [account_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let timestamp = now();
        if let Some(pid) = parent_id {
            let rows: Vec<(String, Option<String>)> = {
                let mut stmt = tx.prepare(
                    "SELECT id, parent_id FROM folders
                     WHERE account_id = ?1 AND mailbox_source_id = ?2 AND move_retention=0",
                )?;
                stmt.query_map(params![account_id, mailbox_source_id], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?
            };
            let all_ids: HashSet<&str> = rows.iter().map(|(id, _)| id.as_str()).collect();
            if !all_ids.contains(pid) {
                return Err(AppError::new(ErrorCode::NotFound));
            }
            for (id, row_parent) in &rows {
                let effective = row_parent.as_deref().filter(|p| all_ids.contains(*p));
                if effective == Some(pid) {
                    tx.execute(
                        "UPDATE folder_preferences SET sort_order = NULL, updated_at = ?2
                         WHERE folder_id = ?1 AND sort_order IS NOT NULL",
                        params![id, timestamp],
                    )?;
                }
            }
        } else {
            tx.execute(
                "UPDATE folder_preferences
                 SET sort_order = NULL, updated_at = ?2
                 WHERE folder_id IN (
                   SELECT id FROM folders
                   WHERE account_id = ?1 AND mailbox_source_id = ?3
                 )
                 AND sort_order IS NOT NULL",
                params![account_id, timestamp, mailbox_source_id],
            )?;
        }
        tx.execute(
            "DELETE FROM folder_preferences
             WHERE pinned_position IS NULL
               AND pinned_alias IS NULL
               AND hidden = 0
               AND sync_paused = 0
               AND keep_offline = 0
               AND sort_order IS NULL",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }
}

fn default_role_rank(role: FolderRole) -> u8 {
    match role {
        FolderRole::Inbox => 0,
        FolderRole::Drafts => 1,
        FolderRole::Sent => 2,
        FolderRole::Archive => 3,
        FolderRole::Junk => 4,
        FolderRole::Trash => 5,
        FolderRole::Other => 6,
    }
}

fn subtree_contains_inbox(
    conn: &Connection,
    folder_id: &str,
    account_id: &str,
    mailbox_source_id: &str,
) -> Result<bool, AppError> {
    let found: bool = conn.query_row(
        "WITH RECURSIVE sub(id, role, depth) AS (
            SELECT id, role, 0 FROM folders
            WHERE id = ?1 AND account_id = ?2 AND mailbox_source_id = ?3
            UNION ALL
            SELECT f.id, f.role, sub.depth + 1
            FROM folders f JOIN sub ON f.parent_id = sub.id
            WHERE f.account_id = ?2 AND f.mailbox_source_id = ?3 AND sub.depth < 64
         )
         SELECT EXISTS (SELECT 1 FROM sub WHERE role = 'inbox')",
        params![folder_id, account_id, mailbox_source_id],
        |row| row.get(0),
    )?;
    Ok(found)
}

fn compact_pinned_positions(
    tx: &Transaction<'_>,
    timestamp: &str,
) -> Result<Vec<String>, AppError> {
    let rows: Vec<(String, String)> = {
        let mut stmt = tx.prepare(
            "SELECT fp.folder_id, f.account_id
             FROM folder_preferences fp
             JOIN folders f ON f.id = fp.folder_id
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             WHERE fp.pinned_position IS NOT NULL AND f.selectable = 1
             ORDER BY fp.pinned_position ASC, f.id ASC",
        )?;
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?
    };
    let mut affected = Vec::new();
    let mut seen = HashSet::new();
    for (idx, (folder_id, account_id)) in rows.iter().enumerate() {
        let changed = tx.execute(
            "UPDATE folder_preferences
             SET pinned_position = ?2, updated_at = ?3
             WHERE folder_id = ?1 AND pinned_position <> ?2",
            params![folder_id, idx as i64, timestamp],
        )?;
        if changed > 0 && seen.insert(account_id.clone()) {
            affected.push(account_id.clone());
        }
    }
    Ok(affected)
}

fn folder_depth(conn: &Connection, folder_id: &str) -> Result<i64, AppError> {
    let mut current = Some(folder_id.to_owned());
    let mut depth = 0i64;
    let mut stmt = conn.prepare_cached("SELECT parent_id FROM folders WHERE id = ?1")?;
    while let Some(id) = current {
        if depth >= MAX_REMOTE_FOLDER_DEPTH {
            return Ok(depth);
        }
        let parent: Option<String> = stmt
            .query_row([&id], |row| row.get(0))
            .optional()?
            .flatten();
        if parent.is_some() {
            depth += 1;
        }
        current = parent;
    }
    Ok(depth)
}

fn remote_subtree_ids(conn: &Connection, folder_id: &str) -> Result<Vec<String>, AppError> {
    let mut stmt = conn.prepare(
        "WITH RECURSIVE sub(id, depth) AS (
            SELECT ?1, 0
            UNION ALL
            SELECT f.id, sub.depth + 1
            FROM folders f JOIN sub ON f.parent_id = sub.id
            WHERE f.origin = 'remote' AND sub.depth < ?2
         )
         SELECT id FROM sub",
    )?;
    Ok(stmt
        .query_map(params![folder_id, MAX_REMOTE_FOLDER_DEPTH], |row| {
            row.get(0)
        })?
        .collect::<Result<_, _>>()?)
}

fn recompute_effective_folder_roles(
    tx: &Transaction<'_>,
    account_id: &str,
    mailbox_source_id: &str,
    backend: Option<MailBackend>,
    imap_host: Option<&str>,
) -> Result<(), AppError> {
    // Backfill `detected_role` on any remote folder rows inserted without it
    // (for example, test fixtures) before applying overrides.
    tx.execute(
        "UPDATE folders SET detected_role = role
         WHERE account_id = ?1 AND mailbox_source_id = ?2
           AND origin = 'remote' AND detected_role IS NULL",
        params![account_id, mailbox_source_id],
    )?;

    struct RemoteRoleRow {
        id: String,
        remote_name: String,
        selectable: bool,
        detected_role: String,
        current_role: String,
        delimiter: Option<String>,
        attributes: String,
    }
    let folders: Vec<RemoteRoleRow> = {
        let mut stmt = tx.prepare(
            "SELECT id, remote_name, selectable, COALESCE(detected_role, role), role,
                    delimiter, attributes
             FROM folders
             WHERE account_id = ?1 AND mailbox_source_id = ?2 AND origin = 'remote'",
        )?;
        stmt.query_map(params![account_id, mailbox_source_id], |row| {
            Ok(RemoteRoleRow {
                id: row.get(0)?,
                remote_name: row.get(1)?,
                selectable: row.get(2)?,
                detected_role: row.get(3)?,
                current_role: row.get(4)?,
                delimiter: row.get(5)?,
                attributes: row.get(6)?,
            })
        })?
        .collect::<Result<_, _>>()?
    };

    let eligible_ids: HashSet<&str> = folders
        .iter()
        .filter(|row| {
            if !row.selectable {
                return false;
            }
            let role = role_from_text(&row.current_role);
            let detected = role_from_text(&row.detected_role);
            let (_, system_protected, virtual_summary, on_demand_sync) = compute_folder_flags(
                backend,
                FolderOrigin::Remote,
                role,
                detected,
                &row.remote_name,
                row.delimiter.as_deref(),
                &row.attributes,
                imap_host,
            );
            !system_protected && !virtual_summary && !on_demand_sync
        })
        .map(|row| row.id.as_str())
        .collect();

    let raw_overrides: Vec<(String, String)> = {
        let mut stmt = tx.prepare(
            "SELECT role, folder_id FROM account_folder_role_overrides
             WHERE account_id = ?1 AND mailbox_source_id = ?2",
        )?;
        stmt.query_map(params![account_id, mailbox_source_id], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<Result<_, _>>()?
    };

    let mut override_by_folder: HashMap<String, String> =
        HashMap::with_capacity(raw_overrides.len());
    let mut overridden_roles: HashSet<String> = HashSet::with_capacity(raw_overrides.len());
    let mut drop_override = tx.prepare(
        "DELETE FROM account_folder_role_overrides
         WHERE account_id = ?1 AND mailbox_source_id = ?2 AND role = ?3",
    )?;
    for (role, folder_id) in raw_overrides {
        if !eligible_ids.contains(folder_id.as_str()) {
            drop_override.execute(params![account_id, mailbox_source_id, role])?;
            continue;
        }
        overridden_roles.insert(role.clone());
        override_by_folder.insert(folder_id, role);
    }
    drop(drop_override);

    let mut update = tx.prepare("UPDATE folders SET role = ?2 WHERE id = ?1")?;
    for row in folders {
        let effective = if row.detected_role == "inbox" {
            "inbox"
        } else if let Some(ov_role) = override_by_folder.get(&row.id) {
            ov_role.as_str()
        } else if overridden_roles.contains(&row.detected_role) {
            "other"
        } else {
            row.detected_role.as_str()
        };
        if effective != row.current_role {
            update.execute(params![row.id, effective])?;
        }
    }
    Ok(())
}

fn read_account_folder_roles(
    conn: &Connection,
    account_id: &str,
    mailbox_source_id: &str,
) -> Result<AccountFolderRoles, AppError> {
    let mut override_stmt = conn.prepare(
        "SELECT folder_id FROM account_folder_role_overrides
         WHERE account_id = ?1 AND mailbox_source_id = ?2 AND role = ?3",
    )?;
    let mut detected_stmt = conn.prepare(
        "SELECT id FROM folders
         WHERE account_id = ?1 AND mailbox_source_id = ?2
           AND origin = 'remote' AND selectable = 1
           AND COALESCE(detected_role, role) = ?3
         ORDER BY id ASC
         LIMIT 1",
    )?;
    let mut effective_stmt = conn.prepare(
        "SELECT id FROM folders
         WHERE account_id = ?1 AND mailbox_source_id = ?2
           AND origin = 'remote' AND selectable = 1
           AND role = ?3
         ORDER BY id ASC
         LIMIT 1",
    )?;

    let mut roles = Vec::with_capacity(OVERRIDABLE_ROLES.len());
    for role in OVERRIDABLE_ROLES {
        let role_str = role_text(role);
        let override_folder_id: Option<String> = override_stmt
            .query_row(params![account_id, mailbox_source_id, role_str], |row| {
                row.get(0)
            })
            .optional()?;
        let detected_folder_id: Option<String> = detected_stmt
            .query_row(params![account_id, mailbox_source_id, role_str], |row| {
                row.get(0)
            })
            .optional()?;
        let effective_folder_id: Option<String> = effective_stmt
            .query_row(params![account_id, mailbox_source_id, role_str], |row| {
                row.get(0)
            })
            .optional()?;
        roles.push(FolderRoleEntry {
            role,
            effective_folder_id,
            detected_folder_id,
            override_folder_id,
        });
    }
    Ok(AccountFolderRoles {
        account_id: account_id.to_owned(),
        roles,
    })
}

pub(super) fn read_remote_folder(
    tx: &Connection,
    folder_id: &str,
    backend: MailBackend,
    imap_host: Option<&str>,
) -> Result<Folder, AppError> {
    let mut folder = tx
        .query_row(
            "SELECT f.id, f.account_id, f.parent_id, f.name, f.role, f.selectable,
                f.unread_count, f.total_count, (f.selectable = 1 AND f.synced_at <> ''),
                f.remote_name, f.delimiter, f.attributes,
                EXISTS (
                  SELECT 1 FROM account_folder_role_overrides o
                  WHERE o.account_id = f.account_id
                    AND o.mailbox_source_id = f.mailbox_source_id
                    AND o.folder_id = f.id
                ),
                COALESCE(f.detected_role, f.role),
                fp.pinned_position,
                fp.pinned_alias,
                COALESCE(fp.hidden, 0),
                COALESCE(fp.sync_paused, 0),
                fp.sort_order,
                COALESCE(fp.keep_offline, 0)
         FROM folders f
         LEFT JOIN folder_preferences fp ON fp.folder_id = f.id
         WHERE f.id = ?1 AND f.origin = 'remote'",
            [folder_id],
            |row| {
                let role = role_from_text(&row.get::<_, String>(4)?);
                let selectable: bool = row.get(5)?;
                let remote_name: String = row.get(9)?;
                let delimiter: Option<String> = row.get(10)?;
                let attributes_json: String = row.get(11)?;
                let all_mail = has_all_mail_attr(&attributes_json);
                let role_overridden: bool = row.get(12)?;
                let detected_role = role_from_text(&row.get::<_, String>(13)?);
                let raw_pinned_position: Option<u32> = row.get(14)?;
                let raw_pinned_alias: Option<String> = row.get(15)?;
                let raw_hidden: bool = row.get(16)?;
                let raw_sync_paused: bool = row.get(17)?;
                let sort_order: Option<u32> = row.get(18)?;
                let raw_keep_offline: bool = row.get(19)?;
                let (no_inferiors, system_protected, virtual_summary, on_demand_sync) =
                    compute_folder_flags(
                        Some(backend),
                        FolderOrigin::Remote,
                        role,
                        detected_role,
                        &remote_name,
                        delimiter.as_deref(),
                        &attributes_json,
                        imap_host,
                    );
                let pinned_position = if selectable {
                    raw_pinned_position
                } else {
                    None
                };
                let pinned_alias = if pinned_position.is_some() {
                    raw_pinned_alias
                } else {
                    None
                };
                let hidden = role != FolderRole::Inbox && raw_hidden;
                let sync_paused =
                    selectable && role != FolderRole::Inbox && !on_demand_sync && raw_sync_paused;
                let keep_offline = selectable && !on_demand_sync && raw_keep_offline;
                Ok(Folder {
                    id: row.get(0)?,
                    account_id: row.get(1)?,
                    parent_id: row.get(2)?,
                    name: row.get(3)?,
                    role,
                    origin: FolderOrigin::Remote,
                    selectable,
                    counts_known: row.get(8)?,
                    unread_count: row.get(6)?,
                    total_count: row.get(7)?,
                    archived_count: 0,
                    archived_unread_count: 0,
                    snoozed_count: None,
                    snoozed_unread_count: None,
                    set_aside_count: None,
                    set_aside_unread_count: None,
                    no_inferiors,
                    system_protected,
                    virtual_summary,
                    all_mail,
                    server_archive_target: false,
                    on_demand_sync,
                    role_overridden,
                    pinned_position,
                    pinned_alias,
                    hidden,
                    sync_paused,
                    keep_offline,
                    sort_order,
                })
            },
        )
        .optional()?
        .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
    folder.server_archive_target =
        Storage::resolve_server_archive_folder_in(tx, &folder.account_id)?
            .is_some_and(|(target_id, _)| target_id == folder.id);
    Ok(folder)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::accounts::AccountService;
    use crate::accounts::types::CreateAccountRequest;
    use crate::secrets::test_support::MemorySecrets;
    use crate::sync::folders::FolderRecord;

    fn imap_account_request(host: &str) -> CreateAccountRequest {
        serde_json::from_value(serde_json::json!({
            "requestId": Uuid::new_v4().to_string(),
            "config": {
                "displayName": "Test",
                "emailAddress": "alice@example.test",
                "providerId": "custom",
                "imap": { "host": host, "port": 993, "tls": "implicit", "username": "alice@example.test" },
                "smtp": { "host": "smtp.example.test", "port": 465, "tls": "implicit", "username": "alice@example.test" },
                "authentication": { "kind": "password", "mode": "shared", "password": { "action": "replace", "value": "secret" } },
                "route": { "kind": "direct" }
            }
        }))
        .unwrap()
    }

    fn record(
        remote_name: &str,
        parent: Option<&str>,
        name: &str,
        delimiter: Option<&str>,
        role: FolderRole,
        selectable: bool,
        attrs: &[&str],
    ) -> FolderRecord {
        FolderRecord {
            remote_name: remote_name.to_owned(),
            parent_remote_name: parent.map(str::to_owned),
            name: name.to_owned(),
            delimiter: delimiter.map(str::to_owned),
            role,
            selectable,
            attributes: attrs.iter().map(|s| (*s).to_owned()).collect(),
            status: None,
        }
    }

    #[test]
    fn remote_folder_flags_protect_gmail_and_noinferiors_and_allow_subtree_rename() {
        let dir = TempDir::new().unwrap();
        let mut service =
            AccountService::open(dir.path(), std::sync::Arc::new(MemorySecrets::default()))
                .unwrap();
        let account = service
            .create(imap_account_request("imap.gmail.com"))
            .unwrap();
        let source = account.mailbox_source_id.clone();

        service
            .store_folders(
                &account.id,
                &source,
                &[
                    record(
                        "INBOX",
                        None,
                        "INBOX",
                        Some("/"),
                        FolderRole::Inbox,
                        true,
                        &[],
                    ),
                    record(
                        "[Gmail]",
                        None,
                        "[Gmail]",
                        Some("/"),
                        FolderRole::Other,
                        false,
                        &["\\Noselect"],
                    ),
                    record(
                        "[Gmail]/All Mail",
                        Some("[Gmail]"),
                        "All Mail",
                        Some("/"),
                        FolderRole::Other,
                        true,
                        &["\\All"],
                    ),
                    record(
                        "[Gmail]/Starred",
                        Some("[Gmail]"),
                        "Starred",
                        Some("/"),
                        FolderRole::Other,
                        true,
                        &["\\Flagged"],
                    ),
                    record(
                        "[Gmail]/Important",
                        Some("[Gmail]"),
                        "Important",
                        Some("/"),
                        FolderRole::Other,
                        true,
                        &["\\Important"],
                    ),
                    record(
                        "Work",
                        None,
                        "Work",
                        Some("/"),
                        FolderRole::Other,
                        true,
                        &[],
                    ),
                    record(
                        "Work/2026",
                        Some("Work"),
                        "2026",
                        Some("/"),
                        FolderRole::Other,
                        true,
                        &["\\Noinferiors"],
                    ),
                ],
            )
            .unwrap();

        let folders = service.mail_folders(&account.id).unwrap();
        let by_name = |n: &str| folders.iter().find(|f| f.name == n).unwrap().clone();
        let gmail_root = by_name("[Gmail]");
        assert!(gmail_root.system_protected);
        assert!(gmail_root.no_inferiors);
        assert!(!gmail_root.virtual_summary);
        assert!(by_name("All Mail").system_protected);
        assert!(by_name("All Mail").virtual_summary);
        assert!(!by_name("All Mail").on_demand_sync);
        assert!(by_name("Starred").virtual_summary);
        assert!(by_name("Starred").on_demand_sync);
        assert!(by_name("Important").virtual_summary);
        assert!(by_name("Important").on_demand_sync);
        assert!(!by_name("INBOX").virtual_summary);
        assert!(!by_name("INBOX").on_demand_sync);
        assert!(by_name("2026").no_inferiors);
        assert!(!by_name("Work").no_inferiors);
        assert!(!by_name("Work").system_protected);
        assert!(!by_name("Work").virtual_summary);

        // Cannot create under [Gmail] or \Noinferiors, nor rename/delete [Gmail].
        assert_eq!(
            service
                .prepare_remote_folder_create(&account.id, "Sub", Some(&gmail_root.id))
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );
        assert_eq!(
            service
                .prepare_remote_folder_create(&account.id, "Sub", Some(&by_name("2026").id))
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );
        assert_eq!(
            service
                .prepare_remote_folder_rename(&gmail_root.id, "Other")
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );
        assert_eq!(
            service
                .prepare_remote_folder_delete(&gmail_root.id, DeleteFolderStrategy::MoveToTrash)
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );

        // Gmail MoveToTrash succeeds even when no Trash folder is synced because
        // Gmail label deletion preserves messages in All Mail.
        let work = by_name("Work");
        let delete_plan = service
            .prepare_remote_folder_delete(&work.id, DeleteFolderStrategy::MoveToTrash)
            .unwrap();
        assert_eq!(delete_plan.subtree.len(), 2);
        assert_eq!(delete_plan.subtree[0].remote_name, "Work/2026");
        assert_eq!(delete_plan.subtree[1].remote_name, "Work");

        // Renaming Work preserves folder.id and rewrites descendant remote_name.
        let rename_plan = service
            .prepare_remote_folder_rename(&work.id, "Projects")
            .unwrap();
        assert_eq!(rename_plan.new_remote_name, "Projects");
        let renamed = service
            .commit_renamed_remote_folder(&rename_plan, None)
            .unwrap();
        assert_eq!(renamed.id, work.id);
        assert_eq!(renamed.name, "Projects");

        let delete_after_rename = service
            .prepare_remote_folder_delete(&work.id, DeleteFolderStrategy::Permanent)
            .unwrap();
        assert_eq!(delete_after_rename.subtree[0].remote_name, "Projects/2026");
        assert_eq!(delete_after_rename.subtree[1].remote_name, "Projects");
    }

    #[test]
    fn local_folder_delete_strategies_and_empty_trash_work_offline() {
        let dir = TempDir::new().unwrap();
        let mut storage = Storage::open(dir.path()).unwrap();
        let parent = storage.create_local_folder("Projects", None).unwrap();
        let child = storage
            .create_local_folder("Archive", Some(&parent.id))
            .unwrap();
        assert_eq!(child.parent_id.as_deref(), Some(parent.id.as_str()));

        // Permanent delete removes entire subtree without touching Trash.
        let perm = storage
            .delete_local_folder_with_strategy(&parent.id, DeleteFolderStrategy::Permanent)
            .unwrap();
        assert_eq!(perm.deleted_folder_ids.len(), 2);
        assert_eq!(perm.trash_folder_id, None);
        assert_eq!(perm.moved_messages, 0);

        // Structural Trash can be emptied offline and refuses rename/delete.
        let trash = storage
            .mail_folders(&parent.account_id)
            .unwrap()
            .into_iter()
            .find(|f| f.role == FolderRole::Trash)
            .unwrap();
        assert!(trash.no_inferiors);
        let (_, empty_outcome) = storage.empty_local_folder(&trash.id).unwrap();
        assert_eq!(empty_outcome.folder_id, trash.id);
        assert_eq!(empty_outcome.deleted_count, 0);
        assert_eq!(
            storage
                .delete_local_folder_with_strategy(&trash.id, DeleteFolderStrategy::Permanent)
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );
    }

    #[test]
    fn validate_folder_segment_name_rejects_empty_and_delimiter() {
        assert_eq!(
            validate_folder_segment_name("  ", Some("/"))
                .unwrap_err()
                .field
                .as_deref(),
            Some("folder.name")
        );
        assert_eq!(
            validate_folder_segment_name("Work/2026", Some("/"))
                .unwrap_err()
                .field
                .as_deref(),
            Some("folder.delimiter")
        );
        assert_eq!(
            validate_folder_segment_name("  工作  ", Some("/")).unwrap(),
            "工作"
        );
    }

    #[test]
    fn folder_role_overrides_promote_demote_persist_and_fallback_cleanly() {
        let dir = TempDir::new().unwrap();
        let mut service =
            AccountService::open(dir.path(), std::sync::Arc::new(MemorySecrets::default()))
                .unwrap();
        let account = service
            .create(imap_account_request("imap.example.test"))
            .unwrap();
        let source = account.mailbox_source_id.clone();

        let initial_records = vec![
            record(
                "INBOX",
                None,
                "INBOX",
                Some("/"),
                FolderRole::Inbox,
                true,
                &[],
            ),
            record(
                "Sent",
                None,
                "Sent",
                Some("/"),
                FolderRole::Sent,
                true,
                &["\\Sent"],
            ),
            record(
                "已发送",
                None,
                "已发送",
                Some("/"),
                FolderRole::Other,
                true,
                &[],
            ),
            record(
                "垃圾箱",
                None,
                "垃圾箱",
                Some("/"),
                FolderRole::Other,
                true,
                &[],
            ),
            record(
                "Starred",
                None,
                "Starred",
                Some("/"),
                FolderRole::Other,
                true,
                &["\\Starred"],
            ),
            record(
                "Container",
                None,
                "Container",
                Some("/"),
                FolderRole::Other,
                false,
                &["\\Noselect"],
            ),
        ];
        service
            .store_folders(&account.id, &source, &initial_records)
            .unwrap();

        let folders = service.mail_folders(&account.id).unwrap();
        let by_name = |list: &[Folder], n: &str| list.iter().find(|f| f.name == n).unwrap().clone();
        let inbox = by_name(&folders, "INBOX");
        let sent_auto = by_name(&folders, "Sent");
        let sent_cn = by_name(&folders, "已发送");
        let trash_cn = by_name(&folders, "垃圾箱");
        let starred = by_name(&folders, "Starred");
        let container = by_name(&folders, "Container");

        // Initial auto-detected mapping.
        let roles = service.folder_role_overrides(&account.id).unwrap();
        let sent_entry = roles
            .roles
            .iter()
            .find(|r| r.role == FolderRole::Sent)
            .unwrap();
        assert_eq!(
            sent_entry.detected_folder_id.as_deref(),
            Some(sent_auto.id.as_str())
        );
        assert_eq!(
            sent_entry.effective_folder_id.as_deref(),
            Some(sent_auto.id.as_str())
        );
        assert_eq!(sent_entry.override_folder_id, None);

        // Reject invalid roles and invalid target folders.
        assert_eq!(
            service
                .set_folder_role_override(&account.id, FolderRole::Inbox, Some(&sent_cn.id))
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );
        assert_eq!(
            service
                .set_folder_role_override(&account.id, FolderRole::Other, Some(&sent_cn.id))
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );
        assert_eq!(
            service
                .set_folder_role_override(&account.id, FolderRole::Sent, Some(&inbox.id))
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );
        assert_eq!(
            service
                .set_folder_role_override(&account.id, FolderRole::Sent, Some(&starred.id))
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );
        assert_eq!(
            service
                .set_folder_role_override(&account.id, FolderRole::Sent, Some(&container.id))
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );

        // Map Sent -> 已发送: demotes auto-detected Sent to Other and promotes 已发送.
        let updated = service
            .set_folder_role_override(&account.id, FolderRole::Sent, Some(&sent_cn.id))
            .unwrap();
        let sent_entry = updated
            .roles
            .iter()
            .find(|r| r.role == FolderRole::Sent)
            .unwrap();
        assert_eq!(
            sent_entry.detected_folder_id.as_deref(),
            Some(sent_auto.id.as_str())
        );
        assert_eq!(
            sent_entry.override_folder_id.as_deref(),
            Some(sent_cn.id.as_str())
        );
        assert_eq!(
            sent_entry.effective_folder_id.as_deref(),
            Some(sent_cn.id.as_str())
        );

        let folders = service.mail_folders(&account.id).unwrap();
        assert_eq!(by_name(&folders, "Sent").role, FolderRole::Other);
        assert!(!by_name(&folders, "Sent").role_overridden);
        assert!(by_name(&folders, "Sent").system_protected);
        assert_eq!(by_name(&folders, "已发送").role, FolderRole::Sent);
        assert!(by_name(&folders, "已发送").role_overridden);

        // Demoted server SPECIAL-USE folder remains protected against rename,
        // delete, and reassignment to another special role.
        assert_eq!(
            service
                .prepare_remote_folder_rename(&sent_auto.id, "OldSent")
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );
        assert_eq!(
            service
                .prepare_remote_folder_delete(&sent_auto.id, DeleteFolderStrategy::Permanent)
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );
        assert_eq!(
            service
                .set_folder_role_override(&account.id, FolderRole::Trash, Some(&sent_auto.id))
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );

        // Overrides survive subsequent server folder syncs (replace_folders).
        service
            .store_folders(&account.id, &source, &initial_records)
            .unwrap();
        let folders = service.mail_folders(&account.id).unwrap();
        assert_eq!(by_name(&folders, "Sent").role, FolderRole::Other);
        assert_eq!(by_name(&folders, "已发送").role, FolderRole::Sent);
        assert!(by_name(&folders, "已发送").role_overridden);

        // Assigning the same folder to Trash moves the override cleanly without leaving stale Sent override.
        service
            .set_folder_role_override(&account.id, FolderRole::Trash, Some(&trash_cn.id))
            .unwrap();
        // Now Empty Trash is permitted on 垃圾箱 because its effective role is Trash.
        assert!(service.prepare_remote_folder_empty(&trash_cn.id).is_ok());

        // If the server deletes 已发送 on the next sync, ON DELETE CASCADE drops the
        // override and auto-detected Sent is automatically restored!
        let without_sent_cn: Vec<_> = initial_records
            .into_iter()
            .filter(|r| r.remote_name != "已发送")
            .collect();
        service
            .store_folders(&account.id, &source, &without_sent_cn)
            .unwrap();
        let folders = service.mail_folders(&account.id).unwrap();
        assert_eq!(by_name(&folders, "Sent").role, FolderRole::Sent);
        assert!(!by_name(&folders, "Sent").role_overridden);

        // Resetting Trash override offline restores 垃圾箱 back to Other.
        let cleared = service
            .set_folder_role_override(&account.id, FolderRole::Trash, None)
            .unwrap();
        let trash_entry = cleared
            .roles
            .iter()
            .find(|r| r.role == FolderRole::Trash)
            .unwrap();
        assert_eq!(trash_entry.override_folder_id, None);
        assert_eq!(trash_entry.effective_folder_id, None);
        let folders = service.mail_folders(&account.id).unwrap();
        assert_eq!(by_name(&folders, "垃圾箱").role, FolderRole::Other);
        assert!(!by_name(&folders, "垃圾箱").role_overridden);

        // Virtual summary (\All / [Gmail]/All Mail) can never be mapped to Trash.
        let gmail = service
            .create(imap_account_request("imap.gmail.com"))
            .unwrap();
        service
            .store_folders(
                &gmail.id,
                &gmail.mailbox_source_id,
                &[
                    record(
                        "INBOX",
                        None,
                        "INBOX",
                        Some("/"),
                        FolderRole::Inbox,
                        true,
                        &[],
                    ),
                    record(
                        "[Gmail]/All Mail",
                        None,
                        "All Mail",
                        Some("/"),
                        FolderRole::Other,
                        true,
                        &["\\All"],
                    ),
                ],
            )
            .unwrap();
        let all_mail = service
            .mail_folders(&gmail.id)
            .unwrap()
            .into_iter()
            .find(|f| f.name == "All Mail")
            .unwrap();
        assert!(all_mail.virtual_summary);
        assert!(all_mail.system_protected);
        assert_eq!(
            service
                .set_folder_role_override(&gmail.id, FolderRole::Trash, Some(&all_mail.id))
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );
    }

    #[test]
    fn folder_preferences_pin_hide_pause_sync_and_reorder_preserve_invariants() {
        let dir = TempDir::new().unwrap();
        let mut service =
            AccountService::open(dir.path(), std::sync::Arc::new(MemorySecrets::default()))
                .unwrap();
        let work = service
            .create(imap_account_request("imap.work.example"))
            .unwrap();
        let personal = service
            .create(imap_account_request("imap.personal.example"))
            .unwrap();

        service
            .store_folders(
                &work.id,
                &work.mailbox_source_id,
                &[
                    record(
                        "INBOX",
                        None,
                        "INBOX",
                        Some("/"),
                        FolderRole::Inbox,
                        true,
                        &[],
                    ),
                    record(
                        "Sent",
                        None,
                        "Sent",
                        Some("/"),
                        FolderRole::Sent,
                        true,
                        &["\\Sent"],
                    ),
                    record(
                        "Projects",
                        None,
                        "Projects",
                        Some("/"),
                        FolderRole::Other,
                        true,
                        &[],
                    ),
                    record(
                        "Projects/Alpha",
                        Some("Projects"),
                        "Alpha",
                        Some("/"),
                        FolderRole::Other,
                        true,
                        &[],
                    ),
                    record(
                        "Projects/Beta",
                        Some("Projects"),
                        "Beta",
                        Some("/"),
                        FolderRole::Other,
                        true,
                        &[],
                    ),
                    record(
                        "ArchiveOld",
                        None,
                        "ArchiveOld",
                        Some("/"),
                        FolderRole::Other,
                        true,
                        &[],
                    ),
                    record(
                        "Container",
                        None,
                        "Container",
                        Some("/"),
                        FolderRole::Other,
                        false,
                        &["\\Noselect"],
                    ),
                    record(
                        "Starred",
                        None,
                        "Starred",
                        Some("/"),
                        FolderRole::Other,
                        true,
                        &["\\Flagged"],
                    ),
                ],
            )
            .unwrap();
        service
            .store_folders(
                &personal.id,
                &personal.mailbox_source_id,
                &[
                    record(
                        "INBOX",
                        None,
                        "INBOX",
                        Some("/"),
                        FolderRole::Inbox,
                        true,
                        &[],
                    ),
                    record(
                        "Receipts",
                        None,
                        "Receipts",
                        Some("/"),
                        FolderRole::Other,
                        true,
                        &[],
                    ),
                ],
            )
            .unwrap();

        let by_name = |folders: &[Folder], name: &str| {
            folders.iter().find(|f| f.name == name).cloned().unwrap()
        };
        let work_folders = service.mail_folders(&work.id).unwrap();
        let personal_folders = service.mail_folders(&personal.id).unwrap();
        let inbox = by_name(&work_folders, "INBOX");
        let projects = by_name(&work_folders, "Projects");
        let alpha = by_name(&work_folders, "Alpha");
        let beta = by_name(&work_folders, "Beta");
        let archive_old = by_name(&work_folders, "ArchiveOld");
        let container = by_name(&work_folders, "Container");
        let starred = by_name(&work_folders, "Starred");
        let receipts = by_name(&personal_folders, "Receipts");

        // 1. \Noselect container cannot be pinned; Inbox cannot be hidden or sync-paused;
        //    virtual mirror (\Flagged) cannot be user-paused (already on-demand).
        assert_eq!(
            service
                .set_folder_preferences(&FolderPreferencePatch {
                    folder_id: container.id.clone(),
                    pinned: Some(true),
                    ..Default::default()
                })
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );
        assert_eq!(
            service
                .set_folder_preferences(&FolderPreferencePatch {
                    folder_id: inbox.id.clone(),
                    hidden: Some(true),
                    ..Default::default()
                })
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );
        assert_eq!(
            service
                .set_folder_preferences(&FolderPreferencePatch {
                    folder_id: inbox.id.clone(),
                    sync_paused: Some(true),
                    ..Default::default()
                })
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );
        assert_eq!(
            service
                .set_folder_preferences(&FolderPreferencePatch {
                    folder_id: starred.id.clone(),
                    sync_paused: Some(true),
                    ..Default::default()
                })
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );

        // 2. Pinning across accounts + custom alias + profile-safe slot-preserving reorder.
        let (f1, _, _) = service
            .set_folder_preferences(&FolderPreferencePatch {
                folder_id: alpha.id.clone(),
                pinned: Some(true),
                pinned_alias: Some("  Alpha Short ".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(f1.pinned_position, Some(0));
        assert_eq!(f1.pinned_alias.as_deref(), Some("Alpha Short"));

        let (f2, _, _) = service
            .set_folder_preferences(&FolderPreferencePatch {
                folder_id: receipts.id.clone(),
                pinned: Some(true),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(f2.pinned_position, Some(1));

        let (f3, _, _) = service
            .set_folder_preferences(&FolderPreferencePatch {
                folder_id: beta.id.clone(),
                pinned: Some(true),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(f3.pinned_position, Some(2));

        // Reorder only the Work profile subset [Beta, Alpha] — Personal's Receipts must remain at slot 1!
        let affected = service
            .reorder_pinned_folders(&[beta.id.clone(), alpha.id.clone()])
            .unwrap();
        assert_eq!(affected, vec![work.id.clone()]);
        let wf = service.mail_folders(&work.id).unwrap();
        let pf = service.mail_folders(&personal.id).unwrap();
        assert_eq!(by_name(&wf, "Beta").pinned_position, Some(0));
        assert_eq!(by_name(&pf, "Receipts").pinned_position, Some(1));
        assert_eq!(by_name(&wf, "Alpha").pinned_position, Some(2));

        // Unpinning Beta (slot 0) shifts Receipts (slot 1 -> 0) and reports Personal as compacted.
        let (unpinned_beta, _, compacted) = service
            .set_folder_preferences(&FolderPreferencePatch {
                folder_id: beta.id.clone(),
                pinned: Some(false),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(unpinned_beta.pinned_position, None);
        assert!(compacted.contains(&personal.id));
        let pf_after = service.mail_folders(&personal.id).unwrap();
        assert_eq!(by_name(&pf_after, "Receipts").pinned_position, Some(0));

        // Unpinning Alpha clears pinned_alias and compacts remaining positions.
        let (unpinned, _, _) = service
            .set_folder_preferences(&FolderPreferencePatch {
                folder_id: alpha.id.clone(),
                pinned: Some(false),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(unpinned.pinned_position, None);
        assert_eq!(unpinned.pinned_alias, None);

        // 3. Pausing background sync skips folder in normal sync_folders, includes it when
        //    requested on demand, and wakes sync when resumed.
        let (paused, resumed, _) = service
            .set_folder_preferences(&FolderPreferencePatch {
                folder_id: archive_old.id.clone(),
                sync_paused: Some(true),
                hidden: Some(true),
                ..Default::default()
            })
            .unwrap();
        assert!(paused.sync_paused);
        assert!(paused.hidden);
        assert!(!resumed);

        let bg_targets: Vec<String> = service
            .sync_folders(&work.id, &work.mailbox_source_id)
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert!(!bg_targets.contains(&archive_old.id));
        assert!(bg_targets.contains(&inbox.id));

        assert_eq!(
            service
                .on_demand_mirror_folder_account(&archive_old.id)
                .unwrap(),
            Some(work.id.clone())
        );
        let on_demand_ids = service
            .on_demand_mirror_folder_ids(&work.id, &work.mailbox_source_id)
            .unwrap();
        assert!(on_demand_ids.contains(&archive_old.id));

        let requested = HashSet::from([archive_old.id.clone()]);
        let requested_targets: Vec<String> = service
            .sync_folders_with_requested(&work.id, &work.mailbox_source_id, &requested)
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert!(requested_targets.contains(&archive_old.id));

        let (resumed_folder, did_resume, _) = service
            .set_folder_preferences(&FolderPreferencePatch {
                folder_id: archive_old.id.clone(),
                sync_paused: Some(false),
                ..Default::default()
            })
            .unwrap();
        assert!(!resumed_folder.sync_paused);
        assert!(did_resume);

        // 4. Sibling reordering preserves hidden siblings, rejects cross-parent IDs, and resets cleanly.
        assert_eq!(
            service
                .reorder_folders(&work.id, None, &[alpha.id.clone(), projects.id.clone()])
                .unwrap_err()
                .code,
            ErrorCode::Validation
        );
        service
            .reorder_folders(
                &work.id,
                Some(&projects.id),
                &[beta.id.clone(), alpha.id.clone()],
            )
            .unwrap();
        let wf = service.mail_folders(&work.id).unwrap();
        assert_eq!(by_name(&wf, "Beta").sort_order, Some(0));
        assert_eq!(by_name(&wf, "Alpha").sort_order, Some(1));

        service.reset_folder_order(&work.id, None).unwrap();
        let wf = service.mail_folders(&work.id).unwrap();
        assert_eq!(by_name(&wf, "Beta").sort_order, None);
        assert_eq!(by_name(&wf, "Alpha").sort_order, None);
    }

    fn pop3_account_request() -> CreateAccountRequest {
        serde_json::from_value(serde_json::json!({
            "requestId": Uuid::new_v4().to_string(),
            "config": {
                "displayName": "POP3",
                "emailAddress": "pop@example.test",
                "providerId": null,
                "backend": "pop3",
                "pop3": {
                    "host": "127.0.0.1",
                    "port": 110,
                    "tls": "none",
                    "username": "pop",
                    "leaveOnServer": "keepForever",
                    "deleteOnServerWhenDeletedLocally": false
                },
                "authentication": {
                    "kind": "password",
                    "mode": "pop3",
                    "password": { "action": "replace", "value": "secret" }
                },
                "route": { "kind": "direct" }
            }
        }))
        .unwrap()
    }

    #[test]
    fn keep_offline_preference_validates_supported_folders_and_persists() {
        let dir = TempDir::new().unwrap();
        let mut service =
            AccountService::open(dir.path(), std::sync::Arc::new(MemorySecrets::default()))
                .unwrap();
        let work = service
            .create(imap_account_request("imap.work.example"))
            .unwrap();
        let pop3 = service.create(pop3_account_request()).unwrap();
        service
            .store_folders(
                &work.id,
                &work.mailbox_source_id,
                &[
                    record(
                        "INBOX",
                        None,
                        "INBOX",
                        Some("/"),
                        FolderRole::Inbox,
                        true,
                        &[],
                    ),
                    record(
                        "Projects",
                        None,
                        "Projects",
                        Some("/"),
                        FolderRole::Other,
                        true,
                        &[],
                    ),
                    record(
                        "Container",
                        None,
                        "Container",
                        Some("/"),
                        FolderRole::Other,
                        false,
                        &["\\Noselect"],
                    ),
                    record(
                        "Starred",
                        None,
                        "Starred",
                        Some("/"),
                        FolderRole::Other,
                        true,
                        &["\\Flagged"],
                    ),
                ],
            )
            .unwrap();
        service
            .store_folders(
                &pop3.id,
                &pop3.mailbox_source_id,
                &[record(
                    "INBOX",
                    None,
                    "INBOX",
                    None,
                    FolderRole::Inbox,
                    true,
                    &[],
                )],
            )
            .unwrap();
        let work_folders = service.mail_folders(&work.id).unwrap();
        let by_name = |folders: &[Folder], name: &str| {
            folders.iter().find(|f| f.name == name).cloned().unwrap()
        };
        let inbox = by_name(&work_folders, "INBOX");
        let projects = by_name(&work_folders, "Projects");
        let container = by_name(&work_folders, "Container");
        let starred = by_name(&work_folders, "Starred");
        let pop3_inbox = by_name(&service.mail_folders(&pop3.id).unwrap(), "INBOX");

        for rejected in [&container, &starred, &pop3_inbox] {
            assert_eq!(
                service
                    .set_folder_preferences(&FolderPreferencePatch {
                        folder_id: rejected.id.clone(),
                        keep_offline: Some(true),
                        ..Default::default()
                    })
                    .unwrap_err()
                    .code,
                ErrorCode::Unsupported,
                "{} must not accept keep_offline",
                rejected.name
            );
        }

        // Remote selectable IMAP folders (including Inbox) can be kept offline,
        // and the preference coexists with other local preferences.
        let (kept, _, _) = service
            .set_folder_preferences(&FolderPreferencePatch {
                folder_id: projects.id.clone(),
                keep_offline: Some(true),
                pinned: Some(true),
                hidden: Some(true),
                ..Default::default()
            })
            .unwrap();
        assert!(kept.keep_offline);
        assert_eq!(kept.pinned_position, Some(0));
        assert!(kept.hidden);
        let (inbox_kept, _, _) = service
            .set_folder_preferences(&FolderPreferencePatch {
                folder_id: inbox.id.clone(),
                keep_offline: Some(true),
                ..Default::default()
            })
            .unwrap();
        assert!(inbox_kept.keep_offline);
        let listed = service.mail_folders(&work.id).unwrap();
        assert!(by_name(&listed, "Projects").keep_offline);
        assert!(by_name(&listed, "INBOX").keep_offline);

        // Turning keep_offline off keeps the other preferences and the row.
        let (unkept, _, _) = service
            .set_folder_preferences(&FolderPreferencePatch {
                folder_id: projects.id.clone(),
                keep_offline: Some(false),
                ..Default::default()
            })
            .unwrap();
        assert!(!unkept.keep_offline);
        assert!(unkept.hidden);
        assert_eq!(unkept.pinned_position, Some(0));

        // Local folders are never eligible for keep_offline.
        let local = service.create_local_folder("LocalOnly", None).unwrap();
        assert_eq!(
            service
                .set_folder_preferences(&FolderPreferencePatch {
                    folder_id: local.id.clone(),
                    keep_offline: Some(true),
                    ..Default::default()
                })
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );
    }

    #[test]
    fn reset_folder_order_preserves_keep_offline_only_preference() {
        let dir = TempDir::new().unwrap();
        let mut service =
            AccountService::open(dir.path(), std::sync::Arc::new(MemorySecrets::default()))
                .unwrap();
        let work = service
            .create(imap_account_request("imap.order.example"))
            .unwrap();
        service
            .store_folders(
                &work.id,
                &work.mailbox_source_id,
                &[
                    record(
                        "INBOX",
                        None,
                        "INBOX",
                        Some("/"),
                        FolderRole::Inbox,
                        true,
                        &[],
                    ),
                    record(
                        "Projects",
                        None,
                        "Projects",
                        Some("/"),
                        FolderRole::Other,
                        true,
                        &[],
                    ),
                ],
            )
            .unwrap();
        let folders = service.mail_folders(&work.id).unwrap();
        let projects = folders
            .iter()
            .find(|f| f.name == "Projects")
            .unwrap()
            .clone();
        service
            .set_folder_preferences(&FolderPreferencePatch {
                folder_id: projects.id.clone(),
                keep_offline: Some(true),
                ..Default::default()
            })
            .unwrap();
        service.reset_folder_order(&work.id, None).unwrap();
        let after = service.mail_folders(&work.id).unwrap();
        assert!(
            after
                .iter()
                .find(|f| f.id == projects.id)
                .unwrap()
                .keep_offline,
            "resetting folder order must not drop a keep_offline preference"
        );
    }

    #[test]
    fn offline_estimate_rejects_virtual_mirrors_and_ignores_folder_uid_validity() {
        let dir = TempDir::new().unwrap();
        let mut service =
            AccountService::open(dir.path(), std::sync::Arc::new(MemorySecrets::default()))
                .unwrap();
        let work = service
            .create(imap_account_request("imap.estimate.example"))
            .unwrap();
        service
            .store_folders(
                &work.id,
                &work.mailbox_source_id,
                &[
                    record(
                        "INBOX",
                        None,
                        "INBOX",
                        Some("/"),
                        FolderRole::Inbox,
                        true,
                        &[],
                    ),
                    record(
                        "Starred",
                        None,
                        "Starred",
                        Some("/"),
                        FolderRole::Other,
                        true,
                        &["\\Flagged"],
                    ),
                    record(
                        "Archive",
                        None,
                        "Archive",
                        Some("/"),
                        FolderRole::Other,
                        true,
                        &[],
                    ),
                ],
            )
            .unwrap();
        let folders = service.mail_folders(&work.id).unwrap();
        let starred = folders
            .iter()
            .find(|f| f.name == "Starred")
            .unwrap()
            .clone();
        let archive = folders
            .iter()
            .find(|f| f.name == "Archive")
            .unwrap()
            .clone();

        assert_eq!(
            service.offline_estimate(&starred.id).unwrap_err().code,
            ErrorCode::Unsupported,
            "virtual mirror folders cannot be kept offline or estimated"
        );

        // Proxy backends (EWS / Graph) store no uid_validity on the folder;
        // history completeness must come from the cursor alone.
        assert!(
            !service
                .offline_estimate(&archive.id)
                .unwrap()
                .history_complete
        );
        let db = &mut service.storage_mut().db;
        db.execute(
            "UPDATE folders SET uid_validity = NULL WHERE id = ?1",
            [&archive.id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO folder_sync_cursors(folder_id, uid_validity, window_start,
             window_capped, backfill_done, highest_uid, updated_at, history_complete)
             VALUES (?1, 1, '2026-01-01', 0, 1, 5, '2026-10-19T00:00:00.000Z', 1)",
            [&archive.id],
        )
        .unwrap();
        assert!(
            service
                .offline_estimate(&archive.id)
                .unwrap()
                .history_complete
        );
    }

    #[test]
    fn folder_preferences_survive_rename_and_cascade_on_delete() {
        let dir = TempDir::new().unwrap();
        let mut service =
            AccountService::open(dir.path(), std::sync::Arc::new(MemorySecrets::default()))
                .unwrap();
        let folder = service.create_local_folder("BeforeRename", None).unwrap();
        service
            .set_folder_preferences(&FolderPreferencePatch {
                folder_id: folder.id.clone(),
                pinned: Some(true),
                hidden: Some(true),
                ..Default::default()
            })
            .unwrap();
        let renamed = service
            .rename_local_folder(&folder.id, "AfterRename")
            .unwrap();
        assert_eq!(renamed.name, "AfterRename");
        assert!(renamed.hidden);
        assert!(renamed.pinned_position.is_some());
        let count: i64 = service
            .storage()
            .db
            .query_row(
                "SELECT COUNT(*) FROM folder_preferences WHERE folder_id = ?1",
                [&folder.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);

        service.delete_local_folder(&folder.id).unwrap();
        let count: i64 = service
            .storage()
            .db
            .query_row(
                "SELECT COUNT(*) FROM folder_preferences WHERE folder_id = ?1",
                [&folder.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            count, 0,
            "deleting a folder must cascade to its preferences"
        );
    }

    #[test]
    fn offline_storage_accounting_and_clear_cover_pinned_and_cached_remote_bodies() {
        let dir = TempDir::new().unwrap();
        let mut service =
            AccountService::open(dir.path(), std::sync::Arc::new(MemorySecrets::default()))
                .unwrap();
        let account = service
            .create(imap_account_request("imap.offline.example"))
            .unwrap();
        service
            .store_folders(
                &account.id,
                &account.mailbox_source_id,
                &[
                    record(
                        "INBOX",
                        None,
                        "INBOX",
                        Some("/"),
                        FolderRole::Inbox,
                        true,
                        &[],
                    ),
                    record(
                        "Archive",
                        None,
                        "Archive",
                        Some("/"),
                        FolderRole::Other,
                        true,
                        &[],
                    ),
                ],
            )
            .unwrap();
        let folders = service.mail_folders(&account.id).unwrap();
        let inbox = folders.iter().find(|f| f.name == "INBOX").unwrap().clone();
        let archive = folders
            .iter()
            .find(|f| f.name == "Archive")
            .unwrap()
            .clone();
        service
            .set_folder_preferences(&FolderPreferencePatch {
                folder_id: inbox.id.clone(),
                keep_offline: Some(true),
                ..Default::default()
            })
            .unwrap();
        let local_folder = service.create_local_folder("Saved", None).unwrap();
        let hash = "a".repeat(64);
        let cache_hash = "b".repeat(64);
        let local_hash = "c".repeat(64);
        {
            let db = &mut service.storage_mut().db;
            db.execute(
                "INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                 subject, from_address, to_addresses, cc_addresses, reply_to_addresses, received_at,
                 size, is_read, is_flagged, flags, has_attachment, remote_state, updated_at,
                 body_state, body_retention, sync_link_state)
                 VALUES ('m-offline', ?1, ?2, ?3, 7, 1, 's', 'x@example.test', '[]', '[]', '[]',
                 '2026-10-19T00:00:00.000Z', 1234, 0, 0, '[]', 0, 'present', 't', 'ready', 'pinned', 'linked')",
                rusqlite::params![account.id, account.mailbox_source_id, inbox.id],
            )
            .unwrap();
            db.execute(
                "INSERT INTO message_bodies(message_id, raw_sha256, raw_size, plain_text,
                 sanitizer_version, links, remote_images_blocked, truncated, fetched_at, is_partial)
                 VALUES ('m-offline', ?1, 1234, 'body', 1, '[]', 0, 0, 't', 0)",
                [&hash],
            )
            .unwrap();
            // A header-only missing row must never be counted or cleared.
            db.execute(
                "INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                 subject, from_address, to_addresses, cc_addresses, reply_to_addresses, received_at,
                 size, is_read, is_flagged, flags, has_attachment, remote_state, updated_at,
                 body_state, body_retention, sync_link_state)
                 VALUES ('m-missing', ?1, ?2, ?3, 7, 2, 's', 'x@example.test', '[]', '[]', '[]',
                 '2026-10-19T00:00:00.000Z', 777, 0, 0, '[]', 0, 'present', 't', 'missing', 'cache', 'linked')",
                rusqlite::params![account.id, account.mailbox_source_id, inbox.id],
            )
            .unwrap();
            // A cache-retained remote body in another folder IS included in offline storage.
            db.execute(
                "INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                 subject, from_address, to_addresses, cc_addresses, reply_to_addresses, received_at,
                 size, is_read, is_flagged, flags, has_attachment, remote_state, updated_at,
                 body_state, body_retention, sync_link_state)
                 VALUES ('m-cache', ?1, ?2, ?3, 7, 1, 's', 'x@example.test', '[]', '[]', '[]',
                 '2026-10-19T00:00:00.000Z', 900, 0, 0, '[]', 0, 'present', 't', 'ready', 'cache', 'linked')",
                rusqlite::params![account.id, account.mailbox_source_id, archive.id],
            )
            .unwrap();
            db.execute(
                "INSERT INTO message_bodies(message_id, raw_sha256, raw_size, plain_text,
                 sanitizer_version, links, remote_images_blocked, truncated, fetched_at, is_partial)
                 VALUES ('m-cache', ?1, 900, 'body', 1, '[]', 0, 0, 't', 0)",
                [&cache_hash],
            )
            .unwrap();
            // An authoritative local-folder body must never be counted or cleared.
            let (local_account_id, local_source_id): (String, String) = db
                .query_row(
                    "SELECT account_id, mailbox_source_id FROM folders WHERE id = ?1",
                    [&local_folder.id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            db.execute(
                "INSERT INTO messages(id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                 subject, from_address, to_addresses, cc_addresses, reply_to_addresses, received_at,
                 size, is_read, is_flagged, flags, has_attachment, remote_state, updated_at,
                 body_state, body_retention, sync_link_state)
                 VALUES ('m-local', ?1, ?2, ?3, 1, 1, 's', 'x@example.test', '[]', '[]', '[]',
                 '2026-10-19T00:00:00.000Z', 500, 0, 0, '[]', 0, 'present', 't', 'ready', 'authoritative', 'local_only')",
                rusqlite::params![local_account_id, local_source_id, local_folder.id],
            )
            .unwrap();
            db.execute(
                "INSERT INTO message_bodies(message_id, raw_sha256, raw_size, plain_text,
                 sanitizer_version, links, remote_images_blocked, truncated, fetched_at, is_partial)
                 VALUES ('m-local', ?1, 500, 'body', 1, '[]', 0, 0, 't', 0)",
                [&local_hash],
            )
            .unwrap();
        }
        let summary = service.offline_storage_summary().unwrap();
        assert_eq!(summary.total_bytes, 2134);
        assert_eq!(summary.total_messages, 2);
        assert_eq!(summary.folders.len(), 2);
        let inbox_summary = summary
            .folders
            .iter()
            .find(|f| f.folder_id == inbox.id)
            .unwrap();
        assert!(inbox_summary.keep_offline);
        assert_eq!(inbox_summary.bytes, 1234);
        let archive_summary = summary
            .folders
            .iter()
            .find(|f| f.folder_id == archive.id)
            .unwrap();
        assert!(!archive_summary.keep_offline);
        assert_eq!(archive_summary.bytes, 900);

        let cleared = service.offline_clear_folder(&inbox.id).unwrap();
        assert!(!cleared.keep_offline);
        let db = &service.storage().db;
        let (state, retention): (String, String) = db
            .query_row(
                "SELECT body_state, body_retention FROM messages WHERE id = 'm-offline'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(state, "missing");
        assert_eq!(retention, "cache");
        let body_rows: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM message_bodies WHERE message_id = 'm-offline'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(body_rows, 0);
        let retired: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM blob_retirements WHERE raw_sha256 = ?1 AND reason = 'offline_cache_cleared'",
                [&hash],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(retired, 1);
        let missing_state: (String, String) = db
            .query_row(
                "SELECT body_state, body_retention FROM messages WHERE id = 'm-missing'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(missing_state, ("missing".to_string(), "cache".to_string()));
        // Other folders and authoritative local content stay untouched.
        let cache_state: (String, String) = db
            .query_row(
                "SELECT body_state, body_retention FROM messages WHERE id = 'm-cache'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(cache_state, ("ready".to_string(), "cache".to_string()));
        let local_state: (String, String) = db
            .query_row(
                "SELECT body_state, body_retention FROM messages WHERE id = 'm-local'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            local_state,
            ("ready".to_string(), "authoritative".to_string())
        );
        assert_eq!(service.offline_storage_summary().unwrap().total_bytes, 900);

        let freed_messages = service.offline_clear_all().unwrap();
        assert_eq!(freed_messages, 1);
        let after_all = service.offline_storage_summary().unwrap();
        assert_eq!(after_all.total_bytes, 0);
        assert_eq!(after_all.total_messages, 0);
        assert!(after_all.folders.is_empty());
        let db = &service.storage().db;
        let cache_after: (String, String) = db
            .query_row(
                "SELECT body_state, body_retention FROM messages WHERE id = 'm-cache'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(cache_after, ("missing".to_string(), "cache".to_string()));
        let cache_retired: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM blob_retirements WHERE raw_sha256 = ?1 AND reason = 'offline_cache_cleared_all'",
                [&cache_hash],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(cache_retired, 1);
        let missing_after: (String, String) = db
            .query_row(
                "SELECT body_state, body_retention FROM messages WHERE id = 'm-missing'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(missing_after, ("missing".to_string(), "cache".to_string()));
        let local_after: (String, String) = db
            .query_row(
                "SELECT body_state, body_retention FROM messages WHERE id = 'm-local'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            local_after,
            ("ready".to_string(), "authoritative".to_string())
        );
        let local_body_rows: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM message_bodies WHERE message_id = 'm-local'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(local_body_rows, 1);
    }
}
