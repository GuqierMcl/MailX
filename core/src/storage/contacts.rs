//! Contact settings stored on this device: which senders are aggregated into
//! one list row. Rules are global (every account) and keyed by the sender's
//! address, ASCII-lowercased the way SQLite's `lower()` does.
//!
//! Also the reads behind recipient suggestions (sending.md section 17.4),
//! built from mail already cached: no contact table is kept in step.

use std::collections::HashMap;

use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};

use super::{
    Storage,
    messages::{LOCAL_COPIES, VISIBLE_MESSAGES},
    outbox::EXPLICIT_RECIPIENT,
};
use crate::{
    AppError, ErrorCode,
    mail::{
        ContactAggregation, ContactSenderPreview, MailCategory, SavedContactAggregation,
        SenderRule, SenderRuleState, encoded_word::decode_display_name,
    },
};

/// Normalized ASCII-trimmed, ASCII-lowercased `from_name` expression matching
/// [`crate::accounts::contacts::normalize_optional_sender_name`] bit-for-bit.
pub(crate) const SENDER_NAME_KEY_SQL: &str =
    "lower(trim(COALESCE(m.from_name, ''), ' ' || char(9, 10, 13)))";

/// The contact view leaves junk and trash out, so the counts do too.
const OUTSIDE_JUNK: &str = "f.role NOT IN ('junk', 'trash')";

/// Sent-role rows; the folder restriction is repeated as `m.folder_id IN`
/// so SQLite reads `messages_by_folder` instead of scanning every message.
const SENT: &str =
    "f.role = 'sent' AND m.folder_id IN (SELECT id FROM folders WHERE role = 'sent')";

/// What one source (received mail or sent mail) knows about one address:
/// message count, the newest message time and the newest non-empty display
/// name with its time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ContactStats {
    pub count: u32,
    pub last: String,
    pub name: Option<(String, String)>,
}

/// `MAX()` over `time TAB name` picks the newest named mention; stored times
/// are fixed-width UTC and sort as text.
fn newest_name(time: &str, name: &str) -> String {
    format!(
        "MAX(CASE WHEN trim(COALESCE({name}, ''), ' ' || char(9, 10, 13)) <> ''
              THEN {time} || char(9) || trim({name}, ' ' || char(9, 10, 13)) END)"
    )
}

/// How [`Storage::contact_candidates`] narrows rows before the exact match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CandidateFilter {
    /// Every address.
    All,
    /// The value contains this ASCII-lowercased text; when `pinyin` is true,
    /// names containing Han ideographs are also passed through for Rust Pinyin
    /// matching.
    Contains { text: String, pinyin: bool },
    /// The whole query, already lowercased, where SQLite's ASCII-only
    /// `lower()` folds it exactly as Rust does: the address contains it, or
    /// the name has it at the start of a word. Names with other whitespace
    /// than a plain space, or with CJK text, fall back to containing it; when
    /// `pinyin` is true, names containing Han ideographs are also passed
    /// through for Rust Pinyin matching.
    Prefix { text: String, pinyin: bool },
}

/// Characters `char::is_whitespace` accepts besides the plain space, as a
/// GLOB class.
const OTHER_WHITESPACE: &str =
    "*[\u{9}-\u{d}\u{85}\u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}]*";
/// A superset of the CJK ranges the exact match treats as CJK, as a GLOB class.
const CJK: &str =
    "*[\u{1100}-\u{11ff}\u{2e80}-\u{9fff}\u{ac00}-\u{d7af}\u{f900}-\u{faff}\u{20000}-\u{3134f}]*";
/// Han ideographs (plus `〇`) that can match Pinyin queries, excluding Kana
/// and Hangul so ASCII queries do not pull all JP/KR contacts through SQLite.
const HAN: &str =
    "*[\u{3007}\u{3400}-\u{4dbf}\u{4e00}-\u{9fff}\u{f900}-\u{faff}\u{20000}-\u{3134f}]*";

