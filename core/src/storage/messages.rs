//! Cached message headers and committed per-folder synchronization progress.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{Connection, OptionalExtension, Row, params, params_from_iter, types::Value};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Storage, contacts::SENDER_NAME_KEY_SQL, decode, encode};
use crate::{
    AppError, ErrorCode,
    events::NewMailMessage,
    mail::{
        ArchiveScope, AttachmentSummary, BlockedScope, BodyFailureCode, BodyRetention, BodyState,
        CategoryGroup, ConversationPage, Coverage, EmailBody, EmailDetail, EmailListQuery,
        EmailPage, EmailRecipients, EmailSelection, EmailSummary, FolderOrigin, FolderRole,
        LOCAL_SENT_PREFIX, MailAddress, MailCategory, OfflineState, PreviewState,
        ReminderViewFilter, SelectedEmail, SenderGroup, SetAsideScope, SnoozeScope, SyncLinkState,
        ThreadGroup, ThreadParticipant,
    },
    sync::headers::MessageRecord,
};

mod backfill;
pub(super) mod label_groups;
pub(crate) use backfill::{ReopenHistoryOutcome, covers_date};
mod overview;
pub(crate) mod provider;
mod sent_copies;

pub(crate) use backfill::BackfillFolderJob;
pub(crate) use overview::{
    CodeSource, NewMailRows, OverviewScope, SenderCount, SentRecipient, SnoozeOverviewRows,
    TopSender, is_awaiting_reply_email_on,
};

/// The folder a message shows in: where it is moving to, else where it is.
macro_rules! shown_folder {
    () => {
        shown_folder!("m")
    };
    ($m:literal) => {
        concat!(
            "COALESCE((SELECT v.target_folder_id FROM message_moves v WHERE v.message_id = ",
            $m,
            ".id), ",
            $m,
            ".folder_id)"
        )
    };
}

/// An inbox message is archived locally when `message_archives` holds its
/// exact organization key for the account's current source.
/// Only inbox-role folders count, so a copy elsewhere is never archived.
macro_rules! archived_sql {
    () => {
        "(f.role = 'inbox' AND NOT EXISTS (SELECT 1 FROM message_moves moving WHERE moving.message_id = m.id) AND EXISTS (SELECT 1 FROM message_archives r WHERE r.account_id = m.account_id AND r.mailbox_source_id = m.mailbox_source_id AND r.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=m.id)))"
    };
    ($m:literal, $f:literal) => {
        concat!(
            "(",
            $f,
            ".role = 'inbox' AND NOT EXISTS (SELECT 1 FROM message_moves moving WHERE moving.message_id = ",
            $m,
            ".id) AND EXISTS (SELECT 1 FROM message_archives r WHERE r.account_id = ",
            $m,
            ".account_id AND r.mailbox_source_id = ",
            $m,
            ".mailbox_source_id AND r.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=",
            $m,
            ".id)))"
        )
    };
}
pub(super) use archived_sql;

/// An inbox message is actively snoozed when `message_snoozes` holds its
/// exact organization key for the account's current source
/// with a non-null `snoozed_until`.
macro_rules! snoozed_sql {
    () => {
        "(f.role = 'inbox' AND NOT EXISTS (SELECT 1 FROM message_moves moving WHERE moving.message_id = m.id) AND EXISTS (SELECT 1 FROM message_snoozes s WHERE s.account_id = m.account_id AND s.mailbox_source_id = m.mailbox_source_id AND s.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=m.id) AND s.snoozed_until IS NOT NULL))"
    };
    ($m:literal, $f:literal) => {
        concat!(
            "(",
            $f,
            ".role = 'inbox' AND NOT EXISTS (SELECT 1 FROM message_moves moving WHERE moving.message_id = ",
            $m,
            ".id) AND EXISTS (SELECT 1 FROM message_snoozes s WHERE s.account_id = ",
            $m,
            ".account_id AND s.mailbox_source_id = ",
            $m,
            ".mailbox_source_id AND s.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=",
            $m,
            ".id) AND s.snoozed_until IS NOT NULL))"
        )
    };
}
pub(super) use snoozed_sql;

/// An inbox message is set aside locally when `message_set_aside` holds its
/// exact organization key for the account's current source.
macro_rules! set_aside_sql {
    () => {
        "(f.role = 'inbox' AND NOT EXISTS (SELECT 1 FROM message_moves moving WHERE moving.message_id = m.id) AND EXISTS (SELECT 1 FROM message_set_aside sa WHERE sa.account_id = m.account_id AND sa.mailbox_source_id = m.mailbox_source_id AND sa.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=m.id)))"
    };
    ($m:literal, $f:literal) => {
        concat!(
            "(",
            $f,
            ".role = 'inbox' AND NOT EXISTS (SELECT 1 FROM message_moves moving WHERE moving.message_id = ",
            $m,
            ".id) AND EXISTS (SELECT 1 FROM message_set_aside sa WHERE sa.account_id = ",
            $m,
            ".account_id AND sa.mailbox_source_id = ",
            $m,
            ".mailbox_source_id AND sa.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=",
            $m,
            ".id)))"
        )
    };
}
pub(super) use set_aside_sql;

/// An inbox message that was snoozed and has since awakened (`snoozed_until IS NULL`
/// and `awakened_at IS NOT NULL`).
macro_rules! awakened_sql {
    () => {
        "(f.role = 'inbox' AND NOT EXISTS (SELECT 1 FROM message_moves moving WHERE moving.message_id = m.id) AND EXISTS (SELECT 1 FROM message_snoozes s WHERE s.account_id = m.account_id AND s.mailbox_source_id = m.mailbox_source_id AND s.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=m.id) AND s.snoozed_until IS NULL AND s.awakened_at IS NOT NULL))"
    };
}

/// Global sender rule predicates matched on ASCII-lowercased `from_address`.
#[allow(unused_macros)]
macro_rules! priority_sql {
    () => {
        "EXISTS (SELECT 1 FROM sender_rules sr WHERE sr.address = lower(m.from_address) AND sr.is_priority = 1)"
    };
    ($m:literal) => {
        concat!(
            "EXISTS (SELECT 1 FROM sender_rules sr WHERE sr.address = lower(",
            $m,
            ".from_address) AND sr.is_priority = 1)"
        )
    };
}

macro_rules! blocked_sql {
    () => {
        "EXISTS (SELECT 1 FROM sender_rules sr WHERE sr.address = lower(m.from_address) AND sr.is_blocked = 1)"
    };
    ($m:literal) => {
        concat!(
            "EXISTS (SELECT 1 FROM sender_rules sr WHERE sr.address = lower(",
            $m,
            ".from_address) AND sr.is_blocked = 1)"
        )
    };
}
pub(super) use blocked_sql;

// Only ready bodies can change OfflineState based on the partial marker. A
// mailbox-wide probe for is_partial = 1 would scan every fully cached body.
macro_rules! partial_body_sql {
    () => {
        "CASE WHEN m.body_state = 'ready' THEN EXISTS (SELECT 1 FROM message_bodies b WHERE b.message_id = m.id AND b.is_partial = 1) ELSE 0 END"
    };
}

macro_rules! effective_category_sql {
    () => {
        $crate::storage::messages::effective_category_sql!("m")
    };
    ($m:literal) => {
        concat!(
            "COALESCE(",
            "(SELECT mc.id FROM message_category_overrides mco ",
            "JOIN mail_categories mc ON mc.id = mco.category_id AND mc.enabled = 1 ",
            "WHERE mco.account_id = ",
            $m,
            ".account_id AND mco.mailbox_source_id = ",
            $m,
            ".mailbox_source_id AND mco.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=",
            $m,
            ".id)), ",
            "(SELECT mc.id FROM message_assigned_categories mac ",
            "JOIN mail_categories mc ON mc.id = mac.category_id AND mc.enabled = 1 ",
            "WHERE mac.account_id = ",
            $m,
            ".account_id AND mac.mailbox_source_id = ",
            $m,
            ".mailbox_source_id AND mac.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=",
            $m,
            ".id) AND mac.source = 'rule'), ",
            "(SELECT mc.id FROM mail_categories mc WHERE mc.id = ",
            $m,
            ".rule_category AND mc.enabled = 1), ",
            "(SELECT mc.id FROM sender_rules sr ",
            "JOIN mail_categories mc ON mc.id = sr.category_override AND mc.enabled = 1 ",
            "WHERE sr.address = lower(",
            $m,
            ".from_address)), ",
            "(SELECT mc.id FROM message_assigned_categories mac ",
            "JOIN mail_categories mc ON mc.id = mac.category_id AND mc.enabled = 1 ",
            "WHERE mac.account_id = ",
            $m,
            ".account_id AND mac.mailbox_source_id = ",
            $m,
            ".mailbox_source_id AND mac.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=",
            $m,
            ".id) AND mac.source = 'auto'), ",
            "(SELECT mc.id FROM mail_categories mc WHERE mc.id = ",
            $m,
            ".detected_category AND mc.enabled = 1), ",
            "'personal')"
        )
    };
}
pub(super) use effective_category_sql;

macro_rules! in_main_list_sql {
    () => {
        $crate::storage::messages::in_main_list_sql!("m", "f")
    };
    ($m:literal, $f:literal) => {
        concat!(
            "(NOT EXISTS (SELECT 1 FROM mail_categories mc WHERE mc.id = ",
            $crate::storage::messages::effective_category_sql!($m),
            " AND mc.enabled = 1 AND mc.fold_in_focused = 1)",
            " OR EXISTS (SELECT 1 FROM sender_rules sr WHERE sr.address = lower(",
            $m,
            ".from_address) AND (sr.is_priority = 1 OR sr.show_in_main_list = 1))",
            " OR (",
            $m,
            ".is_code_candidate = 1 AND ",
            $m,
            ".received_at >= ?)",
            " OR (",
            $f,
            ".role = 'inbox' AND EXISTS (SELECT 1 FROM message_snoozes s WHERE s.account_id = ",
            $m,
            ".account_id AND s.mailbox_source_id = ",
            $m,
            ".mailbox_source_id AND s.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=",
            $m,
            ".id) AND s.snoozed_until IS NULL AND s.awakened_at IS NOT NULL AND s.reminder_dismissed = 0)))"
        )
    };
}
pub(super) use in_main_list_sql;

pub(super) fn verification_code_cutoff() -> String {
    (chrono::Utc::now() - chrono::Duration::minutes(15))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn sql_quote_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Per-query, same-connection snapshot of small configuration/state tables so
/// SQL generators can prune empty-table correlated subqueries without changing
/// any observable semantics or shifting bound parameter indices.
#[derive(Clone, Debug)]
pub(super) struct CategoryQueryPlan {
    has_overrides: bool,
    has_rule_assigned: bool,
    has_auto_assigned: bool,
    has_sender_category_override: bool,
    has_disabled_categories: bool,
    has_priority_or_main_list_sender: bool,
    has_awakened_unacknowledged_snooze: bool,
    folded_category_ids: Vec<String>,
}

impl CategoryQueryPlan {
    pub(super) fn load(conn: &Connection) -> Result<Self, AppError> {
        let (
            has_overrides,
            has_rule_assigned,
            has_auto_assigned,
            has_sender_category_override,
            has_disabled_categories,
            has_priority_or_main_list_sender,
            has_awakened_unacknowledged_snooze,
        ): (bool, bool, bool, bool, bool, bool, bool) = conn
            .prepare_cached(
                "SELECT
                   EXISTS(SELECT 1 FROM message_category_overrides),
                   EXISTS(SELECT 1 FROM message_assigned_categories WHERE source = 'rule'),
                   EXISTS(SELECT 1 FROM message_assigned_categories WHERE source = 'auto'),
                   EXISTS(SELECT 1 FROM sender_rules WHERE category_override IS NOT NULL),
                   EXISTS(SELECT 1 FROM mail_categories WHERE enabled = 0),
                   EXISTS(SELECT 1 FROM sender_rules WHERE is_priority = 1 OR show_in_main_list = 1),
                   EXISTS(SELECT 1 FROM message_snoozes WHERE snoozed_until IS NULL AND awakened_at IS NOT NULL AND reminder_dismissed = 0)",
            )?
            .query_row([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            })?;
        let mut stmt = conn.prepare_cached(
            "SELECT id FROM mail_categories WHERE enabled = 1 AND fold_in_focused = 1",
        )?;
        let folded_category_ids = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Self {
            has_overrides,
            has_rule_assigned,
            has_auto_assigned,
            has_sender_category_override,
            has_disabled_categories,
            has_priority_or_main_list_sender,
            has_awakened_unacknowledged_snooze,
            folded_category_ids,
        })
    }

    /// Parameter-free SQL expression equivalent to `effective_category_sql!(m)`.
    pub(super) fn effective_category_sql(&self, m: &str) -> String {
        if !self.has_overrides
            && !self.has_rule_assigned
            && !self.has_auto_assigned
            && !self.has_sender_category_override
            && !self.has_disabled_categories
        {
            return format!("COALESCE({m}.rule_category, {m}.detected_category)");
        }
        let mut arms: Vec<String> = Vec::with_capacity(7);
        if self.has_overrides {
            arms.push(format!(
                "(SELECT mc.id FROM message_category_overrides mco \
                 JOIN mail_categories mc ON mc.id = mco.category_id AND mc.enabled = 1 \
                 WHERE mco.account_id = {m}.account_id AND mco.mailbox_source_id = {m}.mailbox_source_id \
                 AND mco.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id={m}.id))"
            ));
        }
        if self.has_rule_assigned {
            arms.push(format!(
                "(SELECT mc.id FROM message_assigned_categories mac \
                 JOIN mail_categories mc ON mc.id = mac.category_id AND mc.enabled = 1 \
                 WHERE mac.account_id = {m}.account_id AND mac.mailbox_source_id = {m}.mailbox_source_id \
                 AND mac.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id={m}.id) AND mac.source = 'rule')"
            ));
        }
        if self.has_disabled_categories {
            arms.push(format!(
                "(SELECT mc.id FROM mail_categories mc WHERE mc.id = {m}.rule_category AND mc.enabled = 1)"
            ));
        } else {
            arms.push(format!("{m}.rule_category"));
        }
        if self.has_sender_category_override {
            arms.push(format!(
                "(SELECT mc.id FROM sender_rules sr \
                 JOIN mail_categories mc ON mc.id = sr.category_override AND mc.enabled = 1 \
                 WHERE sr.address = lower({m}.from_address))"
            ));
        }
        if self.has_auto_assigned {
            arms.push(format!(
                "(SELECT mc.id FROM message_assigned_categories mac \
                 JOIN mail_categories mc ON mc.id = mac.category_id AND mc.enabled = 1 \
                 WHERE mac.account_id = {m}.account_id AND mac.mailbox_source_id = {m}.mailbox_source_id \
                 AND mac.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id={m}.id) AND mac.source = 'auto')"
            ));
        }
        if self.has_disabled_categories {
            arms.push(format!(
                "(SELECT mc.id FROM mail_categories mc WHERE mc.id = {m}.detected_category AND mc.enabled = 1)"
            ));
        } else {
            arms.push(format!("{m}.detected_category"));
        }
        arms.push("'personal'".to_owned());
        format!("COALESCE({})", arms.join(", "))
    }

    /// SQL expression equivalent to `in_main_list_sql!(m, f)` with **exactly one**
    /// anonymous `?` placeholder for `code_cutoff` (preserving caller bindings).
    pub(super) fn in_main_list_sql(&self, m: &str, f: &str) -> String {
        let mut disjuncts: Vec<String> = Vec::with_capacity(4);
        if self.folded_category_ids.is_empty() {
            disjuncts.push("1 = 1".to_owned());
        } else {
            let cat = self.effective_category_sql(m);
            let list = self
                .folded_category_ids
                .iter()
                .map(|id| sql_quote_literal(id))
                .collect::<Vec<_>>()
                .join(", ");
            disjuncts.push(format!("{cat} NOT IN ({list})"));
        }
        if self.has_priority_or_main_list_sender {
            disjuncts.push(format!(
                "EXISTS (SELECT 1 FROM sender_rules sr WHERE sr.address = lower({m}.from_address) AND (sr.is_priority = 1 OR sr.show_in_main_list = 1))"
            ));
        }
        // Always include the code-candidate disjunct so the bound `?` count is always 1.
        disjuncts.push(format!(
            "({m}.is_code_candidate = 1 AND {m}.received_at >= ?)"
        ));
        if self.has_awakened_unacknowledged_snooze {
            disjuncts.push(format!(
                "({f}.role = 'inbox' AND EXISTS (SELECT 1 FROM message_snoozes s WHERE s.account_id = {m}.account_id AND s.mailbox_source_id = {m}.mailbox_source_id AND s.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id={m}.id) AND s.snoozed_until IS NULL AND s.awakened_at IS NOT NULL AND s.reminder_dismissed = 0))"
            ));
        }
        format!("({})", disjuncts.join(" OR "))
    }
}

/// Same-connection snapshot of small overlay tables so list/select/conversation
/// queries skip correlated EXISTS subqueries on empty tables.
#[derive(Clone, Debug)]
pub(super) struct QueryTablePresence {
    pub(super) has_deletions: bool,
    pub(super) has_pending_flag_changes: bool,
    pub(super) has_moves: bool,
    pub(super) has_archives: bool,
    pub(super) has_active_snoozes: bool,
    pub(super) has_set_aside: bool,
    pub(super) has_priority_senders: bool,
    pub(super) has_blocked_senders: bool,
    pub(super) cat: CategoryQueryPlan,
}

impl QueryTablePresence {
    pub(super) fn load(conn: &Connection) -> Result<Self, AppError> {
        let (
            has_deletions,
            has_pending_flag_changes,
            has_moves,
            has_archives,
            has_active_snoozes,
            has_set_aside,
            has_priority_senders,
            has_blocked_senders,
        ): (bool, bool, bool, bool, bool, bool, bool, bool) = conn
            .prepare_cached(
                "SELECT
                   EXISTS(SELECT 1 FROM message_deletions),
                   EXISTS(SELECT 1 FROM flag_changes WHERE state = 'pending'),
                   EXISTS(SELECT 1 FROM message_moves),
                   EXISTS(SELECT 1 FROM message_archives),
                   EXISTS(SELECT 1 FROM message_snoozes WHERE snoozed_until IS NOT NULL),
                   EXISTS(SELECT 1 FROM message_set_aside),
                   EXISTS(SELECT 1 FROM sender_rules WHERE is_priority = 1),
                   EXISTS(SELECT 1 FROM sender_rules WHERE is_blocked = 1)",
            )?
            .query_row([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ))
            })?;
        let cat = CategoryQueryPlan::load(conn)?;
        Ok(Self {
            has_deletions,
            has_pending_flag_changes,
            has_moves,
            has_archives,
            has_active_snoozes,
            has_set_aside,
            has_priority_senders,
            has_blocked_senders,
            cat,
        })
    }

    pub(super) fn visible_messages(&self, source: &str) -> String {
        let del_guard = if self.has_deletions {
            " AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)"
        } else {
            ""
        };
        format!(
            "{source} JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id \
             JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id \
             WHERE m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1{del_guard}"
        )
    }

    pub(super) fn shown_folder(&self, m: &str) -> String {
        if self.has_moves {
            format!(
                "COALESCE((SELECT v.target_folder_id FROM message_moves v WHERE v.message_id = {m}.id), {m}.folder_id)"
            )
        } else {
            format!("{m}.folder_id")
        }
    }

    // A pending move temporarily takes precedence over local inbox state.
    // Keep the rows intact so cancelling or returning the batch restores them.
    fn stationary_inbox(&self, m: &str, f: &str) -> String {
        if self.has_moves {
            format!(
                "{f}.role = 'inbox' AND NOT EXISTS (SELECT 1 FROM message_moves moving WHERE moving.message_id = {m}.id)"
            )
        } else {
            format!("{f}.role = 'inbox'")
        }
    }

    pub(super) fn archived_sql(&self, m: &str, f: &str) -> String {
        if self.has_archives {
            let stationary = self.stationary_inbox(m, f);
            format!(
                "({stationary} AND EXISTS (SELECT 1 FROM message_archives r WHERE r.account_id = {m}.account_id AND r.mailbox_source_id = {m}.mailbox_source_id AND r.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id={m}.id)))"
            )
        } else {
            "0".to_owned()
        }
    }

    pub(super) fn snoozed_sql(&self, m: &str, f: &str) -> String {
        if self.has_active_snoozes {
            let stationary = self.stationary_inbox(m, f);
            format!(
                "({stationary} AND EXISTS (SELECT 1 FROM message_snoozes s WHERE s.account_id = {m}.account_id AND s.mailbox_source_id = {m}.mailbox_source_id AND s.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id={m}.id) AND s.snoozed_until IS NOT NULL))"
            )
        } else {
            "0".to_owned()
        }
    }

    pub(super) fn set_aside_sql(&self, m: &str, f: &str) -> String {
        if self.has_set_aside {
            let stationary = self.stationary_inbox(m, f);
            format!(
                "({stationary} AND EXISTS (SELECT 1 FROM message_set_aside sa WHERE sa.account_id = {m}.account_id AND sa.mailbox_source_id = {m}.mailbox_source_id AND sa.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id={m}.id)))"
            )
        } else {
            "0".to_owned()
        }
    }

    pub(super) fn priority_sql(&self, m: &str) -> String {
        if self.has_priority_senders {
            format!(
                "EXISTS (SELECT 1 FROM sender_rules sr WHERE sr.address = lower({m}.from_address) AND sr.is_priority = 1)"
            )
        } else {
            "0".to_owned()
        }
    }

    pub(super) fn blocked_sql(&self, m: &str) -> String {
        if self.has_blocked_senders {
            format!(
                "EXISTS (SELECT 1 FROM sender_rules sr WHERE sr.address = lower({m}.from_address) AND sr.is_blocked = 1)"
            )
        } else {
            "0".to_owned()
        }
    }

    pub(super) fn summary_columns(&self) -> String {
        let shown = self.shown_folder("m");
        let pending_flags = if self.has_pending_flag_changes {
            "EXISTS (SELECT 1 FROM flag_changes c WHERE c.message_id = m.id AND c.flag IN ('seen', 'flagged') AND c.state = 'pending')"
        } else {
            "0"
        };
        let archived = self.archived_sql("m", "f");
        let moving = if self.has_moves {
            "EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)"
        } else {
            "0"
        };
        let priority = self.priority_sql("m");
        let blocked = self.blocked_sql("m");
        let cat = self.cat.effective_category_sql("m");
        let partial = partial_body_sql!();
        format!(
            "m.id, m.account_id, {shown}, m.subject, m.from_name, m.from_address, m.received_at, m.is_read, m.is_flagged, m.has_attachment, m.preview, m.body_state, {pending_flags}, m.preview_state, m.to_addresses, json_array_length(m.to_addresses), 0, {archived}, {moving}, m.body_failure, m.sync_link_state, {priority}, {blocked}, {cat}, {partial}, m.is_replied, m.is_forwarded, m.preview_version, a.protocol_kind"
        )
    }

    pub(super) fn selected_columns(&self) -> String {
        let shown = self.shown_folder("m");
        let archived = self.archived_sql("m", "f");
        let snoozed = self.snoozed_sql("m", "f");
        format!(
            "m.id, m.account_id, {shown}, m.received_at, m.is_read, m.is_flagged, {archived}, 0, {snoozed}, m.from_address"
        )
    }
}

macro_rules! local_priority_sql {
    () => {
        local_priority_sql!("o")
    };
    ($o:literal) => {
        concat!(
            "EXISTS (SELECT 1 FROM sender_rules sr WHERE sr.address = lower(json_extract(",
            $o,
            ".envelope, '$.from')) AND sr.is_priority = 1)"
        )
    };
}

macro_rules! sender_grouped_sql {
    ($m:literal) => {
        concat!(
            "EXISTS (SELECT 1 FROM contact_aggregations r WHERE r.exempt = 0 AND r.address = lower(",
            $m,
            ".from_address) AND (r.sender_name_key = '' OR r.sender_name_key = lower(trim(COALESCE(",
            $m,
            ".from_name, ''), ' ' || char(9, 10, 13)))))"
        )
    };
}

pub(crate) fn flags_have_answered(flags: &[String]) -> bool {
    flags
        .iter()
        .any(|flag| flag.eq_ignore_ascii_case("\\Answered"))
}

pub(crate) fn flags_have_forwarded(flags: &[String]) -> bool {
    flags.iter().any(|flag| {
        flag.eq_ignore_ascii_case("$Forwarded") || flag.eq_ignore_ascii_case("Forwarded")
    })
}

/// Persists the tri-state RFC 8058 One-Click flag in the compact `message_unsubscribe_post`
/// side table without altering `messages`. Guards against concurrent message deletion or
/// content invalidation during unlocked blob reads, and never downgrades `1` to `0`.
pub(super) fn upsert_unsubscribe_post(
    conn: &rusqlite::Connection,
    message_id: &str,
    one_click: Option<bool>,
) -> rusqlite::Result<()> {
    let Some(value) = one_click else {
        return Ok(());
    };
    conn.prepare_cached(
        "INSERT INTO message_unsubscribe_post (message_id, one_click)
         SELECT ?1, ?2
         WHERE EXISTS (
             SELECT 1 FROM messages m
             WHERE m.id = ?1
               AND m.id NOT IN (SELECT message_id FROM message_content_pending)
         )
         ON CONFLICT(message_id) DO UPDATE SET
             one_click = MAX(message_unsubscribe_post.one_click, excluded.one_click)",
    )?
    .execute(params![message_id, i32::from(value)])?;
    Ok(())
}

/// Identity captured before network I/O; every write checks it again in its transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SyncTarget {
    pub account_id: String,
    pub mailbox_source_id: String,
    pub folder_id: String,
    pub uid_validity: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FolderSyncCursor {
    pub uid_validity: u32,
    pub window_start: String,
    pub window_capped: bool,
    pub backfill_done: bool,
    pub highest_uid: u32,
    pub updated_at: String,
    /// Set when this call started a new generation (first sync or UIDVALIDITY
    /// change), which hides previously visible messages. Not stored.
    pub created: bool,
    pub history_target_date: Option<String>,
    pub history_covered_since: Option<String>,
    pub history_cursor_before: Option<String>,
    pub history_fetched: u32,
    pub history_total: Option<u32>,
    pub history_state: String,
    pub history_failure_code: Option<String>,
}

/// Present cached row metadata used to plan header fetches and flag refreshes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CachedMessage {
    pub uid: u32,
    pub received_at: String,
    pub is_read: bool,
    pub is_flagged: bool,
    pub is_draft: bool,
    pub is_replied: bool,
    pub is_forwarded: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PageCursor {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g: Option<String>,
    pub r: String,
    pub i: String,
}

/// AccountService validates and normalizes all external values before SQL sees them.
pub(crate) struct ValidatedEmailQuery {
    pub query: EmailListQuery,
    pub cursor: Option<PageCursor>,
    pub limit: u32,
}

/// Flags in a stable order so the same server state always encodes the same
/// way; servers may list flags in any order between FETCH responses.
fn encode_flags(flags: &[String]) -> Result<String, AppError> {
    let mut sorted = flags.to_vec();
    sorted.sort_by_key(|flag| flag.to_ascii_lowercase());
    sorted.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    encode(&sorted)
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn current_folder(
    db: &Connection,
    account_id: &str,
    source: &str,
    folder_id: &str,
) -> Result<bool, AppError> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM folders f JOIN accounts a ON a.id = f.account_id
         WHERE f.id = ?1 AND f.account_id = ?2 AND f.mailbox_source_id = ?3
         AND a.mailbox_source_id = ?3 AND f.selectable = 1 AND f.origin = 'remote')",
        params![folder_id, account_id, source],
        |row| row.get(0),
    )?)
}

fn current_target(db: &Connection, target: &SyncTarget) -> Result<bool, AppError> {
    if !current_folder(
        db,
        &target.account_id,
        &target.mailbox_source_id,
        &target.folder_id,
    )? {
        return Ok(false);
    }
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM folder_sync_cursors WHERE folder_id = ?1 AND uid_validity = ?2)",
        params![target.folder_id, target.uid_validity],
        |row| row.get(0),
    )?)
}

fn flag_guard(flag: &str, overlapping: bool) -> String {
    let own = format!(
        "EXISTS (SELECT 1 FROM flag_changes c WHERE c.message_id=messages.id AND c.flag='{flag}')"
    );
    if !overlapping {
        return own;
    }
    format!(
        "({own} OR EXISTS (SELECT 1 FROM message_object_links l
             JOIN flag_changes c ON c.message_id=l.sibling_id AND c.flag='{flag}'
             WHERE l.message_id=messages.id AND c.state='pending' AND c.attempts<{}))",
        crate::storage::MAX_FLAG_ATTEMPTS
    )
}

fn folder_waiting_unread_writeback(
    db: &Connection,
    account_id: &str,
    folder_id: &str,
) -> Result<bool, AppError> {
    let overlapping = super::folders::account_uses_overlapping_label_folders(db, account_id)?;
    let sibling_pending = if overlapping {
        " OR EXISTS (
             SELECT 1 FROM flag_changes c
             JOIN message_object_links l ON l.message_id=c.message_id
             WHERE l.sibling_folder_id=?1 AND c.flag='seen' AND c.state='pending' AND c.attempts<?2
         )"
    } else {
        ""
    };
    Ok(db.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM flag_changes c JOIN messages m ON m.id = c.message_id
                           WHERE m.folder_id = ?1 AND c.flag = 'seen' AND c.state = 'pending'
                             AND c.attempts < ?2 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions))
                 OR EXISTS(SELECT 1 FROM message_deletions d JOIN messages m ON m.id = d.message_id
                           WHERE d.folder_id = ?1 AND m.is_read = 0)
                 OR EXISTS(SELECT 1 FROM message_moves v JOIN messages m ON m.id = v.message_id
                           WHERE (v.folder_id = ?1 OR v.target_folder_id = ?1) AND m.is_read = 0){sibling_pending}"
        ),
        params![folder_id, crate::storage::MAX_FLAG_ATTEMPTS],
        |row| row.get(0),
    )?)
}

fn read_cursor(db: &Connection, folder_id: &str) -> Result<Option<FolderSyncCursor>, AppError> {
    Ok(db.query_row(
        "SELECT uid_validity, window_start, window_capped, backfill_done, highest_uid, updated_at,
                history_target_date, history_covered_since, history_cursor_before,
                history_fetched, history_total, history_state, history_failure_code
         FROM folder_sync_cursors WHERE folder_id = ?1",
        [folder_id],
        |row| {
            let fetched: i64 = row.get(9)?;
            let total: Option<i64> = row.get(10)?;
            Ok(FolderSyncCursor {
                uid_validity: row.get(0)?,
                window_start: row.get(1)?,
                window_capped: row.get(2)?,
                backfill_done: row.get(3)?,
                highest_uid: row.get(4)?,
                updated_at: row.get(5)?,
                created: false,
                history_target_date: row.get(6)?,
                history_covered_since: row.get(7)?,
                history_cursor_before: row.get(8)?,
                history_fetched: u32::try_from(fetched).unwrap_or(u32::MAX),
                history_total: total.and_then(|value| u32::try_from(value).ok()),
                history_state: row.get(11)?,
                history_failure_code: row.get(12)?,
            })
        },
    ).optional()?)
}

