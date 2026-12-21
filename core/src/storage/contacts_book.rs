//! Persistent local-first address book storage: saved contacts, multi-email
//! bindings, contact groups, suggestion suppressions, and vCard batch upsert.

use std::collections::{HashMap, HashSet};

use chrono::{SecondsFormat, Utc};
use rusqlite::{OptionalExtension, params};
use uuid::Uuid;

use super::Storage;
use crate::{
    AppError, ErrorCode,
    contacts::{
        Contact, ContactEmail, ContactGroup, ContactSource, LOCAL_DEFAULT_BOOK_ID,
        VcardImportResult, vcard::ParsedVcard,
    },
};

pub(crate) struct ValidatedContactUpsert {
    pub id: Option<String>,
    pub book_id: String,
    pub display_name: String,
    pub emails: Vec<ContactEmail>,
    pub company: String,
    pub title: String,
    pub phone: String,
    pub notes: String,
    pub is_starred: bool,
    pub source: ContactSource,
    pub group_ids: Vec<String>,
}

pub(crate) struct ValidatedGroupUpsert {
    pub id: Option<String>,
    pub book_id: String,
    pub name: String,
    pub member_contact_ids: Option<Vec<String>>,
}

pub(crate) struct ValidatedMergeContacts {
    pub target_id: String,
    pub source_ids: Vec<String>,
    pub display_name: String,
    pub primary_address: Option<String>,
    pub company: String,
    pub title: String,
    pub phone: String,
    pub notes: String,
    pub is_starred: bool,
}