impl CandidateFilter {
    /// The condition on one address expression and its name expression.
    /// Parameters: ?1 the text, ?2 the text escaped for LIKE, ?3..=?5 the
    /// GLOB classes (`OTHER_WHITESPACE`, `CJK`, `HAN`).
    fn sql(&self, address: &str, name: Option<&str>) -> String {
        let address = format!("lower(COALESCE({address}, ''))");
        let name = name.map(|name| format!("lower(COALESCE({name}, ''))"));
        match self {
            Self::All => "1".into(),
            Self::Contains { pinyin, .. } => {
                let mut sql = format!("instr({address}, ?1) > 0");
                if let Some(name) = name {
                    if *pinyin {
                        sql.push_str(&format!(" OR instr({name}, ?1) > 0 OR {name} GLOB ?5"));
                    } else {
                        sql.push_str(&format!(" OR instr({name}, ?1) > 0"));
                    }
                }
                sql
            }
            Self::Prefix { pinyin, .. } => {
                let mut sql = format!("instr({address}, ?1) > 0");
                if let Some(name) = name {
                    if *pinyin {
                        sql.push_str(&format!(
                            " OR {name} GLOB ?5
                              OR (instr({name}, ?1) > 0 AND ({name} LIKE ?2 || '%' ESCAPE '\\'
                               OR {name} LIKE '% ' || ?2 || '%' ESCAPE '\\'
                               OR {name} LIKE '%.' || ?2 || '%' ESCAPE '\\'
                               OR {name} LIKE '%-' || ?2 || '%' ESCAPE '\\'
                               OR {name} LIKE '%\\_' || ?2 || '%' ESCAPE '\\'
                               OR {name} GLOB ?3 OR {name} GLOB ?4))"
                        ));
                    } else {
                        sql.push_str(&format!(
                            " OR (instr({name}, ?1) > 0 AND ({name} LIKE ?2 || '%' ESCAPE '\\'
                               OR {name} LIKE '% ' || ?2 || '%' ESCAPE '\\'
                               OR {name} LIKE '%.' || ?2 || '%' ESCAPE '\\'
                               OR {name} LIKE '%-' || ?2 || '%' ESCAPE '\\'
                               OR {name} LIKE '%\\_' || ?2 || '%' ESCAPE '\\'
                               OR {name} GLOB ?3 OR {name} GLOB ?4))"
                        ));
                    }
                }
                sql
            }
        }
    }

    /// Exactly the parameters [`Self::sql`] refers to (`?1`..=`?5`).
    fn params(&self) -> Vec<String> {
        match self {
            Self::All => vec![String::new(); 5],
            Self::Contains { text, .. } => vec![
                text.clone(),
                String::new(),
                String::new(),
                String::new(),
                HAN.into(),
            ],
            Self::Prefix { text, .. } => vec![
                text.clone(),
                text.replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_"),
                OTHER_WHITESPACE.into(),
                CJK.into(),
                HAN.into(),
            ],
        }
    }
}

fn stats(row: &rusqlite::Row<'_>) -> rusqlite::Result<(String, ContactStats)> {
    let count: i64 = row.get(1)?;
    let name: Option<String> = row.get(3)?;
    Ok((
        row.get(0)?,
        ContactStats {
            count: u32::try_from(count).unwrap_or(u32::MAX),
            last: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
            name: name.and_then(|value| {
                let (time, name) = value.split_once('\t')?;
                Some((time.to_owned(), name.to_owned()))
            }),
        },
    ))
}