impl Storage {
    /// Every selectable folder on the current source that participates in
    /// automatic background sync, with a stable order so a busy account still
    /// gives each folder one bounded attempt per round.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn sync_folders(
        &self,
        account_id: &str,
        source: &str,
    ) -> Result<Vec<(String, String)>, AppError> {
        self.sync_folders_with_requested(account_id, source, &std::collections::HashSet::new())
    }

    /// Like [`Self::sync_folders`], additionally including any virtual mirror
    /// folder (`\Flagged`, `\Starred`, `\Important`) explicitly requested on
    /// demand for this round.
    pub(crate) fn sync_folders_with_requested(
        &self,
        account_id: &str,
        source: &str,
        requested_ids: &std::collections::HashSet<String>,
    ) -> Result<Vec<(String, String)>, AppError> {
        let capabilities = match self.account_capabilities(account_id) {
            Ok(capabilities) => capabilities,
            Err(error) if error.code == ErrorCode::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        if !capabilities.supports_sync {
            return Ok(Vec::new());
        }
        let on_demand_sql = super::folders::on_demand_sync_folder_sql!("f");
        if requested_ids.is_empty() {
            let mut statement = self.db.prepare(&format!(
                "SELECT f.id, f.remote_name FROM folders f JOIN accounts a ON a.id = f.account_id
                 WHERE f.account_id = ?1 AND f.mailbox_source_id = ?2 AND a.mailbox_source_id = ?2
                 AND f.selectable = 1 AND f.origin = 'remote'
                 AND NOT {on_demand_sql}
                 ORDER BY (f.role = 'inbox') DESC, f.remote_name, f.id"
            ))?;
            Ok(statement
                .query_map(params![account_id, source], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?
                .collect::<Result<_, _>>()?)
        } else {
            let encoded = encode(&requested_ids.iter().collect::<Vec<_>>())?;
            let mut statement = self.db.prepare(&format!(
                "SELECT f.id, f.remote_name FROM folders f JOIN accounts a ON a.id = f.account_id
                 WHERE f.account_id = ?1 AND f.mailbox_source_id = ?2 AND a.mailbox_source_id = ?2
                 AND f.selectable = 1 AND f.origin = 'remote'
                 AND (NOT {on_demand_sql} OR f.id IN (SELECT value FROM json_each(?3)))
                 ORDER BY (f.role = 'inbox') DESC, f.remote_name, f.id"
            ))?;
            Ok(statement
                .query_map(params![account_id, source, encoded], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?
                .collect::<Result<_, _>>()?)
        }
    }

    /// Returns the owning account id when `folder_id` is any selectable remote
    /// folder on its account's current `mailbox_source_id`.
    pub(crate) fn selectable_remote_folder_account(
        &self,
        folder_id: &str,
    ) -> Result<Option<String>, AppError> {
        Ok(self
            .db
            .prepare_cached(
                "SELECT f.account_id
                 FROM folders f
                 JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                 WHERE f.id = ?1 AND f.selectable = 1 AND f.origin = 'remote'",
            )?
            .query_row([folder_id], |row| row.get(0))
            .optional()?)
    }

    /// All selectable remote inbox folder ids on `(account_id, source)` across
    /// IMAP, Graph, and EWS (matched by role `'inbox'` or literal `'INBOX'`).
    pub(crate) fn inbox_folder_ids(
        &self,
        account_id: &str,
        source: &str,
    ) -> Result<std::collections::HashSet<String>, AppError> {
        let mut statement = self.db.prepare(
            "SELECT f.id
             FROM folders f
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             WHERE f.account_id = ?1 AND f.mailbox_source_id = ?2
               AND f.selectable = 1 AND f.origin = 'remote'
               AND (f.role = 'inbox' OR upper(f.remote_name) = 'INBOX')",
        )?;
        Ok(statement
            .query_map(params![account_id, source], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    /// Returns the owning account id when `folder_id` is a selectable remote
    /// folder synced on demand when opened directly (either a virtual mirror
    /// folder `\Flagged`/`\Starred`/`\Important` or a user-paused folder).
    pub(crate) fn on_demand_mirror_folder_account(
        &self,
        folder_id: &str,
    ) -> Result<Option<String>, AppError> {
        Ok(self
            .db
            .prepare_cached(&format!(
                "SELECT f.account_id
                 FROM folders f
                 JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                 WHERE f.id = ?1 AND f.selectable = 1 AND f.origin = 'remote'
                   AND {}",
                super::folders::on_demand_sync_folder_sql!("f")
            ))?
            .query_row([folder_id], |row| row.get(0))
            .optional()?)
    }

    /// All selectable remote on-demand folder ids (virtual mirrors and
    /// user-paused folders) on `(account_id, source)` so `SyncManager` preserves
    /// their `FolderSyncState` across quiet rounds.
    pub(crate) fn on_demand_mirror_folder_ids(
        &self,
        account_id: &str,
        source: &str,
    ) -> Result<std::collections::HashSet<String>, AppError> {
        let mut statement = self.db.prepare(&format!(
            "SELECT f.id
             FROM folders f
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             WHERE f.account_id = ?1 AND f.mailbox_source_id = ?2
               AND f.selectable = 1 AND f.origin = 'remote'
               AND {}",
            super::folders::on_demand_sync_folder_sql!("f")
        ))?;
        Ok(statement
            .query_map(params![account_id, source], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    pub(crate) fn folder_role(
        &self,
        account_id: &str,
        source: &str,
        folder_id: &str,
    ) -> Result<Option<FolderRole>, AppError> {
        Ok(self
            .db
            .query_row(
                "SELECT f.role FROM folders f JOIN accounts a ON a.id = f.account_id
                 WHERE f.id = ?1 AND f.account_id = ?2 AND f.mailbox_source_id = ?3
                 AND a.mailbox_source_id = ?3 AND f.selectable = 1 AND f.origin = 'remote'",
                params![folder_id, account_id, source],
                |row| Ok(super::folders::role_from_text(&row.get::<_, String>(0)?)),
            )
            .optional()?)
    }

    pub(crate) fn folder_has_pending_unread_changes(
        &self,
        account_id: &str,
        folder_id: &str,
    ) -> Result<bool, AppError> {
        folder_waiting_unread_writeback(&self.db, account_id, folder_id)
    }

    pub(crate) fn synced_folder_total_count(
        &self,
        folder_id: &str,
    ) -> Result<Option<u32>, AppError> {
        let count: Option<i64> = self
            .db
            .query_row(
                "SELECT total_count FROM folders WHERE id = ?1 AND synced_at <> ''",
                [folder_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(count.and_then(|value| u32::try_from(value).ok()))
    }

    pub(crate) fn update_folder_counts(
        &mut self,
        account_id: &str,
        source: &str,
        folder_id: &str,
        unread: u32,
        total: u32,
    ) -> Result<Option<usize>, AppError> {
        let tx = self.db.transaction()?;
        if !current_folder(&tx, account_id, source, folder_id)? {
            return Ok(None);
        }
        // While a read / unread change in this folder has not reached the server, its
        // STATUS number still counts the old state, and taking it would make the
        // sidebar jump back. The local number stays until those changes are sent;
        // the next round then reads the server's own. An unread message waiting
        // to be deleted is the same case: hidden here, still counted there.
        // A change that will never be sent does not count: one given up after
        // too many failures, or one on a message the server no longer has.
        // Holding the number for those would freeze it for good.
        let waiting = folder_waiting_unread_writeback(&tx, account_id, folder_id)?;
        // An empty synced_at marks counts as unknown, so filling it in is a change too.
        let changed = tx.execute(
            "UPDATE folders SET unread_count = CASE WHEN ?5 AND synced_at <> '' THEN unread_count ELSE ?1 END,
                    total_count = ?2, synced_at = ?3
             WHERE id = ?4 AND ((unread_count <> ?1 AND NOT (?5 AND synced_at <> '')) OR total_count <> ?2 OR synced_at = '')",
            params![unread, total, now(), folder_id, waiting],
        )?;
        tx.commit()?;
        Ok(Some(changed))
    }

    pub(crate) fn ensure_generation(
        &mut self,
        target: &SyncTarget,
        window_start: &str,
    ) -> Result<Option<FolderSyncCursor>, AppError> {
        let supports_backfill = match self.account_capabilities(&target.account_id) {
            Ok(capabilities) => capabilities.supports_backfill,
            Err(error) if error.code == ErrorCode::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !supports_backfill {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let tx = self.db.transaction()?;
        let origin: Option<String> = tx
            .query_row(
                "SELECT f.origin FROM folders f JOIN accounts a ON a.id = f.account_id
                 WHERE f.id = ?1 AND f.account_id = ?2 AND f.mailbox_source_id = ?3
                   AND a.mailbox_source_id = ?3 AND f.selectable = 1",
                params![
                    target.folder_id,
                    target.account_id,
                    target.mailbox_source_id
                ],
                |row| row.get(0),
            )
            .optional()?;
        match origin.as_deref().and_then(FolderOrigin::from_db_str) {
            Some(FolderOrigin::Local) => return Err(AppError::new(ErrorCode::Unsupported)),
            Some(FolderOrigin::Remote) => {}
            _ => return Ok(None),
        }
        let existing = read_cursor(&tx, &target.folder_id)?;
        if let Some(cursor) = existing.filter(|cursor| cursor.uid_validity == target.uid_validity) {
            return Ok(Some(cursor));
        }
        let timestamp = now();
        super::search_index::remove_folder(&tx, &target.folder_id)?;
        tx.execute(
            "UPDATE messages SET remote_state = 'stale', updated_at = ?1
             WHERE folder_id = ?2 AND remote_state = 'present' AND sync_link_state <> 'local_only'",
            params![timestamp, target.folder_id],
        )?;
        tx.execute(
            "INSERT INTO folder_sync_cursors (folder_id, uid_validity, window_start, window_capped, backfill_done, history_complete, highest_uid, updated_at)
             VALUES (?1, ?2, ?3, 0, 0, 0, 0, ?4)
             ON CONFLICT (folder_id) DO UPDATE SET uid_validity = excluded.uid_validity,
             window_start = excluded.window_start, window_capped = 0, backfill_done = 0, history_complete = 0,
             highest_uid = 0, history_target_date = NULL, history_covered_since = NULL,
             history_cursor_before = NULL, history_fetched = 0, history_total = NULL,
             history_state = 'idle', history_failure_code = NULL, updated_at = excluded.updated_at",
            params![target.folder_id, target.uid_validity, window_start, timestamp],
        )?;
        tx.prepare_cached("UPDATE message_move_resolutions SET cursor_seen=1, evidence_version=evidence_version+1, updated_at=?3
             WHERE target_folder_id=?1 AND target_uid_validity=?2 AND cursor_seen=0 AND receipt_uid IS NOT NULL")?
            .execute(params![target.folder_id,target.uid_validity,timestamp])?;
        let cursor = read_cursor(&tx, &target.folder_id)?.map(|cursor| FolderSyncCursor {
            created: true,
            ..cursor
        });
        tx.commit()?;
        Ok(cursor)
    }

    pub(crate) fn cached_uids(&self, target: &SyncTarget) -> Result<Vec<CachedMessage>, AppError> {
        if !current_target(&self.db, target)? {
            return Ok(vec![]);
        }
        let mut statement = self.db.prepare(
            "SELECT uid, received_at, is_read, is_flagged, is_replied, is_forwarded, flags FROM messages
             WHERE folder_id = ?1 AND uid_validity = ?2 AND remote_state = 'present' AND id NOT IN (SELECT message_id FROM message_move_resolutions) ORDER BY uid",
        )?;
        Ok(statement
            .query_map(params![target.folder_id, target.uid_validity], |row| {
                let raw_flags: String = row.get(6)?;
                let is_draft = serde_json::from_str::<Vec<String>>(&raw_flags)
                    .unwrap_or_default()
                    .iter()
                    .any(|flag| flag.eq_ignore_ascii_case("\\Draft"));
                Ok(CachedMessage {
                    uid: row.get(0)?,
                    received_at: row.get(1)?,
                    is_read: row.get(2)?,
                    is_flagged: row.get(3)?,
                    is_draft,
                    is_replied: row.get(4)?,
                    is_forwarded: row.get(5)?,
                })
            })?
            .collect::<Result<_, _>>()?)
    }

    pub(crate) fn store_message_batch(
        &mut self,
        target: &SyncTarget,
        records: &[MessageRecord],
        highest_uid: u32,
    ) -> Result<Option<usize>, AppError> {
        let update_cursor_highest = match self.account_backend(&target.account_id) {
            Ok(profile) => profile.backend == crate::accounts::backend::MailBackend::ImapSmtp,
            Err(error) if error.code == ErrorCode::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let tx = self.db.transaction()?;
        if !current_target(&tx, target)? {
            return Ok(None);
        }
        let timestamp = now();
        let observe_moves: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM message_move_resolutions WHERE target_folder_id=?1 AND target_uid_validity=?2)",
            params![target.folder_id,target.uid_validity],|r|r.get(0),
        )?;
        let overlapping = update_cursor_highest
            && super::folders::account_uses_overlapping_label_folders(&tx, &target.account_id)?;
        let grouping = label_groups::Snapshot::capture(
            &tx,
            target,
            overlapping,
            records.iter().map(|r| r.uid),
            records,
            std::iter::empty(),
        )?;
        let seen_guard = flag_guard("seen", overlapping);
        let flagged_guard = flag_guard("flagged", overlapping);
        let mut statement = tx.prepare(&format!(
            "INSERT INTO messages (id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
             message_id_header, subject, from_name, from_address, to_addresses, cc_addresses, reply_to_addresses,
             received_at, sent_at, size, is_read, is_flagged, is_replied, is_forwarded, flags, has_attachment, remote_state, updated_at,
             original_message_id, sent_identity_policy, in_reply_to, references_header,
             detected_category, is_code_candidate, list_unsubscribe)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?29, ?30, ?19, ?20, 'present', ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28)
             ON CONFLICT (folder_id, uid_validity, uid) DO UPDATE SET
             in_reply_to = excluded.in_reply_to, references_header = excluded.references_header,
             message_id_header = excluded.message_id_header, subject = excluded.subject,
             original_message_id = excluded.original_message_id, sent_identity_policy = excluded.sent_identity_policy,
             from_name = excluded.from_name, from_address = excluded.from_address,
             to_addresses = excluded.to_addresses, cc_addresses = excluded.cc_addresses, reply_to_addresses = excluded.reply_to_addresses,
             received_at = excluded.received_at, sent_at = excluded.sent_at, size = excluded.size,
             is_read = CASE WHEN {seen_guard}
                            THEN messages.is_read ELSE excluded.is_read END,
             is_flagged = CASE WHEN {flagged_guard}
                               THEN messages.is_flagged ELSE excluded.is_flagged END,
             is_replied = CASE WHEN messages.is_replied = 1 OR EXISTS (
                    SELECT 1 FROM flag_changes c WHERE c.message_id = messages.id AND c.flag = 'answered')
                    THEN messages.is_replied ELSE excluded.is_replied END,
             is_forwarded = CASE WHEN messages.is_forwarded = 1 OR EXISTS (
                    SELECT 1 FROM flag_changes c WHERE c.message_id = messages.id AND c.flag = 'forwarded')
                    THEN messages.is_forwarded ELSE excluded.is_forwarded END,
             flags = excluded.flags,
             -- Once the body is downloaded, has_attachment comes from the real MIME parts;
             -- a revived message must not fall back to the header-based estimate.
             has_attachment = CASE WHEN messages.body_state = 'ready' THEN messages.has_attachment ELSE excluded.has_attachment END,
             detected_category = excluded.detected_category,
             is_code_candidate = excluded.is_code_candidate,
             list_unsubscribe = COALESCE(excluded.list_unsubscribe, NULLIF(messages.list_unsubscribe, '')),
             threading_version = CASE WHEN messages.remote_state <> 'present' THEN 0 ELSE messages.threading_version END,
             conversation_id = CASE WHEN messages.remote_state <> 'present' THEN NULL ELSE messages.conversation_id END,
             remote_state = 'present', updated_at = excluded.updated_at
             WHERE messages.id NOT IN (SELECT message_id FROM message_move_resolutions)
             RETURNING id, body_state, preview",
        ))?;
        let mut stored_rows: Vec<(String, String, String, usize)> =
            Vec::with_capacity(records.len());
        for (idx, record) in records.iter().enumerate() {
            let proposed_id = Uuid::new_v4().to_string();
            let row: Option<(String, String, String)> = statement
                .query_row(
                    params![
                        proposed_id,
                        target.account_id,
                        target.mailbox_source_id,
                        target.folder_id,
                        target.uid_validity,
                        record.uid,
                        record.message_id_header,
                        record.subject,
                        record.from_name,
                        record.from_address,
                        encode(&record.to_addresses)?,
                        encode(&record.cc_addresses)?,
                        encode(&record.reply_to_addresses)?,
                        record.received_at,
                        record.sent_at,
                        record.size,
                        record.is_read,
                        record.is_flagged,
                        encode_flags(&record.flags)?,
                        record.has_attachment,
                        timestamp,
                        record.original_message_id,
                        record.sent_identity_policy,
                        record.in_reply_to,
                        record.references_header,
                        record.detected_category.as_db_str(),
                        record.is_code_candidate,
                        record.list_unsubscribe,
                        flags_have_answered(&record.flags),
                        flags_have_forwarded(&record.flags),
                    ],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((stored_id, body_state, preview)) = row else {
                // Repeated header sync must neither replace the original nor
                // cause unbounded rechecks for the same observation.
                tx.prepare_cached(
                    "UPDATE message_move_resolutions SET evidence_version = evidence_version+1, source_seen=1, updated_at = ?4
                     WHERE folder_id = ?1 AND uid_validity = ?2 AND uid = ?3 AND source_seen = 0",
                )?.execute(params![target.folder_id, target.uid_validity, record.uid, timestamp])?;
                continue;
            };
            upsert_unsubscribe_post(&tx, &stored_id, record.list_unsubscribe_post)?;
            if update_cursor_highest
                && let Some(value) = &record.provider_identity
                && (overlapping
                    || !matches!(
                        value,
                        crate::mail::compatibility::ProviderIdentity::Gmail(_)
                    ))
            {
                provider::observe(&tx, target, &stored_id, value, stored_id != proposed_id)?;
            }
            if observe_moves {
                tx.prepare_cached(super::moves::checks::TARGET_SEEN)?
                    .execute(params![
                        target.folder_id,
                        target.uid_validity,
                        record.uid,
                        timestamp,
                    ])?;
            }
            stored_rows.push((stored_id, body_state, preview, idx));
        }
        drop(statement);
        if let Some(grouping) = grouping {
            grouping.finish(&tx, target)?;
        }
        // In-Reply-To is threading evidence only. A Sent header cannot mark
        // an arbitrary delivery as answered. Accepted drafts know the source ID.
        {
            let ids = stored_rows
                .iter()
                .map(|(id, ..)| id.as_str())
                .collect::<Vec<_>>();
            super::organization::recheck(&tx, &ids)?;
            if overlapping {
                super::flag_changes::reconcile_object_flags(&tx, &ids, &timestamp)?;
            }
        }
        for (stored_id, body_state, preview, idx) in &stored_rows {
            let record = &records[*idx];
            super::conversations::sync_message_thread_refs_in_tx(
                &tx,
                &target.account_id,
                stored_id,
                record.message_id_header.as_deref(),
                record.in_reply_to.as_deref(),
                record.references_header.as_deref(),
            )?;
            if body_state != "ready" {
                super::search_index::index_new_header_record(
                    &tx,
                    stored_id,
                    &record.subject,
                    record.from_name.as_deref(),
                    &record.from_address,
                    &record.to_addresses,
                    &record.cc_addresses,
                    preview,
                )?;
            } else {
                super::search_index::refresh_message(&tx, stored_id)?;
            }
        }
        super::outbox::reconcile_sent_copies(
            &tx,
            &target.account_id,
            Some(&target.folder_id),
            &timestamp,
        )?;
        if let Some(first_policy) = records.first().map(|r| r.sent_identity_policy) {
            let mixed_policy = records
                .iter()
                .any(|r| r.sent_identity_policy != first_policy);
            if mixed_policy || first_policy.is_empty() {
                tx.prepare_cached(
                    "UPDATE folder_sync_cursors SET sent_identity_policy_done = NULL
                     WHERE folder_id = ?1 AND sent_identity_policy_done IS NOT NULL",
                )?
                .execute([&target.folder_id])?;
            } else {
                tx.prepare_cached(
                    "UPDATE folder_sync_cursors SET sent_identity_policy_done = NULL
                     WHERE folder_id = ?1 AND sent_identity_policy_done IS NOT NULL
                       AND sent_identity_policy_done <> ?2",
                )?
                .execute(params![&target.folder_id, first_policy])?;
            }
        }
        if update_cursor_highest {
            tx.execute(
                "UPDATE folder_sync_cursors SET highest_uid = MAX(highest_uid, ?1), updated_at = ?2 WHERE folder_id = ?3",
                params![highest_uid, timestamp, target.folder_id],
            )?;
        } else {
            // Non-UID backends (such as EWS) maintain their sole local UID
            // watermark in `folder_seq`, never `folder_sync_cursors.highest_uid`.
            tx.execute(
                "UPDATE folder_sync_cursors SET updated_at = ?1 WHERE folder_id = ?2",
                params![timestamp, target.folder_id],
            )?;
        }
        tx.commit()?;
        let uids: Vec<u32> = stored_rows
            .iter()
            .map(|(_, _, _, idx)| records[*idx].uid)
            .collect();
        self.thread_stored(&target.folder_id, target.uid_validity, &uids);
        Ok(Some(stored_rows.len()))
    }

    /// Of the given just-stored UIDs, the ones worth a new-mail notice: still
    /// unread, in an inbox, received at or after `since`. Newest first.
    pub(crate) fn new_arrivals(
        &self,
        target: &SyncTarget,
        uids: &[u32],
        since: &str,
    ) -> Result<Vec<NewMailMessage>, AppError> {
        if uids.is_empty() || !current_target(&self.db, target)? {
            return Ok(vec![]);
        }
        let placeholders = vec!["?"; uids.len()].join(", ");
        let code_cutoff = verification_code_cutoff();
        let mut statement = self.db.prepare(&format!(
            "SELECT m.id, m.from_name, m.from_address, m.subject, m.received_at, {}
             FROM messages m JOIN folders f ON f.id = m.folder_id
             WHERE m.folder_id = ? AND m.uid_validity = ? AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
               AND f.role = 'inbox' AND m.is_read = 0 AND m.received_at >= ?
               AND m.uid IN ({placeholders})
               -- A copy of a message the user is moving here is not new mail,
               -- even when this sync stores it before the move lands.
               AND NOT EXISTS (SELECT 1 FROM confirmed_move_targets v WHERE v.folder_id=m.folder_id
                       AND v.uid_validity=m.uid_validity AND v.uid=m.uid AND v.account_id=m.account_id
                       AND v.mailbox_source_id=m.mailbox_source_id)
             ORDER BY m.received_at DESC, m.uid DESC",
            in_main_list_sql!(),
        ))?;
        let mut values: Vec<Value> = vec![
            Value::Text(code_cutoff),
            Value::Text(target.folder_id.clone()),
            Value::Integer(target.uid_validity.into()),
            Value::Text(since.to_owned()),
        ];
        values.extend(uids.iter().map(|uid| Value::Integer((*uid).into())));
        Ok(statement
            .query_map(params_from_iter(values), |row| {
                Ok(NewMailMessage {
                    email_id: row.get(0)?,
                    from: MailAddress {
                        name: row.get(1)?,
                        address: row.get(2)?,
                    },
                    subject: row.get(3)?,
                    received_at: row.get(4)?,
                    is_priority: false,
                    in_main_list: row.get(5)?,
                })
            })?
            .collect::<Result<_, _>>()?)
    }

    pub(crate) fn begin_backfill(
        &mut self,
        target: &SyncTarget,
        capped: bool,
    ) -> Result<Option<usize>, AppError> {
        self.set_backfill_state(target, capped, false)
    }

    pub(crate) fn finish_backfill(
        &mut self,
        target: &SyncTarget,
        capped: bool,
    ) -> Result<Option<usize>, AppError> {
        self.set_backfill_state(target, capped, true)
    }

    fn set_backfill_state(
        &mut self,
        target: &SyncTarget,
        capped: bool,
        done: bool,
    ) -> Result<Option<usize>, AppError> {
        let tx = self.db.transaction()?;
        if !current_target(&tx, target)? {
            return Ok(None);
        }
        // Coverage depends on these two flags, so only a real transition counts.
        let changed = tx.execute("UPDATE folder_sync_cursors SET backfill_done = ?1, window_capped = ?2, updated_at = ?3 WHERE folder_id = ?4 AND (backfill_done <> ?1 OR window_capped <> ?2)", params![done, capped, now(), target.folder_id])?;
        // The generation's history stays complete while later rounds run:
        // only finishing an uncapped round sets it and only a capped round
        // clears it. Not counted above: it only flips together with one of
        // the two flags (complete implies uncapped, and is set as a round
        // that began with backfill_done = 0 finishes), so the round reports
        // the change already.
        if capped || done {
            tx.execute(
                "UPDATE folder_sync_cursors SET history_complete = ?1 WHERE folder_id = ?2 AND history_complete <> ?1",
                params![!capped, target.folder_id],
            )?;
        }
        tx.commit()?;
        Ok(Some(changed))
    }

    pub(crate) fn mark_deleted(
        &mut self,
        target: &SyncTarget,
        uids: &[u32],
    ) -> Result<Option<usize>, AppError> {
        let tx = self.db.transaction()?;
        if !current_target(&tx, target)? {
            return Ok(None);
        }
        let timestamp = now();
        let mut changed = 0;
        // A message the write-back worker is moving leaves its source on the
        // server first; the worker, not this sync, records where it went.
        let mut statement = tx.prepare("UPDATE messages SET remote_state = 'deleted', updated_at = ?1 WHERE folder_id = ?2 AND uid_validity = ?3 AND uid = ?4 AND remote_state = 'present' AND id NOT IN (SELECT message_id FROM message_move_resolutions) AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = messages.id)")?;
        for uid in uids {
            changed += statement.execute(params![
                timestamp,
                target.folder_id,
                target.uid_validity,
                uid
            ])?;
        }
        drop(statement);
        for uid in uids {
            super::search_index::refresh_by_uid(&tx, &target.folder_id, target.uid_validity, *uid)?;
        }
        tx.commit()?;
        Ok(Some(changed))
    }

    pub(crate) fn apply_flags(
        &mut self,
        target: &SyncTarget,
        flags: &[(u32, Vec<String>)],
    ) -> Result<Option<usize>, AppError> {
        let tx = self.db.transaction()?;
        if !current_target(&tx, target)? {
            return Ok(None);
        }
        let timestamp = now();
        let mut changed = 0;
        // Rows whose flags already match are left alone so the count reflects real changes.
        // A flag with a change still waiting (or kept only on this device) is the
        // user's latest word: the server's older value must not undo it. The raw
        // `flags` list always follows the server, so the two never get mixed up.
        let overlapping =
            super::folders::account_uses_overlapping_label_folders(&tx, &target.account_id)?;
        let seen_guard = flag_guard("seen", overlapping);
        let flagged_guard = flag_guard("flagged", overlapping);
        let mut statement = tx.prepare(&format!(
            "UPDATE messages SET
                is_read = CASE WHEN {seen_guard}
                               THEN is_read ELSE ?1 END,
                is_flagged = CASE WHEN {flagged_guard}
                                  THEN is_flagged ELSE ?2 END,
                is_replied = CASE WHEN is_replied = 1 OR EXISTS (
                    SELECT 1 FROM flag_changes c WHERE c.message_id = messages.id AND c.flag = 'answered')
                    THEN is_replied ELSE ?8 END,
                is_forwarded = CASE WHEN is_forwarded = 1 OR EXISTS (
                    SELECT 1 FROM flag_changes c WHERE c.message_id = messages.id AND c.flag = 'forwarded')
                    THEN is_forwarded ELSE ?9 END,
                flags = ?3, updated_at = ?4
             WHERE folder_id = ?5 AND uid_validity = ?6 AND uid = ?7 AND remote_state = 'present' AND id NOT IN (SELECT message_id FROM message_move_resolutions)
               AND (flags <> ?3
                    OR (is_read <> ?1 AND NOT {seen_guard})
                    OR (is_flagged <> ?2 AND NOT {flagged_guard})
                    OR (is_replied = 0 AND ?8 = 1)
                    OR (is_forwarded = 0 AND ?9 = 1))"
        ))?;
        for (uid, values) in flags {
            changed += statement.execute(params![
                values
                    .iter()
                    .any(|flag| flag.eq_ignore_ascii_case("\\Seen")),
                values
                    .iter()
                    .any(|flag| flag.eq_ignore_ascii_case("\\Flagged")),
                encode_flags(values)?,
                timestamp,
                target.folder_id,
                target.uid_validity,
                uid,
                flags_have_answered(values),
                flags_have_forwarded(values),
            ])?;
        }
        drop(statement);
        tx.commit()?;
        Ok(Some(changed))
    }

    /// The folders a list query covers, with the sync-coverage columns the
    /// coverage report needs. The page query and the coverage share this one
    /// read instead of each joining folders.
    fn scoped_folders(&self, query: &EmailListQuery) -> Result<Vec<ScopedFolder>, AppError> {
        let scope = ScopeFilter::new(query)?;
        let sql = format!(
            "SELECT f.id, f.role, f.account_id, f.origin, c.folder_id IS NOT NULL,
                    COALESCE(c.backfill_done, 0), COALESCE(c.window_capped, 0),
                    c.history_covered_since, c.window_start
             FROM folders f
             JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
             LEFT JOIN folder_sync_cursors c ON c.folder_id = f.id
             WHERE {}",
            scope.sql()
        );
        let mut stmt = self.db.prepare_cached(&sql)?;
        let folders = stmt
            .query_map(params_from_iter(scope.values), |row| {
                Ok(ScopedFolder {
                    id: row.get(0)?,
                    role: row.get(1)?,
                    account_id: row.get(2)?,
                    origin: row.get(3)?,
                    has_cursor: row.get(4)?,
                    backfill_done: row.get(5)?,
                    window_capped: row.get(6)?,
                    history_covered_since: row.get(7)?,
                    window_start: row.get(8)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(folders)
    }

    fn has_aggregated_rules(&self, query: &EmailListQuery) -> Result<bool, AppError> {
        if !grouping(query) {
            return Ok(false);
        }
        Ok(self
            .db
            .prepare_cached("SELECT EXISTS (SELECT 1 FROM contact_aggregations WHERE exempt = 0)")?
            .query_row([], |row| row.get(0))?)
    }

    fn has_any_contact_aggregation_rows(&self, query: &EmailListQuery) -> Result<bool, AppError> {
        if !grouping(query) {
            return Ok(false);
        }
        Ok(self
            .db
            .prepare_cached("SELECT EXISTS (SELECT 1 FROM contact_aggregations)")?
            .query_row([], |row| row.get(0))?)
    }

    fn aggregated_rules(
        &self,
        query: &EmailListQuery,
    ) -> Result<Vec<AggregatedRuleMeta>, AppError> {
        if !grouping(query) {
            return Ok(Vec::new());
        }
        let mut stmt = self.db.prepare_cached(
            "SELECT address, sender_name_key, sender_name, custom_name, group_by_subject
             FROM contact_aggregations
             WHERE exempt = 0
             ORDER BY address, sender_name_key",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(AggregatedRuleMeta {
                    address: row.get(0)?,
                    sender_name_key: row.get(1)?,
                    sender_name: row.get(2)?,
                    custom_name: row.get(3)?,
                    group_by_subject: row.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    fn has_pending_moves(&self) -> Result<bool, AppError> {
        Ok(self
            .db
            .prepare_cached("SELECT EXISTS (SELECT 1 FROM message_moves)")?
            .query_row([], |row| row.get(0))?)
    }

    /// Resolves server-archive target folder ids onto a cloned query when
    /// `query.server_archive == Some(true)`.
    fn bind_server_archive_query(
        &self,
        query: &EmailListQuery,
    ) -> Result<EmailListQuery, AppError> {
        let mut bound = query.clone();
        if bound.server_archive != Some(true) {
            bound.resolved_server_archive_folder_ids = None;
            bound.resolved_all_mail_archive_folder_ids.clear();
            return Ok(bound);
        }
        let account_ids: Vec<String> = match &bound.account_ids {
            Some(ids) => ids.clone(),
            None => self
                .db
                .prepare_cached("SELECT id FROM accounts ORDER BY id")?
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?,
        };
        let mut target_ids = Vec::new();
        let mut all_mail_ids = Vec::new();
        for account_id in account_ids {
            if let Some((folder_id, is_all_mail)) =
                Storage::resolve_server_archive_folder_in(&self.db, &account_id)?
            {
                if is_all_mail {
                    all_mail_ids.push(folder_id.clone());
                }
                target_ids.push(folder_id);
            }
        }
        bound.resolved_server_archive_folder_ids = Some(target_ids);
        bound.resolved_all_mail_archive_folder_ids = all_mail_ids;
        Ok(bound)
    }

    /// Accounts in `scoped_folders` that span at least two folders (or at least
    /// one folder when listing `server_archive` so pending moves into `\All`
    /// deduplicate against existing `\All` siblings) and connect to an
    /// overlapping-label IMAP server.
    fn overlapping_label_accounts_in_scope(
        &self,
        scoped_folders: &[ScopedFolder],
        server_archive: bool,
    ) -> Result<Vec<String>, AppError> {
        let mut counts: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
        for folder in scoped_folders {
            *counts.entry(folder.account_id.as_str()).or_insert(0) += 1;
        }
        let min_folders = if server_archive { 1 } else { 2 };
        let mut result = Vec::new();
        for (account_id, count) in counts {
            if count >= min_folders
                && super::folders::account_uses_overlapping_label_folders(&self.db, account_id)?
            {
                result.push(account_id.to_owned());
            }
        }
        Ok(result)
    }

    pub(crate) fn list_emails(
        &self,
        validated: &ValidatedEmailQuery,
    ) -> Result<EmailPage, AppError> {
        let _snapshot = self
            .db
            .is_autocommit()
            .then(|| self.db.unchecked_transaction())
            .transpose()?;
        let bound_query = self.bind_server_archive_query(&validated.query)?;
        let bound_validated = ValidatedEmailQuery {
            query: bound_query,
            cursor: validated.cursor.clone(),
            limit: validated.limit,
        };
        let query = &bound_validated.query;
        let scoped_folders = self.scoped_folders(query)?;
        let presence = QueryTablePresence::load(&self.db)?;
        let overlapping_accounts = if query.folder_id.is_none() && query.folder_role.is_none() {
            self.overlapping_label_accounts_in_scope(
                &scoped_folders,
                query.server_archive == Some(true),
            )?
        } else {
            Vec::new()
        };
        let group_stamp =
            if query.reminder_filter.is_none() && query.snooze != Some(SnoozeScope::Only) {
                label_groups::stamp(&self.db, &overlapping_accounts)?
            } else {
                None
            };
        if validated
            .cursor
            .as_ref()
            .is_some_and(|cursor| cursor.g != group_stamp)
        {
            return Err(AppError::validation("cursorGrouping"));
        }
        let has_deletions = presence.has_deletions && !overlapping_accounts.is_empty();
        let own_addresses = if query.correspondent_addresses.is_empty() {
            Vec::new()
        } else {
            self.own_addresses(query.account_ids.as_deref())?
        };
        let code_cutoff = verification_code_cutoff();
        let (base_content, local_content, plan, snooze_scope, blocked_scope) = content_filters(
            query,
            &scoped_folders,
            &code_cutoff,
            &overlapping_accounts,
            has_deletions,
            &own_addresses,
            &presence,
        )?;
        let searches_body = plan.as_ref().is_some_and(|p| p.searches_body());
        if let Some(reminder_filter) = query.reminder_filter {
            return self.list_reminder_emails(&bound_validated, reminder_filter, plan);
        }
        if scoped_folders.is_empty() {
            return Ok(EmailPage {
                items: Vec::new(),
                next_cursor: None,
                coverage: self.email_coverage(query, &scoped_folders, searches_body)?,
            });
        }
        if snooze_scope == SnoozeScope::Only {
            return self.list_snoozed_emails(&bound_validated, base_content, plan, &presence);
        }
        let focused_main = is_focused_main(query, &scoped_folders, snooze_scope, blocked_scope);
        let in_main_sql = presence.cat.in_main_list_sql("m", "f");
        let content = if focused_main {
            let mut filtered = base_content.clone();
            filtered.add(&in_main_sql, code_cutoff.clone());
            filtered
        } else {
            base_content.clone()
        };
        let summary_cols = presence.summary_columns();
        let aggregated = self.aggregated_rules(query)?;
        let has_grouping = !aggregated.is_empty();
        let has_moves = presence.has_moves;
        let not_moving = if has_moves {
            format!(" AND {NOT_MOVING}")
        } else {
            String::new()
        };
        let has_awakened = !matches!(query.archive, Some(ArchiveScope::Only))
            && !matches!(query.set_aside, Some(SetAsideScope::Only))
            && scoped_folders.iter().any(|folder| folder.role == "inbox")
            && self.has_awakened_snoozes()?;
        let has_overdue_watches = query.include_overdue_watches == Some(true)
            && !matches!(query.archive, Some(ArchiveScope::Only))
            && !matches!(query.set_aside, Some(SetAsideScope::Only))
            && scoped_folders.iter().any(|folder| folder.role == "inbox")
            && query.unread != Some(true)
            && query.starred != Some(true)
            && query.priority != Some(true)
            && query.has_attachment.is_none()
            && query.from_address.is_none()
            && query.correspondent_addresses.is_empty()
            && query.received_after.is_none()
            && query.received_before.is_none()
            && plan.is_none()
            && query
                .category
                .as_ref()
                .is_none_or(MailCategory::is_personal)
            && !matches!(blocked_scope, BlockedScope::Only)
            && self.has_overdue_reply_watches()?;
        let page_limit = i64::from(validated.limit) + 1;
        let include_local = scoped_folders.iter().any(|folder| folder.role == "sent")
            && query.unread != Some(true)
            && query.starred != Some(true)
            && query
                .category
                .as_ref()
                .is_none_or(MailCategory::is_personal)
            && !matches!(query.archive, Some(ArchiveScope::Only))
            && !matches!(query.set_aside, Some(SetAsideScope::Only))
            && !matches!(blocked_scope, BlockedScope::Only);
        let has_auto_grouping = auto_grouping(query);
        let auto_sender_sibling = if has_auto_grouping {
            let has_any_rules = self.has_any_contact_aggregation_rows(query)?;
            Some(AutoSenderSiblingSpec::build(
                query,
                &scoped_folders,
                &code_cutoff,
                &overlapping_accounts,
                has_deletions,
                &own_addresses,
                focused_main,
                has_any_rules,
                has_awakened,
                &presence,
            )?)
        } else {
            None
        };
        let has_conv_grouping =
            conversation_grouping(query, &scoped_folders, snooze_scope, blocked_scope);
        let conv_sibling = if has_conv_grouping {
            Some(ConversationSiblingSpec::build(
                query,
                &scoped_folders,
                &code_cutoff,
                &overlapping_accounts,
                has_deletions,
                &own_addresses,
                focused_main,
                has_grouping,
                auto_sender_sibling.as_ref(),
                has_awakened,
                include_local,
                &presence,
            )?)
        } else {
            None
        };

        let mut values: Vec<Value> = Vec::new();
        let mut ctes: Vec<String> = Vec::new();
        let mut arms: Vec<String> = Vec::new();
        if has_grouping {
            // Page only after ranking all matching messages within each rule.
            let group_sort_expr = if has_awakened {
                "CASE WHEN f.role = 'inbox' THEN MAX(m.received_at, COALESCE((SELECT s.awakened_at FROM message_snoozes s WHERE s.account_id = m.account_id AND s.mailbox_source_id = m.mailbox_source_id AND s.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=m.id) AND s.snoozed_until IS NULL), '')) ELSE m.received_at END"
            } else {
                "m.received_at"
            };
            ctes.push(sender_groups(
                query,
                &content,
                &not_moving,
                group_sort_expr,
                &mut values,
            )?);
        }
        if focused_main && query.exact_subject.is_none() {
            let unread_guard = if query.unread == Some(true) {
                " AND r.unread > 0"
            } else {
                ""
            };
            let cat_expr = presence.cat.effective_category_sql("m");
            let vis_folder =
                presence.visible_messages("FROM messages m INDEXED BY messages_by_folder");
            let mut cg_extra_clauses = base_content.clauses.clone();
            cg_extra_clauses.push(format!("NOT {in_main_sql}"));
            let cg_extra_sql = cg_extra_clauses.join(" AND ");
            let inbox_folders: Vec<&ScopedFolder> = scoped_folders
                .iter()
                .filter(|folder| folder.role == "inbox")
                .collect();
            let cg_base_sql = if !inbox_folders.is_empty()
                && inbox_folders.len() <= MAX_PER_FOLDER_ARMS
            {
                let mut parts = Vec::with_capacity(inbox_folders.len());
                for folder in &inbox_folders {
                    parts.push(format!(
                        "SELECT m.id AS id,
                                {cat_expr} AS cat,
                                CASE WHEN m.is_read = 0 THEN 1 ELSE 0 END AS unread_flag,
                                COALESCE(NULLIF(TRIM(m.from_name), ''), m.from_address) AS sender_label,
                                m.from_address AS sender_addr,
                                m.received_at AS effective_at
                         {vis_folder}{not_moving} AND m.folder_id = ? AND {cg_extra_sql}"
                    ));
                    values.push(folder.id.clone().into());
                    values.extend(base_content.values.iter().cloned());
                    values.push(code_cutoff.clone().into());
                }
                parts.join(" UNION ALL ")
            } else {
                let scope = ScopeFilter::new(query)?;
                values.extend(scope.values);
                values.extend(base_content.values.iter().cloned());
                values.push(code_cutoff.clone().into());
                let vis_plain = presence.visible_messages("FROM messages m");
                format!(
                    "SELECT m.id AS id,
                            {cat_expr} AS cat,
                            CASE WHEN m.is_read = 0 THEN 1 ELSE 0 END AS unread_flag,
                            COALESCE(NULLIF(TRIM(m.from_name), ''), m.from_address) AS sender_label,
                            m.from_address AS sender_addr,
                            m.received_at AS effective_at
                     {vis_plain}{not_moving} AND {} AND {cg_extra_sql}",
                    scope.clauses.join(" AND ")
                )
            };
            ctes.push(format!(
                "cg_base AS ({cg_base_sql}),
                cg_ranked AS (
                    SELECT id, cat, unread_flag, sender_label, sender_addr, effective_at,
                           COUNT(*) OVER (PARTITION BY cat) AS total,
                           SUM(unread_flag) OVER (PARTITION BY cat) AS unread,
                           ROW_NUMBER() OVER (PARTITION BY cat ORDER BY effective_at DESC, id DESC) AS cat_rn,
                           ROW_NUMBER() OVER (PARTITION BY cat, lower(sender_label) ORDER BY effective_at DESC, id DESC) AS sender_rn
                    FROM cg_base
                ),
                cg_sender_top AS (
                    SELECT cat, sender_label,
                           ROW_NUMBER() OVER (PARTITION BY cat ORDER BY effective_at DESC, id DESC) AS top_rn
                    FROM cg_ranked
                    WHERE sender_rn = 1 AND sender_label <> ''
                ),
                cg_senders AS (
                    SELECT cat,
                           json_array(
                               MAX(CASE WHEN top_rn = 1 THEN sender_label END),
                               MAX(CASE WHEN top_rn = 2 THEN sender_label END),
                               MAX(CASE WHEN top_rn = 3 THEN sender_label END)
                           ) AS senders_json
                    FROM cg_sender_top
                    WHERE top_rn <= 3
                    GROUP BY cat
                ),
                cg AS (
                    SELECT r.id, r.cat, r.total, r.unread, COALESCE(s.senders_json, '[]') AS senders_json, r.effective_at
                    FROM cg_ranked r
                    LEFT JOIN cg_senders s ON s.cat = r.cat
                    WHERE r.cat_rn = 1{unread_guard}
                )"
            ));
        }

        let use_corr_cte = !query.correspondent_addresses.is_empty() && plan.is_none();
        if use_corr_cte {
            let (corr_sql, corr_vals) = build_correspondent_matched_ids_sql(query, &own_addresses)?;
            ctes.push(format!("corr_ids AS MATERIALIZED ({corr_sql})"));
            values.extend(corr_vals);
        }

        let prefix = if ctes.is_empty() {
            String::new()
        } else {
            format!("WITH {} ", ctes.join(", "))
        };

        let req_tags = required_tag_ids(query);
        let tag_driven = !req_tags.is_empty()
            && plan.is_none()
            && query.from_address.is_none()
            && query.correspondent_addresses.is_empty()
            && !use_corr_cte;

        let (stationary_content, _) = if tag_driven || use_corr_cte {
            let (c, _, _, _, _) = content_filters_aliased_with_skips(
                query,
                &scoped_folders,
                &code_cutoff,
                &overlapping_accounts,
                has_deletions,
                &own_addresses,
                QueryAliases::Main,
                &presence,
                tag_driven,
                use_corr_cte,
            )?;
            let c = if focused_main {
                let mut filtered = c;
                filtered.add(&in_main_sql, code_cutoff.clone());
                filtered
            } else {
                c
            };
            (c, ())
        } else {
            (content.clone(), ())
        };

        let mut msg_extra_clauses: Vec<String> = stationary_content.clauses.clone();
        let mut msg_extra_values: Vec<Value> = stationary_content.values.clone();
        if has_grouping {
            msg_extra_clauses.push(format!("NOT {SENDER_GROUPED}"));
        }
        if has_awakened {
            msg_extra_clauses.push(format!("NOT {}", awakened_sql!()));
        }
        if let Some(auto_spec) = &auto_sender_sibling {
            auto_spec.push_winner_clause(
                "m",
                "m.received_at",
                &mut msg_extra_clauses,
                &mut msg_extra_values,
            );
        }
        if let Some(sibling) = &conv_sibling {
            sibling.push_winner_clause_with_auto_bypass(
                "m.account_id",
                "m.conversation_id",
                "m.received_at",
                "m.id",
                auto_sender_sibling.as_ref(),
                "m",
                &mut msg_extra_clauses,
                &mut msg_extra_values,
            );
        }
        if let Some(cursor) = &validated.cursor {
            msg_extra_clauses.push("(m.received_at, m.id) < (?, ?)".into());
            msg_extra_values.extend([cursor.r.clone().into(), cursor.i.clone().into()]);
        }

        let per_folder = per_folder_ok(
            query,
            plan.as_ref(),
            scoped_folders.len(),
            msg_extra_values.len(),
        );
        let only_inbox_state = matches!(query.archive, Some(ArchiveScope::Only))
            || matches!(query.set_aside, Some(SetAsideScope::Only));
        if per_folder {
            let vis_folder =
                presence.visible_messages("FROM messages m INDEXED BY messages_by_folder");
            let extra_sql = if msg_extra_clauses.is_empty() {
                String::new()
            } else {
                format!(" AND {}", msg_extra_clauses.join(" AND "))
            };
            for folder in &scoped_folders {
                if only_inbox_state && folder.role != "inbox" {
                    continue;
                }
                arms.push(format!(
                    "SELECT {summary_cols}, NULL, NULL, NULL, NULL, NULL, NULL, NULL, m.received_at {vis_folder}{not_moving} AND m.folder_id = ?{extra_sql} ORDER BY m.received_at DESC, m.id DESC LIMIT ?"
                ));
                values.push(folder.id.clone().into());
                values.extend(msg_extra_values.iter().cloned());
                values.push(page_limit.into());
            }
        } else if tag_driven {
            let tag_id = &req_tags[0];
            let scope = ScopeFilter::new(query)?;
            let mut all_clauses = scope.clauses;
            all_clauses.extend(msg_extra_clauses);
            let clause_sql = all_clauses.join(" AND ");
            let del_guard = if presence.has_deletions {
                " AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)"
            } else {
                ""
            };
            for source in [TAGGED_MESSAGES_BY_OBJECT, TAGGED_MESSAGES_BY_ID] {
                arms.push(format!(
                    "SELECT {summary_cols}, NULL, NULL, NULL, NULL, NULL, NULL, NULL, m.received_at {source}{del_guard}{not_moving} AND {clause_sql} ORDER BY m.received_at DESC, m.id DESC LIMIT ?"
                ));
                values.push(tag_id.clone().into());
                values.extend(scope.values.iter().cloned());
                values.extend(msg_extra_values.iter().cloned());
                values.push(page_limit.into());
            }
        } else if use_corr_cte {
            let scope = ScopeFilter::new(query)?;
            let mut all_clauses = scope.clauses;
            all_clauses.extend(msg_extra_clauses);
            let vis_corr = presence
                .visible_messages("FROM corr_ids CROSS JOIN messages m ON m.id = corr_ids.id");
            arms.push(format!(
                "SELECT {summary_cols}, NULL, NULL, NULL, NULL, NULL, NULL, NULL, m.received_at {vis_corr}{not_moving} AND {} ORDER BY m.received_at DESC, m.id DESC LIMIT ?",
                all_clauses.join(" AND ")
            ));
            values.extend(scope.values);
            values.extend(msg_extra_values);
            values.push(page_limit.into());
        } else {
            let scope = ScopeFilter::new(query)?;
            let mut all_clauses = scope.clauses;
            all_clauses.extend(msg_extra_clauses);
            let source = sender_pinned_source(query, plan.is_some(), !req_tags.is_empty());
            let vis_plain = presence.visible_messages(source);
            arms.push(format!(
                "SELECT {summary_cols}, NULL, NULL, NULL, NULL, NULL, NULL, NULL, m.received_at {vis_plain}{not_moving} AND {} ORDER BY m.received_at DESC, m.id DESC LIMIT ?",
                all_clauses.join(" AND ")
            ));
            values.extend(scope.values);
            values.extend(msg_extra_values);
            values.push(page_limit.into());
        }

        if has_awakened {
            let scope = ScopeFilter::new(query)?;
            let mut clauses = scope.clauses;
            let mut awakened_values = scope.values;
            clauses.extend(content.clauses.iter().cloned());
            awakened_values.extend(content.values.iter().cloned());
            if has_grouping {
                clauses.push(format!("NOT {SENDER_GROUPED}"));
            }
            if let Some(auto_spec) = &auto_sender_sibling {
                auto_spec.push_winner_clause(
                    "m",
                    AWAKENED_SORT_AT,
                    &mut clauses,
                    &mut awakened_values,
                );
            }
            if let Some(sibling) = &conv_sibling {
                sibling.push_winner_clause_with_auto_bypass(
                    "m.account_id",
                    "m.conversation_id",
                    AWAKENED_SORT_AT,
                    "m.id",
                    auto_sender_sibling.as_ref(),
                    "m",
                    &mut clauses,
                    &mut awakened_values,
                );
            }
            if let Some(cursor) = &validated.cursor {
                clauses.push(format!("({AWAKENED_SORT_AT}, m.id) < (?, ?)"));
                awakened_values.extend([cursor.r.clone().into(), cursor.i.clone().into()]);
            }
            let clause_sql = clauses.join(" AND ");
            for source in [AWAKENED_MESSAGES_BY_OBJECT, AWAKENED_MESSAGES_BY_ID] {
                arms.push(format!(
                    "SELECT {summary_cols}, NULL, NULL, NULL, NULL, NULL, NULL, NULL, {AWAKENED_SORT_AT} {source}{not_moving} AND {clause_sql} ORDER BY {AWAKENED_SORT_AT} DESC, m.id DESC LIMIT ?"
                ));
                values.extend(awakened_values.iter().cloned());
                values.push(page_limit.into());
            }
        }

        if has_overdue_watches {
            let mut watch_clauses: Vec<String> = Vec::new();
            let mut watch_values: Vec<Value> = Vec::new();
            if let Some(account_ids) = &query.account_ids {
                watch_clauses.push("m.account_id IN (SELECT value FROM json_each(?))".into());
                watch_values.push(encode(account_ids)?.into());
            }
            for tag_id in required_tag_ids(query) {
                watch_clauses.push(
                    "EXISTS (SELECT 1 FROM message_tags mt WHERE mt.account_id = m.account_id AND mt.mailbox_source_id = m.mailbox_source_id AND mt.tag_id = ? AND mt.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=m.id))".into(),
                );
                watch_values.push(tag_id.into());
            }
            if conv_sibling.is_some() {
                watch_clauses.push(
                    "(m.conversation_id IS NULL OR NOT EXISTS (
                        SELECT 1 FROM messages im INDEXED BY messages_by_conversation
                        JOIN folders inf ON inf.id = COALESCE((SELECT mv.target_folder_id FROM message_moves mv WHERE mv.message_id = im.id), im.folder_id)
                             AND inf.account_id = im.account_id AND inf.mailbox_source_id = im.mailbox_source_id
                        WHERE im.account_id = m.account_id AND im.mailbox_source_id = m.mailbox_source_id
                          AND im.conversation_id = m.conversation_id AND im.conversation_id IS NOT NULL
                          AND im.remote_state = 'present' AND im.id NOT IN (SELECT message_id FROM message_move_resolutions) AND inf.selectable = 1 AND inf.role = 'inbox'
                          AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = im.id)
                          AND NOT EXISTS (SELECT 1 FROM message_archives ar WHERE ar.account_id = im.account_id AND ar.mailbox_source_id = im.mailbox_source_id AND ar.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=im.id))
                          AND NOT EXISTS (SELECT 1 FROM message_snoozes sn WHERE sn.account_id = im.account_id AND sn.mailbox_source_id = im.mailbox_source_id AND sn.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=im.id) AND sn.snoozed_until IS NOT NULL)
                          AND NOT EXISTS (SELECT 1 FROM message_set_aside sa WHERE sa.account_id = im.account_id AND sa.mailbox_source_id = im.mailbox_source_id AND sa.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=im.id))
                    ))"
                    .into(),
                );
            }
            if let Some(cursor) = &validated.cursor {
                watch_clauses.push(format!("({OVERDUE_WATCH_SORT_AT}, m.id) < (?, ?)"));
                watch_values.extend([cursor.r.clone().into(), cursor.i.clone().into()]);
            }
            let extra_sql = if watch_clauses.is_empty() {
                String::new()
            } else {
                format!(" AND {}", watch_clauses.join(" AND "))
            };
            for source in [
                OVERDUE_WATCH_MESSAGES_BY_OBJECT,
                OVERDUE_WATCH_MESSAGES_BY_ID,
            ] {
                arms.push(format!(
                    "SELECT {summary_cols}, NULL, NULL, NULL, NULL, NULL, NULL, NULL, {OVERDUE_WATCH_SORT_AT} {source}{not_moving}{extra_sql} ORDER BY {OVERDUE_WATCH_SORT_AT} DESC, m.id DESC LIMIT ?"
                ));
                values.extend(watch_values.iter().cloned());
                values.push(page_limit.into());
            }

            let mut local_watch_clauses: Vec<String> = Vec::new();
            let mut local_watch_values: Vec<Value> = Vec::new();
            if let Some(account_ids) = &query.account_ids {
                local_watch_clauses.push("o.account_id IN (SELECT value FROM json_each(?))".into());
                local_watch_values.push(encode(account_ids)?.into());
            }
            for tag_id in required_tag_ids(query) {
                local_watch_clauses.push(
                    "EXISTS (SELECT 1 FROM message_tags mt WHERE mt.account_id = o.account_id AND mt.mailbox_source_id = a.mailbox_source_id AND mt.tag_id = ? AND mt.archive_key = ('o:' || o.id))".into(),
                );
                local_watch_values.push(tag_id.into());
            }
            if conv_sibling.is_some() {
                local_watch_clauses.push(
                    "(o.conversation_id IS NULL OR NOT EXISTS (
                        SELECT 1 FROM messages im INDEXED BY messages_by_conversation
                        JOIN folders inf ON inf.id = COALESCE((SELECT mv.target_folder_id FROM message_moves mv WHERE mv.message_id = im.id), im.folder_id)
                             AND inf.account_id = im.account_id AND inf.mailbox_source_id = im.mailbox_source_id
                        WHERE im.account_id = o.account_id AND im.mailbox_source_id = a.mailbox_source_id
                          AND im.conversation_id = o.conversation_id AND im.conversation_id IS NOT NULL
                          AND im.remote_state = 'present' AND im.id NOT IN (SELECT message_id FROM message_move_resolutions) AND inf.selectable = 1 AND inf.role = 'inbox'
                          AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = im.id)
                          AND NOT EXISTS (SELECT 1 FROM message_archives ar WHERE ar.account_id = im.account_id AND ar.mailbox_source_id = im.mailbox_source_id AND ar.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=im.id))
                          AND NOT EXISTS (SELECT 1 FROM message_snoozes sn WHERE sn.account_id = im.account_id AND sn.mailbox_source_id = im.mailbox_source_id AND sn.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=im.id) AND sn.snoozed_until IS NOT NULL)
                          AND NOT EXISTS (SELECT 1 FROM message_set_aside sa WHERE sa.account_id = im.account_id AND sa.mailbox_source_id = im.mailbox_source_id AND sa.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=im.id))
                    ))"
                    .into(),
                );
            }
            if let Some(cursor) = &validated.cursor {
                local_watch_clauses.push(format!(
                    "({OVERDUE_WATCH_LOCAL_SORT_AT}, 'local-sent:' || o.id) < (?, ?)"
                ));
                local_watch_values.extend([cursor.r.clone().into(), cursor.i.clone().into()]);
            }
            let local_extra_sql = if local_watch_clauses.is_empty() {
                String::new()
            } else {
                format!(" AND {}", local_watch_clauses.join(" AND "))
            };
            {
                let source = OVERDUE_WATCH_LOCAL_BY_ID;
                arms.push(format!(
                    "SELECT {LOCAL_SUMMARY_COLUMNS}, NULL, NULL, NULL, NULL, NULL, NULL, NULL, {OVERDUE_WATCH_LOCAL_SORT_AT} {source}{local_extra_sql} ORDER BY {OVERDUE_WATCH_LOCAL_SORT_AT} DESC, 'local-sent:' || o.id DESC LIMIT ?"
                ));
                values.extend(local_watch_values.iter().cloned());
                values.push(page_limit.into());
            }
        }

        if include_local {
            let scope = ScopeFilter::new(query)?;
            let mut clauses = scope.clauses;
            let mut local_values = scope.values;
            clauses.extend(local_content.clauses);
            local_values.extend(local_content.values);
            if let Some(sibling) = &conv_sibling {
                sibling.push_winner_clause(
                    "o.account_id",
                    "o.conversation_id",
                    "o.accepted_at",
                    "'local-sent:' || o.id",
                    &mut clauses,
                    &mut local_values,
                );
            }
            if let Some(cursor) = &validated.cursor {
                clauses.push("(o.accepted_at, 'local-sent:' || o.id) < (?, ?)".into());
                local_values.extend([cursor.r.clone().into(), cursor.i.clone().into()]);
            }
            arms.push(format!(
                "SELECT {LOCAL_SUMMARY_COLUMNS}, NULL, NULL, NULL, NULL, NULL, NULL, NULL, o.accepted_at {LOCAL_COPIES} AND {} ORDER BY o.accepted_at DESC, 'local-sent:' || o.id DESC LIMIT ?",
                clauses.join(" AND ")
            ));
            values.extend(local_values);
            values.push(page_limit.into());
        }

        if has_moves {
            let scope = ScopeFilter::new(query)?;
            let mut clauses = scope.clauses;
            let mut moving_values = scope.values;
            clauses.extend(content.clauses);
            moving_values.extend(content.values);
            if let Some(sibling) = &conv_sibling {
                sibling.push_winner_clause(
                    "m.account_id",
                    "m.conversation_id",
                    "m.received_at",
                    "m.id",
                    &mut clauses,
                    &mut moving_values,
                );
            }
            if let Some(cursor) = &validated.cursor {
                clauses.push("(m.received_at, m.id) < (?, ?)".into());
                moving_values.extend([cursor.r.clone().into(), cursor.i.clone().into()]);
            }
            arms.push(format!(
                "SELECT {summary_cols}, NULL, NULL, NULL, NULL, NULL, NULL, NULL, m.received_at {MOVING_MESSAGES} AND {} ORDER BY m.received_at DESC, m.id DESC LIMIT ?",
                clauses.join(" AND ")
            ));
            values.extend(moving_values);
            values.push(page_limit.into());
        }

        if has_grouping {
            let cursor_sql = if let Some(cursor) = &validated.cursor {
                values.extend([cursor.r.clone().into(), cursor.i.clone().into()]);
                " WHERE (g.effective_at, m.id) < (?, ?)"
            } else {
                ""
            };
            arms.push(format!(
                "SELECT {summary_cols}, g.grp_key, g.total, g.unread, NULL, NULL, NULL, NULL, g.effective_at FROM g JOIN messages m ON m.id = g.id JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id{cursor_sql} ORDER BY g.effective_at DESC, m.id DESC LIMIT ?"
            ));
            values.push(page_limit.into());
        }

        if focused_main && query.exact_subject.is_none() {
            let cursor_sql = if let Some(cursor) = &validated.cursor {
                values.extend([cursor.r.clone().into(), cursor.i.clone().into()]);
                " WHERE (cg.effective_at, m.id) < (?, ?)"
            } else {
                ""
            };
            arms.push(format!(
                "SELECT {summary_cols}, NULL, NULL, NULL, cg.cat, cg.total, cg.unread, cg.senders_json, cg.effective_at FROM cg JOIN messages m ON m.id = cg.id JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id{cursor_sql} ORDER BY cg.effective_at DESC, m.id DESC LIMIT ?"
            ));
            values.push(page_limit.into());
        }

        if arms.is_empty() {
            return Ok(EmailPage {
                items: Vec::new(),
                next_cursor: None,
                coverage: self.email_coverage(query, &scoped_folders, searches_body)?,
            });
        }
        let sql = if arms.len() == 1 {
            format!("{prefix}{}", arms[0])
        } else {
            let union = arms
                .into_iter()
                .map(|arm| format!("SELECT * FROM ({arm})"))
                .collect::<Vec<_>>()
                .join(" UNION ALL ");
            values.push(page_limit.into());
            format!(
                "{prefix}{union} ORDER BY {} DESC, 1 DESC LIMIT ?",
                SUMMARY_LEN + 8
            )
        };
        let mut statement = self.db.prepare(&sql)?;
        let mapped = statement
            .query_map(params_from_iter(values), list_summary)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(statement);
        let mut items = Vec::with_capacity(mapped.len());
        let mut sort_keys = Vec::with_capacity(mapped.len());
        for entry in mapped {
            let (item, anomaly, sort_at) = entry?;
            if anomaly {
                self.emit_local_body_unavailable(&item.id);
            }
            items.push(item);
            sort_keys.push(sort_at);
        }
        let next_cursor = if items.len() > validated.limit as usize {
            items.truncate(validated.limit as usize);
            sort_keys.truncate(validated.limit as usize);
            items
                .last()
                .zip(sort_keys.last())
                .map(|(last, sort_at)| {
                    encode(&PageCursor {
                        g: group_stamp.clone(),
                        r: sort_at.clone(),
                        i: last.id.clone(),
                    })
                    .map(|json| URL_SAFE_NO_PAD.encode(json))
                })
                .transpose()?
        } else {
            None
        };
        self.attach_snoozes(&mut items)?;
        self.attach_reply_watches(&mut items)?;
        self.attach_tags(&mut items)?;
        if !aggregated.is_empty() {
            let meta_by_key: std::collections::HashMap<(&str, &str), &AggregatedRuleMeta> =
                aggregated
                    .iter()
                    .map(|meta| ((meta.address.as_str(), meta.sender_name_key.as_str()), meta))
                    .collect();
            let mut multiple_senders = std::collections::HashMap::new();
            for item in &mut items {
                if let Some(group) = item.sender_group.as_mut() {
                    let key_sn = group.sender_name.take().unwrap_or_default();
                    let from_name = item
                        .from
                        .name
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    if let Some(meta) = meta_by_key.get(&(group.address.as_str(), key_sn.as_str()))
                    {
                        if meta.group_by_subject {
                            group.subject = Some(item.subject.trim_matches(' ').to_owned());
                        }
                        group.sender_name = meta.sender_name.clone();
                        group.custom_name = meta.custom_name.clone();
                        let display = if let Some(custom) = &meta.custom_name {
                            custom.clone()
                        } else if let Some(rule_sn) = &meta.sender_name {
                            from_name.unwrap_or(rule_sn).to_owned()
                        } else {
                            let shared = match multiple_senders.entry(meta.address.as_str()) {
                                std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                                std::collections::hash_map::Entry::Vacant(entry) => *entry
                                    .insert(self.address_has_multiple_senders(&group.address)?),
                            };
                            if shared {
                                group.address.clone()
                            } else {
                                from_name.unwrap_or(&group.address).to_owned()
                            }
                        };
                        group.display_name = Some(display);
                    } else {
                        group.display_name = Some(from_name.unwrap_or(&group.address).to_owned());
                    }
                }
            }
        }
        if let Some(auto_spec) = &auto_sender_sibling {
            self.attach_auto_sender_groups(auto_spec, &scoped_folders, &mut items)?;
        }
        if let Some(sibling) = &conv_sibling {
            self.attach_thread_groups(sibling, &presence, &mut items)?;
        }
        if let Some(plan) = &plan {
            let ids: Vec<String> = items.iter().map(|item| item.id.clone()).collect();
            let mut snippets = self.search_snippets(plan, &ids)?;
            for item in &mut items {
                item.match_snippet = snippets.remove(&item.id);
            }
        }
        Ok(EmailPage {
            items,
            next_cursor,
            coverage: self.email_coverage(query, &scoped_folders, searches_body)?,
        })
    }

    /// Actively snoozed inbox messages, soonest due first.
    fn list_snoozed_emails(
        &self,
        validated: &ValidatedEmailQuery,
        content: ScopeFilter,
        plan: Option<super::search_index::SearchPlan>,
        presence: &QueryTablePresence,
    ) -> Result<EmailPage, AppError> {
        let query = &validated.query;
        let has_moves = presence.has_moves;
        let not_moving = if has_moves {
            format!(" AND {NOT_MOVING}")
        } else {
            String::new()
        };
        let summary_cols = presence.summary_columns();
        let page_limit = i64::from(validated.limit) + 1;
        let scope = ScopeFilter::new(query)?;
        let mut clauses = scope.clauses;
        let mut values = scope.values;
        clauses.extend(content.clauses);
        values.extend(content.values);
        if let Some(cursor) = &validated.cursor {
            clauses.push("(s.snoozed_until, m.id) > (?, ?)".into());
            values.extend([cursor.r.clone().into(), cursor.i.clone().into()]);
        }
        let clause_sql = clauses.join(" AND ");
        let mut all_values: Vec<Value> = Vec::with_capacity(values.len() * 2 + 3);
        let mut snooze_arms = Vec::with_capacity(2);
        for source in [SNOOZED_MESSAGES_BY_OBJECT, SNOOZED_MESSAGES_BY_ID] {
            snooze_arms.push(format!(
                "SELECT * FROM (SELECT {summary_cols}, NULL, NULL, NULL, NULL, NULL, NULL, NULL, s.snoozed_until {source}{not_moving} AND {clause_sql} ORDER BY s.snoozed_until ASC, m.id ASC LIMIT ?)"
            ));
            all_values.extend(values.iter().cloned());
            all_values.push(page_limit.into());
        }
        all_values.push(page_limit.into());
        let sql = format!(
            "{} ORDER BY {} ASC, 1 ASC LIMIT ?",
            snooze_arms.join(" UNION ALL "),
            SUMMARY_LEN + 8
        );
        let mut statement = self.db.prepare(&sql)?;
        let mapped = statement
            .query_map(params_from_iter(all_values), list_summary)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(statement);
        let mut items = Vec::with_capacity(mapped.len());
        let mut sort_keys = Vec::with_capacity(mapped.len());
        for entry in mapped {
            let (item, anomaly, sort_at) = entry?;
            if anomaly {
                self.emit_local_body_unavailable(&item.id);
            }
            items.push(item);
            sort_keys.push(sort_at);
        }
        let next_cursor = if items.len() > validated.limit as usize {
            items.truncate(validated.limit as usize);
            sort_keys.truncate(validated.limit as usize);
            items
                .last()
                .zip(sort_keys.last())
                .map(|(last, sort_at)| {
                    encode(&PageCursor {
                        g: None,
                        r: sort_at.clone(),
                        i: last.id.clone(),
                    })
                    .map(|json| URL_SAFE_NO_PAD.encode(json))
                })
                .transpose()?
        } else {
            None
        };
        self.attach_snoozes(&mut items)?;
        self.attach_reply_watches(&mut items)?;
        self.attach_tags(&mut items)?;
        let searches_body = plan.as_ref().is_some_and(|p| p.searches_body());
        if let Some(plan) = &plan {
            let ids: Vec<String> = items.iter().map(|item| item.id.clone()).collect();
            let mut snippets = self.search_snippets(plan, &ids)?;
            for item in &mut items {
                item.match_snippet = snippets.remove(&item.id);
            }
        }
        Ok(EmailPage {
            items,
            next_cursor,
            coverage: self.email_coverage(query, &self.scoped_folders(query)?, searches_body)?,
        })
    }

    fn attach_snoozes(&self, items: &mut [EmailSummary]) -> Result<(), AppError> {
        if items.is_empty() {
            return Ok(());
        }
        self.attach_set_aside(items)?;
        let ids: Vec<String> = items
            .iter()
            .filter(|item| !item.local_only)
            .map(|item| item.id.clone())
            .collect();
        let mut map = self.lookup_snoozes_for_ids(&ids)?;
        if map.is_empty() {
            return Ok(());
        }
        for item in items {
            if let Some(info) = map.remove(&item.id) {
                item.snoozed_until = info.snoozed_until;
                item.snooze_awakened_at = info.awakened_at;
                item.snooze_pending = (item.snoozed_until.is_none()
                    && item.snooze_awakened_at.is_some()
                    && !info.reminder_dismissed)
                    .then_some(true);
            }
        }
        Ok(())
    }

    pub(super) fn attach_reply_watches(&self, items: &mut [EmailSummary]) -> Result<(), AppError> {
        if items.is_empty() || !self.has_any_reply_watches()? {
            return Ok(());
        }
        let mut normal_ids = Vec::new();
        let mut local_outbox_ids = Vec::new();
        for item in items.iter() {
            if item.sender_group.is_some() || item.category_group.is_some() {
                continue;
            }
            if let Some(outbox_id) = item.id.strip_prefix(LOCAL_SENT_PREFIX) {
                local_outbox_ids.push(outbox_id.to_owned());
            } else {
                normal_ids.push(item.id.clone());
            }
        }
        let mut map = self.lookup_reply_watches_for_ids(&normal_ids, &local_outbox_ids)?;
        if map.is_empty() {
            return Ok(());
        }
        for item in items {
            if let Some(info) = map.remove(&item.id) {
                item.watch_reply_until = info.due_at;
                item.watch_reply_overdue_at = info.overdue_at;
                item.watch_reply_pending = (item.watch_reply_until.is_none()
                    && item.watch_reply_overdue_at.is_some()
                    && !info.reminder_dismissed)
                    .then_some(true);
            }
        }
        Ok(())
    }

    /// Unified "Reminders & Follow-ups" list driven directly from the indexed
    /// `message_snoozes` and `message_reply_watches` tables.
    fn list_reminder_emails(
        &self,
        validated: &ValidatedEmailQuery,
        filter: ReminderViewFilter,
        plan: Option<super::search_index::SearchPlan>,
    ) -> Result<EmailPage, AppError> {
        let query = &validated.query;
        let scoped_folders = self.scoped_folders(query)?;
        let rows = self.collect_reminder_rows(query, filter, plan.as_ref())?;
        let total_after_cursor: Vec<(bool, String, EmailSummary)> =
            if let Some(cursor) = &validated.cursor {
                let (cursor_due, cursor_ts) = match cursor.r.split_once(':') {
                    Some(("0", ts)) => (true, ts),
                    Some(("1", ts)) => (false, ts),
                    _ => (true, cursor.r.as_str()),
                };
                rows.into_iter()
                    .filter(|(is_due, ts, item)| {
                        cmp_reminder_key(
                            (*is_due, ts.as_str(), item.id.as_str()),
                            (cursor_due, cursor_ts, cursor.i.as_str()),
                        ) == std::cmp::Ordering::Greater
                    })
                    .collect()
            } else {
                rows
            };

        let limit = validated.limit as usize;
        let has_more = total_after_cursor.len() > limit;
        let mut sliced: Vec<(bool, String, EmailSummary)> =
            total_after_cursor.into_iter().take(limit).collect();
        let next_cursor = if has_more {
            sliced
                .last()
                .map(|(is_due, ts, item)| {
                    encode(&PageCursor {
                        g: None,
                        r: format!("{}:{ts}", if *is_due { "0" } else { "1" }),
                        i: item.id.clone(),
                    })
                    .map(|json| URL_SAFE_NO_PAD.encode(json))
                })
                .transpose()?
        } else {
            None
        };
        let mut items: Vec<EmailSummary> = sliced.drain(..).map(|(_, _, item)| item).collect();
        self.attach_snoozes(&mut items)?;
        self.attach_reply_watches(&mut items)?;
        self.attach_tags(&mut items)?;
        let searches_body = plan.as_ref().is_some_and(|p| p.searches_body());
        if let Some(plan) = &plan {
            let ids: Vec<String> = items.iter().map(|item| item.id.clone()).collect();
            let mut snippets = self.search_snippets(plan, &ids)?;
            for item in &mut items {
                item.match_snippet = snippets.remove(&item.id);
            }
        }
        Ok(EmailPage {
            items,
            next_cursor,
            coverage: self.email_coverage(query, &scoped_folders, searches_body)?,
        })
    }

    fn collect_reminder_rows(
        &self,
        query: &EmailListQuery,
        filter: ReminderViewFilter,
        plan: Option<&super::search_index::SearchPlan>,
    ) -> Result<Vec<(bool, String, EmailSummary)>, AppError> {
        if !self.has_any_snoozes()? && !self.has_any_reply_watches()? {
            return Ok(Vec::new());
        }
        let has_moves = self.has_pending_moves()?;
        let not_moving = if has_moves {
            format!(" AND {NOT_MOVING}")
        } else {
            String::new()
        };
        let account_filter = query.account_ids.as_ref().map(encode).transpose()?;
        let blocked = blocked_sql!();
        let archived = archived_sql!();
        let mut collected: Vec<(bool, String, EmailSummary)> = Vec::new();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

        let include_due_snooze =
            matches!(filter, ReminderViewFilter::All | ReminderViewFilter::Due);
        let include_upcoming_snooze = matches!(
            filter,
            ReminderViewFilter::All | ReminderViewFilter::Snoozed
        );
        let include_due_watch = matches!(filter, ReminderViewFilter::All | ReminderViewFilter::Due);
        let include_upcoming_watch = matches!(
            filter,
            ReminderViewFilter::All | ReminderViewFilter::Watching
        );

        let mut push_query = |sql: &str, is_due: bool| -> Result<(), AppError> {
            let mut stmt = self.db.prepare(sql)?;
            let params_vec: Vec<Value> = match &account_filter {
                Some(json) => vec![json.clone().into()],
                None => Vec::new(),
            };
            let mapped = stmt
                .query_map(params_from_iter(params_vec), |row| {
                    Ok((
                        summary_with_anomaly(row)?,
                        row.get::<_, String>(SUMMARY_LEN)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (checked, ts) in mapped {
                let (item, anomaly) = checked?;
                if anomaly {
                    self.emit_local_body_unavailable(&item.id);
                }
                if query.unread == Some(true) && item.is_read {
                    continue;
                }
                if query.starred == Some(true) && !item.is_starred {
                    continue;
                }
                if query.priority == Some(true) && !item.is_priority {
                    continue;
                }
                if seen.insert(item.id.clone()) {
                    collected.push((is_due, ts, item));
                }
            }
            Ok(())
        };

        let msg_acct = if account_filter.is_some() {
            " AND m.account_id IN (SELECT value FROM json_each(?1))"
        } else {
            ""
        };
        let local_acct = if account_filter.is_some() {
            " AND o.account_id IN (SELECT value FROM json_each(?1))"
        } else {
            ""
        };

        if include_due_snooze && self.has_awakened_snoozes()? {
            let set_aside = set_aside_sql!();
            for source in [AWAKENED_MESSAGES_BY_OBJECT, AWAKENED_MESSAGES_BY_ID] {
                let sql = format!(
                    "SELECT {SUMMARY_COLUMNS}, s.awakened_at {source}{not_moving} AND s.reminder_dismissed = 0 AND NOT {archived} AND NOT {set_aside} AND NOT {blocked}{msg_acct}"
                );
                push_query(&sql, true)?;
            }
        }
        if include_due_watch && self.has_overdue_reply_watches()? {
            for source in [
                ALL_OVERDUE_WATCH_MESSAGES_BY_OBJECT,
                ALL_OVERDUE_WATCH_MESSAGES_BY_ID,
            ] {
                let sql = format!(
                    "SELECT {SUMMARY_COLUMNS}, w.overdue_at {source}{not_moving}{msg_acct}"
                );
                push_query(&sql, true)?;
            }
            {
                let source = OVERDUE_WATCH_LOCAL_BY_ID;
                let sql =
                    format!("SELECT {LOCAL_SUMMARY_COLUMNS}, w.overdue_at {source}{local_acct}");
                push_query(&sql, true)?;
            }
        }
        if include_upcoming_snooze && self.has_any_snoozes()? {
            for source in [SNOOZED_MESSAGES_BY_OBJECT, SNOOZED_MESSAGES_BY_ID] {
                let sql = format!(
                    "SELECT {SUMMARY_COLUMNS}, s.snoozed_until {source}{not_moving} AND NOT {archived} AND NOT {blocked}{msg_acct}"
                );
                push_query(&sql, false)?;
            }
        }
        if include_upcoming_watch && self.has_any_reply_watches()? {
            for source in [ACTIVE_WATCH_MESSAGES_BY_OBJECT, ACTIVE_WATCH_MESSAGES_BY_ID] {
                let sql =
                    format!("SELECT {SUMMARY_COLUMNS}, w.due_at {source}{not_moving}{msg_acct}");
                push_query(&sql, false)?;
            }
            {
                let source = ACTIVE_WATCH_LOCAL_BY_ID;
                let sql = format!("SELECT {LOCAL_SUMMARY_COLUMNS}, w.due_at {source}{local_acct}");
                push_query(&sql, false)?;
            }
        }

        let req_tags = required_tag_ids(query);
        if !req_tags.is_empty() {
            let mut summaries: Vec<EmailSummary> =
                collected.iter().map(|(_, _, item)| item.clone()).collect();
            self.attach_tags(&mut summaries)?;
            let mut keep = std::collections::HashSet::new();
            for item in summaries {
                if req_tags
                    .iter()
                    .all(|req| item.tag_ids.iter().any(|t| t == req))
                {
                    keep.insert(item.id);
                }
            }
            collected.retain(|(_, _, item)| keep.contains(&item.id));
        }
        if let Some(has_attachment) = query.has_attachment {
            collected.retain(|(_, _, item)| item.has_attachment == has_attachment);
        }
        if let Some(plan) = plan {
            collected.retain(|(_, _, item)| plan.matches_summary(&self.db, item));
        }

        collected.sort_by(|a, b| {
            cmp_reminder_key(
                (a.0, a.1.as_str(), a.2.id.as_str()),
                (b.0, b.1.as_str(), b.2.id.as_str()),
            )
        });
        Ok(collected)
    }

    fn attach_auto_sender_groups(
        &self,
        spec: &AutoSenderSiblingSpec,
        scoped_folders: &[ScopedFolder],
        items: &mut [EmailSummary],
    ) -> Result<(), AppError> {
        let scoped_folder_ids: std::collections::HashSet<&str> = scoped_folders
            .iter()
            .map(|folder| folder.id.as_str())
            .collect();
        let ruled_addresses: std::collections::HashSet<String> = if spec.has_any_rules {
            let mut stmt = self
                .db
                .prepare_cached("SELECT DISTINCT address FROM contact_aggregations")?;
            stmt.query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<std::collections::HashSet<String>>>()?
        } else {
            std::collections::HashSet::new()
        };

        let mut candidates: Vec<(usize, String)> = Vec::new();
        let mut unique_addrs: Vec<String> = Vec::new();
        let mut seen_addrs: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (idx, item) in items.iter().enumerate() {
            if item.sender_group.is_some()
                || item.category_group.is_some()
                || item.local_only
                || item.pending_move
                || !scoped_folder_ids.contains(item.folder_id.as_str())
            {
                continue;
            }
            let addr = item.from.address.to_ascii_lowercase();
            if addr.trim().is_empty() || ruled_addresses.contains(&addr) {
                continue;
            }
            if seen_addrs.insert(addr.clone()) {
                unique_addrs.push(addr.clone());
            }
            candidates.push((idx, addr));
        }
        if unique_addrs.is_empty() {
            return Ok(());
        }

        let mut counts: std::collections::HashMap<String, (u32, u32)> =
            std::collections::HashMap::new();
        if unique_addrs.len() == 1 {
            let single_addr = unique_addrs.pop().unwrap();
            let sql = format!(
                "SELECT COUNT(*),
                        COALESCE(SUM(CASE WHEN agm.is_read = 0 THEN 1 ELSE 0 END), 0)
                 FROM messages agm INDEXED BY messages_by_sender
                 JOIN accounts aga ON aga.id = agm.account_id AND aga.mailbox_source_id = agm.mailbox_source_id
                 JOIN folders agf ON agf.id = agm.folder_id AND agf.account_id = agm.account_id AND agf.mailbox_source_id = agm.mailbox_source_id
                 WHERE lower(agm.from_address) = ?
                   AND agm.remote_state = 'present' AND agm.id NOT IN (SELECT message_id FROM message_move_resolutions)
                   AND agf.selectable = 1{del_guard}{not_moving}
                   AND {agm_clauses}",
                del_guard = spec.agm_del_guard,
                not_moving = spec.agm_not_moving,
                agm_clauses = spec.agm_clauses_sql,
            );
            let mut params: Vec<Value> = Vec::with_capacity(1 + spec.agm_values.len());
            params.push(single_addr.clone().into());
            params.extend(spec.agm_values.iter().cloned());
            let (total, unread): (u32, u32) =
                self.db
                    .prepare(&sql)?
                    .query_row(params_from_iter(params), |row| {
                        let total = u32::try_from(row.get::<_, i64>(0)?).unwrap_or(u32::MAX);
                        let unread = u32::try_from(row.get::<_, i64>(1)?).unwrap_or(u32::MAX);
                        Ok((total, unread))
                    })?;
            if total >= 2 {
                counts.insert(single_addr, (total, unread));
            }
        } else {
            let marks = vec!["?"; unique_addrs.len()].join(",");
            let sql = format!(
                "SELECT lower(agm.from_address),
                        COUNT(*),
                        SUM(CASE WHEN agm.is_read = 0 THEN 1 ELSE 0 END)
                 FROM messages agm INDEXED BY messages_by_sender
                 JOIN accounts aga ON aga.id = agm.account_id AND aga.mailbox_source_id = agm.mailbox_source_id
                 JOIN folders agf ON agf.id = agm.folder_id AND agf.account_id = agm.account_id AND agf.mailbox_source_id = agm.mailbox_source_id
                 WHERE lower(agm.from_address) IN ({marks})
                   AND agm.remote_state = 'present' AND agm.id NOT IN (SELECT message_id FROM message_move_resolutions)
                   AND agf.selectable = 1{del_guard}{not_moving}
                   AND {agm_clauses}
                 GROUP BY lower(agm.from_address)",
                del_guard = spec.agm_del_guard,
                not_moving = spec.agm_not_moving,
                agm_clauses = spec.agm_clauses_sql,
            );
            let mut params: Vec<Value> =
                Vec::with_capacity(unique_addrs.len() + spec.agm_values.len());
            params.extend(unique_addrs.into_iter().map(Value::from));
            params.extend(spec.agm_values.iter().cloned());
            let mut stmt = self.db.prepare(&sql)?;
            for row in stmt.query_map(params_from_iter(params), |row| {
                let addr: String = row.get(0)?;
                let total = u32::try_from(row.get::<_, i64>(1)?).unwrap_or(u32::MAX);
                let unread = u32::try_from(row.get::<_, i64>(2)?).unwrap_or(u32::MAX);
                Ok((addr, total, unread))
            })? {
                let (addr, total, unread) = row?;
                if total >= 2 {
                    counts.insert(addr, (total, unread));
                }
            }
        }
        if counts.is_empty() {
            return Ok(());
        }

        let mut multiple_senders: std::collections::HashMap<String, bool> =
            std::collections::HashMap::new();
        for (idx, addr) in candidates {
            let Some(&(total, unread)) = counts.get(&addr) else {
                continue;
            };
            let item = &mut items[idx];
            let from_name = item
                .from
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let shared = match multiple_senders.entry(addr.clone()) {
                std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    *entry.insert(self.address_has_multiple_senders(&addr)?)
                }
            };
            let display_name = if shared {
                addr.clone()
            } else {
                from_name.unwrap_or(&addr).to_owned()
            };
            item.sender_group = Some(SenderGroup {
                subject: None,
                address: addr,
                sender_name: None,
                display_name: Some(display_name),
                custom_name: None,
                total,
                unread,
            });
        }
        Ok(())
    }

    fn attach_thread_groups(
        &self,
        spec: &ConversationSiblingSpec,
        presence: &QueryTablePresence,
        items: &mut [EmailSummary],
    ) -> Result<(), AppError> {
        let mut msg_indices: Vec<(usize, &str)> = Vec::new();
        let mut outbox_indices: Vec<(usize, &str)> = Vec::new();
        for (idx, item) in items.iter().enumerate() {
            if item.sender_group.is_some() || item.category_group.is_some() {
                continue;
            }
            if let Some(outbox_id) = item.id.strip_prefix(LOCAL_SENT_PREFIX) {
                outbox_indices.push((idx, outbox_id));
            } else {
                msg_indices.push((idx, item.id.as_str()));
            }
        }
        if msg_indices.is_empty() && outbox_indices.is_empty() {
            return Ok(());
        }
        let mut cid_by_id: std::collections::HashMap<String, String> =
            std::collections::HashMap::with_capacity(msg_indices.len() + outbox_indices.len());
        if !msg_indices.is_empty() {
            let marks = vec!["?"; msg_indices.len()].join(",");
            let mut stmt = self.db.prepare(&format!(
                "SELECT id, conversation_id FROM messages WHERE id IN ({marks}) AND conversation_id IS NOT NULL"
            ))?;
            for row in stmt.query_map(
                params_from_iter(msg_indices.iter().map(|(_, id)| *id)),
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )? {
                let (id, cid) = row?;
                cid_by_id.insert(id, cid);
            }
        }
        if !outbox_indices.is_empty() {
            let marks = vec!["?"; outbox_indices.len()].join(",");
            let mut stmt = self.db.prepare(&format!(
                "SELECT id, conversation_id FROM outbox WHERE id IN ({marks}) AND conversation_id IS NOT NULL"
            ))?;
            for row in stmt.query_map(
                params_from_iter(outbox_indices.iter().map(|(_, id)| *id)),
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )? {
                let (id, cid) = row?;
                cid_by_id.insert(format!("{LOCAL_SENT_PREFIX}{id}"), cid);
            }
        }

        let mut candidates: Vec<(usize, String)> = Vec::new();
        let mut account_set: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for (idx, item) in items.iter().enumerate() {
            if let Some(cid) = cid_by_id.remove(&item.id) {
                account_set.insert(item.account_id.clone());
                candidates.push((idx, cid));
            }
        }
        if candidates.is_empty() {
            return Ok(());
        }
        let account_ids: Vec<String> = account_set.into_iter().collect();
        let own_addresses = self.own_addresses(Some(&account_ids))?;
        let has_any_snoozes = self.has_any_snoozes()?;
        let has_any_reply_watches = self.has_any_reply_watches()?;
        let has_any_set_aside = presence.has_set_aside;
        let has_any_tags: bool = self
            .db
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM message_tags)")?
            .query_row([], |row| row.get(0))?;
        let has_unreconciled_local: bool = self
            .db
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM outbox WHERE state = 'accepted' AND server_copy_message_id IS NULL AND deleted_locally_at IS NULL AND snapshot_released_at IS NULL AND snapshot_hash IS NOT NULL AND conversation_id IS NOT NULL)",
            )?
            .query_row([], |row| row.get(0))?;

        let vis_conv =
            presence.visible_messages("FROM messages m INDEXED BY messages_by_conversation");
        let blocked_expr = presence.blocked_sql("m");
        let shown_m = presence.shown_folder("m");
        let sent_rank_sql = if presence.has_moves {
            format!(
                "CASE WHEN COALESCE((SELECT mf.role FROM folders mf WHERE mf.id = {shown_m}), '') = 'sent' THEN 1 ELSE 0 END"
            )
        } else {
            "CASE WHEN COALESCE(f.role, '') = 'sent' THEN 1 ELSE 0 END".to_owned()
        };
        let thread_msg_sql = format!(
            "SELECT m.id, m.from_name, m.from_address, m.received_at, m.is_read, m.has_attachment,
                    m.is_replied, m.is_forwarded,
                    NULLIF(trim(COALESCE(m.message_id_header, ''), ' <>'), ''),
                    {sent_rank_sql},
                    m.subject,
                    {shown_m},
                    m.is_flagged
             {vis_conv} AND m.account_id = ?1 AND m.conversation_id = ?2 AND m.conversation_id IS NOT NULL
               AND (COALESCE(f.role, '') NOT IN ('junk', 'trash') OR m.id = ?3)
               AND (NOT {blocked_expr} OR m.id = ?3 OR ?4 OR (?5 IS NOT NULL AND lower(m.from_address) = ?5))"
        );
        let thread_local_sql = has_unreconciled_local.then(|| {
            format!(
                "SELECT 'local-sent:' || o.id, json_extract(o.envelope, '$.fromName'),
                        COALESCE(json_extract(o.envelope, '$.from'), ''),
                        o.accepted_at, 1, COALESCE(o.attachment_count, 0) > 0,
                        0, 0,
                        NULLIF(trim(COALESCE(o.message_id, ''), ' <>'), ''), 2,
                        o.subject,
                        f.id,
                        0
                 {} AND o.account_id = ?1 AND o.conversation_id = ?2 AND o.conversation_id IS NOT NULL",
                LOCAL_COPIES.replace("FROM outbox o", "FROM outbox o INDEXED BY outbox_by_conversation")
            )
        });
        let shown_sm = presence.shown_folder("sm");
        let del_guard_sm = if presence.has_deletions {
            " AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = sm.id)"
        } else {
            ""
        };
        let member_msg_sql = format!(
            "SELECT sm.id, sm.account_id, {shown_sm}, {eff_at}, sm.is_read, sm.is_flagged,
                    {archived}, 0, {snoozed}, sm.from_address
             FROM messages sm INDEXED BY messages_by_conversation
             JOIN accounts sa ON sa.id = sm.account_id AND sa.mailbox_source_id = sm.mailbox_source_id
             JOIN folders sf ON sf.id = {shown_sm}
                  AND sf.account_id = sm.account_id AND sf.mailbox_source_id = sm.mailbox_source_id
             WHERE sm.account_id = ? AND sm.conversation_id = ? AND sm.conversation_id IS NOT NULL
               AND sm.remote_state = 'present' AND sm.id NOT IN (SELECT message_id FROM message_move_resolutions) AND sf.selectable = 1{del_guard_sm}
               AND {clauses}",
            eff_at = spec.sm_eff_at,
            archived = presence.archived_sql("sm", "sf"),
            snoozed = presence.snoozed_sql("sm", "sf"),
            clauses = spec.sm_clauses_sql,
        );
        let member_local_sql = if has_unreconciled_local {
            spec.so_clauses_sql.as_ref().map(|so_clauses| {
                format!(
                    "SELECT 'local-sent:' || so.id, so.account_id, sf.id, so.accepted_at, 1, 0, 0, 1, 0, NULL
                     FROM outbox so INDEXED BY outbox_by_conversation
                     JOIN accounts sa ON sa.id = so.account_id
                     JOIN folders sf ON sf.account_id = so.account_id AND sf.mailbox_source_id = sa.mailbox_source_id
                          AND sf.role = 'sent' AND sf.selectable = 1
                          AND sf.id = (SELECT MIN(s2.id) FROM folders s2 WHERE s2.account_id = so.account_id AND s2.mailbox_source_id = sa.mailbox_source_id AND s2.role = 'sent' AND s2.selectable = 1)
                     WHERE so.account_id = ? AND so.conversation_id = ? AND so.conversation_id IS NOT NULL
                       AND so.state = 'accepted' AND so.server_copy_message_id IS NULL
                       AND so.deleted_locally_at IS NULL AND so.snapshot_released_at IS NULL
                       AND so.snapshot_hash IS NOT NULL
                       AND {so_clauses}"
                )
            })
        } else {
            None
        };

        struct ThreadMemberLite {
            id: String,
            folder_id: String,
            from: MailAddress,
            received_at: String,
            is_read: bool,
            is_starred: bool,
            has_attachment: bool,
            is_replied: bool,
            is_forwarded: bool,
            subject: String,
            copy_rank: u8,
        }

        let mut thread_msg_stmt = self.db.prepare(&thread_msg_sql)?;
        let mut thread_local_stmt = thread_local_sql
            .as_deref()
            .map(|sql| self.db.prepare(sql))
            .transpose()?;
        let mut member_msg_stmt = self.db.prepare(&member_msg_sql)?;
        let mut member_local_stmt = member_local_sql
            .as_deref()
            .map(|sql| self.db.prepare(sql))
            .transpose()?;
        let mut folder_junk_or_trash_cache: std::collections::HashMap<String, bool> =
            std::collections::HashMap::new();

        for (idx, cid) in candidates {
            let item = &mut items[idx];
            let seed_in_junk_or_trash = match folder_junk_or_trash_cache.get(&item.folder_id) {
                Some(&cached) => cached,
                None => {
                    let is_jt: bool = self
                        .db
                        .prepare_cached(
                            "SELECT COALESCE(role, '') IN ('junk', 'trash') FROM folders WHERE id = ?1",
                        )?
                        .query_row([&item.folder_id], |row| row.get(0))
                        .optional()?
                        .unwrap_or(false);
                    folder_junk_or_trash_cache.insert(item.folder_id.clone(), is_jt);
                    is_jt
                }
            };
            let seed_blocked_addr = item
                .is_blocked
                .then(|| item.from.address.trim().to_ascii_lowercase())
                .filter(|addr| !addr.is_empty());

            let mut raw_rows: Vec<(ThreadMemberLite, Option<String>, u8)> = Vec::new();
            for row in thread_msg_stmt.query_map(
                params![
                    item.account_id,
                    cid,
                    item.id,
                    seed_in_junk_or_trash,
                    seed_blocked_addr,
                ],
                |row| {
                    let copy_rank: u8 = row.get(9)?;
                    Ok((
                        ThreadMemberLite {
                            id: row.get(0)?,
                            folder_id: row.get(11)?,
                            from: MailAddress {
                                name: row.get(1)?,
                                address: row.get(2)?,
                            },
                            received_at: row.get(3)?,
                            is_read: row.get(4)?,
                            is_starred: row.get(12)?,
                            has_attachment: row.get(5)?,
                            is_replied: row.get(6)?,
                            is_forwarded: row.get(7)?,
                            subject: row.get(10)?,
                            copy_rank,
                        },
                        row.get::<_, Option<String>>(8)?,
                        copy_rank,
                    ))
                },
            )? {
                raw_rows.push(row?);
            }
            if let Some(stmt) = thread_local_stmt.as_mut() {
                for row in stmt.query_map(params![item.account_id, cid], |row| {
                    let copy_rank: u8 = row.get(9)?;
                    Ok((
                        ThreadMemberLite {
                            id: row.get(0)?,
                            folder_id: row.get(11)?,
                            from: MailAddress {
                                name: row.get(1)?,
                                address: row.get(2)?,
                            },
                            received_at: row.get(3)?,
                            is_read: row.get(4)?,
                            is_starred: row.get(12)?,
                            has_attachment: row.get(5)?,
                            is_replied: row.get(6)?,
                            is_forwarded: row.get(7)?,
                            subject: row.get(10)?,
                            copy_rank,
                        },
                        row.get::<_, Option<String>>(8)?,
                        copy_rank,
                    ))
                })? {
                    raw_rows.push(row?);
                }
            }
            raw_rows.sort_by(|a, b| {
                a.0.received_at
                    .cmp(&b.0.received_at)
                    .then_with(|| a.0.id.cmp(&b.0.id))
            });
            let collapsed = collapse_copy_items(raw_rows, &item.id, |row| row.id.as_str());
            if collapsed.len() <= 1 {
                continue;
            }
            let item_base = super::conversations::normalize_subject(&item.subject);
            if let Some((latest_subject, latest_base)) = collapsed
                .iter()
                .rev()
                .map(|row| {
                    let trimmed = row.subject.trim();
                    (trimmed, super::conversations::normalize_subject(trimmed))
                })
                .find(|(_, base)| !base.is_empty())
                && (item_base.is_empty() || latest_base != item_base)
            {
                item.subject = latest_subject.to_owned();
            }
            let total = u32::try_from(collapsed.len()).unwrap_or(u32::MAX);

            // Fetch in-scope members matching the exact list query scope + content filters first,
            // so `participants[].has_unread`, `thread_group.unread`, and `item.is_read` stay aligned.
            let mut sm_params: Vec<Value> =
                vec![item.account_id.clone().into(), cid.clone().into()];
            sm_params.extend(spec.sm_values.iter().cloned());
            let mut member_rows: Vec<(String, SelectedEmail)> = member_msg_stmt
                .query_map(params_from_iter(sm_params), |row| {
                    Ok((row.get::<_, String>(3)?, selected_row(row)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if let Some(stmt) = member_local_stmt.as_mut() {
                let mut so_params: Vec<Value> =
                    vec![item.account_id.clone().into(), cid.clone().into()];
                so_params.extend(spec.so_values.iter().cloned());
                for row in stmt.query_map(params_from_iter(so_params), |row| {
                    Ok((row.get::<_, String>(3)?, selected_row(row)?))
                })? {
                    member_rows.push(row?);
                }
            }
            member_rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.id.cmp(&a.1.id)));
            let mut seen_member_ids: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            let mut members: Vec<SelectedEmail> = Vec::with_capacity(member_rows.len());
            for (_, member) in member_rows {
                if seen_member_ids.insert(member.id.clone()) {
                    members.push(member);
                }
            }
            if has_any_set_aside {
                self.attach_selected_set_aside(&mut members)?;
            }
            if has_any_tags {
                self.attach_selected_tags(&mut members)?;
            }

            let mut unread_self = false;
            let mut unread_addrs: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            let mut has_unread_without_addr = false;
            for member in &members {
                if !member.is_read {
                    let trimmed = member
                        .sender_address
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or("");
                    if trimmed.is_empty() {
                        has_unread_without_addr = true;
                    } else if crate::identities::is_own(&own_addresses, trimmed) {
                        unread_self = true;
                    } else {
                        unread_addrs.insert(trimmed.to_ascii_lowercase());
                    }
                }
            }

            let mut all_participants: Vec<ThreadParticipant> = Vec::new();
            let mut participant_index: std::collections::HashMap<String, usize> =
                std::collections::HashMap::new();
            for row in &collapsed {
                let addr_key = row.from.address.trim().to_ascii_lowercase();
                let is_self = crate::identities::is_own(&own_addresses, &row.from.address);
                let key = if is_self {
                    "__self__".to_owned()
                } else if !addr_key.is_empty() {
                    addr_key.clone()
                } else {
                    row.from
                        .name
                        .as_deref()
                        .unwrap_or("")
                        .trim()
                        .to_ascii_lowercase()
                };
                let name = row
                    .from
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let participant_has_unread = if is_self {
                    unread_self
                } else if !addr_key.is_empty() {
                    unread_addrs.contains(&addr_key)
                } else {
                    has_unread_without_addr && !row.is_read
                };
                if let Some(&pos) = participant_index.get(&key) {
                    if participant_has_unread {
                        all_participants[pos].has_unread = true;
                    }
                    if all_participants[pos].name.is_none() && name.is_some() {
                        all_participants[pos].name = name;
                    }
                } else {
                    participant_index.insert(key, all_participants.len());
                    all_participants.push(ThreadParticipant {
                        name,
                        address: row.from.address.clone(),
                        is_self,
                        has_unread: participant_has_unread,
                    });
                }
            }
            let participant_count = u32::try_from(all_participants.len()).unwrap_or(u32::MAX);
            let participants = if all_participants.len() > 4 {
                let len = all_participants.len();
                vec![
                    all_participants[0].clone(),
                    all_participants[len - 3].clone(),
                    all_participants[len - 2].clone(),
                    all_participants[len - 1].clone(),
                ]
            } else {
                all_participants
            };
            let counterpart = collapsed
                .iter()
                .rev()
                .find(|row| !crate::identities::is_own(&own_addresses, &row.from.address))
                .map(|row| row.from.clone());
            let thread_has_attachment = collapsed.iter().any(|row| row.has_attachment);

            let unread =
                u32::try_from(members.iter().filter(|m| !m.is_read).count()).unwrap_or(u32::MAX);
            let any_starred = members.iter().any(|m| m.is_starred);
            for member in &members {
                for tag_id in &member.tag_ids {
                    if !item.tag_ids.contains(tag_id) {
                        item.tag_ids.push(tag_id.clone());
                    }
                }
            }
            item.is_read = unread == 0;
            item.is_starred = any_starred;
            item.has_attachment = item.has_attachment || thread_has_attachment;
            // Surface active/due reminder cues from any message in this thread so
            // collapsed conversation rows never hide snooze or watch-for-reply badges.
            if (has_any_snoozes || has_any_reply_watches) && !collapsed.is_empty() {
                let mut normal_ids = Vec::new();
                let mut local_ids = Vec::new();
                for row in &collapsed {
                    if let Some(outbox_id) = row.id.strip_prefix(LOCAL_SENT_PREFIX) {
                        local_ids.push(outbox_id.to_owned());
                    } else {
                        normal_ids.push(row.id.clone());
                    }
                }
                if has_any_snoozes && item.snooze_pending != Some(true) && !normal_ids.is_empty() {
                    let snooze_map = self.lookup_snoozes_for_ids(&normal_ids)?;
                    for info in snooze_map.values() {
                        if info.snoozed_until.is_none()
                            && info.awakened_at.is_some()
                            && !info.reminder_dismissed
                        {
                            item.snooze_pending = Some(true);
                            if item.snooze_awakened_at.is_none() {
                                item.snooze_awakened_at = info.awakened_at.clone();
                            }
                            break;
                        }
                    }
                }
                if has_any_reply_watches && item.watch_reply_pending != Some(true) {
                    let watch_map = self.lookup_reply_watches_for_ids(&normal_ids, &local_ids)?;
                    for info in watch_map.values() {
                        if info.due_at.is_none()
                            && info.overdue_at.is_some()
                            && !info.reminder_dismissed
                        {
                            item.watch_reply_pending = Some(true);
                            if item.watch_reply_overdue_at.is_none() {
                                item.watch_reply_overdue_at = info.overdue_at.clone();
                            }
                        } else if item.watch_reply_until.is_none() && info.due_at.is_some() {
                            item.watch_reply_until = info.due_at.clone();
                        }
                    }
                }
            }
            // Turn-based response state for collapsed conversation rows: reflect whether
            // the latest external incoming turn has already been replied to / forwarded,
            // consistently across Inbox, Tags, Archive, and cross-folder views.
            if let Some(inc_idx) = collapsed
                .iter()
                .rposition(|row| !crate::identities::is_own(&own_addresses, &row.from.address))
            {
                let inc = &collapsed[inc_idx];
                let later = &collapsed[inc_idx + 1..];
                item.is_replied = inc.is_replied
                    || later
                        .iter()
                        .any(|row| crate::identities::is_own(&own_addresses, &row.from.address));
                item.is_forwarded = inc.is_forwarded || later.iter().any(|row| row.is_forwarded);
            }
            let sent_members: Vec<SelectedEmail> = if seed_in_junk_or_trash || spec.scoped_to_sent {
                Vec::new()
            } else {
                collapsed
                    .iter()
                    .rev()
                    .filter(|row| {
                        (row.copy_rank == 1 || row.copy_rank == 2)
                            && !seen_member_ids.contains(&row.id)
                    })
                    .map(|row| SelectedEmail {
                        id: row.id.clone(),
                        account_id: item.account_id.clone(),
                        folder_id: row.folder_id.clone(),
                        is_read: row.is_read,
                        is_starred: row.is_starred,
                        archived: false,
                        local_only: row.copy_rank == 2,
                        set_aside: false,
                        snoozed: None,
                        watching_reply: None,
                        tag_ids: Vec::new(),
                        sender_address: (!row.from.address.trim().is_empty())
                            .then(|| row.from.address.clone()),
                    })
                    .collect()
            };
            item.thread_group = Some(ThreadGroup {
                conversation_id: cid,
                total,
                unread,
                participants,
                participant_count,
                counterpart,
                members,
                sent_members,
            });
        }
        Ok(())
    }

    /// The first `limit` messages `list_emails` would show for the same query,
    /// in the same order, ignoring its page size and cursor; `truncated` says
    /// more matched. Carries only what a multi-selection needs.
    pub(crate) fn select_emails(
        &self,
        query: &EmailListQuery,
        limit: u32,
    ) -> Result<EmailSelection, AppError> {
        let _snapshot = self
            .db
            .is_autocommit()
            .then(|| self.db.unchecked_transaction())
            .transpose()?;
        let bound_query = self.bind_server_archive_query(query)?;
        let query = &bound_query;
        let scoped_folders = self.scoped_folders(query)?;
        let presence = QueryTablePresence::load(&self.db)?;
        let overlapping_accounts = if query.folder_id.is_none() && query.folder_role.is_none() {
            self.overlapping_label_accounts_in_scope(
                &scoped_folders,
                query.server_archive == Some(true),
            )?
        } else {
            Vec::new()
        };
        let has_deletions = presence.has_deletions && !overlapping_accounts.is_empty();
        let own_addresses = if query.correspondent_addresses.is_empty() {
            Vec::new()
        } else {
            self.own_addresses(query.account_ids.as_deref())?
        };
        let code_cutoff = verification_code_cutoff();
        let (base_content, local_content, plan, snooze_scope, blocked_scope) = content_filters(
            query,
            &scoped_folders,
            &code_cutoff,
            &overlapping_accounts,
            has_deletions,
            &own_addresses,
            &presence,
        )?;
        if let Some(reminder_filter) = query.reminder_filter {
            let rows = self.collect_reminder_rows(query, reminder_filter, plan.as_ref())?;
            let truncated = rows.len() > limit as usize;
            let mut page_items: Vec<EmailSummary> = rows
                .into_iter()
                .take(limit as usize)
                .map(|(_, _, item)| item)
                .collect();
            self.attach_snoozes(&mut page_items)?;
            self.attach_reply_watches(&mut page_items)?;
            let mut items: Vec<SelectedEmail> = page_items
                .into_iter()
                .map(|item| SelectedEmail {
                    id: item.id,
                    account_id: item.account_id,
                    folder_id: item.folder_id,
                    is_read: item.is_read,
                    is_starred: item.is_starred,
                    archived: item.archived,
                    local_only: item.local_only,
                    set_aside: item.set_aside,
                    snoozed: item.snoozed_until.is_some().then_some(true),
                    watching_reply: (item.watch_reply_until.is_some()
                        || item.watch_reply_pending == Some(true))
                    .then_some(true),
                    tag_ids: item.tag_ids,
                    sender_address: Some(item.from.address),
                })
                .collect();
            self.attach_selected_tags(&mut items)?;
            return Ok(EmailSelection { items, truncated });
        }
        if scoped_folders.is_empty() {
            return Ok(EmailSelection {
                items: Vec::new(),
                truncated: false,
            });
        }
        let focused_main = is_focused_main(query, &scoped_folders, snooze_scope, blocked_scope);
        let in_main_sql = presence.cat.in_main_list_sql("m", "f");
        let content = if focused_main {
            let mut filtered = base_content;
            filtered.add(&in_main_sql, code_cutoff.clone());
            filtered
        } else {
            base_content
        };
        let selected_cols = presence.selected_columns();
        let has_moves = presence.has_moves;
        let not_moving = if has_moves {
            format!(" AND {NOT_MOVING}")
        } else {
            String::new()
        };
        let page_limit = i64::from(limit) + 1;
        if snooze_scope == SnoozeScope::Only {
            let scope = ScopeFilter::new(query)?;
            let mut clauses = scope.clauses;
            let mut values = scope.values;
            clauses.extend(content.clauses);
            values.extend(content.values);
            let clause_sql = clauses.join(" AND ");
            let mut all_values: Vec<Value> = Vec::with_capacity(values.len() * 2 + 3);
            let mut snooze_arms = Vec::with_capacity(2);
            for source in [SNOOZED_MESSAGES_BY_OBJECT, SNOOZED_MESSAGES_BY_ID] {
                snooze_arms.push(format!(
                    "SELECT * FROM (SELECT {SNOOZED_SELECTED_COLUMNS} {source}{not_moving} AND {clause_sql} ORDER BY s.snoozed_until ASC, m.id ASC LIMIT ?)"
                ));
                all_values.extend(values.iter().cloned());
                all_values.push(page_limit.into());
            }
            all_values.push(page_limit.into());
            let sql = format!(
                "{} ORDER BY 4 ASC, 1 ASC LIMIT ?",
                snooze_arms.join(" UNION ALL ")
            );
            let mut statement = self.db.prepare(&sql)?;
            let mut items = statement
                .query_map(params_from_iter(all_values), selected_row)?
                .collect::<Result<Vec<_>, _>>()?;
            let truncated = items.len() > limit as usize;
            items.truncate(limit as usize);
            self.attach_selected_set_aside(&mut items)?;
            self.attach_selected_tags(&mut items)?;
            return Ok(EmailSelection { items, truncated });
        }
        let has_grouping = self.has_aggregated_rules(query)?;
        let has_auto_grouping = auto_grouping(query);
        let mut values = Vec::new();
        let mut ctes: Vec<String> = Vec::new();
        let mut selectable = format!("NOT {SENDER_GROUPED}");
        let mut original_query_for_auto: Option<EmailListQuery> = None;
        if has_grouping
            && self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM contact_aggregations WHERE exempt = 0 AND group_by_subject = 1)",
                [],
                |row| row.get::<_, bool>(0),
            )?
        {
            let mut original = content.clone();
            if query.select_unread_only == Some(true) && query.unread == Some(true) {
                let mut full_query = query.clone();
                full_query.unread = None;
                original = content_filters(
                    &full_query,
                    &scoped_folders,
                    &code_cutoff,
                    &overlapping_accounts,
                    has_deletions,
                    &own_addresses,
                    &presence,
                )?
                .0;
                if focused_main {
                    original.add(&in_main_sql, code_cutoff.clone());
                }
                original_query_for_auto = Some(full_query);
            }
            let groups =
                sender_groups(query, &original, &not_moving, "m.received_at", &mut values)?;
            ctes.push(groups);
            selectable =
                format!("({selectable} OR m.id IN (SELECT id FROM g WHERE grp_key IS NULL))");
        }
        let auto_sender_select = if has_auto_grouping {
            let auto_query = if let Some(full) = &original_query_for_auto {
                full
            } else if query.select_unread_only == Some(true) && query.unread == Some(true) {
                let mut full = query.clone();
                full.unread = None;
                original_query_for_auto = Some(full);
                original_query_for_auto.as_ref().unwrap()
            } else {
                query
            };
            let has_any_rules = self.has_any_contact_aggregation_rows(query)?;
            Some(AutoSenderSiblingSpec::build(
                auto_query,
                &scoped_folders,
                &code_cutoff,
                &overlapping_accounts,
                has_deletions,
                &own_addresses,
                focused_main,
                has_any_rules,
                false,
                &presence,
            )?)
        } else {
            None
        };
        let use_corr_cte = !query.correspondent_addresses.is_empty() && plan.is_none();
        if use_corr_cte {
            let (corr_sql, corr_vals) = build_correspondent_matched_ids_sql(query, &own_addresses)?;
            ctes.push(format!("corr_ids AS MATERIALIZED ({corr_sql})"));
            values.extend(corr_vals);
        }
        let prefix = if ctes.is_empty() {
            String::new()
        } else {
            format!("WITH {} ", ctes.join(", "))
        };
        let has_awakened = !matches!(query.archive, Some(ArchiveScope::Only))
            && !matches!(query.set_aside, Some(SetAsideScope::Only))
            && scoped_folders.iter().any(|folder| folder.role == "inbox")
            && self.has_awakened_snoozes()?;
        let include_local = scoped_folders.iter().any(|folder| folder.role == "sent")
            && query.unread != Some(true)
            && query.starred != Some(true)
            && !matches!(query.archive, Some(ArchiveScope::Only))
            && !matches!(query.set_aside, Some(SetAsideScope::Only))
            && !matches!(blocked_scope, BlockedScope::Only)
            && query
                .category
                .as_ref()
                .is_none_or(MailCategory::is_personal);

        let req_tags = required_tag_ids(query);
        let tag_driven = !req_tags.is_empty()
            && plan.is_none()
            && query.from_address.is_none()
            && query.correspondent_addresses.is_empty()
            && !use_corr_cte;
        let stationary_content = if tag_driven || use_corr_cte {
            let (mut c, _, _, _, _) = content_filters_aliased_with_skips(
                query,
                &scoped_folders,
                &code_cutoff,
                &overlapping_accounts,
                has_deletions,
                &own_addresses,
                QueryAliases::Main,
                &presence,
                tag_driven,
                use_corr_cte,
            )?;
            if focused_main {
                c.add(&in_main_sql, code_cutoff);
            }
            c
        } else {
            content.clone()
        };

        let mut msg_extra_clauses = stationary_content.clauses.clone();
        let mut msg_extra_values = stationary_content.values.clone();
        if has_grouping {
            msg_extra_clauses.push(selectable.clone());
        }
        if let Some(auto_spec) = &auto_sender_select {
            let grouped = auto_spec.is_grouped_sql("m", false, &mut msg_extra_values);
            msg_extra_clauses.push(format!("NOT {grouped}"));
        }
        if has_awakened {
            msg_extra_clauses.push(format!("NOT {}", awakened_sql!()));
        }

        let mut arms: Vec<String> = Vec::new();
        let per_folder = per_folder_ok(
            query,
            plan.as_ref(),
            scoped_folders.len(),
            msg_extra_values.len(),
        );
        let only_inbox_state = matches!(query.archive, Some(ArchiveScope::Only))
            || matches!(query.set_aside, Some(SetAsideScope::Only));
        if per_folder {
            let vis_folder =
                presence.visible_messages("FROM messages m INDEXED BY messages_by_folder");
            let extra_sql = if msg_extra_clauses.is_empty() {
                String::new()
            } else {
                format!(" AND {}", msg_extra_clauses.join(" AND "))
            };
            for folder in &scoped_folders {
                if only_inbox_state && folder.role != "inbox" {
                    continue;
                }
                arms.push(format!(
                    "SELECT {selected_cols} {vis_folder}{not_moving} AND m.folder_id = ?{extra_sql} ORDER BY m.received_at DESC, m.id DESC LIMIT ?"
                ));
                values.push(folder.id.clone().into());
                values.extend(msg_extra_values.iter().cloned());
                values.push(page_limit.into());
            }
        } else if tag_driven {
            let tag_id = &req_tags[0];
            let scope = ScopeFilter::new(query)?;
            let mut all_clauses = scope.clauses;
            all_clauses.extend(msg_extra_clauses);
            let clause_sql = all_clauses.join(" AND ");
            let del_guard = if presence.has_deletions {
                " AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)"
            } else {
                ""
            };
            for source in [TAGGED_MESSAGES_BY_OBJECT, TAGGED_MESSAGES_BY_ID] {
                arms.push(format!(
                    "SELECT {selected_cols} {source}{del_guard}{not_moving} AND {clause_sql} ORDER BY m.received_at DESC, m.id DESC LIMIT ?"
                ));
                values.push(tag_id.clone().into());
                values.extend(scope.values.iter().cloned());
                values.extend(msg_extra_values.iter().cloned());
                values.push(page_limit.into());
            }
        } else if use_corr_cte {
            let scope = ScopeFilter::new(query)?;
            let mut all_clauses = scope.clauses;
            all_clauses.extend(msg_extra_clauses);
            let vis_corr = presence
                .visible_messages("FROM corr_ids CROSS JOIN messages m ON m.id = corr_ids.id");
            arms.push(format!(
                "SELECT {selected_cols} {vis_corr}{not_moving} AND {} ORDER BY m.received_at DESC, m.id DESC LIMIT ?",
                all_clauses.join(" AND ")
            ));
            values.extend(scope.values);
            values.extend(msg_extra_values);
            values.push(page_limit.into());
        } else {
            let scope = ScopeFilter::new(query)?;
            let mut all_clauses = scope.clauses;
            all_clauses.extend(msg_extra_clauses);
            let source = sender_pinned_source(query, plan.is_some(), !req_tags.is_empty());
            let vis_plain = presence.visible_messages(source);
            arms.push(format!(
                "SELECT {selected_cols} {vis_plain}{not_moving} AND {} ORDER BY m.received_at DESC, m.id DESC LIMIT ?",
                all_clauses.join(" AND ")
            ));
            values.extend(scope.values);
            values.extend(msg_extra_values);
            values.push(page_limit.into());
        }

        if has_awakened {
            let scope = ScopeFilter::new(query)?;
            let mut clauses = scope.clauses;
            let mut awakened_values = scope.values;
            clauses.extend(content.clauses.iter().cloned());
            awakened_values.extend(content.values.iter().cloned());
            if has_grouping {
                clauses.push(selectable.clone());
            }
            if let Some(auto_spec) = &auto_sender_select {
                let grouped = auto_spec.is_grouped_sql("m", false, &mut awakened_values);
                clauses.push(format!("NOT {grouped}"));
            }
            let clause_sql = clauses.join(" AND ");
            for source in [AWAKENED_MESSAGES_BY_OBJECT, AWAKENED_MESSAGES_BY_ID] {
                arms.push(format!(
                    "SELECT {AWAKENED_SELECTED_COLUMNS} {source}{not_moving} AND {clause_sql} ORDER BY {AWAKENED_SORT_AT} DESC, m.id DESC LIMIT ?"
                ));
                values.extend(awakened_values.iter().cloned());
                values.push(page_limit.into());
            }
        }

        if include_local {
            let scope = ScopeFilter::new(query)?;
            let mut clauses = scope.clauses;
            let mut local_values = scope.values;
            clauses.extend(local_content.clauses);
            local_values.extend(local_content.values);
            arms.push(format!(
                "SELECT {LOCAL_SELECTED_COLUMNS} {LOCAL_COPIES} AND {} ORDER BY o.accepted_at DESC, 'local-sent:' || o.id DESC LIMIT ?",
                clauses.join(" AND ")
            ));
            values.extend(local_values);
            values.push(page_limit.into());
        }

        if has_moves {
            let scope = ScopeFilter::new(query)?;
            let mut clauses = scope.clauses;
            let mut moving_values = scope.values;
            clauses.extend(content.clauses);
            moving_values.extend(content.values);
            arms.push(format!(
                "SELECT {selected_cols} {MOVING_MESSAGES} AND {} ORDER BY m.received_at DESC, m.id DESC LIMIT ?",
                clauses.join(" AND ")
            ));
            values.extend(moving_values);
            values.push(page_limit.into());
        }

        if arms.is_empty() {
            return Ok(EmailSelection {
                items: Vec::new(),
                truncated: false,
            });
        }
        let sql = if arms.len() == 1 {
            arms.remove(0)
        } else {
            let union = arms
                .into_iter()
                .map(|arm| format!("SELECT * FROM ({arm})"))
                .collect::<Vec<_>>()
                .join(" UNION ALL ");
            values.push(page_limit.into());
            format!("{union} ORDER BY 4 DESC, 1 DESC LIMIT ?")
        };
        let mut statement = self.db.prepare(&format!("{prefix}{sql}"))?;
        let mut items = statement
            .query_map(params_from_iter(values), selected_row)?
            .collect::<Result<Vec<_>, _>>()?;
        let truncated = items.len() > limit as usize;
        items.truncate(limit as usize);
        self.attach_selected_set_aside(&mut items)?;
        self.attach_selected_tags(&mut items)?;
        Ok(EmailSelection { items, truncated })
    }

    fn email_coverage(
        &self,
        query: &EmailListQuery,
        scoped: &[ScopedFolder],
        include_indexed_bodies: bool,
    ) -> Result<Coverage, AppError> {
        let backends = self.account_backend_map()?;
        let mut total = 0i64;
        let mut complete = 0i64;
        let mut reached_end_count = 0i64;
        let mut window_capped = false;
        let mut synced_after: Option<String> = None;
        for folder in scoped {
            let (
                account_id,
                origin,
                has_cursor,
                backfill_done,
                capped,
                covered_since,
                window_start,
            ) = (
                folder.account_id.as_str(),
                folder.origin.as_str(),
                folder.has_cursor,
                folder.backfill_done,
                folder.window_capped,
                folder.history_covered_since.as_deref(),
                folder.window_start.as_deref(),
            );
            total += 1;
            let origin = FolderOrigin::from_db_str(origin)
                .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
            let supports_backfill = backends
                .get(account_id)
                .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?
                .capabilities
                .supports_backfill;
            if origin == FolderOrigin::Local || !supports_backfill {
                // A backend that never backfills has no remote history to
                // miss: every local folder is inherently complete.
                complete += 1;
                reached_end_count += 1;
                continue;
            }
            if !has_cursor {
                continue;
            }
            if backfill_done && !capped {
                complete += 1;
            }
            window_capped |= capped;
            match covered_since {
                Some("all") => reached_end_count += 1,
                _ => {
                    if let Some(boundary) = covered_since.or(window_start) {
                        synced_after = Some(match synced_after {
                            Some(current) => current.max(boundary.to_owned()),
                            None => boundary.to_owned(),
                        });
                    }
                }
            }
        }
        let history_reached_end = total > 0 && total == reached_end_count;
        let indexed_bodies: i64 = if include_indexed_bodies && !scoped.is_empty() {
            let (sql, values) = indexed_bodies_query(query)?;
            self.db
                .prepare_cached(&sql)?
                .query_row(params_from_iter(values), |row| row.get(0))?
        } else {
            0
        };
        Ok(Coverage {
            headers_complete: total > 0 && total == complete,
            window_capped,
            bodies_complete: false,
            history_reached_end,
            indexed_bodies: u64::try_from(indexed_bodies).unwrap_or(0),
            synced_after: if history_reached_end {
                None
            } else {
                synced_after
            },
            synced_before: None,
        })
    }

    /// The visible messages of the conversation the given email belongs to,
    /// oldest first, including unreconciled local Sent copies linked to the
    /// same conversation. An email without a conversation is returned alone.
    /// Junk and Trash copies are left out unless they are the opened email itself.
    pub(crate) fn mail_conversation(&self, email_id: &str) -> Result<ConversationPage, AppError> {
        let presence = QueryTablePresence::load(&self.db)?;
        let summary_cols = presence.summary_columns();
        let vis_plain = presence.visible_messages("FROM messages m");
        let (own_checked, conversation_id, seed_in_junk_or_trash) = if let Some(outbox_id) =
            email_id.strip_prefix(LOCAL_SENT_PREFIX)
        {
            let sql = format!(
                "SELECT {LOCAL_SUMMARY_COLUMNS}, o.conversation_id {LOCAL_COPIES} AND o.id = ?1"
            );
            self.db
                .query_row(&sql, [outbox_id], |row| {
                    Ok((
                        summary_with_anomaly(row)?,
                        row.get::<_, Option<String>>(SUMMARY_LEN)?,
                        false,
                    ))
                })
                .optional()?
                .ok_or_else(|| AppError::new(ErrorCode::NotFound))?
        } else {
            let sql = format!(
                "SELECT {summary_cols}, m.conversation_id, COALESCE(f.role, '') IN ('junk', 'trash') {vis_plain} AND m.id = ?1"
            );
            self.db
                .query_row(&sql, [email_id], |row| {
                    Ok((
                        summary_with_anomaly(row)?,
                        row.get::<_, Option<String>>(SUMMARY_LEN)?,
                        row.get::<_, bool>(SUMMARY_LEN + 1)?,
                    ))
                })
                .optional()?
                .ok_or_else(|| AppError::new(ErrorCode::NotFound))?
        };
        let (mut own, own_anomaly) = own_checked?;
        if own_anomaly {
            self.emit_local_body_unavailable(&own.id);
        }
        let Some(conversation_id) = conversation_id else {
            self.attach_snoozes(std::slice::from_mut(&mut own))?;
            self.attach_reply_watches(std::slice::from_mut(&mut own))?;
            self.attach_tags(std::slice::from_mut(&mut own))?;
            return Ok(ConversationPage {
                messages: vec![own],
                possibly_incomplete: false,
            });
        };
        let seed_blocked_addr = own
            .is_blocked
            .then(|| own.from.address.trim().to_ascii_lowercase())
            .filter(|addr| !addr.is_empty());
        let vis_conv =
            presence.visible_messages("FROM messages m INDEXED BY messages_by_conversation");
        let blocked_expr = presence.blocked_sql("m");
        let sql = format!(
            "SELECT {summary_cols}, NULLIF(trim(COALESCE(m.message_id_header, ''), ' <>'), ''),
                    CASE WHEN COALESCE(f.role, '') = 'sent' THEN 1 ELSE 0 END
             {vis_conv} AND m.account_id = ?1 AND m.conversation_id = ?2 AND m.conversation_id IS NOT NULL
             AND (COALESCE(f.role, '') NOT IN ('junk', 'trash') OR m.id = ?3)
             AND (NOT {blocked_expr} OR m.id = ?3 OR ?4 OR (?5 IS NOT NULL AND lower(m.from_address) = ?5))"
        );
        let raw_rows = self
            .db
            .prepare(&sql)?
            .query_map(
                params![
                    own.account_id,
                    conversation_id,
                    email_id,
                    seed_in_junk_or_trash,
                    seed_blocked_addr,
                ],
                |row| {
                    Ok((
                        summary_with_anomaly(row)?,
                        row.get::<_, Option<String>>(SUMMARY_LEN)?,
                        row.get::<_, u8>(SUMMARY_LEN + 1)?,
                    ))
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut rows: Vec<(EmailSummary, Option<String>, u8)> = Vec::with_capacity(raw_rows.len());
        for (checked, header, copy_rank) in raw_rows {
            let (item, anomaly) = checked?;
            if anomaly {
                self.emit_local_body_unavailable(&item.id);
            }
            rows.push((item, header, copy_rank));
        }
        let has_local_for_conv: bool = self
            .db
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM outbox INDEXED BY outbox_by_conversation
                 WHERE account_id = ?1 AND conversation_id = ?2 AND conversation_id IS NOT NULL
                   AND state = 'accepted' AND server_copy_message_id IS NULL
                   AND deleted_locally_at IS NULL AND snapshot_released_at IS NULL
                   AND snapshot_hash IS NOT NULL)",
            )?
            .query_row(params![own.account_id, conversation_id], |row| row.get(0))?;
        if has_local_for_conv {
            let local_sql = format!(
                "SELECT {LOCAL_SUMMARY_COLUMNS}, NULLIF(trim(COALESCE(o.message_id, ''), ' <>'), '')
                 {} AND o.account_id = ?1 AND o.conversation_id = ?2 AND o.conversation_id IS NOT NULL",
                LOCAL_COPIES.replace("FROM outbox o", "FROM outbox o INDEXED BY outbox_by_conversation")
            );
            let local_rows = self
                .db
                .prepare(&local_sql)?
                .query_map(params![own.account_id, conversation_id], |row| {
                    Ok((
                        summary_with_anomaly(row)?,
                        row.get::<_, Option<String>>(SUMMARY_LEN)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (checked, header) in local_rows {
                let (item, anomaly) = checked?;
                if anomaly {
                    self.emit_local_body_unavailable(&item.id);
                }
                rows.push((item, header, 2));
            }
        }
        rows.sort_by(|a, b| {
            a.0.received_at
                .cmp(&b.0.received_at)
                .then_with(|| a.0.id.cmp(&b.0.id))
        });
        let mut messages = collapse_copies(rows, email_id);
        self.attach_snoozes(&mut messages)?;
        self.attach_tags(&mut messages)?;
        // A backend that never backfills has no remote history to miss:
        // cursorless folders there are complete by definition.
        let possibly_incomplete = if !self
            .account_capabilities(&own.account_id)?
            .supports_backfill
        {
            false
        } else {
            self.db.query_row(
                &format!(
                    "SELECT EXISTS(
                       SELECT 1 FROM folders f JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                       LEFT JOIN folder_sync_cursors c ON c.folder_id = f.id
                       WHERE f.account_id = ?1 AND f.selectable = 1 AND f.origin = 'remote'
                         AND COALESCE(f.role, '') NOT IN ('junk', 'trash')
                         AND NOT {}
                         AND (c.folder_id IS NULL OR c.window_capped = 1 OR c.backfill_done = 0))",
                    super::folders::on_demand_sync_folder_sql!("f")
                ),
                [&own.account_id],
                |row| row.get(0),
            )?
        };
        Ok(ConversationPage {
            messages,
            possibly_incomplete,
        })
    }

    /// Keyset-paged conversation metadata. Copies are collapsed in SQL before
    /// pagination, with the same preference as the desktop conversation.
    pub(crate) fn conversation_page(
        &self,
        email_id: &str,
        after: Option<(&str, &str)>,
        limit: u32,
    ) -> Result<ConversationPage, AppError> {
        let own = self.get_email(email_id)?.summary;
        self.conversation_page_with_seed(email_id, own, after, limit)
    }

    pub(crate) fn conversation_page_snapshot(
        &self,
        email_id: &str,
        after: Option<(&str, &str)>,
        limit: u32,
    ) -> Result<Option<ConversationPage>, AppError> {
        let Some(detail) = self.get_email_snapshot(email_id)? else {
            return Ok(None);
        };
        self.conversation_page_with_seed(email_id, detail.summary, after, limit)
            .map(Some)
    }

    fn conversation_page_with_seed(
        &self,
        email_id: &str,
        own: EmailSummary,
        after: Option<(&str, &str)>,
        limit: u32,
    ) -> Result<ConversationPage, AppError> {
        let (conversation, seed_in_junk_or_trash): (Option<String>, bool) =
            if let Some(outbox_id) = email_id.strip_prefix(LOCAL_SENT_PREFIX) {
                let cid: Option<String> = self
                    .db
                    .query_row(
                        "SELECT conversation_id FROM outbox WHERE id = ?1",
                        [outbox_id],
                        |row| row.get(0),
                    )
                    .optional()?
                    .flatten();
                (cid, false)
            } else {
                self.db.query_row(
                    "SELECT m.conversation_id, COALESCE(f.role, '') IN ('junk', 'trash')
                     FROM messages m LEFT JOIN folders f ON f.id = m.folder_id
                     WHERE m.id = ?1",
                    [email_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?
            };
        let Some(conversation) = conversation else {
            return Ok(ConversationPage {
                messages: if after.is_none() { vec![own] } else { vec![] },
                possibly_incomplete: false,
            });
        };
        let seed_blocked_addr = own
            .is_blocked
            .then(|| own.from.address.trim().to_ascii_lowercase())
            .filter(|addr| !addr.is_empty());
        let presence = QueryTablePresence::load(&self.db)?;
        let summary_cols = presence.summary_columns();
        let vis_conv =
            presence.visible_messages("FROM messages m INDEXED BY messages_by_conversation");
        let blocked_expr = presence.blocked_sql("m");
        let local_conv = LOCAL_COPIES.replace(
            "FROM outbox o",
            "FROM outbox o INDEXED BY outbox_by_conversation",
        );
        let sql = format!(
            "WITH combined AS (
               SELECT {summary_cols}, m.id AS cursor_id, m.received_at AS cursor_at,
                      CASE WHEN COALESCE(trim(m.message_id_header, ' <>'), '') = ''
                        THEN 'i:' || m.id ELSE 'm:' || trim(m.message_id_header, ' <>') END AS dedup_key,
                      CASE WHEN COALESCE(f.role, '') = 'sent' THEN 1 ELSE 0 END AS copy_priority
               {vis_conv} AND m.account_id = ?1 AND m.conversation_id = ?2 AND m.conversation_id IS NOT NULL
                 AND (COALESCE(f.role, '') NOT IN ('junk', 'trash') OR m.id = ?3)
                 AND (NOT {blocked_expr} OR m.id = ?3 OR ?7 OR (?8 IS NOT NULL AND lower(m.from_address) = ?8))
               UNION ALL
               SELECT {LOCAL_SUMMARY_COLUMNS}, 'local-sent:' || o.id AS cursor_id, o.accepted_at AS cursor_at,
                      CASE WHEN COALESCE(trim(o.message_id, ' <>'), '') = ''
                        THEN 'i:local-sent:' || o.id ELSE 'm:' || trim(o.message_id, ' <>') END AS dedup_key,
                      2 AS copy_priority
               {local_conv} AND o.account_id = ?1 AND o.conversation_id = ?2 AND o.conversation_id IS NOT NULL
             ),
             ranked AS (
               SELECT *, ROW_NUMBER() OVER (
                   PARTITION BY dedup_key
                   ORDER BY (cursor_id = ?3) DESC, copy_priority ASC, cursor_at ASC, cursor_id ASC
                 ) AS copy_rank
               FROM combined
             )
             SELECT * FROM ranked WHERE copy_rank = 1
               AND (?4 IS NULL OR cursor_at > ?4 OR (cursor_at = ?4 AND cursor_id > ?5))
             ORDER BY cursor_at ASC, cursor_id ASC LIMIT ?6"
        );
        let raw_messages = self
            .db
            .prepare(&sql)?
            .query_map(
                params![
                    own.account_id,
                    conversation,
                    email_id,
                    after.map(|p| p.0),
                    after.map(|p| p.1),
                    limit,
                    seed_in_junk_or_trash,
                    seed_blocked_addr,
                ],
                summary_with_anomaly,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut messages = Vec::with_capacity(raw_messages.len());
        for checked in raw_messages {
            let (item, anomaly) = checked?;
            if anomaly {
                self.emit_local_body_unavailable(&item.id);
            }
            messages.push(item);
        }
        self.attach_snoozes(&mut messages)?;
        self.attach_tags(&mut messages)?;
        let possibly_incomplete = if !self
            .account_capabilities(&own.account_id)?
            .supports_backfill
        {
            false
        } else {
            self.db.query_row(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM folders f
                       JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
                       LEFT JOIN folder_sync_cursors c ON c.folder_id = f.id
                       WHERE f.account_id = ?1 AND f.selectable = 1 AND f.origin = 'remote'
                         AND COALESCE(f.role, '') NOT IN ('junk', 'trash')
                         AND NOT {}
                         AND (c.folder_id IS NULL OR c.window_capped = 1 OR c.backfill_done = 0))",
                    super::folders::on_demand_sync_folder_sql!("f")
                ),
                [&own.account_id],
                |row| row.get(0),
            )?
        };
        Ok(ConversationPage {
            messages,
            possibly_incomplete,
        })
    }

    pub(crate) fn email_summary(&self, id: &str) -> Result<EmailSummary, AppError> {
        let (sql, key) = match id.strip_prefix(LOCAL_SENT_PREFIX) {
            Some(key) => (
                format!("SELECT {LOCAL_SUMMARY_COLUMNS} {LOCAL_COPIES} AND o.id = ?1"),
                key,
            ),
            None => (
                format!("SELECT {SUMMARY_COLUMNS} {VISIBLE_MESSAGES} AND m.id = ?1"),
                id,
            ),
        };
        let checked = self
            .db
            .prepare_cached(&sql)?
            .query_row([key], summary_with_anomaly)
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let (mut item, anomaly) = checked?;
        if anomaly {
            self.emit_local_body_unavailable(&item.id);
        }
        self.attach_snoozes(std::slice::from_mut(&mut item))?;
        self.attach_reply_watches(std::slice::from_mut(&mut item))?;
        self.attach_tags(std::slice::from_mut(&mut item))?;
        Ok(item)
    }

    pub(crate) fn get_email(&self, id: &str) -> Result<EmailDetail, AppError> {
        self.read_email(id, !self.is_read_only())?
            .ok_or_else(|| AppError::new(ErrorCode::Internal))
    }

    /// Reads an email detail on a read-only WAL snapshot connection without
    /// issuing write-repair `UPDATE` statements. Returns `Ok(None)` when the
    /// row requires a one-time write repair (`authoritative` corrupt body or
    /// pre-v64 `list_unsubscribe` backfill) so the caller can release its
    /// reader slot and fall back to the primary writer connection.
    pub(crate) fn get_email_snapshot(&self, id: &str) -> Result<Option<EmailDetail>, AppError> {
        self.read_email(id, !self.is_read_only())
    }

    fn read_email(
        &self,
        id: &str,
        allow_write_repair: bool,
    ) -> Result<Option<EmailDetail>, AppError> {
        if let Some(outbox_id) = id.strip_prefix(LOCAL_SENT_PREFIX) {
            return self.local_email(outbox_id).map(Some);
        }
        let sql = format!(
            "SELECT {SUMMARY_COLUMNS}, m.to_addresses, m.cc_addresses, m.reply_to_addresses, m.body_failure, m.body_retention, m.list_unsubscribe,
                    (SELECT up.one_click FROM message_unsubscribe_post up WHERE up.message_id = m.id)
             {VISIBLE_MESSAGES} AND m.id = ?1"
        );
        let result = self
            .db
            .prepare_cached(&sql)?
            .query_row([id], |row| {
                Ok((
                    summary_with_anomaly(row)?,
                    row.get::<_, String>(SUMMARY_LEN)?,
                    row.get::<_, String>(SUMMARY_LEN + 1)?,
                    row.get::<_, String>(SUMMARY_LEN + 2)?,
                    row.get::<_, Option<String>>(SUMMARY_LEN + 3)?,
                    row.get::<_, String>(SUMMARY_LEN + 4)?,
                    row.get::<_, Option<String>>(SUMMARY_LEN + 5)?,
                    row.get::<_, Option<i64>>(SUMMARY_LEN + 6)?,
                ))
            })
            .optional()?;
        let (
            checked_summary,
            to,
            cc,
            reply_to,
            body_failure,
            retention_raw,
            mut list_unsubscribe,
            mut list_unsubscribe_post,
        ) = result.ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let (mut summary, anomaly) = checked_summary?;
        if anomaly {
            self.emit_local_body_unavailable(&summary.id);
        }
        self.attach_snoozes(std::slice::from_mut(&mut summary))?;
        self.attach_reply_watches(std::slice::from_mut(&mut summary))?;
        self.attach_tags(std::slice::from_mut(&mut summary))?;
        let retention = BodyRetention::from_db_str(&retention_raw)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        let mut body_failure: Option<BodyFailureCode> = body_failure
            .map(|failure| serde_json::from_value(serde_json::Value::String(failure)))
            .transpose()
            .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
        let (body, attachments) = if summary.body_state == BodyState::Ready {
            // Do not select HTML even internally on the ordinary IPC read path.
            let stored = self.db.query_row(
                "SELECT plain_text, sanitized_html IS NOT NULL, truncated, remote_images_blocked,
                        raw_sha256, raw_size
                 FROM message_bodies WHERE message_id = ?1", [id], |row| {
                    Ok((
                        EmailBody {
                            text: row.get(0)?, has_html: row.get(1)?, truncated: row.get(2)?,
                            remote_images_blocked: row.get(3)?,
                        },
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)?,
                    ))
                },
            ).optional()?;
            let authoritative_corrupt = if retention == BodyRetention::Authoritative {
                match &stored {
                    None => true,
                    Some((_, sha256, raw_size)) => match u64::try_from(*raw_size) {
                        Ok(size) => self
                            .blobs
                            .read(&super::bodies::StoredBlob {
                                sha256: sha256.clone(),
                                size,
                            })
                            .is_err(),
                        Err(_) => true,
                    },
                }
            } else {
                false
            };
            if authoritative_corrupt {
                if !allow_write_repair {
                    return Ok(None);
                }
                // An authoritative local copy has no server truth to fall back to:
                // transition directly to permanent `corrupt` (`bodyUnavailable`),
                // never back to `missing`.
                self.db.execute(
                    "UPDATE messages SET body_state = 'failed', body_failure = 'corrupt'
                     WHERE id = ?1 AND body_retention = 'authoritative'",
                    [id],
                )?;
                self.emit_diagnostic(crate::diagnostics::DiagnosticEvent::AuthoritativeBodyCorrupt);
                summary.body_state = BodyState::Failed;
                summary.offline_state = OfflineState::BodyUnavailable;
                body_failure = Some(BodyFailureCode::Corrupt);
                (None, vec![])
            } else {
                let (body, sha256, raw_size) =
                    stored.ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
                let needs_unsub_backfill = list_unsubscribe.is_none()
                    || (list_unsubscribe.as_deref().is_some_and(|s| !s.is_empty())
                        && list_unsubscribe_post.is_none());
                if needs_unsub_backfill
                    && let Ok(size) = u64::try_from(raw_size)
                    && let Some(prefix) = self
                        .blobs
                        .read_header_prefix(&super::bodies::StoredBlob { sha256, size }, 65_536)
                {
                    if !allow_write_repair {
                        if list_unsubscribe.is_some() {
                            // Avoid bouncing to the main writer lock just to fill `one_click` on a
                            // pre-0095 newsletter; background maintenance persists it later.
                            let (_, extracted_one_click) =
                                crate::mail::unsubscribe::extract_unsubscribe_from_header_bytes(
                                    &prefix,
                                );
                            list_unsubscribe_post = Some(i64::from(extracted_one_click));
                        } else {
                            return Ok(None);
                        }
                    } else {
                        let (extracted_unsub, extracted_one_click) =
                            crate::mail::unsubscribe::extract_unsubscribe_from_header_bytes(
                                &prefix,
                            );
                        // Store "" as a checked-empty sentinel so messages genuinely without
                        // List-Unsubscribe do not re-read the MIME blob on every open.
                        let sentinel = extracted_unsub.as_deref().unwrap_or("");
                        let post_val = i64::from(extracted_one_click);
                        let _ = self.db.execute(
                            "UPDATE messages SET
                                list_unsubscribe = COALESCE(NULLIF(list_unsubscribe, ''), ?2)
                             WHERE id = ?1",
                            params![id, sentinel],
                        );
                        let _ = upsert_unsubscribe_post(&self.db, id, Some(extracted_one_click));
                        if list_unsubscribe.is_none() {
                            list_unsubscribe = extracted_unsub;
                        }
                        if list_unsubscribe_post != Some(1) {
                            list_unsubscribe_post = Some(post_val);
                        }
                    }
                }
                let mut statement = self.db.prepare(
                    "SELECT part_index, filename, mime_type, size, is_inline FROM message_parts
                     WHERE message_id = ?1 ORDER BY part_index",
                )?;
                let attachments = statement
                    .query_map([id], |row| {
                        let index: i64 = row.get(0)?;
                        let size: i64 = row.get(3)?;
                        let size = u64::try_from(size)
                            .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(3, size))?;
                        let mime_type: String = row.get(2)?;
                        let filename = row
                            .get::<_, Option<String>>(1)?
                            .map(|name| {
                                crate::mail::filename::repair_attachment_name(&name, &mime_type)
                            })
                            .unwrap_or_default();
                        Ok(AttachmentSummary {
                            id: format!("{id}:{index}"),
                            filename,
                            mime_type,
                            size,
                            is_inline: row.get(4)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                (Some(body), attachments)
            }
        } else {
            (None, vec![])
        };
        let unsubscribe = list_unsubscribe.as_deref().and_then(|raw| {
            crate::mail::unsubscribe::parse_list_unsubscribe_with_post(
                raw,
                list_unsubscribe_post.map(|v| v != 0),
            )
        });
        Ok(Some(EmailDetail {
            summary,
            to: decode(&to)?,
            cc: decode(&cc)?,
            received_as: None,
            reply_to: decode(&reply_to)?,
            body,
            body_failure,
            attachments,
            unsubscribe,
        }))
    }
}

impl Storage {
    /// Detail of a local Sent copy, read from its frozen snapshot
    /// (sending.md section 9.3). A snapshot that is gone, unreadable or not
    /// parseable is `notFound`, the same as an item that no longer qualifies.
    fn local_email(&self, outbox_id: &str) -> Result<EmailDetail, AppError> {
        let not_found = || AppError::new(ErrorCode::NotFound);
        let id = format!("{LOCAL_SENT_PREFIX}{outbox_id}");
        let mut summary = self
            .db
            .query_row(
                &format!("SELECT {LOCAL_SUMMARY_COLUMNS} {LOCAL_COPIES} AND o.id = ?1"),
                [outbox_id],
                summary,
            )
            .optional()?
            .ok_or_else(not_found)??;
        self.attach_reply_watches(std::slice::from_mut(&mut summary))?;
        self.attach_tags(std::slice::from_mut(&mut summary))?;
        let identity = super::bodies::read_identity(&self.db, &id)?.ok_or_else(not_found)?;
        let (_, rendered) = self.local_rendered(&identity)?;
        let raw = self
            .blobs
            .read(&self.local_snapshot(&identity)?)
            .map_err(|_| not_found())?;
        let parsed = mail_parser::MessageParser::default()
            .parse(&raw)
            .ok_or_else(not_found)?;
        if summary.from.name.is_none()
            && let Some(from) = parsed.from().and_then(|from| from.first())
            && from
                .address()
                .is_some_and(|a| a.eq_ignore_ascii_case(&summary.from.address))
        {
            summary.from.name = from.name().map(str::to_owned);
        }
        let addresses = |address: Option<&mail_parser::Address<'_>>| -> Vec<MailAddress> {
            address
                .into_iter()
                .flat_map(|address| address.iter())
                .filter_map(|addr| {
                    Some(MailAddress {
                        name: addr.name().map(str::to_owned),
                        address: addr.address()?.to_owned(),
                    })
                })
                .collect()
        };
        let attachments = rendered
            .parts
            .iter()
            .map(|part| AttachmentSummary {
                id: format!("{id}:{}", part.part_index),
                filename: part
                    .filename
                    .as_deref()
                    .map(|name| {
                        crate::mail::filename::repair_attachment_name(name, &part.mime_type)
                    })
                    .unwrap_or_default(),
                mime_type: part.mime_type.clone(),
                size: part.size,
                is_inline: part.is_inline,
            })
            .collect();
        Ok(EmailDetail {
            summary,
            to: addresses(parsed.to()),
            cc: addresses(parsed.cc()),
            received_as: None,
            reply_to: addresses(parsed.reply_to()),
            body: Some(EmailBody {
                text: rendered.plain_text,
                has_html: rendered.sanitized_html.is_some(),
                truncated: rendered.truncated,
                remote_images_blocked: rendered.remote_images_blocked,
            }),
            body_failure: None,
            attachments,
            unsubscribe: None,
        })
    }
}

pub(super) const AWAKENED_SORT_AT: &str =
    "CASE WHEN s.awakened_at > m.received_at THEN s.awakened_at ELSE m.received_at END";

pub(super) const OVERDUE_WATCH_SORT_AT: &str =
    "CASE WHEN w.overdue_at > m.received_at THEN w.overdue_at ELSE m.received_at END";

pub(super) const OVERDUE_WATCH_LOCAL_SORT_AT: &str =
    "CASE WHEN w.overdue_at > o.accepted_at THEN w.overdue_at ELSE o.accepted_at END";

pub(super) const OVERDUE_WATCH_MESSAGES_BY_OBJECT: &str = "FROM message_reply_watches w
 CROSS JOIN organization_objects obj ON obj.account_id=w.account_id
             AND obj.mailbox_source_id=w.mailbox_source_id AND obj.kind='gmail_message_id'
             AND obj.value=substr(w.archive_key,20)
         CROSS JOIN messages m ON m.id=obj.message_id
 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
 WHERE w.due_at IS NULL AND w.overdue_at IS NOT NULL AND w.reminder_dismissed = 0
   AND w.archive_key GLOB 'p:gmail_message_id:*'
   AND m.mailbox_source_id = w.mailbox_source_id
   AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1
   AND f.role NOT IN ('inbox', 'drafts', 'trash', 'junk')
   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
   AND NOT EXISTS (
       SELECT 1 FROM messages mi
       JOIN folders fi ON fi.id = mi.folder_id AND fi.account_id = mi.account_id
            AND fi.mailbox_source_id = mi.mailbox_source_id
       WHERE mi.account_id = w.account_id AND mi.mailbox_source_id = w.mailbox_source_id
         AND mi.id IN (SELECT message_id FROM organization_objects WHERE account_id=w.account_id AND mailbox_source_id=w.mailbox_source_id AND kind='gmail_message_id' AND value=substr(w.archive_key,20))
         AND mi.remote_state = 'present' AND mi.id NOT IN (SELECT message_id FROM message_move_resolutions) AND fi.selectable = 1 AND fi.role = 'inbox'
         AND NOT EXISTS (SELECT 1 FROM message_deletions di WHERE di.message_id = mi.id)
   )
   AND m.id = (
       SELECT m2.id FROM messages m2
       JOIN folders f2 ON f2.id = m2.folder_id AND f2.account_id = m2.account_id
            AND f2.mailbox_source_id = m2.mailbox_source_id
       WHERE m2.account_id = w.account_id AND m2.mailbox_source_id = w.mailbox_source_id
         AND m2.id IN (SELECT message_id FROM organization_objects WHERE account_id=w.account_id AND mailbox_source_id=w.mailbox_source_id AND kind='gmail_message_id' AND value=substr(w.archive_key,20))
         AND m2.remote_state = 'present' AND m2.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f2.selectable = 1
         AND f2.role NOT IN ('inbox', 'drafts', 'trash', 'junk')
         AND NOT EXISTS (SELECT 1 FROM message_deletions d2 WHERE d2.message_id = m2.id)
       ORDER BY CASE WHEN f2.role = 'sent' THEN 0 ELSE 1 END, m2.received_at DESC, m2.id DESC
       LIMIT 1
   )";

pub(super) const OVERDUE_WATCH_MESSAGES_BY_ID: &str = "FROM message_reply_watches w
 CROSS JOIN messages m ON m.id = substr(w.archive_key, 3)
 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
 WHERE w.due_at IS NULL AND w.overdue_at IS NOT NULL AND w.reminder_dismissed = 0
   AND w.archive_key GLOB 'i:*'
   AND m.account_id = w.account_id AND m.mailbox_source_id = w.mailbox_source_id
   AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1
   AND f.role NOT IN ('inbox', 'drafts', 'trash', 'junk')
   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)";

pub(super) const ALL_OVERDUE_WATCH_MESSAGES_BY_OBJECT: &str = "FROM message_reply_watches w
 CROSS JOIN organization_objects obj ON obj.account_id=w.account_id
             AND obj.mailbox_source_id=w.mailbox_source_id AND obj.kind='gmail_message_id'
             AND obj.value=substr(w.archive_key,20)
         CROSS JOIN messages m ON m.id=obj.message_id
 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
 WHERE w.due_at IS NULL AND w.overdue_at IS NOT NULL AND w.reminder_dismissed = 0
   AND w.archive_key GLOB 'p:gmail_message_id:*'
   AND m.mailbox_source_id = w.mailbox_source_id
   AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1
   AND f.role NOT IN ('drafts', 'trash', 'junk')
   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
   AND m.id = (
       SELECT m2.id FROM messages m2
       JOIN folders f2 ON f2.id = m2.folder_id AND f2.account_id = m2.account_id
            AND f2.mailbox_source_id = m2.mailbox_source_id
       WHERE m2.account_id = w.account_id AND m2.mailbox_source_id = w.mailbox_source_id
         AND m2.id IN (SELECT message_id FROM organization_objects WHERE account_id=w.account_id AND mailbox_source_id=w.mailbox_source_id AND kind='gmail_message_id' AND value=substr(w.archive_key,20))
         AND m2.remote_state = 'present' AND m2.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f2.selectable = 1
         AND f2.role NOT IN ('drafts', 'trash', 'junk')
         AND NOT EXISTS (SELECT 1 FROM message_deletions d2 WHERE d2.message_id = m2.id)
       ORDER BY CASE WHEN f2.role = 'sent' THEN 0 ELSE 1 END, m2.received_at DESC, m2.id DESC
       LIMIT 1
   )";

pub(super) const ALL_OVERDUE_WATCH_MESSAGES_BY_ID: &str = "FROM message_reply_watches w
 CROSS JOIN messages m ON m.id = substr(w.archive_key, 3)
 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
 WHERE w.due_at IS NULL AND w.overdue_at IS NOT NULL AND w.reminder_dismissed = 0
   AND w.archive_key GLOB 'i:*'
   AND m.account_id = w.account_id AND m.mailbox_source_id = w.mailbox_source_id
   AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1
   AND f.role NOT IN ('drafts', 'trash', 'junk')
   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)";

pub(super) const ACTIVE_WATCH_MESSAGES_BY_OBJECT: &str = "FROM message_reply_watches w
 CROSS JOIN organization_objects obj ON obj.account_id=w.account_id
             AND obj.mailbox_source_id=w.mailbox_source_id AND obj.kind='gmail_message_id'
             AND obj.value=substr(w.archive_key,20)
         CROSS JOIN messages m ON m.id=obj.message_id
 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
 WHERE w.due_at IS NOT NULL
   AND w.archive_key GLOB 'p:gmail_message_id:*'
   AND m.mailbox_source_id = w.mailbox_source_id
   AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1
   AND f.role NOT IN ('drafts', 'trash', 'junk')
   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
   AND m.id = (
       SELECT m2.id FROM messages m2
       JOIN folders f2 ON f2.id = m2.folder_id AND f2.account_id = m2.account_id
            AND f2.mailbox_source_id = m2.mailbox_source_id
       WHERE m2.account_id = w.account_id AND m2.mailbox_source_id = w.mailbox_source_id
         AND m2.id IN (SELECT message_id FROM organization_objects WHERE account_id=w.account_id AND mailbox_source_id=w.mailbox_source_id AND kind='gmail_message_id' AND value=substr(w.archive_key,20))
         AND m2.remote_state = 'present' AND m2.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f2.selectable = 1
         AND f2.role NOT IN ('drafts', 'trash', 'junk')
         AND NOT EXISTS (SELECT 1 FROM message_deletions d2 WHERE d2.message_id = m2.id)
       ORDER BY CASE WHEN f2.role = 'sent' THEN 0 ELSE 1 END, m2.received_at DESC, m2.id DESC
       LIMIT 1
   )";

pub(super) const ACTIVE_WATCH_MESSAGES_BY_ID: &str = "FROM message_reply_watches w
 CROSS JOIN messages m ON m.id = substr(w.archive_key, 3)
 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
 WHERE w.due_at IS NOT NULL
   AND w.archive_key GLOB 'i:*'
   AND m.account_id = w.account_id AND m.mailbox_source_id = w.mailbox_source_id
   AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1
   AND f.role NOT IN ('drafts', 'trash', 'junk')
   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)";

pub(super) const OVERDUE_WATCH_LOCAL_BY_ID: &str = "FROM message_reply_watches w
 JOIN accounts a ON a.id = w.account_id AND a.mailbox_source_id = w.mailbox_source_id
 JOIN outbox o ON o.id = substr(w.archive_key, 3) AND o.account_id = w.account_id
 JOIN folders f ON f.account_id = o.account_id AND f.mailbox_source_id = a.mailbox_source_id
      AND f.role = 'sent' AND f.selectable = 1
      AND f.id = (SELECT MIN(f2.id) FROM folders f2 WHERE f2.account_id = o.account_id AND f2.mailbox_source_id = a.mailbox_source_id AND f2.role = 'sent' AND f2.selectable = 1)
 WHERE w.due_at IS NULL AND w.overdue_at IS NOT NULL AND w.reminder_dismissed = 0
   AND w.archive_key GLOB 'o:*'
   AND o.state = 'accepted' AND o.server_copy_message_id IS NULL
   AND o.deleted_locally_at IS NULL AND o.snapshot_released_at IS NULL
   AND o.snapshot_hash IS NOT NULL";

pub(super) const ACTIVE_WATCH_LOCAL_BY_ID: &str = "FROM message_reply_watches w
 JOIN accounts a ON a.id = w.account_id AND a.mailbox_source_id = w.mailbox_source_id
 JOIN outbox o ON o.id = substr(w.archive_key, 3) AND o.account_id = w.account_id
 JOIN folders f ON f.account_id = o.account_id AND f.mailbox_source_id = a.mailbox_source_id
      AND f.role = 'sent' AND f.selectable = 1
      AND f.id = (SELECT MIN(f2.id) FROM folders f2 WHERE f2.account_id = o.account_id AND f2.mailbox_source_id = a.mailbox_source_id AND f2.role = 'sent' AND f2.selectable = 1)
 WHERE w.due_at IS NOT NULL
   AND w.archive_key GLOB 'o:*'
   AND o.state = 'accepted' AND o.server_copy_message_id IS NULL
   AND o.deleted_locally_at IS NULL AND o.snapshot_released_at IS NULL
   AND o.snapshot_hash IS NOT NULL";

fn cmp_reminder_key(a: (bool, &str, &str), b: (bool, &str, &str)) -> std::cmp::Ordering {
    match (a.0, b.0) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        // Due items: newest due_at first.
        (true, true) => b.1.cmp(a.1).then_with(|| b.2.cmp(a.2)),
        // Upcoming items: soonest due_at first.
        (false, false) => a.1.cmp(b.1).then_with(|| a.2.cmp(b.2)),
    }
}

pub(super) const SNOOZED_MESSAGES_BY_OBJECT: &str = "FROM message_snoozes s
 CROSS JOIN organization_objects obj ON obj.account_id=s.account_id
             AND obj.mailbox_source_id=s.mailbox_source_id AND obj.kind='gmail_message_id'
             AND obj.value=substr(s.archive_key,20)
         CROSS JOIN messages m ON m.id=obj.message_id
 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
 WHERE s.snoozed_until IS NOT NULL
   AND s.archive_key GLOB 'p:gmail_message_id:*'
   AND m.mailbox_source_id = s.mailbox_source_id
   AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1 AND f.role = 'inbox'
   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)";

pub(super) const SNOOZED_MESSAGES_BY_ID: &str = "FROM message_snoozes s
 CROSS JOIN messages m ON m.id = substr(s.archive_key, 3)
 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
 WHERE s.snoozed_until IS NOT NULL
   AND s.archive_key GLOB 'i:*'
   AND m.account_id = s.account_id AND m.mailbox_source_id = s.mailbox_source_id
   AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1 AND f.role = 'inbox'
   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)";

pub(super) const AWAKENED_MESSAGES_BY_OBJECT: &str = "FROM message_snoozes s
 CROSS JOIN organization_objects obj ON obj.account_id=s.account_id
             AND obj.mailbox_source_id=s.mailbox_source_id AND obj.kind='gmail_message_id'
             AND obj.value=substr(s.archive_key,20)
         CROSS JOIN messages m ON m.id=obj.message_id
 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
 WHERE s.snoozed_until IS NULL AND s.awakened_at IS NOT NULL
   AND s.archive_key GLOB 'p:gmail_message_id:*'
   AND m.mailbox_source_id = s.mailbox_source_id
   AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1 AND f.role = 'inbox'
   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)";

pub(super) const AWAKENED_MESSAGES_BY_ID: &str = "FROM message_snoozes s
 CROSS JOIN messages m ON m.id = substr(s.archive_key, 3)
 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
 WHERE s.snoozed_until IS NULL AND s.awakened_at IS NOT NULL
   AND s.archive_key GLOB 'i:*'
   AND m.account_id = s.account_id AND m.mailbox_source_id = s.mailbox_source_id
   AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1 AND f.role = 'inbox'
   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)";