impl Storage {
    /// Lists all saved contacts across all address books, ordered starred first
    /// then case-insensitively by display name.
    pub(crate) fn list_contacts(&self) -> Result<Vec<Contact>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT id, book_id, display_name, company, title, phone, notes,
                    is_starred, source, created_at, updated_at
             FROM contacts
             ORDER BY is_starred DESC, display_name COLLATE NOCASE ASC, id ASC",
        )?;
        let mut contacts: Vec<Contact> = stmt
            .query_map([], |row| {
                let raw_source: String = row.get(8)?;
                let source =
                    ContactSource::from_db_str(&raw_source).unwrap_or(ContactSource::Manual);
                Ok(Contact {
                    id: row.get(0)?,
                    book_id: row.get(1)?,
                    display_name: row.get(2)?,
                    emails: Vec::new(),
                    company: row.get(3)?,
                    title: row.get(4)?,
                    phone: row.get(5)?,
                    notes: row.get(6)?,
                    is_starred: row.get::<_, i64>(7)? != 0,
                    source,
                    group_ids: Vec::new(),
                    created_at: row.get(9)?,
                    updated_at: row.get(10)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        if contacts.is_empty() {
            return Ok(contacts);
        }

        let mut email_map: HashMap<String, Vec<ContactEmail>> = HashMap::new();
        {
            let mut estmt = self.db.prepare(
                "SELECT contact_id, address, label, is_primary
                 FROM contact_emails
                 ORDER BY is_primary DESC, position ASC, address ASC",
            )?;
            let rows = estmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    ContactEmail {
                        address: row.get(1)?,
                        label: row.get(2)?,
                        is_primary: row.get::<_, i64>(3)? != 0,
                    },
                ))
            })?;
            for row in rows {
                let (contact_id, email) = row?;
                email_map.entry(contact_id).or_default().push(email);
            }
        }

        let mut group_map: HashMap<String, Vec<String>> = HashMap::new();
        {
            let mut gstmt = self.db.prepare(
                "SELECT m.contact_id, m.group_id
                 FROM contact_group_members m
                 JOIN contact_groups g ON g.id = m.group_id
                 ORDER BY g.sort_order ASC, g.name COLLATE NOCASE ASC, g.id ASC",
            )?;
            let rows = gstmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (contact_id, group_id) = row?;
                group_map.entry(contact_id).or_default().push(group_id);
            }
        }

        for contact in &mut contacts {
            if let Some(emails) = email_map.remove(&contact.id) {
                contact.emails = emails;
            }
            if let Some(group_ids) = group_map.remove(&contact.id) {
                contact.group_ids = group_ids;
            }
        }
        Ok(contacts)
    }

    pub(crate) fn get_contact(&self, id: &str) -> Result<Option<Contact>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT id, book_id, display_name, company, title, phone, notes,
                    is_starred, source, created_at, updated_at
             FROM contacts WHERE id = ?1",
        )?;
        let Some(mut contact) = stmt
            .query_row([id], |row| {
                let raw_source: String = row.get(8)?;
                let source =
                    ContactSource::from_db_str(&raw_source).unwrap_or(ContactSource::Manual);
                Ok(Contact {
                    id: row.get(0)?,
                    book_id: row.get(1)?,
                    display_name: row.get(2)?,
                    emails: Vec::new(),
                    company: row.get(3)?,
                    title: row.get(4)?,
                    phone: row.get(5)?,
                    notes: row.get(6)?,
                    is_starred: row.get::<_, i64>(7)? != 0,
                    source,
                    group_ids: Vec::new(),
                    created_at: row.get(9)?,
                    updated_at: row.get(10)?,
                })
            })
            .optional()?
        else {
            return Ok(None);
        };

        let mut estmt = self.db.prepare(
            "SELECT address, label, is_primary
             FROM contact_emails
             WHERE contact_id = ?1
             ORDER BY is_primary DESC, position ASC, address ASC",
        )?;
        contact.emails = estmt
            .query_map([id], |row| {
                Ok(ContactEmail {
                    address: row.get(0)?,
                    label: row.get(1)?,
                    is_primary: row.get::<_, i64>(2)? != 0,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut gstmt = self.db.prepare(
            "SELECT m.group_id
             FROM contact_group_members m
             JOIN contact_groups g ON g.id = m.group_id
             WHERE m.contact_id = ?1
             ORDER BY g.sort_order ASC, g.name COLLATE NOCASE ASC, g.id ASC",
        )?;
        contact.group_ids = gstmt
            .query_map([id], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Some(contact))
    }

    pub(crate) fn upsert_contact(
        &mut self,
        input: ValidatedContactUpsert,
    ) -> Result<Contact, AppError> {
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        let tx = self.db.transaction()?;

        let (contact_id, book_id) = match input.id {
            Some(ref existing_id) => {
                let row: Option<(String, i64)> = tx
                    .query_row(
                        "SELECT c.book_id, b.read_only
                         FROM contacts c
                         JOIN address_books b ON b.id = c.book_id
                         WHERE c.id = ?1",
                        [existing_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((book_id, read_only)) = row else {
                    return Err(AppError::new(ErrorCode::NotFound));
                };
                if read_only != 0 {
                    return Err(AppError::validation("bookId"));
                }
                (existing_id.clone(), book_id)
            }
            None => {
                let read_only: Option<i64> = tx
                    .query_row(
                        "SELECT read_only FROM address_books WHERE id = ?1",
                        [&input.book_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if read_only != Some(0) {
                    return Err(AppError::validation("bookId"));
                }
                (Uuid::new_v4().to_string(), input.book_id)
            }
        };

        // Check email ownership conflicts inside the same address book.
        for email in &input.emails {
            let owner: Option<String> = tx
                .query_row(
                    "SELECT contact_id FROM contact_emails WHERE book_id = ?1 AND address = ?2",
                    params![&book_id, &email.address],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(owner_id) = owner
                && owner_id != contact_id
            {
                return Err(AppError::new(ErrorCode::Conflict));
            }
        }

        // Verify requested group_ids belong to the same book.
        let mut valid_groups = Vec::new();
        for gid in &input.group_ids {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM contact_groups WHERE id = ?1 AND book_id = ?2)",
                params![gid, &book_id],
                |r| r.get(0),
            )?;
            if !exists {
                return Err(AppError::validation("groupIds"));
            }
            if !valid_groups.contains(gid) {
                valid_groups.push(gid.clone());
            }
        }

        if input.id.is_some() {
            tx.execute(
                "UPDATE contacts
                 SET display_name = ?2,
                     company = ?3,
                     title = ?4,
                     phone = ?5,
                     notes = ?6,
                     is_starred = ?7,
                     updated_at = ?8
                 WHERE id = ?1",
                params![
                    &contact_id,
                    &input.display_name,
                    &input.company,
                    &input.title,
                    &input.phone,
                    &input.notes,
                    i64::from(input.is_starred),
                    &now,
                ],
            )?;
            tx.execute(
                "DELETE FROM contact_emails WHERE contact_id = ?1",
                [&contact_id],
            )?;
            tx.execute(
                "DELETE FROM contact_group_members WHERE contact_id = ?1",
                [&contact_id],
            )?;
        } else {
            tx.execute(
                "INSERT INTO contacts(
                    id, book_id, uid, display_name, company, title, phone, notes,
                    is_starred, source, created_at, updated_at
                 ) VALUES (?1, ?2, ?1, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                params![
                    &contact_id,
                    &book_id,
                    &input.display_name,
                    &input.company,
                    &input.title,
                    &input.phone,
                    &input.notes,
                    i64::from(input.is_starred),
                    input.source.as_db_str(),
                    &now,
                ],
            )?;
        }

        for (pos, email) in input.emails.iter().enumerate() {
            tx.execute(
                "INSERT INTO contact_emails(contact_id, book_id, address, label, is_primary, position)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    &contact_id,
                    &book_id,
                    &email.address,
                    &email.label,
                    i64::from(email.is_primary),
                    pos as i64,
                ],
            )?;
            // Explicitly saving an address lifts any prior suggestion suppression.
            tx.execute(
                "DELETE FROM contact_suggestion_suppressions WHERE address = ?1",
                [&email.address],
            )?;
        }

        for gid in &valid_groups {
            tx.execute(
                "INSERT INTO contact_group_members(group_id, contact_id, book_id, added_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![gid, &contact_id, &book_id, &now],
            )?;
        }

        tx.commit()?;
        self.get_contact(&contact_id)?
            .ok_or_else(|| AppError::new(ErrorCode::Internal))
    }

    pub(crate) fn delete_contact(&mut self, id: &str) -> Result<bool, AppError> {
        let tx = self.db.transaction()?;
        let row: Option<i64> = tx
            .query_row(
                "SELECT b.read_only FROM contacts c
                 JOIN address_books b ON b.id = c.book_id
                 WHERE c.id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(read_only) = row else {
            return Ok(false);
        };
        if read_only != 0 {
            return Err(AppError::validation("bookId"));
        }
        let changed = tx.execute("DELETE FROM contacts WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(changed > 0)
    }

    pub(crate) fn list_contact_groups(&self) -> Result<Vec<ContactGroup>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT id, book_id, name, sort_order, created_at, updated_at
             FROM contact_groups
             ORDER BY sort_order ASC, name COLLATE NOCASE ASC, id ASC",
        )?;
        let mut groups: Vec<ContactGroup> = stmt
            .query_map([], |row| {
                Ok(ContactGroup {
                    id: row.get(0)?,
                    book_id: row.get(1)?,
                    name: row.get(2)?,
                    sort_order: row.get(3)?,
                    member_count: 0,
                    member_contact_ids: Vec::new(),
                    created_at: row.get(4)?,
                    updated_at: row.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        if groups.is_empty() {
            return Ok(groups);
        }

        let mut member_map: HashMap<String, Vec<String>> = HashMap::new();
        {
            let mut mstmt = self.db.prepare(
                "SELECT m.group_id, m.contact_id
                 FROM contact_group_members m
                 JOIN contacts c ON c.id = m.contact_id
                 ORDER BY c.is_starred DESC, c.display_name COLLATE NOCASE ASC, c.id ASC",
            )?;
            let rows = mstmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (gid, cid) = row?;
                member_map.entry(gid).or_default().push(cid);
            }
        }

        for group in &mut groups {
            if let Some(members) = member_map.remove(&group.id) {
                group.member_count = u32::try_from(members.len()).unwrap_or(u32::MAX);
                group.member_contact_ids = members;
            }
        }
        Ok(groups)
    }

    pub(crate) fn upsert_contact_group(
        &mut self,
        input: ValidatedGroupUpsert,
    ) -> Result<(ContactGroup, Vec<String>), AppError> {
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        let tx = self.db.transaction()?;

        let (group_id, book_id) = match input.id {
            Some(ref existing_id) => {
                let row: Option<(String, i64)> = tx
                    .query_row(
                        "SELECT g.book_id, b.read_only
                         FROM contact_groups g
                         JOIN address_books b ON b.id = g.book_id
                         WHERE g.id = ?1",
                        [existing_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((book_id, read_only)) = row else {
                    return Err(AppError::new(ErrorCode::NotFound));
                };
                if read_only != 0 {
                    return Err(AppError::validation("bookId"));
                }
                (existing_id.clone(), book_id)
            }
            None => {
                let read_only: Option<i64> = tx
                    .query_row(
                        "SELECT read_only FROM address_books WHERE id = ?1",
                        [&input.book_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(read_only) = read_only else {
                    return Err(AppError::new(ErrorCode::NotFound));
                };
                if read_only != 0 {
                    return Err(AppError::validation("bookId"));
                }
                (Uuid::new_v4().to_string(), input.book_id)
            }
        };

        // Case-insensitive Unicode name uniqueness per address book.
        let wanted_lower = input.name.to_lowercase();
        {
            let mut stmt =
                tx.prepare("SELECT id, name FROM contact_groups WHERE book_id = ?1 AND id <> ?2")?;
            let conflict = stmt
                .query_map(params![&book_id, &group_id], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .any(|(_, existing_name)| existing_name.to_lowercase() == wanted_lower);
            if conflict {
                return Err(AppError::new(ErrorCode::Conflict));
            }
        }

        if input.id.is_some() {
            tx.execute(
                "UPDATE contact_groups SET name = ?2, updated_at = ?3 WHERE id = ?1",
                params![&group_id, &input.name, &now],
            )?;
        } else {
            let next_order: i32 = tx.query_row(
                "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM contact_groups WHERE book_id = ?1",
                [&book_id],
                |r| r.get(0),
            )?;
            tx.execute(
                "INSERT INTO contact_groups(id, book_id, name, sort_order, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                params![&group_id, &book_id, &input.name, next_order, &now],
            )?;
        }

        let mut affected_contacts: HashSet<String> = HashSet::new();
        if let Some(member_ids) = input.member_contact_ids {
            let prev_members: Vec<String> = {
                let mut stmt =
                    tx.prepare("SELECT contact_id FROM contact_group_members WHERE group_id = ?1")?;
                stmt.query_map([&group_id], |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()?
            };
            let prev_set: HashSet<String> = prev_members.into_iter().collect();

            let mut next_set: HashSet<String> = HashSet::new();
            let mut next_list: Vec<String> = Vec::new();
            for cid in member_ids {
                if !next_set.insert(cid.clone()) {
                    continue;
                }
                let exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM contacts WHERE id = ?1 AND book_id = ?2)",
                    params![&cid, &book_id],
                    |r| r.get(0),
                )?;
                if !exists {
                    return Err(AppError::validation("memberContactIds"));
                }
                next_list.push(cid);
            }

            for changed in prev_set.symmetric_difference(&next_set) {
                affected_contacts.insert(changed.clone());
            }

            tx.execute(
                "DELETE FROM contact_group_members WHERE group_id = ?1",
                [&group_id],
            )?;
            for cid in &next_list {
                tx.execute(
                    "INSERT INTO contact_group_members(group_id, contact_id, book_id, added_at)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![&group_id, cid, &book_id, &now],
                )?;
            }
        }

        tx.commit()?;
        let group = self
            .list_contact_groups()?
            .into_iter()
            .find(|g| g.id == group_id)
            .ok_or_else(|| AppError::new(ErrorCode::Internal))?;
        let mut affected: Vec<String> = affected_contacts.into_iter().collect();
        affected.sort();
        Ok((group, affected))
    }

    pub(crate) fn delete_contact_group(
        &mut self,
        id: &str,
    ) -> Result<(bool, Vec<String>), AppError> {
        let tx = self.db.transaction()?;
        let read_only: Option<i64> = tx
            .query_row(
                "SELECT b.read_only FROM contact_groups g
                 JOIN address_books b ON b.id = g.book_id
                 WHERE g.id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(read_only) = read_only else {
            return Ok((false, Vec::new()));
        };
        if read_only != 0 {
            return Err(AppError::validation("bookId"));
        }
        let affected: Vec<String> = {
            let mut stmt =
                tx.prepare("SELECT contact_id FROM contact_group_members WHERE group_id = ?1")?;
            stmt.query_map([id], |r| r.get(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        let changed = tx.execute("DELETE FROM contact_groups WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok((changed > 0, affected))
    }

    pub(crate) fn saved_contact_addresses(&self) -> Result<HashSet<String>, AppError> {
        let mut stmt = self
            .db
            .prepare("SELECT DISTINCT address FROM contact_emails")?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<HashSet<_>, _>>()?;
        Ok(rows)
    }

    pub(crate) fn blocked_sender_addresses(&self) -> Result<HashSet<String>, AppError> {
        let mut stmt = self
            .db
            .prepare("SELECT address FROM sender_rules WHERE is_blocked = 1")?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<HashSet<_>, _>>()?;
        Ok(rows)
    }

    pub(crate) fn list_suppressed_suggestions(&self) -> Result<Vec<String>, AppError> {
        let mut stmt = self.db.prepare(
            "SELECT address FROM contact_suggestion_suppressions ORDER BY created_at DESC, address ASC",
        )?;
        Ok(stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub(crate) fn suppressed_suggestion_set(&self) -> Result<HashSet<String>, AppError> {
        let mut stmt = self
            .db
            .prepare("SELECT address FROM contact_suggestion_suppressions")?;
        Ok(stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<HashSet<_>, _>>()?)
    }

    pub(crate) fn set_suggestion_suppression(
        &mut self,
        address: &str,
        suppressed: bool,
    ) -> Result<(), AppError> {
        if suppressed {
            let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
            self.db.execute(
                "INSERT INTO contact_suggestion_suppressions(address, created_at)
                 VALUES (?1, ?2)
                 ON CONFLICT(address) DO NOTHING",
                params![address, now],
            )?;
        } else {
            self.db.execute(
                "DELETE FROM contact_suggestion_suppressions WHERE address = ?1",
                [address],
            )?;
        }
        Ok(())
    }

    pub(crate) fn export_contact_vcard_extras(
        &self,
        contact_ids: &[String],
    ) -> Result<HashMap<String, Vec<String>>, AppError> {
        let mut out = HashMap::new();
        if contact_ids.is_empty() {
            return Ok(out);
        }
        let ids_json =
            serde_json::to_string(contact_ids).map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut stmt = self.db.prepare(
            "SELECT id, vcard_extra FROM contacts
             WHERE vcard_extra IS NOT NULL
               AND id IN (SELECT value FROM json_each(?1))",
        )?;
        let rows = stmt.query_map([ids_json], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (id, raw) = row?;
            if let Ok(lines) = serde_json::from_str::<Vec<String>>(&raw)
                && !lines.is_empty()
            {
                out.insert(id, lines);
            }
        }
        Ok(out)
    }

    /// Imports parsed vCard entries into `local-default`, merging by existing email
    /// address or creating new contacts and groups. Returns summary plus touched
    /// contact IDs and newly created group IDs for E2EE dirty notifications.
    pub(crate) fn import_parsed_vcards(
        &mut self,
        cards: Vec<ParsedVcard>,
        initial_skipped: u32,
    ) -> Result<(VcardImportResult, Vec<String>, Vec<String>), AppError> {
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        let tx = self.db.transaction()?;
        let book_id = LOCAL_DEFAULT_BOOK_ID;

        let mut group_by_lower: HashMap<String, String> = {
            let mut stmt = tx.prepare("SELECT id, name FROM contact_groups WHERE book_id = ?1")?;
            let rows = stmt.query_map([book_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            let mut map = HashMap::new();
            for row in rows {
                let (id, name) = row?;
                map.insert(name.to_lowercase(), id);
            }
            map
        };
        let mut next_group_order: i32 = tx.query_row(
            "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM contact_groups WHERE book_id = ?1",
            [book_id],
            |r| r.get(0),
        )?;

        let mut result = VcardImportResult {
            imported: 0,
            updated: 0,
            skipped: initial_skipped,
        };
        let mut touched_contacts: HashSet<String> = HashSet::new();
        let mut created_groups: Vec<String> = Vec::new();

        for card in cards {
            if card.emails.is_empty() {
                result.skipped = result.skipped.saturating_add(1);
                continue;
            }

            // Ensure categories exist as groups.
            let mut card_group_ids: Vec<String> = Vec::new();
            for cat_name in &card.categories {
                let key = cat_name.to_lowercase();
                let gid = if let Some(existing) = group_by_lower.get(&key) {
                    existing.clone()
                } else {
                    let new_gid = Uuid::new_v4().to_string();
                    tx.execute(
                        "INSERT INTO contact_groups(id, book_id, name, sort_order, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                        params![&new_gid, book_id, cat_name, next_group_order, &now],
                    )?;
                    next_group_order += 1;
                    group_by_lower.insert(key, new_gid.clone());
                    created_groups.push(new_gid.clone());
                    new_gid
                };
                if !card_group_ids.contains(&gid) {
                    card_group_ids.push(gid);
                }
            }

            // Find if any email already belongs to an existing contact in this book.
            let mut existing_contact_id: Option<String> = None;
            for email in &card.emails {
                if let Some(cid) = tx
                    .query_row(
                        "SELECT contact_id FROM contact_emails WHERE book_id = ?1 AND address = ?2",
                        params![book_id, &email.address],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?
                {
                    existing_contact_id = Some(cid);
                    break;
                }
            }

            let extra_json = if card.extra_lines.is_empty() {
                None
            } else {
                serde_json::to_string(&card.extra_lines).ok()
            };

            if let Some(cid) = existing_contact_id {
                // Merge missing fields & new unowned emails into the existing contact.
                let (cur_company, cur_title, cur_phone, cur_notes, cur_extra): (
                    String,
                    String,
                    String,
                    String,
                    Option<String>,
                ) = tx.query_row(
                    "SELECT company, title, phone, notes, vcard_extra FROM contacts WHERE id = ?1",
                    [&cid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )?;
                let next_company = if cur_company.is_empty() {
                    &card.company
                } else {
                    &cur_company
                };
                let next_title = if cur_title.is_empty() {
                    &card.title
                } else {
                    &cur_title
                };
                let next_phone = if cur_phone.is_empty() {
                    &card.phone
                } else {
                    &cur_phone
                };
                let next_notes = if cur_notes.is_empty() {
                    &card.notes
                } else {
                    &cur_notes
                };
                let next_extra = cur_extra.as_deref().or(extra_json.as_deref());

                tx.execute(
                    "UPDATE contacts
                     SET company = ?2, title = ?3, phone = ?4, notes = ?5,
                         is_starred = CASE WHEN ?6 <> 0 THEN 1 ELSE is_starred END,
                         vcard_extra = ?7, updated_at = ?8
                     WHERE id = ?1",
                    params![
                        &cid,
                        next_company,
                        next_title,
                        next_phone,
                        next_notes,
                        i64::from(card.is_starred),
                        next_extra,
                        &now
                    ],
                )?;

                let mut email_count: usize = tx.query_row(
                    "SELECT COUNT(*) FROM contact_emails WHERE contact_id = ?1",
                    [&cid],
                    |r| r.get::<_, i64>(0),
                )? as usize;
                let mut next_pos: i64 = tx.query_row(
                    "SELECT COALESCE(MAX(position) + 1, 0) FROM contact_emails WHERE contact_id = ?1",
                    [&cid],
                    |r| r.get(0),
                )?;
                for email in &card.emails {
                    let owned: bool = tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM contact_emails WHERE book_id = ?1 AND address = ?2)",
                        params![book_id, &email.address],
                        |r| r.get(0),
                    )?;
                    if !owned && email_count < crate::contacts::MAX_CONTACT_EMAILS {
                        tx.execute(
                            "INSERT INTO contact_emails(contact_id, book_id, address, label, is_primary, position)
                             VALUES (?1, ?2, ?3, ?4, 0, ?5)",
                            params![&cid, book_id, &email.address, &email.label, next_pos],
                        )?;
                        next_pos += 1;
                        email_count += 1;
                    }
                    tx.execute(
                        "DELETE FROM contact_suggestion_suppressions WHERE address = ?1",
                        [&email.address],
                    )?;
                }
                for gid in &card_group_ids {
                    tx.execute(
                        "INSERT INTO contact_group_members(group_id, contact_id, book_id, added_at)
                         VALUES (?1, ?2, ?3, ?4)
                         ON CONFLICT(group_id, contact_id) DO NOTHING",
                        params![gid, &cid, book_id, &now],
                    )?;
                }
                touched_contacts.insert(cid);
                result.updated = result.updated.saturating_add(1);
            } else {
                let cid = Uuid::new_v4().to_string();
                let uid = match card.uid {
                    Some(u)
                        if !tx.query_row(
                            "SELECT EXISTS(SELECT 1 FROM contacts WHERE book_id = ?1 AND uid = ?2)",
                            params![book_id, &u],
                            |r| r.get::<_, bool>(0),
                        )? =>
                    {
                        u
                    }
                    _ => cid.clone(),
                };
                tx.execute(
                    "INSERT INTO contacts(
                        id, book_id, uid, display_name, company, title, phone, notes,
                        is_starred, source, vcard_extra, created_at, updated_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'import', ?10, ?11, ?11)",
                    params![
                        &cid,
                        book_id,
                        &uid,
                        &card.display_name,
                        &card.company,
                        &card.title,
                        &card.phone,
                        &card.notes,
                        i64::from(card.is_starred),
                        extra_json.as_deref(),
                        &now,
                    ],
                )?;
                for (pos, email) in card.emails.iter().enumerate() {
                    tx.execute(
                        "INSERT INTO contact_emails(contact_id, book_id, address, label, is_primary, position)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![
                            &cid,
                            book_id,
                            &email.address,
                            &email.label,
                            i64::from(email.is_primary),
                            pos as i64,
                        ],
                    )?;
                    tx.execute(
                        "DELETE FROM contact_suggestion_suppressions WHERE address = ?1",
                        [&email.address],
                    )?;
                }
                for gid in &card_group_ids {
                    tx.execute(
                        "INSERT INTO contact_group_members(group_id, contact_id, book_id, added_at)
                         VALUES (?1, ?2, ?3, ?4)
                         ON CONFLICT(group_id, contact_id) DO NOTHING",
                        params![gid, &cid, book_id, &now],
                    )?;
                }
                touched_contacts.insert(cid);
                result.imported = result.imported.saturating_add(1);
            }
        }

        tx.commit()?;
        let mut touched: Vec<String> = touched_contacts.into_iter().collect();
        touched.sort();
        Ok((result, touched, created_groups))
    }

    /// Auto-saves newly sent UI recipients into `local-default` when
    /// `compose.auto_save_contacts` is enabled and undo-send has committed.
    /// Skips addresses already saved or suppressed; returns created contact IDs.
    pub(crate) fn auto_save_sent_recipients(
        &mut self,
        recipients: &[(Option<String>, String)],
    ) -> Result<Vec<String>, AppError> {
        if recipients.is_empty() {
            return Ok(Vec::new());
        }
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        let tx = self.db.transaction()?;
        let book_id = LOCAL_DEFAULT_BOOK_ID;
        let mut created_ids = Vec::new();
        let mut seen = HashSet::new();

        for (raw_name, address) in recipients {
            if !seen.insert(address.clone()) {
                continue;
            }
            let already_saved: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM contact_emails WHERE book_id = ?1 AND address = ?2)",
                params![book_id, address],
                |r| r.get(0),
            )?;
            if already_saved {
                continue;
            }
            let suppressed: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM contact_suggestion_suppressions WHERE address = ?1)",
                [address],
                |r| r.get(0),
            )?;
            if suppressed {
                continue;
            }
            let display_name = raw_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
                .map(|s| s.chars().take(120).collect::<String>())
                .unwrap_or_else(|| {
                    address
                        .split_once('@')
                        .map_or(address.as_str(), |(local, _)| local)
                        .chars()
                        .take(120)
                        .collect::<String>()
                });
            let display_name = if display_name.trim().is_empty() {
                address.clone()
            } else {
                display_name
            };
            let cid = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO contacts(
                    id, book_id, uid, display_name, company, title, phone, notes,
                    is_starred, source, created_at, updated_at
                 ) VALUES (?1, ?2, ?1, ?3, '', '', '', '', 0, 'auto_sent', ?4, ?4)",
                params![&cid, book_id, &display_name, &now],
            )?;
            tx.execute(
                "INSERT INTO contact_emails(contact_id, book_id, address, label, is_primary, position)
                 VALUES (?1, ?2, ?3, '', 1, 0)",
                params![&cid, book_id, address],
            )?;
            created_ids.push(cid);
        }

        tx.commit()?;
        Ok(created_ids)
    }

    /// Reads the draft's explicit To/Cc/Bcc recipients and origin for an outbox
    /// item that has just transitioned out of the undo-send window.
    pub(crate) fn draft_recipients_for_auto_save(
        &self,
        draft_id: &str,
    ) -> Result<Option<(crate::drafts::types::DraftOrigin, Vec<crate::MailAddress>)>, AppError>
    {
        let row: Option<(String, String, String, String)> = self
            .db
            .query_row(
                "SELECT origin, to_addresses, cc_addresses, bcc_addresses FROM drafts WHERE id = ?1",
                [draft_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((origin_raw, to_json, cc_json, bcc_json)) = row else {
            return Ok(None);
        };
        let origin = match origin_raw.as_str() {
            "user" => crate::drafts::types::DraftOrigin::User,
            "mcp" => crate::drafts::types::DraftOrigin::Mcp,
            "ai" => crate::drafts::types::DraftOrigin::Ai,
            _ => crate::drafts::types::DraftOrigin::User,
        };
        let mut all = Vec::new();
        for json in [to_json, cc_json, bcc_json] {
            if let Ok(list) = serde_json::from_str::<Vec<crate::MailAddress>>(&json) {
                all.extend(list);
            }
        }
        Ok(Some((origin, all)))
    }

    /// Atomically merges one or more source contacts into `target_id` inside
    /// the same writable address book, uniting all emails, groups, and
    /// `vcard_extra` lines. Deletes source contacts first so `UNIQUE(book_id, address)`
    /// never conflicts, returning `(merged_contact, deleted_source_ids)`.
    pub(crate) fn merge_contacts(
        &mut self,
        input: ValidatedMergeContacts,
    ) -> Result<(Contact, Vec<String>), AppError> {
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        let tx = self.db.transaction()?;

        let target_row: Option<(String, i64, Option<String>)> = tx
            .query_row(
                "SELECT c.book_id, b.read_only, c.vcard_extra
                 FROM contacts c
                 JOIN address_books b ON b.id = c.book_id
                 WHERE c.id = ?1",
                [&input.target_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((book_id, read_only, target_extra)) = target_row else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        if read_only != 0 {
            return Err(AppError::validation("bookId"));
        }

        let mut all_ids = Vec::with_capacity(1 + input.source_ids.len());
        all_ids.push(input.target_id.clone());

        let mut extras: Vec<String> = target_extra
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Vec<String>>(raw).ok())
            .unwrap_or_default();
        let mut extra_seen: HashSet<String> = extras.iter().cloned().collect();
        let mut extra_bytes: usize = extras.iter().map(|s| s.len()).sum();

        for src_id in &input.source_ids {
            let row: Option<(String, Option<String>)> = tx
                .query_row(
                    "SELECT book_id, vcard_extra FROM contacts WHERE id = ?1",
                    [src_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((src_book, src_extra)) = row else {
                return Err(AppError::new(ErrorCode::NotFound));
            };
            if src_book != book_id {
                return Err(AppError::validation("sourceIds"));
            }
            if let Some(raw) = src_extra
                && let Ok(lines) = serde_json::from_str::<Vec<String>>(&raw)
            {
                for line in lines {
                    if extra_bytes + line.len() <= crate::contacts::MAX_VCARD_EXTRA_BYTES
                        && extra_seen.insert(line.clone())
                    {
                        extra_bytes += line.len();
                        extras.push(line);
                    }
                }
            }
            all_ids.push(src_id.clone());
        }

        // Collect union of all emails across target + sources (target first).
        let mut merged_emails: Vec<ContactEmail> = Vec::new();
        let mut email_index_by_addr: HashMap<String, usize> = HashMap::new();
        for cid in &all_ids {
            let mut stmt = tx.prepare(
                "SELECT address, label, is_primary
                 FROM contact_emails
                 WHERE contact_id = ?1
                 ORDER BY is_primary DESC, position ASC, address ASC",
            )?;
            let rows = stmt.query_map([cid], |r| {
                Ok(ContactEmail {
                    address: r.get(0)?,
                    label: r.get(1)?,
                    is_primary: r.get::<_, i64>(2)? != 0,
                })
            })?;
            for row in rows {
                let email = row?;
                if let Some(&idx) = email_index_by_addr.get(&email.address) {
                    if merged_emails[idx].label.is_empty() && !email.label.is_empty() {
                        merged_emails[idx].label = email.label;
                    }
                } else {
                    let idx = merged_emails.len();
                    email_index_by_addr.insert(email.address.clone(), idx);
                    merged_emails.push(email);
                }
            }
        }

        if merged_emails.is_empty() || merged_emails.len() > crate::contacts::MAX_CONTACT_EMAILS {
            return Err(AppError::validation("emails"));
        }

        let primary_idx = match input.primary_address.as_deref() {
            Some(addr) => merged_emails
                .iter()
                .position(|e| e.address == addr)
                .ok_or_else(|| AppError::validation("primaryAddress"))?,
            None => 0,
        };
        for (i, email) in merged_emails.iter_mut().enumerate() {
            email.is_primary = i == primary_idx;
        }
        if primary_idx > 0 {
            let primary = merged_emails.remove(primary_idx);
            merged_emails.insert(0, primary);
        }

        // Collect union of all group memberships.
        let mut group_ids: Vec<String> = Vec::new();
        let mut group_seen: HashSet<String> = HashSet::new();
        for cid in &all_ids {
            let mut stmt = tx.prepare(
                "SELECT group_id FROM contact_group_members WHERE contact_id = ?1 ORDER BY added_at ASC",
            )?;
            let rows = stmt.query_map([cid], |r| r.get::<_, String>(0))?;
            for row in rows {
                let gid = row?;
                if group_seen.insert(gid.clone()) {
                    group_ids.push(gid);
                }
            }
        }

        // Delete absorbed source contacts FIRST so their emails no longer occupy UNIQUE(book_id, address).
        for src_id in &input.source_ids {
            tx.execute("DELETE FROM contacts WHERE id = ?1", [src_id])?;
        }

        let extra_json = if extras.is_empty() {
            None
        } else {
            serde_json::to_string(&extras).ok()
        };
        tx.execute(
            "UPDATE contacts
             SET display_name = ?2, company = ?3, title = ?4, phone = ?5, notes = ?6,
                 is_starred = ?7, vcard_extra = ?8, updated_at = ?9
             WHERE id = ?1",
            params![
                &input.target_id,
                &input.display_name,
                &input.company,
                &input.title,
                &input.phone,
                &input.notes,
                i64::from(input.is_starred),
                extra_json.as_deref(),
                &now,
            ],
        )?;

        tx.execute(
            "DELETE FROM contact_emails WHERE contact_id = ?1",
            [&input.target_id],
        )?;
        for (pos, email) in merged_emails.iter().enumerate() {
            tx.execute(
                "INSERT INTO contact_emails(contact_id, book_id, address, label, is_primary, position)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    &input.target_id,
                    &book_id,
                    &email.address,
                    &email.label,
                    i64::from(email.is_primary),
                    pos as i64,
                ],
            )?;
            tx.execute(
                "DELETE FROM contact_suggestion_suppressions WHERE address = ?1",
                [&email.address],
            )?;
        }

        tx.execute(
            "DELETE FROM contact_group_members WHERE contact_id = ?1",
            [&input.target_id],
        )?;
        for gid in &group_ids {
            tx.execute(
                "INSERT INTO contact_group_members(group_id, contact_id, book_id, added_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(group_id, contact_id) DO NOTHING",
                params![gid, &input.target_id, &book_id, &now],
            )?;
        }

        tx.commit()?;
        let merged = self
            .get_contact(&input.target_id)?
            .ok_or_else(|| AppError::new(ErrorCode::Internal))?;
        Ok((merged, input.source_ids))
    }
}