/// Moves grouping rules saved under a sender name with an undecoded word to the
/// decoded name, which is what messages carry now. The key alone is not enough:
/// it is lowercased, and Base64 text is case-sensitive. When a rule for the
/// decoded name already exists, that one stays and the unreachable one goes.
///
/// Returns `(address, old_key, Some(new_key))` for moved rules and
/// `(address, old_key, None)` for removed duplicates so callers can mark E2EE
/// sync records dirty and notify listeners.
pub(super) fn rekey_undecoded_sender_names(
    db: &Connection,
) -> rusqlite::Result<Vec<(String, String, Option<String>)>> {
    let rules: Vec<(String, String, String)> = db
        .prepare(
            "SELECT address, sender_name_key, sender_name FROM contact_aggregations
             WHERE instr(sender_name, '=?') > 0",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut changes = Vec::new();
    for (address, key, name) in rules {
        // Rules never hold control characters (`normalize_optional_sender_name`).
        let Some(decoded) = decode_display_name(&name)
            .filter(|decoded| *decoded != name && !decoded.chars().any(char::is_control))
        else {
            continue;
        };
        let new_key = decoded.to_ascii_lowercase();
        let moved = db.execute(
            "UPDATE OR IGNORE contact_aggregations SET sender_name_key = ?3, sender_name = ?4
             WHERE address = ?1 AND sender_name_key = ?2",
            params![address, key, new_key, decoded],
        )?;
        if moved > 0 {
            changes.push((address, key, Some(new_key)));
        } else {
            let deleted = db.execute(
                "DELETE FROM contact_aggregations WHERE address = ?1 AND sender_name_key = ?2",
                params![address, key],
            )?;
            if deleted > 0 {
                changes.push((address, key, None));
            }
        }
    }
    Ok(changes)
}

impl Storage {
    pub(crate) fn contact_own_addresses(
        &self,
        account_ids: Option<&[String]>,
    ) -> Result<Vec<String>, AppError> {
        self.own_addresses(account_ids)
    }

    /// Adds, updates, exempts, or removes a contact aggregation rule while enforcing
    /// mutual exclusion between address-wide (`sender_name_key = ''`) and
    /// sub-sender (`sender_name_key <> ''`) rules on the same address.
    /// Returns the previous rules on `address` modified or replaced, for lossless undo.
    pub(crate) fn set_contact_aggregation(
        &mut self,
        address: &str,
        sender_name: Option<(&str, &str)>,
        aggregated: bool,
        custom_name: Option<&str>,
        group_by_subject: Option<bool>,
        exempt: bool,
    ) -> Result<Vec<SavedContactAggregation>, AppError> {
        if aggregated && exempt {
            return Err(AppError::validation("exempt"));
        }
        if exempt && sender_name.is_some() {
            return Err(AppError::validation("senderName"));
        }
        let tx = self.db.transaction()?;
        type RuleRow = (String, Option<String>, Option<String>, bool, bool);
        let existing: Vec<RuleRow> = {
            let mut stmt = tx.prepare(
                "SELECT sender_name_key, sender_name, custom_name, group_by_subject, exempt
                 FROM contact_aggregations
                 WHERE address = ?1
                 ORDER BY sender_name_key ASC",
            )?;
            stmt.query_map([address], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
        };
        let to_saved = |rows: Vec<RuleRow>| {
            rows.into_iter()
                .map(|(_, sender_name, custom_name, group_by_subject, exempt)| {
                    SavedContactAggregation {
                        address: address.to_owned(),
                        sender_name,
                        custom_name,
                        group_by_subject,
                        exempt,
                    }
                })
                .collect::<Vec<_>>()
        };
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        let previous = if aggregated {
            match sender_name {
                None => {
                    tx.execute(
                        "DELETE FROM contact_aggregations WHERE address = ?1 AND sender_name_key <> ''",
                        [address],
                    )?;
                    tx.execute(
                        "INSERT INTO contact_aggregations(address, sender_name_key, sender_name, custom_name, created_at, group_by_subject, exempt)
                         VALUES (?1, '', NULL, ?2, ?3, COALESCE(?4, 0), 0)
                         ON CONFLICT(address, sender_name_key) DO UPDATE SET
                            custom_name = COALESCE(excluded.custom_name, CASE WHEN contact_aggregations.exempt = 1 THEN NULL ELSE contact_aggregations.custom_name END),
                            group_by_subject = COALESCE(?4, CASE WHEN contact_aggregations.exempt = 1 THEN 0 ELSE contact_aggregations.group_by_subject END),
                            exempt = 0",
                        params![address, custom_name, now, group_by_subject],
                    )?;
                    to_saved(existing)
                }
                Some((display_sn, sn_key)) => {
                    let affected: Vec<_> = existing
                        .into_iter()
                        .filter(|(key, _, _, _, _)| key.is_empty() || key == sn_key)
                        .collect();
                    tx.execute(
                        "DELETE FROM contact_aggregations WHERE address = ?1 AND sender_name_key = ''",
                        [address],
                    )?;
                    tx.execute(
                        "INSERT INTO contact_aggregations(address, sender_name_key, sender_name, custom_name, created_at, group_by_subject, exempt)
                         VALUES (?1, ?2, ?3, ?4, ?5, COALESCE(?6, 0), 0)
                         ON CONFLICT(address, sender_name_key) DO UPDATE SET
                            sender_name = excluded.sender_name,
                            custom_name = COALESCE(excluded.custom_name, CASE WHEN contact_aggregations.exempt = 1 THEN NULL ELSE contact_aggregations.custom_name END),
                            group_by_subject = COALESCE(?6, CASE WHEN contact_aggregations.exempt = 1 THEN 0 ELSE contact_aggregations.group_by_subject END),
                            exempt = 0",
                        params![address, sn_key, display_sn, custom_name, now, group_by_subject],
                    )?;
                    to_saved(affected)
                }
            }
        } else if exempt {
            tx.execute(
                "DELETE FROM contact_aggregations WHERE address = ?1 AND sender_name_key <> ''",
                [address],
            )?;
            tx.execute(
                "INSERT INTO contact_aggregations(address, sender_name_key, sender_name, custom_name, created_at, group_by_subject, exempt)
                 VALUES (?1, '', NULL, NULL, ?2, 0, 1)
                 ON CONFLICT(address, sender_name_key) DO UPDATE SET
                    custom_name = NULL,
                    group_by_subject = 0,
                    exempt = 1",
                params![address, now],
            )?;
            to_saved(existing)
        } else {
            let target_key = sender_name.map(|(_, key)| key).unwrap_or("");
            let affected: Vec<_> = existing
                .into_iter()
                .filter(|(key, _, _, _, _)| key == target_key)
                .collect();
            tx.execute(
                "DELETE FROM contact_aggregations WHERE address = ?1 AND sender_name_key = ?2",
                params![address, target_key],
            )?;
            to_saved(affected)
        };
        tx.commit()?;
        Ok(previous)
    }

    /// Updates or clears the local custom display name on an existing aggregation rule.
    pub(crate) fn rename_contact_aggregation(
        &mut self,
        address: &str,
        sender_name_key: &str,
        custom_name: Option<&str>,
    ) -> Result<ContactAggregation, AppError> {
        let changed = self.db.execute(
            "UPDATE contact_aggregations SET custom_name = ?3
             WHERE address = ?1 AND sender_name_key = ?2 AND exempt = 0",
            params![address, sender_name_key, custom_name],
        )?;
        if changed == 0 {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        self.list_contact_aggregations()?
            .into_iter()
            .find(|item| {
                item.address == address
                    && item
                        .sender_name
                        .as_deref()
                        .map(|name| {
                            name.trim_matches([' ', '\t', '\n', '\r'])
                                .to_ascii_lowercase()
                        })
                        .as_deref()
                        .unwrap_or("")
                        == sender_name_key
            })
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))
    }

    /// Returns whether visible messages (outside junk & trash) for `address`
    /// carry at least two distinct non-empty normalized `from_name` values.
    pub(crate) fn address_has_multiple_senders(&self, address: &str) -> Result<bool, AppError> {
        let sql = format!(
            "SELECT COUNT(*) >= 2 FROM (
                 SELECT DISTINCT {SENDER_NAME_KEY_SQL} AS k
                 {VISIBLE_MESSAGES}
                   AND {OUTSIDE_JUNK}
                   AND lower(m.from_address) = ?1
                   AND {SENDER_NAME_KEY_SQL} <> ''
                 LIMIT 2
             )"
        );
        Ok(self
            .db
            .prepare_cached(&sql)?
            .query_row([address], |row| row.get(0))?)
    }

    /// Inspects distinct sender names and active aggregation rules on `address`
    /// so the UI can decide whether to prompt for scope choice.
    pub(crate) fn inspect_contact_aggregation(
        &self,
        address: &str,
        is_relay_with_distinct_name: bool,
    ) -> Result<ContactSenderPreview, AppError> {
        let names_sql = format!(
            "SELECT {SENDER_NAME_KEY_SQL} AS k,
                    MAX(m.received_at || char(9) || trim(COALESCE(m.from_name, ''), ' ' || char(9, 10, 13))) AS newest
             {VISIBLE_MESSAGES}
               AND {OUTSIDE_JUNK}
               AND lower(m.from_address) = ?1
               AND {SENDER_NAME_KEY_SQL} <> ''
             GROUP BY k
             ORDER BY newest DESC
             LIMIT 50"
        );
        let mut stmt = self.db.prepare_cached(&names_sql)?;
        let rows: Vec<String> = stmt
            .query_map([address], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter_map(|value| value.split_once('\t').map(|(_, name)| name.to_owned()))
            .filter(|name| !name.is_empty())
            .collect();
        let distinct_sender_count = u32::try_from(rows.len()).unwrap_or(u32::MAX);
        let distinct_sender_names: Vec<String> = rows.into_iter().take(5).collect();

        let (has_address_rule, existing_sub_rule_count): (bool, u32) = self
            .db
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM contact_aggregations WHERE address = ?1 AND sender_name_key = '' AND exempt = 0),
                        (SELECT COUNT(*) FROM contact_aggregations WHERE address = ?1 AND sender_name_key <> '' AND exempt = 0)",
            )?
            .query_row([address], |row| {
                let count: i64 = row.get(1)?;
                Ok((row.get(0)?, u32::try_from(count).unwrap_or(u32::MAX)))
            })?;

        let is_shared_address = distinct_sender_count >= 2
            || existing_sub_rule_count > 0
            || is_relay_with_distinct_name;

        Ok(ContactSenderPreview {
            address: address.to_owned(),
            distinct_sender_names,
            distinct_sender_count,
            is_shared_address,
            existing_sub_rule_count,
            has_address_rule,
        })
    }

    /// Every rule with its effective display name and visible message count
    /// outside junk and trash (what the contact view lists), ordered by
    /// display name without regard to case.
    pub(crate) fn list_contact_aggregations(&self) -> Result<Vec<ContactAggregation>, AppError> {
        // Unary `+` removes STRICT TEXT affinity on `r.address` / `r.sender_name_key`
        // so SQLite seeks `messages_by_sender_scope` instead of scanning the full index.
        let vis_scope = super::messages::QueryTablePresence::load(&self.db)?
            .visible_messages("FROM messages m INDEXED BY messages_by_sender_scope");
        let scope_match = format!(
            "lower(m.from_address) = +r.address AND (r.sender_name_key = '' OR {SENDER_NAME_KEY_SQL} = +r.sender_name_key)"
        );
        let multi_sender_sql = format!(
            "(SELECT COUNT(*) >= 2 FROM (
                 SELECT DISTINCT {SENDER_NAME_KEY_SQL} AS k
                 {vis_scope}
                   AND {OUTSIDE_JUNK}
                   AND lower(m.from_address) = +r.address
                   AND {SENDER_NAME_KEY_SQL} <> ''
                 LIMIT 2
             ))"
        );
        let sql = format!(
            "SELECT r.address, r.sender_name_key, r.sender_name, r.custom_name, r.created_at,
                (SELECT COUNT(*) {vis_scope} AND {scope_match} AND {OUTSIDE_JUNK}),
                (SELECT m.from_name {vis_scope} AND {scope_match} AND {OUTSIDE_JUNK}
                    ORDER BY m.received_at DESC, m.id DESC LIMIT 1),
                (SELECT MAX(m.received_at) {vis_scope} AND {scope_match} AND {OUTSIDE_JUNK}),
                {multi_sender_sql}, r.group_by_subject, r.exempt
             FROM contact_aggregations r"
        );
        let mut statement = self.db.prepare_cached(&sql)?;
        let mut items = statement
            .query_map(params_from_iter(std::iter::empty::<i64>()), |row| {
                let address: String = row.get(0)?;
                let sender_name_key: String = row.get(1)?;
                let sender_name: Option<String> = row.get(2)?;
                let custom_name: Option<String> = row.get(3)?;
                let created_at: String = row.get(4)?;
                let count: i64 = row.get(5)?;
                let raw_name: Option<String> = row.get(6)?;
                let latest_received_at: Option<String> = row.get(7)?;
                let multi_sender_address: bool = row.get(8)?;
                let group_by_subject: bool = row.get(9)?;
                let exempt: bool = row.get(10)?;
                let newest_name = raw_name
                    .map(|name| name.trim().to_owned())
                    .filter(|name| !name.is_empty());
                let display_name = if let Some(custom) = &custom_name {
                    custom.clone()
                } else if !sender_name_key.is_empty() {
                    newest_name
                        .clone()
                        .or_else(|| sender_name.clone())
                        .unwrap_or_else(|| address.clone())
                } else if multi_sender_address {
                    address.clone()
                } else {
                    newest_name.clone().unwrap_or_else(|| address.clone())
                };
                Ok(ContactAggregation {
                    address,
                    name: newest_name,
                    sender_name,
                    custom_name,
                    display_name: Some(display_name),
                    multi_sender_address,
                    group_by_subject,
                    exempt,
                    message_count: u32::try_from(count).unwrap_or(u32::MAX),
                    latest_received_at,
                    created_at,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        items.sort_by_cached_key(|item| {
            (
                item.display_name
                    .as_deref()
                    .or(item.name.as_deref())
                    .unwrap_or(&item.address)
                    .to_lowercase(),
                item.address.clone(),
                item.sender_name
                    .as_deref()
                    .map(|name| name.to_ascii_lowercase())
                    .unwrap_or_default(),
            )
        });
        Ok(items)
    }

    /// Sets or clears priority/block/category/main-list flags for an already normalized
    /// sender address, returning the state before the write. Clearing every rule
    /// removes the row.
    #[cfg(test)]
    pub(crate) fn set_sender_rule(
        &mut self,
        address: &str,
        state: SenderRuleState,
    ) -> Result<SenderRuleState, AppError> {
        self.set_sender_rule_with_options(address, state, false)
    }

    pub(crate) fn set_sender_rule_with_options(
        &mut self,
        address: &str,
        mut state: SenderRuleState,
        clear_message_overrides: bool,
    ) -> Result<SenderRuleState, AppError> {
        if state.is_blocked {
            state.show_in_main_list = false;
        }
        if state
            .category_override
            .as_ref()
            .is_some_and(MailCategory::is_personal)
        {
            state.show_in_main_list = false;
        }
        let tx = self.db.transaction()?;
        if let Some(cat) = &state.category_override
            && !super::categories::category_exists(&tx, cat)?
        {
            return Err(AppError::validation("categoryOverride"));
        }
        let previous = tx
            .query_row(
                "SELECT is_priority, is_blocked, category_override, show_in_main_list
                 FROM sender_rules WHERE address = ?1",
                [address],
                |row| {
                    let raw_cat: Option<String> = row.get(2)?;
                    let category_override = match raw_cat {
                        Some(ref value) => match MailCategory::from_db_str(value) {
                            Some(cat) => Some(cat),
                            None => return Err(rusqlite::Error::InvalidQuery),
                        },
                        None => None,
                    };
                    Ok(SenderRuleState {
                        is_priority: row.get(0)?,
                        is_blocked: row.get(1)?,
                        category_override,
                        show_in_main_list: row.get(3)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default();
        if !state.is_priority
            && !state.is_blocked
            && state.category_override.is_none()
            && !state.show_in_main_list
        {
            tx.execute("DELETE FROM sender_rules WHERE address = ?1", [address])?;
        } else {
            tx.execute(
                "INSERT INTO sender_rules(address, is_priority, is_blocked, category_override, show_in_main_list, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(address) DO UPDATE SET
                    is_priority = excluded.is_priority,
                    is_blocked = excluded.is_blocked,
                    category_override = excluded.category_override,
                    show_in_main_list = excluded.show_in_main_list,
                    updated_at = excluded.updated_at",
                params![
                    address,
                    i64::from(state.is_priority),
                    i64::from(state.is_blocked),
                    state
                        .category_override
                        .as_ref()
                        .map(MailCategory::as_db_str),
                    i64::from(state.show_in_main_list),
                    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
                ],
            )?;
        }
        if clear_message_overrides {
            super::categories::clear_manual_overrides_for_sender_in_tx(&tx, address)?;
        }
        tx.commit()?;
        Ok(previous)
    }

    /// Every configured sender rule with the newest visible sender name and
    /// message count outside junk and trash, newest updated first.
    pub(crate) fn list_sender_rules(&self) -> Result<Vec<SenderRule>, AppError> {
        let vis_sender = super::messages::QueryTablePresence::load(&self.db)?
            .visible_messages("FROM messages m INDEXED BY messages_by_sender");
        let sql = format!(
            "SELECT r.address, r.is_priority, r.is_blocked, r.category_override, r.show_in_main_list, r.updated_at,
                (SELECT COUNT(*) {vis_sender} AND lower(m.from_address) = +r.address AND {OUTSIDE_JUNK}),
                (SELECT m.from_name {vis_sender} AND lower(m.from_address) = +r.address AND {OUTSIDE_JUNK}
                    ORDER BY m.received_at DESC, m.id DESC LIMIT 1),
                (SELECT MAX(m.received_at) {vis_sender} AND lower(m.from_address) = +r.address AND {OUTSIDE_JUNK}),
                (SELECT m.detected_category {vis_sender} AND lower(m.from_address) = +r.address AND {OUTSIDE_JUNK}
                    ORDER BY m.received_at DESC, m.id DESC LIMIT 1)
             FROM sender_rules r
             ORDER BY r.updated_at DESC, r.address ASC"
        );
        let mut statement = self.db.prepare_cached(&sql)?;
        let items = statement
            .query_map([], |row| {
                let address: String = row.get(0)?;
                let raw_override: Option<String> = row.get(3)?;
                let category_override = match raw_override {
                    Some(ref value) => match MailCategory::from_db_str(value) {
                        Some(cat) => Some(cat),
                        None => return Err(rusqlite::Error::InvalidQuery),
                    },
                    None => None,
                };
                let count: i64 = row.get(6)?;
                let name: Option<String> = row.get(7)?;
                let detected_category = row
                    .get::<_, Option<String>>(9)?
                    .as_deref()
                    .and_then(MailCategory::from_db_str)
                    .unwrap_or_else(|| crate::mail::category::classify_sender_hint(&address));
                Ok(SenderRule {
                    address,
                    name: name
                        .map(|name| name.trim().to_owned())
                        .filter(|name| !name.is_empty()),
                    is_priority: row.get(1)?,
                    is_blocked: row.get(2)?,
                    category_override,
                    detected_category,
                    show_in_main_list: row.get(4)?,
                    message_count: u32::try_from(count).unwrap_or(u32::MAX),
                    latest_received_at: row.get(8)?,
                    updated_at: row.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(items)
    }

    /// Looks up rule states for a bounded batch of sender addresses (ASCII-lowercased
    /// keys). Addresses without a rule row are omitted.
    pub(crate) fn sender_rules_for_addresses(
        &self,
        addresses: &[String],
    ) -> Result<HashMap<String, SenderRuleState>, AppError> {
        if addresses.is_empty() {
            return Ok(HashMap::new());
        }
        let mut normalized: Vec<String> = addresses
            .iter()
            .map(|address| address.trim().to_ascii_lowercase())
            .filter(|address| !address.is_empty())
            .collect();
        if normalized.is_empty() {
            return Ok(HashMap::new());
        }
        normalized.sort();
        normalized.dedup();
        let mut statement = self.db.prepare(
            "SELECT address, is_priority, is_blocked, category_override, show_in_main_list
             FROM sender_rules
             WHERE address IN (SELECT value FROM json_each(?1))",
        )?;
        let rows = statement
            .query_map([keys(&normalized)?], |row| {
                let raw_cat: Option<String> = row.get(3)?;
                let category_override = match raw_cat {
                    Some(ref value) => match MailCategory::from_db_str(value) {
                        Some(cat) => Some(cat),
                        None => return Err(rusqlite::Error::InvalidQuery),
                    },
                    None => None,
                };
                Ok((
                    row.get::<_, String>(0)?,
                    SenderRuleState {
                        is_priority: row.get(1)?,
                        is_blocked: row.get(2)?,
                        category_override,
                        show_in_main_list: row.get(4)?,
                    },
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows.into_iter().collect())
    }

    /// Lowercased addresses that may match a suggestion query: senders, and
    /// recipients of sent mail (sent-role rows and accepted local copies),
    /// whose address or display name passes `filter`. A superset checked on
    /// raw rows of any folder; visibility and the exact match come later.
    pub(crate) fn contact_candidates(
        &self,
        filter: &CandidateFilter,
        account_ids: Option<&[String]>,
    ) -> Result<Vec<String>, AppError> {
        let address = "json_extract(j.value, '$.address')";
        let name = "json_extract(j.value, '$.name')";
        // Omit the account predicate when `account_ids` is `None` so `p` executes
        // as a pure `USING COVERING INDEX messages_by_sender_name` scan without
        // touching the `messages` table heap, and drive `u` via `messages_by_folder`.
        let (p_acct, u_acct, o_acct) = if account_ids.is_some() {
            (
                " WHERE account_id IN (SELECT value FROM json_each(?6))",
                " AND m.account_id IN (SELECT value FROM json_each(?6))",
                " AND o.account_id IN (SELECT value FROM json_each(?6))",
            )
        } else {
            ("", "", "")
        };
        let sql = format!(
            "WITH p AS MATERIALIZED (SELECT DISTINCT from_address AS address, from_name AS name
                                       FROM messages{p_acct}),
                  u AS MATERIALIZED (SELECT DISTINCT m.to_addresses AS to_list, m.cc_addresses AS cc_list
                                       FROM folders f
                                       CROSS JOIN messages m INDEXED BY messages_by_folder ON m.folder_id = f.id
                                      WHERE f.role = 'sent' AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions){u_acct}),
                  t AS (SELECT to_list AS list FROM u UNION SELECT cc_list FROM u)
             SELECT lower(p.address) FROM p WHERE p.address <> '' AND ({})
             UNION
             SELECT lower({address}) FROM t, json_each(t.list) j WHERE ({})
             UNION
             SELECT lower(j.value) FROM outbox o, json_each(o.envelope, '$.recipients') j
              WHERE o.state = 'accepted' AND {EXPLICIT_RECIPIENT}{o_acct} AND ({})",
            filter.sql("p.address", Some("p.name")),
            filter.sql(address, Some(name)),
            filter.sql("j.value", None),
        );
        let mut statement = self.db.prepare_cached(&sql)?;
        let mut params_vec: Vec<Option<String>> = filter.params().into_iter().map(Some).collect();
        if let Some(ids) = account_ids {
            params_vec.push(Some(keys(ids)?));
        }
        let bound_count = statement.parameter_count();
        let rows = statement
            .query_map(params_from_iter(&params_vec[..bound_count]), |row| {
                row.get::<_, Option<String>>(0)
            })?
            .filter_map(Result::transpose)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows
            .into_iter()
            .filter(|address| !address.is_empty())
            .collect())
    }

    /// Received mail from each of `addresses` (lowercased): visible mail
    /// outside junk and trash, what the contact view counts. Served by
    /// `messages_by_sender`.
    pub(crate) fn contact_received(
        &self,
        addresses: &[String],
        account_ids: Option<&[String]>,
    ) -> Result<Vec<(String, ContactStats)>, AppError> {
        if addresses.is_empty() {
            return Ok(vec![]);
        }
        let vis_sender = super::messages::QueryTablePresence::load(&self.db)?
            .visible_messages("FROM messages m INDEXED BY messages_by_sender");
        let sql = format!(
            "SELECT lower(m.from_address), COUNT(*), MAX(m.received_at), {}
             {vis_sender} AND {OUTSIDE_JUNK}
               AND lower(m.from_address) IN (SELECT value FROM json_each(?1))
               AND (?2 IS NULL OR m.account_id IN (SELECT value FROM json_each(?2)))
             GROUP BY lower(m.from_address)",
            newest_name("m.received_at", "m.from_name"),
        );
        Ok(self
            .db
            .prepare_cached(&sql)?
            .query_map(
                params![keys(addresses)?, account_ids.map(keys).transpose()?],
                stats,
            )?
            .collect::<Result<Vec<_>, _>>()?)
    }

    /// Mail of the unified Sent view addressed to each of `addresses`
    /// (lowercased): To and Cc of sent-role rows, the SMTP recipients (Bcc
    /// included) of local Sent copies. A recipient listed twice on one
    /// message counts once.
    pub(crate) fn contact_sent(
        &self,
        addresses: &[String],
        account_ids: Option<&[String]>,
    ) -> Result<Vec<(String, ContactStats)>, AppError> {
        if addresses.is_empty() {
            return Ok(vec![]);
        }
        let vis_folder = super::messages::QueryTablePresence::load(&self.db)?
            .visible_messages("FROM messages m INDEXED BY messages_by_folder");
        let sql = format!(
            "WITH k AS (SELECT value AS address FROM json_each(?1)),
                  s AS MATERIALIZED (SELECT m.id, m.received_at, m.to_addresses, m.cc_addresses
                        {vis_folder} AND {SENT}
                          AND (?2 IS NULL OR m.account_id IN (SELECT value FROM json_each(?2)))),
                  l AS MATERIALIZED (SELECT o.id, o.accepted_at, o.envelope {LOCAL_COPIES}
                          AND (?2 IS NULL OR o.account_id IN (SELECT value FROM json_each(?2)))),
                  r(message, address, name, at) AS (
                    SELECT s.id, lower(json_extract(j.value, '$.address')),
                           json_extract(j.value, '$.name'), s.received_at
                      FROM s, json_each(s.to_addresses) j
                    UNION ALL
                    SELECT s.id, lower(json_extract(j.value, '$.address')),
                           json_extract(j.value, '$.name'), s.received_at
                      FROM s, json_each(s.cc_addresses) j
                    UNION ALL
                    SELECT 'local-sent:' || l.id, lower(j.value), NULL, l.accepted_at
                      FROM l, json_each(l.envelope, '$.recipients') j WHERE {EXPLICIT_RECIPIENT})
             SELECT r.address, COUNT(DISTINCT r.message), MAX(r.at), {}
               FROM r WHERE r.address IN (SELECT address FROM k)
              GROUP BY r.address",
            newest_name("r.at", "r.name"),
        );
        Ok(self
            .db
            .prepare_cached(&sql)?
            .query_map(
                params![keys(addresses)?, account_ids.map(keys).transpose()?],
                stats,
            )?
            .collect::<Result<Vec<_>, _>>()?)
    }

    /// Aggregates sent-mail stats across all visible Sent recipients (and
    /// accepted local Sent copies) in a single pass without requiring a
    /// pre-materialized candidate address list.
    pub(crate) fn contact_all_sent(
        &self,
        account_ids: Option<&[String]>,
    ) -> Result<Vec<(String, ContactStats)>, AppError> {
        let vis_folder = super::messages::QueryTablePresence::load(&self.db)?
            .visible_messages("FROM messages m INDEXED BY messages_by_folder");
        let sql = format!(
            "WITH s AS MATERIALIZED (SELECT m.id, m.received_at, m.to_addresses, m.cc_addresses
                        {vis_folder} AND {SENT}
                          AND (?1 IS NULL OR m.account_id IN (SELECT value FROM json_each(?1)))),
                  l AS MATERIALIZED (SELECT o.id, o.accepted_at, o.envelope {LOCAL_COPIES}
                          AND (?1 IS NULL OR o.account_id IN (SELECT value FROM json_each(?1)))),
                  r(message, address, name, at) AS (
                    SELECT s.id, lower(json_extract(j.value, '$.address')),
                           json_extract(j.value, '$.name'), s.received_at
                      FROM s, json_each(s.to_addresses) j
                    UNION ALL
                    SELECT s.id, lower(json_extract(j.value, '$.address')),
                           json_extract(j.value, '$.name'), s.received_at
                      FROM s, json_each(s.cc_addresses) j
                    UNION ALL
                    SELECT 'local-sent:' || l.id, lower(j.value), NULL, l.accepted_at
                      FROM l, json_each(l.envelope, '$.recipients') j WHERE {EXPLICIT_RECIPIENT})
             SELECT r.address, COUNT(DISTINCT r.message), MAX(r.at), {}
               FROM r
              WHERE r.address IS NOT NULL AND r.address <> ''
              GROUP BY r.address",
            newest_name("r.at", "r.name"),
        );
        Ok(self
            .db
            .prepare_cached(&sql)?
            .query_map(params![account_ids.map(keys).transpose()?], stats)?
            .collect::<Result<Vec<_>, _>>()?)
    }

    /// Aggregates received-mail stats across all visible non-junk, non-trash
    /// senders directly via `messages_by_sender` without a `json_each` filter.
    pub(crate) fn contact_all_received(
        &self,
        account_ids: Option<&[String]>,
    ) -> Result<Vec<(String, ContactStats)>, AppError> {
        let vis_sender = super::messages::QueryTablePresence::load(&self.db)?
            .visible_messages("FROM messages m INDEXED BY messages_by_sender");
        let sql = format!(
            "SELECT lower(m.from_address), COUNT(*), MAX(m.received_at), {}
             {vis_sender} AND {OUTSIDE_JUNK}
               AND m.from_address <> ''
               AND (?1 IS NULL OR m.account_id IN (SELECT value FROM json_each(?1)))
             GROUP BY lower(m.from_address)",
            newest_name("m.received_at", "m.from_name"),
        );
        Ok(self
            .db
            .prepare_cached(&sql)?
            .query_map(params![account_ids.map(keys).transpose()?], stats)?
            .collect::<Result<Vec<_>, _>>()?)
    }
}

fn keys(addresses: &[String]) -> Result<String, AppError> {
    serde_json::to_string(addresses).map_err(|_| AppError::new(crate::ErrorCode::Internal))
}