const TAGGED_MESSAGES_BY_OBJECT: &str = "FROM message_tags mt INDEXED BY message_tags_by_tag
 CROSS JOIN organization_objects obj ON obj.account_id=mt.account_id
             AND obj.mailbox_source_id=mt.mailbox_source_id AND obj.kind='gmail_message_id'
             AND obj.value=substr(mt.archive_key,20)
         CROSS JOIN messages m ON m.id=obj.message_id
 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
 WHERE mt.tag_id = ?
   AND mt.archive_key GLOB 'p:gmail_message_id:*'
   AND m.mailbox_source_id = mt.mailbox_source_id
   AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1";

const TAGGED_MESSAGES_BY_ID: &str = "FROM message_tags mt INDEXED BY message_tags_by_tag
 CROSS JOIN messages m ON m.id = substr(mt.archive_key, 3)
 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
 WHERE mt.tag_id = ?
   AND mt.archive_key GLOB 'i:*'
   AND m.account_id = mt.account_id AND m.mailbox_source_id = mt.mailbox_source_id
   AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1";

const SUMMARY_COLUMNS: &str = concat!(
    "m.id, m.account_id, ",
    shown_folder!(),
    ", m.subject, m.from_name, m.from_address, m.received_at, m.is_read, m.is_flagged, m.has_attachment, m.preview, m.body_state, EXISTS (SELECT 1 FROM flag_changes c WHERE c.message_id = m.id AND c.flag IN ('seen', 'flagged') AND c.state = 'pending'), m.preview_state, m.to_addresses, json_array_length(m.to_addresses), 0, ",
    archived_sql!(),
    ", EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id), m.body_failure, m.sync_link_state, ",
    priority_sql!(),
    ", ",
    blocked_sql!(),
    ", ",
    effective_category_sql!(),
    ", ",
    partial_body_sql!(),
    ", m.is_replied, m.is_forwarded, m.preview_version, a.protocol_kind"
);
pub(super) const SUMMARY_LEN: usize = 29;
/// Same 29 columns for a local Sent copy; `to` is the stored recipient preview
/// (plain addresses) and the id carries the `local-sent:` prefix.
const LOCAL_SUMMARY_COLUMNS: &str = concat!(
    "'local-sent:' || o.id, o.account_id, f.id, o.subject, json_extract(o.envelope, '$.fromName'), json_extract(o.envelope, '$.from'), o.accepted_at, 1, 0, COALESCE(o.attachment_count, 0) > 0, COALESCE(o.preview, ''), 'ready', 0, 'ready', o.recipients_preview, COALESCE(json_extract(o.envelope, '$.explicitRecipientCount'), o.recipient_count), 1, 0, 0, NULL, 'local_only', ",
    local_priority_sql!(),
    ", 0, 'personal', 0, 0, 0, 1, NULL"
);
/// `select_emails` columns; the fourth is the sort key, as in a summary row.
#[allow(dead_code)]
const SELECTED_COLUMNS: &str = concat!(
    "m.id, m.account_id, ",
    shown_folder!(),
    ", m.received_at, m.is_read, m.is_flagged, ",
    archived_sql!(),
    ", 0, ",
    snoozed_sql!(),
    ", m.from_address"
);
const AWAKENED_SELECTED_COLUMNS: &str = concat!(
    "m.id, m.account_id, ",
    shown_folder!(),
    ", CASE WHEN s.awakened_at > m.received_at THEN s.awakened_at ELSE m.received_at END, m.is_read, m.is_flagged, 0, 0, 0, m.from_address"
);
const SNOOZED_SELECTED_COLUMNS: &str = concat!(
    "m.id, m.account_id, ",
    shown_folder!(),
    ", s.snoozed_until, m.is_read, m.is_flagged, 0, 0, 1, m.from_address"
);
const LOCAL_SELECTED_COLUMNS: &str =
    "'local-sent:' || o.id, o.account_id, f.id, o.accepted_at, 1, 0, 0, 1, 0, NULL";
/// Messages on their way to another folder of the same account (see
/// `storage::moves`), joined to the folder they are moving to: lists show them
/// there while the messages row still names the source. Pair with
/// `{VISIBLE_MESSAGES} AND {NOT_MOVING}` so each message is listed once.
pub(super) const MOVING_MESSAGES: &str = "FROM message_moves mv JOIN messages m ON m.id = mv.message_id
 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
 JOIN folders f ON f.id = mv.target_folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
 WHERE m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1
 AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)";
pub(super) const NOT_MOVING: &str =
    "NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id = m.id)";
/// Outbox items that are Sent-folder rows: accepted, no server copy found, not
/// removed, snapshot still held. Joined to the account's single sent-role folder.
pub(super) const LOCAL_COPIES: &str = "FROM outbox o JOIN accounts a ON a.id = o.account_id
 JOIN folders f ON f.account_id = o.account_id AND f.mailbox_source_id = a.mailbox_source_id AND f.role = 'sent' AND f.selectable = 1
   AND f.id = (SELECT MIN(s.id) FROM folders s WHERE s.account_id = o.account_id AND s.mailbox_source_id = a.mailbox_source_id AND s.role = 'sent' AND s.selectable = 1)
 WHERE o.state = 'accepted' AND o.server_copy_message_id IS NULL AND o.deleted_locally_at IS NULL
   AND o.snapshot_released_at IS NULL AND o.snapshot_hash IS NOT NULL";
/// Visibility is the local row's own state: present, under the account's
/// current source, in a selectable folder and not hidden by a queued
/// deletion. `ensure_generation` atomically marks the replaced generation
/// stale, so read paths must not join `folder_sync_cursors`; cursorless local
/// folders are visible by the same rule.
macro_rules! visible_messages {
    ($source:literal) => {
        concat!($source, " JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
 WHERE m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable = 1
 AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)")
    };
}
pub(super) const VISIBLE_MESSAGES: &str = visible_messages!("FROM messages m");
// Drive the window from configured rules, never from all messages in the mailbox.
const RULE_MESSAGES: &str = visible_messages!(
    "FROM contact_aggregations r CROSS JOIN messages m INDEXED BY messages_by_sender_scope"
);

/// Both listing and selection determine singleton status before applying a
/// cursor or the select-unread action. Invalid incoming subjects stay readable
/// as individual rows, never as groups that the detail query would reject.
fn sender_groups(
    query: &EmailListQuery,
    content: &ScopeFilter,
    not_moving: &str,
    sort: &str,
    values: &mut Vec<Value>,
) -> Result<String, AppError> {
    let mut scope = ScopeFilter::new(query)?;
    scope.clauses.extend(content.clauses.iter().cloned());
    values.extend(scope.values);
    values.extend(content.values.iter().cloned());
    let filters = scope.clauses.join(" AND ");
    // Unary + removes the column's TEXT affinity to match the expression index.
    // Without it SQLite scans the full sender index once for each rule.
    Ok(format!(
        "g AS (
            SELECT id, CASE WHEN by_subject = 0 OR total > 1 THEN rule_key END AS grp_key,
                   total, unread, effective_at
            FROM (
                SELECT id, rule_key, by_subject, effective_at,
                       COUNT(*) OVER members AS total,
                       SUM(unread_flag) OVER members AS unread,
                       ROW_NUMBER() OVER (members ORDER BY effective_at DESC, id DESC) AS rn
                FROM (
                    SELECT m.id, r.address || char(9) || r.sender_name_key AS rule_key,
                           r.group_by_subject AS by_subject,
                           CASE WHEN r.group_by_subject = 1 THEN trim(m.subject) END AS topic,
                           CASE WHEN r.group_by_subject = 1 AND (
                               length(trim(m.subject)) NOT BETWEEN 1 AND 998
                               OR trim(m.subject, char(32,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288)) = ''
                               OR instr(m.subject, char(0)) > 0
                               OR m.subject GLOB ('*[' || char(1) || '-' || char(31) || char(127) || '-' || char(159) || ']*')
                           ) THEN m.id END AS single_id,
                           NOT m.is_read AS unread_flag, {sort} AS effective_at
                    {RULE_MESSAGES}{not_moving} AND {filters}
                      AND r.exempt = 0
                      AND lower(m.from_address) = +r.address
                      AND (r.sender_name_key = '' OR +r.sender_name_key = {SENDER_NAME_KEY_SQL})
                )
                WINDOW members AS (PARTITION BY rule_key, topic COLLATE BINARY, single_id)
            ) WHERE rn = 1
        )"
    ))
}

/// Collapses rows sharing a Message-ID (the same message filed in several
/// folders or echoed as a local Sent copy) to one: the opened email if present,
/// else lower `copy_rank` (`0` server non-Sent < `1` server Sent < `2` local Sent),
/// else the earliest. Rows without a Message-ID are never collapsed.
fn collapse_copy_items<T>(
    rows: Vec<(T, Option<String>, u8)>,
    opened: &str,
    id_of: impl Fn(&T) -> &str,
) -> Vec<T> {
    let mut keep: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (index, (item, id, copy_rank)) in rows.iter().enumerate() {
        let Some(id) = id.as_deref().filter(|id| !id.is_empty()) else {
            continue;
        };
        match keep.get(id) {
            None => {
                keep.insert(id.to_owned(), index);
            }
            Some(&best) => {
                let (current, _, current_rank) = &rows[best];
                // Rows are ordered by time, so ties keep the earlier one.
                let better = if id_of(current) == opened {
                    false
                } else if id_of(item) == opened {
                    true
                } else {
                    *copy_rank < *current_rank
                };
                if better {
                    keep.insert(id.to_owned(), index);
                }
            }
        }
    }
    let kept: std::collections::HashSet<usize> = keep.values().copied().collect();
    rows.into_iter()
        .enumerate()
        .filter(|(index, (_, id, _))| {
            id.as_deref().is_none_or(|id| id.is_empty()) || kept.contains(index)
        })
        .map(|(_, (item, _, _))| item)
        .collect()
}

fn collapse_copies(
    rows: Vec<(EmailSummary, Option<String>, u8)>,
    opened: &str,
) -> Vec<EmailSummary> {
    collapse_copy_items(rows, opened, |item| item.id.as_str())
}

/// The stored `messages.body_state` value.
fn body_state(value: &str) -> rusqlite::Result<BodyState> {
    match value {
        "missing" => Ok(BodyState::Missing),
        "fetching" => Ok(BodyState::Fetching),
        "ready" => Ok(BodyState::Ready),
        "failed" => Ok(BodyState::Failed),
        _ => Err(rusqlite::Error::InvalidQuery),
    }
}

pub(super) fn summary(row: &Row<'_>) -> rusqlite::Result<Result<EmailSummary, AppError>> {
    Ok(summary_with_anomaly(row)?.map(|(item, _)| item))
}

fn summary_with_anomaly(row: &Row<'_>) -> rusqlite::Result<Result<(EmailSummary, bool), AppError>> {
    let state = body_state(&row.get::<_, String>(11)?)?;
    let failure = match row.get::<_, Option<String>>(19)? {
        Some(raw) => match BodyFailureCode::from_db_str(&raw) {
            Some(code) => Some(code),
            None => return Ok(Err(AppError::new(ErrorCode::StorageIncompatible))),
        },
        None => None,
    };
    let Some(sync_link_state) = SyncLinkState::from_db_str(&row.get::<_, String>(20)?) else {
        return Ok(Err(AppError::new(ErrorCode::StorageIncompatible)));
    };
    let is_partial = row.get::<_, bool>(24)?;
    let (offline_state, anomaly) =
        OfflineState::derive(state, is_partial, failure, sync_link_state);
    let preview_version: i64 = row.get(27)?;
    let protocol_kind: Option<String> = row.get(28)?;
    let is_imap = protocol_kind.as_deref().is_none_or(|kind| {
        crate::accounts::backend::MailBackend::from_db_str(kind)
            == Some(crate::accounts::backend::MailBackend::ImapSmtp)
    });
    let mut preview: String = row.get(10)?;
    let mut preview_state = match row.get::<_, String>(13)?.as_str() {
        "missing" => PreviewState::Missing,
        "ready" => PreviewState::Ready,
        "failed" => PreviewState::Failed,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    if is_imap
        && preview_version == 0
        && state != BodyState::Ready
        && preview_state == PreviewState::Ready
        && crate::mail::preview::looks_like_undecoded_base64_preview(&preview)
    {
        preview.clear();
        preview_state = PreviewState::Missing;
    }
    Ok(Ok((
        EmailSummary {
            id: row.get(0)?,
            account_id: row.get(1)?,
            folder_id: row.get(2)?,
            subject: row.get(3)?,
            from: MailAddress {
                name: row.get(4)?,
                address: row.get(5)?,
            },
            to: recipients(row)?,
            received_at: row.get(6)?,
            is_read: row.get(7)?,
            is_starred: row.get(8)?,
            is_replied: row.get(25)?,
            is_forwarded: row.get(26)?,
            has_attachment: row.get(9)?,
            preview,
            body_state: state,
            pending_changes: row.get(12)?,
            preview_state,
            offline_state,
            local_only: row.get(16)?,
            archived: row.get(17)?,
            set_aside: false,
            pending_move: row.get(18)?,
            snoozed_until: None,
            snooze_awakened_at: None,
            snooze_pending: None,
            watch_reply_until: None,
            watch_reply_overdue_at: None,
            watch_reply_pending: None,
            is_priority: row.get(21)?,
            is_blocked: row.get(22)?,
            category: MailCategory::from_db_str(&row.get::<_, String>(23)?)
                .ok_or(rusqlite::Error::InvalidQuery)?,
            category_group: None,
            tag_ids: Vec::new(),
            match_snippet: None,
            sender_group: None,
            thread_group: None,
        },
        anomaly,
    )))
}

fn selected_row(row: &Row<'_>) -> rusqlite::Result<SelectedEmail> {
    Ok(SelectedEmail {
        id: row.get(0)?,
        account_id: row.get(1)?,
        folder_id: row.get(2)?,
        is_read: row.get(4)?,
        is_starred: row.get(5)?,
        archived: row.get(6)?,
        local_only: row.get(7)?,
        set_aside: false,
        snoozed: row.get::<_, bool>(8)?.then_some(true),
        watching_reply: None,
        tag_ids: Vec::new(),
        sender_address: row
            .get::<_, Option<String>>(9)?
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
    })
}

/// A summary row of `list_emails`: trailing columns carry the optional sender
/// group (`address, total, unread`), the optional category group
/// (`category, total, unread, senders_json`), and the effective sort timestamp.
fn list_summary(row: &Row<'_>) -> rusqlite::Result<Result<(EmailSummary, bool, String), AppError>> {
    let (mut item, anomaly) = match summary_with_anomaly(row)? {
        Ok(pair) => pair,
        Err(error) => return Ok(Err(error)),
    };
    let count = |index| -> rusqlite::Result<u32> {
        Ok(u32::try_from(row.get::<_, i64>(index)?).unwrap_or(u32::MAX))
    };
    if let Some(group_key) = row.get::<_, Option<String>>(SUMMARY_LEN)? {
        let (address, sender_name_key) = group_key
            .split_once('\t')
            .map(|(a, k)| (a.to_owned(), k.to_owned()))
            .unwrap_or((group_key, String::new()));
        item.sender_group = Some(SenderGroup {
            subject: None,
            address,
            sender_name: (!sender_name_key.is_empty()).then_some(sender_name_key),
            display_name: None,
            custom_name: None,
            total: count(SUMMARY_LEN + 1)?,
            unread: count(SUMMARY_LEN + 2)?,
        });
    }
    if let Some(raw_category) = row.get::<_, Option<String>>(SUMMARY_LEN + 3)? {
        let category =
            MailCategory::from_db_str(&raw_category).ok_or(rusqlite::Error::InvalidQuery)?;
        let senders_json = row
            .get::<_, Option<String>>(SUMMARY_LEN + 6)?
            .unwrap_or_else(|| "[]".to_owned());
        let raw_senders: Vec<Option<String>> =
            serde_json::from_str(&senders_json).map_err(|_| rusqlite::Error::InvalidQuery)?;
        item.category_group = Some(CategoryGroup {
            category,
            total: count(SUMMARY_LEN + 4)?,
            unread: count(SUMMARY_LEN + 5)?,
            senders: raw_senders.into_iter().flatten().collect(),
        });
    }
    let sort_at: String = row.get(SUMMARY_LEN + 7)?;
    Ok(Ok((item, anomaly, sort_at)))
}

/// Columns 14 to 16 of a summary row: stored recipients, their count, and
/// whether the row is a local Sent copy (plain addresses instead of objects).
fn recipients(row: &Row<'_>) -> rusqlite::Result<EmailRecipients> {
    let json: String = row.get(14)?;
    let total: i64 = row.get(15)?;
    let invalid = |_| rusqlite::Error::InvalidQuery;
    let mut addresses = if row.get::<_, bool>(16)? {
        serde_json::from_str::<Vec<String>>(&json)
            .map_err(invalid)?
            .into_iter()
            .map(|address| MailAddress {
                name: None,
                address,
            })
            .collect()
    } else {
        serde_json::from_str::<Vec<MailAddress>>(&json).map_err(invalid)?
    };
    addresses.truncate(3);
    Ok(EmailRecipients {
        addresses,
        total: u32::try_from(total).unwrap_or(u32::MAX),
    })
}

/// Whether the list collapses aggregated senders: never in a text search,
/// single-sender view, Set aside view, or the Snoozed due-order view.
fn grouping(query: &EmailListQuery) -> bool {
    query.group_senders
        && !query.has_text_or_field_queries()
        && query.from_address.is_none()
        && query.correspondent_addresses.is_empty()
        && !matches!(query.snooze, Some(SnoozeScope::Only))
        && !matches!(query.set_aside, Some(SetAsideScope::Only))
        && !matches!(query.blocked, Some(BlockedScope::Only))
}

fn auto_grouping(query: &EmailListQuery) -> bool {
    grouping(query) && query.auto_group_senders
}

/// Precomputed sibling-filter SQL and bound values for automatic sender
/// grouping (`EmailListQuery::auto_group_senders`).
struct AutoSenderSiblingSpec {
    agm_clauses_sql: String,
    agm_values: Vec<Value>,
    agm_eff_at: &'static str,
    agm_del_guard: &'static str,
    agm_not_moving: &'static str,
    has_moves: bool,
    has_any_rules: bool,
}

impl AutoSenderSiblingSpec {
    #[allow(clippy::too_many_arguments)]
    fn build(
        query: &EmailListQuery,
        scoped_folders: &[ScopedFolder],
        code_cutoff: &str,
        overlapping_accounts: &[String],
        has_deletions: bool,
        own_addresses: &[String],
        focused_main: bool,
        has_any_rules: bool,
        has_awakened: bool,
        presence: &QueryTablePresence,
    ) -> Result<Self, AppError> {
        let (mut agm_content, _, _, _, _) = content_filters_aliased(
            query,
            scoped_folders,
            code_cutoff,
            overlapping_accounts,
            has_deletions,
            own_addresses,
            QueryAliases::AutoSender,
            presence,
        )?;
        if focused_main {
            let in_main = presence.cat.in_main_list_sql("agm", "agf");
            agm_content.add(&in_main, code_cutoff.to_owned());
        }
        let agm_scope = ScopeFilter::new_aliased(query, "agf")?;
        let mut agm_clauses = agm_scope.clauses;
        let mut agm_values = agm_scope.values;
        agm_clauses.extend(agm_content.clauses);
        agm_values.extend(agm_content.values);
        let agm_eff_at = if has_awakened {
            "CASE WHEN agf.role = 'inbox' THEN MAX(agm.received_at, COALESCE((SELECT s.awakened_at FROM message_snoozes s WHERE s.account_id = agm.account_id AND s.mailbox_source_id = agm.mailbox_source_id AND s.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=agm.id) AND s.snoozed_until IS NULL), '')) ELSE agm.received_at END"
        } else {
            "agm.received_at"
        };
        Ok(Self {
            agm_clauses_sql: agm_clauses.join(" AND "),
            agm_values,
            agm_eff_at,
            agm_del_guard: if presence.has_deletions {
                " AND NOT EXISTS (SELECT 1 FROM message_deletions agd WHERE agd.message_id = agm.id)"
            } else {
                ""
            },
            agm_not_moving: if presence.has_moves {
                " AND NOT EXISTS (SELECT 1 FROM message_moves agmv WHERE agmv.message_id = agm.id)"
            } else {
                ""
            },
            has_moves: presence.has_moves,
            has_any_rules,
        })
    }

    fn push_winner_clause(
        &self,
        outer_alias: &str,
        outer_sort_at: &str,
        clauses: &mut Vec<String>,
        values: &mut Vec<Value>,
    ) {
        let rule_bypass = if self.has_any_rules {
            format!(
                " OR EXISTS (SELECT 1 FROM contact_aggregations r WHERE r.address = lower({outer_alias}.from_address))"
            )
        } else {
            String::new()
        };
        clauses.push(format!(
            "(lower({outer_alias}.from_address) = ''{rule_bypass} OR NOT EXISTS (
                SELECT 1
                FROM messages agm INDEXED BY messages_by_sender
                JOIN accounts aga ON aga.id = agm.account_id AND aga.mailbox_source_id = agm.mailbox_source_id
                JOIN folders agf ON agf.id = agm.folder_id AND agf.account_id = agm.account_id AND agf.mailbox_source_id = agm.mailbox_source_id
                WHERE lower(agm.from_address) = +lower({outer_alias}.from_address)
                  AND agm.remote_state = 'present' AND agm.id NOT IN (SELECT message_id FROM message_move_resolutions)
                  AND agf.selectable = 1{del_guard}{not_moving}
                  AND {agm_clauses}
                  AND ({agm_eff_at} > {outer_sort_at} OR ({agm_eff_at} = {outer_sort_at} AND agm.id > {outer_alias}.id))
            ))",
            del_guard = self.agm_del_guard,
            not_moving = self.agm_not_moving,
            agm_clauses = self.agm_clauses_sql,
            agm_eff_at = self.agm_eff_at,
        ));
        values.extend(self.agm_values.iter().cloned());
    }

    fn is_grouped_sql(
        &self,
        alias: &str,
        check_not_moving: bool,
        values: &mut Vec<Value>,
    ) -> String {
        let not_moving_prefix = if check_not_moving && self.has_moves {
            format!(
                "NOT EXISTS (SELECT 1 FROM message_moves mv_ag WHERE mv_ag.message_id = {alias}.id) AND "
            )
        } else {
            String::new()
        };
        let no_rule_prefix = if self.has_any_rules {
            format!(
                "NOT EXISTS (SELECT 1 FROM contact_aggregations r WHERE r.address = lower({alias}.from_address)) AND "
            )
        } else {
            String::new()
        };
        values.extend(self.agm_values.iter().cloned());
        format!(
            "({not_moving_prefix}lower({alias}.from_address) <> '' AND {no_rule_prefix}EXISTS (
                SELECT 1
                FROM messages agm INDEXED BY messages_by_sender
                JOIN accounts aga ON aga.id = agm.account_id AND aga.mailbox_source_id = agm.mailbox_source_id
                JOIN folders agf ON agf.id = agm.folder_id AND agf.account_id = agm.account_id AND agf.mailbox_source_id = agm.mailbox_source_id
                WHERE lower(agm.from_address) = +lower({alias}.from_address)
                  AND agm.id <> {alias}.id
                  AND agm.remote_state = 'present' AND agm.id NOT IN (SELECT message_id FROM message_move_resolutions)
                  AND agf.selectable = 1{del_guard}{not_moving}
                  AND {agm_clauses}
            ))",
            del_guard = self.agm_del_guard,
            not_moving = self.agm_not_moving,
            agm_clauses = self.agm_clauses_sql,
        )
    }
}

/// Metadata for one active row in `contact_aggregations` used to enrich
/// `SenderGroup` rows returned by `list_emails`.
struct AggregatedRuleMeta {
    group_by_subject: bool,
    address: String,
    sender_name_key: String,
    sender_name: Option<String>,
    custom_name: Option<String>,
}

/// Whether the list collapses conversations into one row each: never in
/// search, exact-subject, snoozed, blocked, or Junk/Trash-only views.
fn conversation_grouping(
    query: &EmailListQuery,
    scoped_folders: &[ScopedFolder],
    snooze_scope: SnoozeScope,
    blocked_scope: BlockedScope,
) -> bool {
    query.group_conversations
        && !query.has_text_or_field_queries()
        && query.exact_subject.is_none()
        && snooze_scope != SnoozeScope::Only
        && blocked_scope != BlockedScope::Only
        && (scoped_folders.is_empty()
            || scoped_folders
                .iter()
                .any(|folder| !matches!(folder.role.as_str(), "junk" | "trash")))
}

/// Precomputed sibling-filter SQL and bound values for cross-arm conversation
/// winner filtering and in-scope `ThreadGroup.members` lookup.
struct ConversationSiblingSpec {
    sm_clauses_sql: String,
    sm_values: Vec<Value>,
    sm_eff_at: &'static str,
    sm_shown_folder: String,
    sm_del_guard: &'static str,
    so_clauses_sql: Option<String>,
    so_values: Vec<Value>,
    scoped_to_sent: bool,
}

impl ConversationSiblingSpec {
    #[allow(clippy::too_many_arguments)]
    fn build(
        query: &EmailListQuery,
        scoped_folders: &[ScopedFolder],
        code_cutoff: &str,
        overlapping_accounts: &[String],
        has_deletions: bool,
        own_addresses: &[String],
        focused_main: bool,
        has_grouping: bool,
        auto_sender: Option<&AutoSenderSiblingSpec>,
        has_awakened: bool,
        include_local: bool,
        presence: &QueryTablePresence,
    ) -> Result<Self, AppError> {
        let has_correspondent = !query.correspondent_addresses.is_empty();
        let (mut sm_content, so_content, _, _, _) = content_filters_aliased_with_skips(
            query,
            scoped_folders,
            code_cutoff,
            overlapping_accounts,
            has_deletions,
            own_addresses,
            QueryAliases::Sibling,
            presence,
            false,
            has_correspondent,
        )?;
        if has_correspondent {
            let (corr_row_sql, corr_row_vals) =
                build_correspondent_row_predicate_sql(query, own_addresses, "sm", "sf")?;
            sm_content.clauses.push(corr_row_sql);
            sm_content.values.extend(corr_row_vals);
        }
        if focused_main {
            let in_main = presence.cat.in_main_list_sql("sm", "sf");
            sm_content.add(&in_main, code_cutoff.to_owned());
        }
        let sm_scope = ScopeFilter::new_aliased(query, "sf")?;
        let mut sm_clauses = sm_scope.clauses;
        let mut sm_values = sm_scope.values;
        sm_clauses.extend(sm_content.clauses);
        sm_values.extend(sm_content.values);
        if has_grouping {
            // Non-moving sender-grouped messages are rendered in the `g` bundle arm,
            // never as standalone conversation rows.
            sm_clauses.push(format!(
                "NOT (NOT EXISTS (SELECT 1 FROM message_moves v2 WHERE v2.message_id = sm.id) AND {})",
                sender_grouped_sql!("sm")
            ));
        }
        if let Some(auto_spec) = auto_sender {
            // Auto-grouped senders (>= 2 messages) render as SenderGroup bundles,
            // never as ungrouped conversation siblings.
            let auto_grouped_sm = auto_spec.is_grouped_sql("sm", true, &mut sm_values);
            sm_clauses.push(format!("NOT {auto_grouped_sm}"));
        }
        let sm_eff_at = if has_awakened {
            "CASE WHEN sf.role = 'inbox' AND NOT EXISTS (SELECT 1 FROM message_moves mv2 WHERE mv2.message_id = sm.id) THEN MAX(sm.received_at, COALESCE((SELECT s.awakened_at FROM message_snoozes s WHERE s.account_id = sm.account_id AND s.mailbox_source_id = sm.mailbox_source_id AND s.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id=sm.id) AND s.snoozed_until IS NULL), '')) ELSE sm.received_at END"
        } else {
            "sm.received_at"
        };
        let (so_clauses_sql, so_values) = if include_local {
            let so_scope = ScopeFilter::new_aliased(query, "sf")?;
            let mut so_clauses = so_scope.clauses;
            let mut so_vals = so_scope.values;
            so_clauses.extend(so_content.clauses);
            so_vals.extend(so_content.values);
            (Some(so_clauses.join(" AND ")), so_vals)
        } else {
            (None, Vec::new())
        };
        Ok(Self {
            sm_clauses_sql: sm_clauses.join(" AND "),
            sm_values,
            sm_eff_at,
            sm_shown_folder: presence.shown_folder("sm"),
            sm_del_guard: if presence.has_deletions {
                " AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = sm.id)"
            } else {
                ""
            },
            so_clauses_sql,
            so_values,
            scoped_to_sent: query.folder_role == Some(FolderRole::Sent)
                || (!scoped_folders.is_empty()
                    && scoped_folders.iter().all(|folder| folder.role == "sent")),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn push_winner_clause_with_auto_bypass(
        &self,
        outer_acct: &str,
        outer_conv: &str,
        outer_sort_at: &str,
        outer_id: &str,
        auto_sender: Option<&AutoSenderSiblingSpec>,
        outer_alias: &str,
        clauses: &mut Vec<String>,
        values: &mut Vec<Value>,
    ) {
        let Some(auto_spec) = auto_sender else {
            self.push_winner_clause(
                outer_acct,
                outer_conv,
                outer_sort_at,
                outer_id,
                clauses,
                values,
            );
            return;
        };
        let auto_grouped = auto_spec.is_grouped_sql(outer_alias, false, values);
        let mut conv_clauses = Vec::with_capacity(1);
        self.push_winner_clause(
            outer_acct,
            outer_conv,
            outer_sort_at,
            outer_id,
            &mut conv_clauses,
            values,
        );
        clauses.push(format!("({auto_grouped} OR {})", conv_clauses[0]));
    }

    fn push_winner_clause(
        &self,
        outer_acct: &str,
        outer_conv: &str,
        outer_sort_at: &str,
        outer_id: &str,
        clauses: &mut Vec<String>,
        values: &mut Vec<Value>,
    ) {
        let sm_exists = format!(
            "NOT EXISTS (
                SELECT 1
                FROM messages sm INDEXED BY messages_by_conversation
                JOIN accounts sa ON sa.id = sm.account_id AND sa.mailbox_source_id = sm.mailbox_source_id
                JOIN folders sf ON sf.id = {shown}
                     AND sf.account_id = sm.account_id AND sf.mailbox_source_id = sm.mailbox_source_id
                WHERE sm.account_id = {outer_acct}
                  AND sm.conversation_id = {outer_conv}
                  AND sm.conversation_id IS NOT NULL
                  AND sm.remote_state = 'present' AND sm.id NOT IN (SELECT message_id FROM message_move_resolutions)
                  AND sf.selectable = 1{del_guard}
                  AND {sm_clauses}
                  AND ({sm_eff_at} > {outer_sort_at} OR ({sm_eff_at} = {outer_sort_at} AND sm.id > {outer_id}))
            )",
            shown = self.sm_shown_folder,
            del_guard = self.sm_del_guard,
            sm_clauses = self.sm_clauses_sql,
            sm_eff_at = self.sm_eff_at,
        );
        values.extend(self.sm_values.iter().cloned());
        if let Some(so_clauses) = &self.so_clauses_sql {
            let so_exists = format!(
                "NOT EXISTS (
                    SELECT 1
                    FROM outbox so INDEXED BY outbox_by_conversation
                    JOIN accounts sa ON sa.id = so.account_id
                    JOIN folders sf ON sf.account_id = so.account_id AND sf.mailbox_source_id = sa.mailbox_source_id
                         AND sf.role = 'sent' AND sf.selectable = 1
                         AND sf.id = (SELECT MIN(s2.id) FROM folders s2 WHERE s2.account_id = so.account_id AND s2.mailbox_source_id = sa.mailbox_source_id AND s2.role = 'sent' AND s2.selectable = 1)
                    WHERE so.account_id = {outer_acct}
                      AND so.conversation_id = {outer_conv}
                      AND so.conversation_id IS NOT NULL
                      AND so.state = 'accepted' AND so.server_copy_message_id IS NULL
                      AND so.deleted_locally_at IS NULL AND so.snapshot_released_at IS NULL
                      AND so.snapshot_hash IS NOT NULL
                      AND {so_clauses}
                      AND (so.accepted_at > {outer_sort_at} OR (so.accepted_at = {outer_sort_at} AND ('local-sent:' || so.id) > {outer_id}))
                )"
            );
            values.extend(self.so_values.iter().cloned());
            clauses.push(format!(
                "({outer_conv} IS NULL OR ({sm_exists} AND {so_exists}))"
            ));
        } else {
            clauses.push(format!("({outer_conv} IS NULL OR {sm_exists})"));
        }
    }
}

/// A message matching an active contact aggregation rule (either address-wide
/// or `(address + senderName)`). Written NULL-safe so it works as `NOT`.
const SENDER_GROUPED: &str = sender_grouped_sql!("m");

/// A folder in a list query's scope, with the sync-coverage columns the
/// coverage report needs. Read once per request and shared by the page query
/// and the coverage, so a list request never joins folders twice.
struct ScopedFolder {
    id: String,
    role: String,
    account_id: String,
    origin: String,
    has_cursor: bool,
    backfill_done: bool,
    window_capped: bool,
    history_covered_since: Option<String>,
    window_start: Option<String>,
}

/// One arm per folder keeps every scan chronological on `messages_by_folder`
/// instead of one full-mailbox scan plus a temp B-tree sort across folders.
/// The parameter budget keeps the total variable count well below SQLite's
/// 32,766 limit; the arm budget bounds how long a statement gets to build and
/// prepare. Past it the single scoped arm still answers correctly, just slower.
const MAX_PER_FOLDER_ARMS: usize = 128;
const MAX_PER_FOLDER_PARAMS: usize = 16_000;

fn required_tag_ids(query: &EmailListQuery) -> Vec<String> {
    let mut ids = Vec::new();
    if let Some(tag_id) = &query.tag_id {
        ids.push(tag_id.clone());
    }
    for tag_id in &query.tag_ids {
        if !ids.contains(tag_id) {
            ids.push(tag_id.clone());
        }
    }
    ids
}

/// Pins sender drill-downs (including folder-scoped sender and subject groups)
/// to `messages_by_sender` / `messages_by_sender_scope` so un-`ANALYZE`d SQLite
/// never falls back to `messages_by_account` when `f.id = ?` is also present.
pub(super) fn sender_pinned_source(
    query: &EmailListQuery,
    has_terms: bool,
    has_tags: bool,
) -> &'static str {
    if query.from_address.is_some() && !has_terms && !has_tags {
        if query.from_sender_name.is_some() {
            "FROM messages m INDEXED BY messages_by_sender_scope"
        } else {
            "FROM messages m INDEXED BY messages_by_sender"
        }
    } else {
        "FROM messages m"
    }
}

fn per_folder_ok(
    query: &EmailListQuery,
    plan: Option<&super::search_index::SearchPlan>,
    folders: usize,
    extra_values: usize,
) -> bool {
    let text_ok = match plan {
        None => true,
        Some(p) => !p.has_server_long_terms() && folders <= 8,
    };
    text_ok
        && query.from_address.is_none()
        && query.correspondent_addresses.is_empty()
        && query.tag_id.is_none()
        && query.tag_ids.is_empty()
        && folders <= MAX_PER_FOLDER_ARMS
        && folders * (extra_values + 2) <= MAX_PER_FOLDER_PARAMS
}

/// For a specific folder, look up present messages in folder order and probe
/// the partial body index by ID. A broad search can have many header-only
/// folders, so keep its ability to start from the smaller set of indexed bodies.
pub(super) fn indexed_bodies_query(
    query: &EmailListQuery,
) -> Result<(String, Vec<Value>), AppError> {
    let filter = ScopeFilter::new(query)?;
    let source = if query.folder_id.is_some() {
        "folders f
         JOIN accounts a ON a.id = f.account_id AND a.mailbox_source_id = f.mailbox_source_id
         CROSS JOIN messages m INDEXED BY messages_by_folder ON m.folder_id = f.id
              AND m.account_id = f.account_id AND m.mailbox_source_id = f.mailbox_source_id
         CROSS JOIN search_docs s INDEXED BY search_docs_with_body ON s.email_id = m.id"
    } else {
        "search_docs s
         JOIN messages m ON m.id = s.email_id
         JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
         JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
              AND f.mailbox_source_id = m.mailbox_source_id"
    };
    let sql = format!(
        "SELECT COUNT(*) FROM {source}
         WHERE s.has_body = 1 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
           AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
           AND {}",
        filter.sql()
    );
    Ok((sql, filter.values))
}

#[derive(Clone, Copy)]
enum QueryAliases {
    Main,
    Sibling,
    AutoSender,
    Label,
}

/// Builds the matched message-ID subquery for `correspondent_addresses`,
/// scoping each branch by `remote_state = 'present'` and optional `account_ids`,
/// driving sender branches via `messages_by_sender` and Sent branches via
/// `messages_by_folder`, and pre-filtering recipient JSON via cheap `instr()`.
/// Returns the JSON-escaped body of an ASCII-lowercased email address (with
/// outer JSON quotes stripped) for lossless `instr()` prefiltering against
/// `serde_json`-encoded recipient arrays (`to_addresses` / `cc_addresses`).
pub(super) fn json_escaped_address_probe(addr_lower: &str) -> String {
    let encoded = serde_json::to_string(addr_lower).unwrap_or_else(|_| addr_lower.to_owned());
    encoded
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(&encoded)
        .to_ascii_lowercase()
}

/// Direct per-row correspondent predicate evaluated on an already-narrowed
/// sibling row `(m_alias, f_alias)` inside `ConversationSiblingSpec` and
/// `attach_thread_groups`, avoiding re-executing the full 3-branch `UNION`
/// (`build_correspondent_matched_ids_sql`) per thread row.
fn build_correspondent_row_predicate_sql(
    query: &EmailListQuery,
    own_addresses: &[String],
    m_alias: &str,
    f_alias: &str,
) -> Result<(String, Vec<Value>), AppError> {
    let addrs_json = serde_json::to_string(&query.correspondent_addresses)
        .map_err(|_| AppError::new(ErrorCode::Internal))?;
    let own_json =
        serde_json::to_string(own_addresses).map_err(|_| AppError::new(ErrorCode::Internal))?;
    let mut vals: Vec<Value> = Vec::new();
    vals.push(addrs_json.clone().into());
    vals.push(own_json.into());
    let mut checks = Vec::with_capacity(query.correspondent_addresses.len() + 1);
    for addr in &query.correspondent_addresses {
        let probe = json_escaped_address_probe(addr);
        checks.push(format!(
            "(instr(lower({m_alias}.to_addresses), ?) > 0 OR instr(lower({m_alias}.cc_addresses), ?) > 0)"
        ));
        vals.push(probe.clone().into());
        vals.push(probe.into());
    }
    checks.push(format!(
        "(instr({m_alias}.to_addresses, '\\u') > 0 OR instr({m_alias}.cc_addresses, '\\u') > 0)"
    ));
    let prefilter = format!("({})", checks.join(" OR "));
    vals.push(addrs_json.clone().into());
    vals.push(addrs_json.into());
    let sql = format!(
        "(lower({m_alias}.from_address) IN (SELECT value FROM json_each(?))
          OR (({f_alias}.role = 'sent' OR lower({m_alias}.from_address) IN (SELECT value FROM json_each(?)))
              AND {prefilter}
              AND (
                EXISTS (SELECT 1 FROM json_each({m_alias}.to_addresses) j WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each(?)))
                OR EXISTS (SELECT 1 FROM json_each({m_alias}.cc_addresses) j WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each(?)))
              )))"
    );
    Ok((sql, vals))
}

fn build_correspondent_matched_ids_sql(
    query: &EmailListQuery,
    own_addresses: &[String],
) -> Result<(String, Vec<Value>), AppError> {
    let addrs_json = serde_json::to_string(&query.correspondent_addresses)
        .map_err(|_| AppError::new(ErrorCode::Internal))?;
    let own_json =
        serde_json::to_string(own_addresses).map_err(|_| AppError::new(ErrorCode::Internal))?;
    let mut vals: Vec<Value> = Vec::new();
    let acct_clause = |alias: &str, vals: &mut Vec<Value>| -> Result<String, AppError> {
        if let Some(accounts) = &query.account_ids {
            if accounts.is_empty() {
                return Ok(" AND 0 = 1".to_owned());
            }
            let marks = vec!["?"; accounts.len()].join(",");
            vals.extend(accounts.iter().cloned().map(Value::from));
            Ok(format!(" AND {alias}.account_id IN ({marks})"))
        } else {
            Ok(String::new())
        }
    };
    let recipient_prefilter = |alias: &str, vals: &mut Vec<Value>| -> String {
        let mut checks = Vec::with_capacity(query.correspondent_addresses.len() + 1);
        for addr in &query.correspondent_addresses {
            let probe = json_escaped_address_probe(addr);
            checks.push(format!(
                "(instr(lower({alias}.to_addresses), ?) > 0 OR instr(lower({alias}.cc_addresses), ?) > 0)"
            ));
            vals.push(probe.clone().into());
            vals.push(probe.into());
        }
        // Pass through any row with `\uXXXX` JSON escapes to exact `json_each` evaluation.
        checks.push(format!(
            "(instr({alias}.to_addresses, '\\u') > 0 OR instr({alias}.cc_addresses, '\\u') > 0)"
        ));
        format!("({})", checks.join(" OR "))
    };

    let m2_acct = acct_clause("m2", &mut vals)?;
    vals.push(addrs_json.clone().into());

    let m3_acct = acct_clause("m3", &mut vals)?;
    let m3_pre = recipient_prefilter("m3", &mut vals);
    vals.push(addrs_json.clone().into());
    vals.push(addrs_json.clone().into());

    let m4_acct = acct_clause("m4", &mut vals)?;
    vals.push(own_json.into());
    let m4_pre = recipient_prefilter("m4", &mut vals);
    vals.push(addrs_json.clone().into());
    vals.push(addrs_json.into());

    let sql = format!(
        "SELECT m2.id FROM messages m2 INDEXED BY messages_by_sender
          WHERE m2.remote_state = 'present' AND m2.id NOT IN (SELECT message_id FROM message_move_resolutions){m2_acct}
            AND lower(m2.from_address) IN (SELECT value FROM json_each(?))
         UNION
         SELECT m3.id FROM folders sf3
         CROSS JOIN messages m3 INDEXED BY messages_by_folder ON m3.folder_id = sf3.id
          WHERE sf3.role = 'sent' AND m3.remote_state = 'present' AND m3.id NOT IN (SELECT message_id FROM message_move_resolutions){m3_acct}
            AND {m3_pre}
            AND (
              EXISTS (SELECT 1 FROM json_each(m3.to_addresses) j WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each(?)))
              OR EXISTS (SELECT 1 FROM json_each(m3.cc_addresses) j WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each(?)))
            )
         UNION
         SELECT m4.id FROM messages m4 INDEXED BY messages_by_sender
          WHERE m4.remote_state = 'present' AND m4.id NOT IN (SELECT message_id FROM message_move_resolutions){m4_acct}
            AND lower(m4.from_address) IN (SELECT value FROM json_each(?))
            AND {m4_pre}
            AND (
              EXISTS (SELECT 1 FROM json_each(m4.to_addresses) j WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each(?)))
              OR EXISTS (SELECT 1 FROM json_each(m4.cc_addresses) j WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each(?)))
            )"
    );
    Ok((sql, vals))
}

/// Content filters of a query (excluding account/folder scope, cursor, and
/// sender grouping), built separately for server messages and local Sent copies.
#[allow(clippy::too_many_arguments)]
fn content_filters(
    query: &EmailListQuery,
    scoped_folders: &[ScopedFolder],
    code_cutoff: &str,
    overlapping_accounts: &[String],
    has_deletions: bool,
    own_addresses: &[String],
    presence: &QueryTablePresence,
) -> Result<
    (
        ScopeFilter,
        ScopeFilter,
        Option<super::search_index::SearchPlan>,
        SnoozeScope,
        BlockedScope,
    ),
    AppError,
> {
    content_filters_aliased(
        query,
        scoped_folders,
        code_cutoff,
        overlapping_accounts,
        has_deletions,
        own_addresses,
        QueryAliases::Main,
        presence,
    )
}

#[allow(clippy::too_many_arguments)]
fn content_filters_aliased(
    query: &EmailListQuery,
    scoped_folders: &[ScopedFolder],
    code_cutoff: &str,
    overlapping_accounts: &[String],
    has_deletions: bool,
    own_addresses: &[String],
    aliases: QueryAliases,
    presence: &QueryTablePresence,
) -> Result<
    (
        ScopeFilter,
        ScopeFilter,
        Option<super::search_index::SearchPlan>,
        SnoozeScope,
        BlockedScope,
    ),
    AppError,
> {
    content_filters_aliased_with_skips(
        query,
        scoped_folders,
        code_cutoff,
        overlapping_accounts,
        has_deletions,
        own_addresses,
        aliases,
        presence,
        false,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn content_filters_aliased_with_skips(
    query: &EmailListQuery,
    scoped_folders: &[ScopedFolder],
    code_cutoff: &str,
    overlapping_accounts: &[String],
    has_deletions: bool,
    own_addresses: &[String],
    aliases: QueryAliases,
    presence: &QueryTablePresence,
    skip_tag_filter: bool,
    skip_correspondent_filter: bool,
) -> Result<
    (
        ScopeFilter,
        ScopeFilter,
        Option<super::search_index::SearchPlan>,
        SnoozeScope,
        BlockedScope,
    ),
    AppError,
> {
    let (m, f, o, a) = match aliases {
        QueryAliases::Label => ("cm", "cf", "co", "ca"),
        QueryAliases::Main => ("m", "f", "o", "a"),
        QueryAliases::Sibling => ("sm", "sf", "so", "sa"),
        QueryAliases::AutoSender => ("agm", "agf", "ago", "aga"),
    };
    let priority = presence.priority_sql(m);
    let local_priority = match aliases {
        QueryAliases::Label => local_priority_sql!("co"),
        QueryAliases::Main => local_priority_sql!("o"),
        QueryAliases::Sibling => local_priority_sql!("so"),
        QueryAliases::AutoSender => local_priority_sql!("ago"),
    };
    let blocked = presence.blocked_sql(m);
    let effective_category = presence.cat.effective_category_sql(m);
    let in_main_list = presence.cat.in_main_list_sql(m, f);
    let archived = presence.archived_sql(m, f);
    let snoozed = presence.snoozed_sql(m, f);
    let set_aside = presence.set_aside_sql(m, f);
    let mut filter = ScopeFilter::empty();
    let mut local = ScopeFilter::empty();
    if let Some(unread) = query.unread {
        if query.keep_ids.is_empty() {
            filter.add(&format!("{m}.is_read = ?"), i64::from(!unread));
        } else {
            filter.clauses.push(format!(
                "({m}.is_read = ? OR {m}.id IN ({}))",
                vec!["?"; query.keep_ids.len()].join(",")
            ));
            filter.values.push(i64::from(!unread).into());
            filter
                .values
                .extend(query.keep_ids.iter().cloned().map(Value::from));
        }
        if unread {
            // Local copies are always read.
            local.clauses.push("0 = 1".into());
        }
    }
    if let Some(starred) = query.starred {
        filter.add(&format!("{m}.is_flagged = ?"), i64::from(starred));
        // Local Sent copies cannot carry stars. Filter before pagination.
        if starred {
            local.clauses.push("0 = 1".into());
        }
    }
    if let Some(is_priority) = query.priority {
        if is_priority {
            if presence.has_priority_senders {
                filter.clauses.push(priority);
                local.clauses.push(local_priority.into());
            } else {
                filter.clauses.push("0 = 1".into());
                local.clauses.push("0 = 1".into());
            }
        } else if presence.has_priority_senders {
            filter.clauses.push(format!("NOT {priority}"));
            local.clauses.push(format!("NOT {local_priority}"));
        }
    }
    let default_blocked = if !scoped_folders.is_empty()
        && scoped_folders
            .iter()
            .all(|folder| matches!(folder.role.as_str(), "junk" | "trash"))
    {
        BlockedScope::Include
    } else {
        BlockedScope::Exclude
    };
    let blocked_scope = query.blocked.unwrap_or(default_blocked);
    match blocked_scope {
        BlockedScope::Include => {}
        BlockedScope::Exclude => {
            if presence.has_blocked_senders {
                filter.clauses.push(format!("NOT {blocked}"));
            }
        }
        BlockedScope::Only => {
            if presence.has_blocked_senders {
                filter.clauses.push(blocked);
            } else {
                filter.clauses.push("0 = 1".into());
            }
            local.clauses.push("0 = 1".into());
        }
    }
    if let Some(attachment) = query.has_attachment {
        filter.add(&format!("{m}.has_attachment = ?"), i64::from(attachment));
        local.add(
            &format!("(COALESCE({o}.attachment_count, 0) > 0) = ?"),
            i64::from(attachment),
        );
    }
    if let Some(subject) = &query.exact_subject {
        filter.add(
            &format!("trim({m}.subject) COLLATE BINARY = ?"),
            subject.clone(),
        );
        local.add(
            &format!("trim({o}.subject) COLLATE BINARY = ?"),
            subject.clone(),
        );
    }
    if let Some(address) = &query.from_address {
        filter.add(&format!("lower({m}.from_address) = ?"), address.clone());
        local.add(
            &format!("lower(json_extract({o}.envelope, '$.from')) = ?"),
            address.clone(),
        );
        if let Some(sender_name_key) = &query.from_sender_name {
            filter.add(
                &format!("lower(trim(COALESCE({m}.from_name, ''), ' ' || char(9, 10, 13))) = ?"),
                sender_name_key.clone(),
            );
            local.add(
                &format!(
                    "lower(trim(COALESCE(json_extract({o}.envelope, '$.fromName'), ''), ' ' || char(9, 10, 13))) = ?"
                ),
                sender_name_key.clone(),
            );
        }
    }
    if !query.correspondent_addresses.is_empty() {
        if !skip_correspondent_filter {
            let (corr_sql, corr_vals) = build_correspondent_matched_ids_sql(query, own_addresses)?;
            filter.clauses.push(format!("{m}.id IN ({corr_sql})"));
            filter.values.extend(corr_vals);
        }
        let addrs_json = serde_json::to_string(&query.correspondent_addresses)
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        local.add(
            &format!(
                "EXISTS (SELECT 1 FROM json_each({o}.envelope, '$.recipients') j WHERE j.key < COALESCE(json_extract({o}.envelope, '$.explicitRecipientCount'), json_array_length({o}.envelope, '$.recipients')) AND lower(j.value) IN (SELECT value FROM json_each(?)))"
            ),
            addrs_json,
        );
    }
    if let Some(category) = &query.category {
        filter.add(
            &format!("{effective_category} = ?"),
            category.as_db_str().to_owned(),
        );
        if !category.is_personal() {
            local.clauses.push("0 = 1".into());
        }
        if query.focused_inbox == Some(true)
            && !category.is_personal()
            && !scoped_folders.is_empty()
            && scoped_folders.iter().all(|folder| folder.role == "inbox")
        {
            filter.add(&format!("NOT {in_main_list}"), code_cutoff.to_owned());
        }
    }
    for (idx, tag_id) in required_tag_ids(query).into_iter().enumerate() {
        if !(skip_tag_filter && idx == 0) {
            filter.add(
                &format!(
                    "EXISTS (SELECT 1 FROM message_tags mt WHERE mt.account_id = {m}.account_id AND mt.mailbox_source_id = {m}.mailbox_source_id AND mt.archive_key = (SELECT archive_key FROM organization_keys WHERE message_id={m}.id) AND mt.tag_id = ?)"
                ),
                tag_id.clone(),
            );
        }
        local.add(
            &format!(
                "EXISTS (SELECT 1 FROM message_tags mt WHERE mt.account_id = {o}.account_id AND mt.mailbox_source_id = {a}.mailbox_source_id AND mt.archive_key = ('o:' || {o}.id) AND mt.tag_id = ?)"
            ),
            tag_id,
        );
    }
    let plan = super::search_index::SearchPlan::from_query(query)?;
    // Local Sent copies are never archived.
    match query.archive.unwrap_or(if plan.is_some() {
        ArchiveScope::Include
    } else {
        ArchiveScope::Exclude
    }) {
        ArchiveScope::Include => {}
        ArchiveScope::Exclude => {
            if presence.has_archives {
                filter.clauses.push(format!("NOT {archived}"));
            }
        }
        ArchiveScope::Only => {
            if presence.has_archives {
                filter.clauses.push(archived);
            } else {
                filter.clauses.push("0 = 1".into());
            }
            local.clauses.push("0 = 1".into());
        }
    }
    // Local Sent copies are never snoozed. `SnoozeScope::Only` is handled via
    // `SNOOZED_MESSAGES` directly so SQLite can drive the join from
    // `message_snoozes_due`.
    let snooze_scope = query.snooze.unwrap_or(if plan.is_some() {
        SnoozeScope::Include
    } else {
        SnoozeScope::Exclude
    });
    match snooze_scope {
        SnoozeScope::Include => {}
        SnoozeScope::Exclude => {
            if presence.has_active_snoozes {
                filter.clauses.push(format!("NOT {snoozed}"));
            }
        }
        SnoozeScope::Only => {
            local.clauses.push("0 = 1".into());
        }
    }
    // Local Sent copies are never set aside.
    match query.set_aside.unwrap_or(if plan.is_some() {
        SetAsideScope::Include
    } else {
        SetAsideScope::Exclude
    }) {
        SetAsideScope::Include => {}
        SetAsideScope::Exclude => {
            if presence.has_set_aside {
                filter.clauses.push(format!("NOT {set_aside}"));
            }
        }
        SetAsideScope::Only => {
            if presence.has_set_aside {
                filter.clauses.push(set_aside);
            } else {
                filter.clauses.push("0 = 1".into());
            }
            local.clauses.push("0 = 1".into());
        }
    }
    if let Some(plan) = &plan {
        plan.apply_to_messages(m, &mut filter.clauses, &mut filter.values);
        plan.apply_to_local(o, &mut local.clauses, &mut local.values);
    }
    if let Some(after) = &query.received_after {
        filter.add(&format!("{m}.received_at >= ?"), after.clone());
        local.add(&format!("{o}.accepted_at >= ?"), after.clone());
    }
    if let Some(before) = &query.received_before {
        filter.add(&format!("{m}.received_at < ?"), before.clone());
        local.add(&format!("{o}.accepted_at < ?"), before.clone());
    }
    if query.server_archive == Some(true) {
        local.clauses.push("0 = 1".into());
        if !query.resolved_all_mail_archive_folder_ids.is_empty() {
            let marks = vec!["?"; query.resolved_all_mail_archive_folder_ids.len()].join(",");
            let del_guard = if presence.has_deletions {
                " AND NOT EXISTS (SELECT 1 FROM message_deletions al_d WHERE al_d.message_id = al_m.id)"
            } else {
                ""
            };
            let target_expr = if presence.has_moves {
                "COALESCE((SELECT al_v.target_folder_id FROM message_moves al_v WHERE al_v.message_id = al_m.id), al_m.folder_id)"
            } else {
                "al_m.folder_id"
            };
            filter.clauses.push(format!(
                "({f}.id NOT IN ({marks}) OR NOT EXISTS (
                     SELECT 1 FROM label_display_links al_l
                     CROSS JOIN messages al_m ON al_m.id = al_l.sibling_id
                     CROSS JOIN folders al_f ON al_f.id = {target_expr}
                          AND al_f.account_id = al_m.account_id AND al_f.mailbox_source_id = al_m.mailbox_source_id
                     WHERE al_l.message_id = {m}.id
                       AND al_m.remote_state = 'present'
                       AND al_m.id NOT IN (SELECT message_id FROM message_move_resolutions){del_guard}
                       AND al_f.selectable = 1 AND al_f.move_retention = 0
                       AND al_f.role IN ('inbox', 'sent', 'drafts', 'trash', 'junk')
                 ))"
            ));
            filter.values.extend(
                query
                    .resolved_all_mail_archive_folder_ids
                    .iter()
                    .cloned()
                    .map(Value::from),
            );
        }
    }
    if query.folder_id.is_none()
        && query.folder_role.is_none()
        && !overlapping_accounts.is_empty()
        && snooze_scope != SnoozeScope::Only
    {
        // An inbox-only exclusion must not make an archived or snoozed
        // message reappear under a different label. Match search predicates
        // and explicit inclusion filters before selecting the representative.
        let mut candidate = query.clone();
        if candidate.archive != Some(ArchiveScope::Only) {
            candidate.archive = Some(ArchiveScope::Include);
        }
        candidate.snooze = Some(SnoozeScope::Include);
        if candidate.set_aside != Some(SetAsideScope::Only) {
            candidate.set_aside = Some(SetAsideScope::Include);
        }
        let (matching, ..) = content_filters_aliased(
            &candidate,
            scoped_folders,
            code_cutoff,
            &[],
            has_deletions,
            own_addresses,
            QueryAliases::Label,
            presence,
        )?;
        collapse_overlapping_label_copies(query, overlapping_accounts, matching, m, &mut filter)?;
    }
    Ok((filter, local, plan, snooze_scope, blocked_scope))
}

/// Choose one position before the page limit. A pending move may display
/// two positions in the same folder, so the folder alone cannot break ties. The fallback is
/// display-only and disappears for the whole header when any evidence arrives.
fn collapse_overlapping_label_copies(
    query: &EmailListQuery,
    overlapping_accounts: &[String],
    matching: ScopeFilter,
    m: &str,
    filter: &mut ScopeFilter,
) -> Result<(), AppError> {
    let scope = ScopeFilter::new_aliased(query, "cf")?;
    let marks = vec!["?"; overlapping_accounts.len()].join(",");
    let all_mail = super::folders::all_mail_folder_sql!("cf");
    let matched = if matching.clauses.is_empty() {
        String::new()
    } else {
        format!(" AND {}", matching.sql())
    };
    let move_tiebreak = if query.server_archive == Some(true) {
        "CASE WHEN EXISTS(SELECT 1 FROM message_moves v WHERE v.message_id=cm.id) THEN 0 ELSE 1 END,"
    } else {
        ""
    };
    filter.clauses.push(format!(
        "({m}.account_id NOT IN ({marks}) OR {m}.id = (
             SELECT cm.id FROM (
                 SELECT {m}.id AS position_id
                 UNION ALL SELECT sibling_id FROM label_display_links WHERE message_id={m}.id
             ) positions
             CROSS JOIN messages cm ON cm.id=positions.position_id
             CROSS JOIN folders cf ON cf.id=coalesce((SELECT v.target_folder_id FROM message_moves v WHERE v.message_id=cm.id),cm.folder_id)
                AND cf.account_id=cm.account_id AND cf.mailbox_source_id=cm.mailbox_source_id
             WHERE cm.account_id={m}.account_id AND cm.mailbox_source_id={m}.mailbox_source_id
               AND cm.remote_state='present' AND cm.id NOT IN (SELECT message_id FROM message_move_resolutions)
               AND NOT EXISTS(SELECT 1 FROM message_deletions d WHERE d.message_id=cm.id)
               AND {scope_sql}{matched}
             ORDER BY CASE WHEN cf.role='inbox' THEN 0 WHEN cf.role='sent' THEN 3
                       WHEN {all_mail} THEN 2 ELSE 1 END,cf.id,{move_tiebreak}cm.id LIMIT 1
        ))",scope_sql=scope.sql()));
    filter
        .values
        .extend(overlapping_accounts.iter().cloned().map(Value::from));
    filter.values.extend(scope.values);
    filter.values.extend(matching.values);
    Ok(())
}

#[cfg(test)]
pub(super) fn label_representative_sql() -> String {
    let mut filter = ScopeFilter::empty();
    collapse_overlapping_label_copies(
        &EmailListQuery::default(),
        &["account".into()],
        ScopeFilter::empty(),
        "m",
        &mut filter,
    )
    .unwrap();
    format!(
        "SELECT m.id FROM messages m WHERE m.id = 'm' AND {}",
        filter.sql()
    )
}

fn is_focused_main(
    query: &EmailListQuery,
    scoped_folders: &[ScopedFolder],
    snooze_scope: SnoozeScope,
    blocked_scope: BlockedScope,
) -> bool {
    query.focused_inbox == Some(true)
        && query.category.is_none()
        && !query.has_text_or_field_queries()
        && query.has_attachment.is_none()
        && (query.from_address.is_none() || query.exact_subject.is_some())
        && query.correspondent_addresses.is_empty()
        && query.received_after.is_none()
        && query.received_before.is_none()
        && query.priority != Some(true)
        && query.starred != Some(true)
        && !matches!(query.archive, Some(ArchiveScope::Only))
        && !matches!(query.set_aside, Some(SetAsideScope::Only))
        && snooze_scope != SnoozeScope::Only
        && blocked_scope != BlockedScope::Only
        && !scoped_folders.is_empty()
        && scoped_folders.iter().all(|folder| folder.role == "inbox")
}

/// Shared account/folder scope for message rows and coverage; filters on message
/// contents must never hide an unsynchronized folder from the coverage calculation.
#[derive(Clone)]
struct ScopeFilter {
    clauses: Vec<String>,
    values: Vec<Value>,
}

impl ScopeFilter {
    fn empty() -> Self {
        Self {
            clauses: Vec::new(),
            values: Vec::new(),
        }
    }

    fn new(query: &EmailListQuery) -> Result<Self, AppError> {
        Self::new_aliased(query, "f")
    }

    fn new_aliased(query: &EmailListQuery, alias: &str) -> Result<Self, AppError> {
        let mut result = Self {
            clauses: vec![format!("{alias}.selectable = 1")],
            values: vec![],
        };
        if let Some(accounts) = &query.account_ids {
            if accounts.is_empty() {
                result.clauses.push("0 = 1".into());
            } else {
                result.clauses.push(format!(
                    "{alias}.account_id IN ({})",
                    vec!["?"; accounts.len()].join(",")
                ));
                result
                    .values
                    .extend(accounts.iter().cloned().map(Value::from));
            }
        }
        if let Some(folder) = &query.folder_id {
            result.add(&format!("{alias}.id = ?"), folder.clone());
        } else {
            result.clauses.push(format!(
                "NOT EXISTS (SELECT 1 FROM json_each({alias}.attributes) WHERE lower(value) IN ('\\flagged', '\\starred', '\\important'))"
            ));
        }
        if let Some(folder_ids) = &query.resolved_server_archive_folder_ids {
            if folder_ids.is_empty() {
                result.clauses.push("0 = 1".into());
            } else {
                result.clauses.push(format!(
                    "{alias}.id IN ({})",
                    vec!["?"; folder_ids.len()].join(",")
                ));
                result
                    .values
                    .extend(folder_ids.iter().cloned().map(Value::from));
            }
        }
        if let Some(role) = query.folder_role {
            let role = encode(&role)?;
            result.add(
                &format!("{alias}.role = ?"),
                role.trim_matches('"').to_owned(),
            );
        }
        for role in &query.exclude_folder_roles {
            let role = encode(role)?;
            result.add(
                &format!("{alias}.role <> ?"),
                role.trim_matches('"').to_owned(),
            );
        }
        Ok(result)
    }

    fn add(&mut self, clause: &str, value: impl Into<Value>) {
        self.clauses.push(clause.into());
        self.values.push(value.into());
    }

    fn sql(&self) -> String {
        self.clauses.join(" AND ")
    }
}

#[cfg(test)]
mod tests;
