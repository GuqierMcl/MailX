//! Read-only contact analytics, correspondent attachments, organization peers,
//! cached inbound signature text lookup, and anchor-email Context Inspector (#379).

use std::collections::{HashMap, HashSet};

use rusqlite::{OptionalExtension, params};

use super::{Storage, contacts::CandidateFilter, messages::VISIBLE_MESSAGES};
use crate::{
    AppError, ErrorCode,
    contacts::{
        Contact, ContactInteractionStats, ContextParticipant, ContextParticipantRole,
        CorrespondentAttachment, CorrespondentAttachmentsPage, EmailContextSnapshot,
        OrganizationPeer,
        org::{extract_corporate_domain, normalize_company_key},
    },
    mail::{AttachmentSummary, EmailSummary, MailAddress},
};

const OUTSIDE_JUNK: &str = "f.role NOT IN ('junk', 'trash')";
const MAX_CO_RECIPIENT_SCAN: usize = 250;
const DEFAULT_CONTEXT_EMAIL_LIMIT: usize = 10;
const DEFAULT_CONTEXT_ATTACHMENT_LIMIT: u32 = 8;
const DEFAULT_ORG_PEER_LIMIT: usize = 8;

impl Storage {
    /// Returns per-address interaction counts (sent, received, last timestamp)
    /// across visible mail and local Sent copies for the requested account scope.
    pub(crate) fn list_contact_interaction_stats(
        &self,
        account_ids: Option<&[String]>,
    ) -> Result<Vec<ContactInteractionStats>, AppError> {
        if account_ids.is_some_and(|ids| ids.is_empty()) {
            return Ok(Vec::new());
        }
        let mut by_addr: HashMap<String, ContactInteractionStats> = HashMap::new();
        for (addr, stat) in self.contact_all_received(account_ids)? {
            let entry = by_addr
                .entry(addr.clone())
                .or_insert_with(|| ContactInteractionStats {
                    address: addr,
                    sent_count: 0,
                    received_count: 0,
                    last_interaction_at: String::new(),
                });
            entry.received_count = entry.received_count.saturating_add(stat.count);
            if stat.last > entry.last_interaction_at {
                entry.last_interaction_at = stat.last;
            }
        }
        for (addr, stat) in self.contact_all_sent(account_ids)? {
            let entry = by_addr
                .entry(addr.clone())
                .or_insert_with(|| ContactInteractionStats {
                    address: addr,
                    sent_count: 0,
                    received_count: 0,
                    last_interaction_at: String::new(),
                });
            entry.sent_count = entry.sent_count.saturating_add(stat.count);
            if stat.last > entry.last_interaction_at {
                entry.last_interaction_at = stat.last;
            }
        }
        let mut items: Vec<ContactInteractionStats> = by_addr
            .into_values()
            .filter(|item| item.sent_count > 0 || item.received_count > 0)
            .collect();
        items.sort_by(|a, b| {
            b.last_interaction_at
                .cmp(&a.last_interaction_at)
                .then_with(|| a.address.cmp(&b.address))
        });
        Ok(items)
    }

    /// Lists cached non-inline attachments exchanged bidirectionally with
    /// `addresses`, plus how many matching attachment-bearing messages have not
    /// downloaded their bodies yet.
    pub(crate) fn list_correspondent_attachments(
        &self,
        addresses: &[String],
        account_ids: Option<&[String]>,
        limit: u32,
    ) -> Result<CorrespondentAttachmentsPage, AppError> {
        self.list_correspondent_attachments_inner(addresses, account_ids, limit, true)
    }

    fn list_correspondent_attachments_inner(
        &self,
        addresses: &[String],
        account_ids: Option<&[String]>,
        limit: u32,
        include_uncached_count: bool,
    ) -> Result<CorrespondentAttachmentsPage, AppError> {
        if addresses.is_empty() || account_ids.is_some_and(|ids| ids.is_empty()) {
            return Ok(CorrespondentAttachmentsPage::default());
        }
        let own_addresses = self.own_addresses(account_ids)?;
        let own_set: HashSet<String> = own_addresses.iter().cloned().collect();
        let addrs_json =
            serde_json::to_string(addresses).map_err(|_| AppError::new(ErrorCode::Internal))?;
        let own_json = serde_json::to_string(&own_addresses)
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let accounts_json = account_ids
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;

        // Fetch extra rows so deduplicating overlapping-label copies (e.g. Gmail Inbox + All Mail)
        // still fills up to `limit`.
        let fetch_limit = i64::from(limit).saturating_mul(3).max(i64::from(limit));
        let mut extra_vals: Vec<rusqlite::types::Value> = vec![
            addrs_json.clone().into(),
            own_json.clone().into(),
            accounts_json.clone().into(),
            fetch_limit.into(),
        ];
        let mut prefilter = |alias: &str| -> String {
            let mut parts: Vec<String> = Vec::with_capacity(addresses.len() + 1);
            for addr in addresses {
                let probe = super::messages::json_escaped_address_probe(addr);
                let idx = extra_vals.len() + 1;
                extra_vals.push(probe.into());
                parts.push(format!(
                    "(instr(lower({alias}.to_addresses), ?{idx}) > 0 OR instr(lower({alias}.cc_addresses), ?{idx}) > 0)"
                ));
            }
            parts.push(format!(
                "(instr({alias}.to_addresses, '\\u') > 0 OR instr({alias}.cc_addresses, '\\u') > 0)"
            ));
            format!("({})", parts.join(" OR "))
        };
        let m3_pre = prefilter("m3");
        let m4_pre = prefilter("m4");
        let att_filter = "(m.has_attachment = 1 OR EXISTS (SELECT 1 FROM message_parts mp2 WHERE mp2.message_id = m.id AND mp2.is_inline = 0))";
        let correspondent_cte = format!(
            "WITH matched_ids AS MATERIALIZED (
                SELECT m.id FROM messages m INDEXED BY messages_by_sender
                 WHERE m.remote_state = 'present'
                   AND (?3 IS NULL OR m.account_id IN (SELECT value FROM json_each(?3)))
                   AND lower(m.from_address) IN (SELECT value FROM json_each(?1))
                   AND {att_filter}
                UNION
                SELECT m3.id FROM folders sf3
                CROSS JOIN messages m3 INDEXED BY messages_by_folder ON m3.folder_id = sf3.id
                 WHERE sf3.role = 'sent' AND m3.remote_state = 'present'
                   AND (?3 IS NULL OR m3.account_id IN (SELECT value FROM json_each(?3)))
                   AND (m3.has_attachment = 1 OR EXISTS (SELECT 1 FROM message_parts mp3 WHERE mp3.message_id = m3.id AND mp3.is_inline = 0))
                   AND {m3_pre}
                   AND (
                     EXISTS (SELECT 1 FROM json_each(m3.to_addresses) j WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each(?1)))
                     OR EXISTS (SELECT 1 FROM json_each(m3.cc_addresses) j WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each(?1)))
                   )
                UNION
                SELECT m4.id FROM messages m4 INDEXED BY messages_by_sender
                 WHERE m4.remote_state = 'present'
                   AND (?3 IS NULL OR m4.account_id IN (SELECT value FROM json_each(?3)))
                   AND lower(m4.from_address) IN (SELECT value FROM json_each(?2))
                   AND (m4.has_attachment = 1 OR EXISTS (SELECT 1 FROM message_parts mp4 WHERE mp4.message_id = m4.id AND mp4.is_inline = 0))
                   AND {m4_pre}
                   AND (
                     EXISTS (SELECT 1 FROM json_each(m4.to_addresses) j WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each(?1)))
                     OR EXISTS (SELECT 1 FROM json_each(m4.cc_addresses) j WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each(?1)))
                   )
            )"
        );

        let visible_rest = VISIBLE_MESSAGES
            .strip_prefix("FROM messages m ")
            .unwrap_or(VISIBLE_MESSAGES);
        let sql = format!(
            "{correspondent_cte}
             SELECT m.id, m.account_id, m.subject, m.from_name, m.from_address, m.received_at,
                    mp.part_index, mp.filename, mp.mime_type, mp.size, m.message_id_header
             FROM matched_ids mi
             CROSS JOIN messages m ON m.id = mi.id
             JOIN message_parts mp ON mp.message_id = m.id
             {visible_rest} AND {OUTSIDE_JUNK}
               AND (?3 IS NULL OR m.account_id IN (SELECT value FROM json_each(?3)))
               AND mp.is_inline = 0
             ORDER BY m.received_at DESC, m.id DESC, mp.part_index ASC
             LIMIT ?4",
        );

        let mut stmt = self.db.prepare(&sql)?;
        let raw_items = stmt
            .query_map(rusqlite::params_from_iter(&extra_vals), |row| {
                let email_id: String = row.get(0)?;
                let account_id: String = row.get(1)?;
                let subject: String = row.get(2)?;
                let from_name: Option<String> = row.get(3)?;
                let from_address: String = row.get(4)?;
                let received_at: String = row.get(5)?;
                let part_index: i64 = row.get(6)?;
                let mime_type: String = row.get(8)?;
                let filename = row
                    .get::<_, Option<String>>(7)?
                    .map(|name| crate::mail::filename::repair_folded_extension(&name, &mime_type))
                    .unwrap_or_default();
                let size = u64::try_from(row.get::<_, i64>(9)?).unwrap_or(0);
                let message_id_header: Option<String> = row.get(10)?;
                let is_outbound = own_set.contains(&from_address.to_ascii_lowercase());
                Ok((
                    message_id_header,
                    part_index,
                    CorrespondentAttachment {
                        attachment: AttachmentSummary {
                            id: format!("{email_id}:{part_index}"),
                            filename,
                            mime_type,
                            size,
                            is_inline: false,
                        },
                        email_id,
                        account_id,
                        subject,
                        from: MailAddress {
                            name: from_name,
                            address: from_address,
                        },
                        received_at,
                        is_outbound,
                    },
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut items: Vec<CorrespondentAttachment> = Vec::with_capacity(limit as usize);
        let mut seen_parts: HashSet<(String, String, i64)> = HashSet::new();
        for (msg_id_hdr, part_index, item) in raw_items {
            if items.len() >= limit as usize {
                break;
            }
            let dedupe_msg = msg_id_hdr
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_ascii_lowercase)
                .unwrap_or_else(|| item.email_id.clone());
            if seen_parts.insert((item.account_id.clone(), dedupe_msg, part_index)) {
                items.push(item);
            }
        }

        let uncached: i64 = if include_uncached_count {
            let uncached_sql = format!(
                "{correspondent_cte}
                 SELECT COUNT(DISTINCT m.account_id || char(0) || COALESCE(NULLIF(lower(trim(m.message_id_header)), ''), m.id))
                 FROM matched_ids mi
                 CROSS JOIN messages m ON m.id = mi.id
                 {visible_rest} AND {OUTSIDE_JUNK}
                   AND (?3 IS NULL OR m.account_id IN (SELECT value FROM json_each(?3)))
                   AND m.has_attachment = 1
                   AND m.body_state <> 'ready'"
            );
            self.db.query_row(
                &uncached_sql,
                rusqlite::params_from_iter(&extra_vals),
                |r| r.get(0),
            )?
        } else {
            0
        };

        Ok(CorrespondentAttachmentsPage {
            items,
            uncached_message_count: u32::try_from(uncached).unwrap_or(u32::MAX),
        })
    }

    /// Returns saved contacts and frequent collected correspondents sharing the
    /// same company name or non-public corporate email domain.
    pub(crate) fn list_organization_peers(
        &self,
        addresses: &[String],
        company: Option<&str>,
        account_ids: Option<&[String]>,
        exclude_contact_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<OrganizationPeer>, AppError> {
        let contacts = self.list_contacts()?;
        self.list_organization_peers_with_contacts(
            addresses,
            company,
            account_ids,
            exclude_contact_id,
            limit,
            &contacts,
        )
    }

    fn list_organization_peers_with_contacts(
        &self,
        addresses: &[String],
        company: Option<&str>,
        account_ids: Option<&[String]>,
        exclude_contact_id: Option<&str>,
        limit: usize,
        contacts: &[Contact],
    ) -> Result<Vec<OrganizationPeer>, AppError> {
        let exclude_addrs: HashSet<String> = addresses
            .iter()
            .map(|a| a.trim().to_ascii_lowercase())
            .collect();
        let target_company = company.and_then(normalize_company_key);
        let target_domains: HashSet<String> = addresses
            .iter()
            .filter_map(|a| extract_corporate_domain(a))
            .collect();

        if target_company.is_none() && target_domains.is_empty() {
            return Ok(Vec::new());
        }

        let own_set: HashSet<String> = self.own_addresses(account_ids)?.into_iter().collect();
        let mut peers: Vec<OrganizationPeer> = Vec::new();
        // Pre-seed with all saved contact emails so an excluded or own contact's
        // secondary corporate address never leaks into the unsaved fallback below.
        let mut seen_addresses: HashSet<String> = exclude_addrs.clone();
        for contact in contacts {
            for email in &contact.emails {
                seen_addresses.insert(email.address.clone());
            }
        }

        for contact in contacts {
            if exclude_contact_id.is_some_and(|id| id == contact.id) {
                continue;
            }
            if contact
                .emails
                .iter()
                .any(|e| exclude_addrs.contains(&e.address))
            {
                continue;
            }
            let company_match = target_company.as_ref().is_some_and(|tc| {
                normalize_company_key(&contact.company).as_deref() == Some(tc.as_str())
            });
            let domain_match = contact.emails.iter().any(|e| {
                extract_corporate_domain(&e.address).is_some_and(|d| target_domains.contains(&d))
            });
            if !company_match && !domain_match {
                continue;
            }
            let Some(primary) = contact
                .emails
                .iter()
                .find(|e| e.is_primary)
                .or_else(|| contact.emails.first())
            else {
                continue;
            };
            if own_set.contains(&primary.address) {
                continue;
            }
            peers.push(OrganizationPeer {
                contact_id: Some(contact.id.clone()),
                display_name: contact.display_name.clone(),
                address: primary.address.clone(),
                company: contact.company.clone(),
                title: contact.title.clone(),
                is_saved: true,
            });
            if peers.len() >= limit {
                return Ok(peers);
            }
        }

        // Fill remaining slots with frequent collected correspondents on matching corporate domains.
        if !target_domains.is_empty() && peers.len() < limit {
            let blocked = self.blocked_sender_addresses()?;
            let suppressed = self.suppressed_suggestion_set()?;
            let mut domain_candidates: Vec<(String, Option<String>, String, u32)> = Vec::new();
            for domain in &target_domains {
                let suffix = format!("@{domain}");
                let cands = self.contact_candidates(
                    &CandidateFilter::Contains {
                        text: suffix.clone(),
                        pinyin: false,
                    },
                    account_ids,
                )?;
                let filtered: Vec<String> = cands
                    .into_iter()
                    .filter(|addr| {
                        addr.ends_with(&suffix)
                            && !seen_addresses.contains(addr)
                            && !own_set.contains(addr)
                            && !blocked.contains(addr)
                            && !suppressed.contains(addr)
                            && !is_noreply_address(addr)
                    })
                    .collect();
                if filtered.is_empty() {
                    continue;
                }
                let received = self.contact_received(&filtered, account_ids)?;
                let sent = self.contact_sent(&filtered, account_ids)?;
                let mut merged: HashMap<String, (Option<String>, String, u32)> = HashMap::new();
                for (addr, stat) in received {
                    let entry = merged.entry(addr).or_insert((None, String::new(), 0));
                    entry.2 = entry.2.saturating_add(stat.count);
                    if stat.last > entry.1 {
                        entry.1 = stat.last;
                    }
                    if let Some((_, name)) = stat.name {
                        entry.0 = Some(name);
                    }
                }
                for (addr, stat) in sent {
                    let entry = merged.entry(addr).or_insert((None, String::new(), 0));
                    entry.2 = entry.2.saturating_add(stat.count.saturating_mul(3));
                    if stat.last > entry.1 {
                        entry.1 = stat.last;
                    }
                    if entry.0.is_none()
                        && let Some((_, name)) = stat.name
                    {
                        entry.0 = Some(name);
                    }
                }
                for (addr, (name, last, score)) in merged {
                    if score > 0 {
                        domain_candidates.push((addr, name, last, score));
                    }
                }
            }
            domain_candidates.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| b.2.cmp(&a.2)));
            for (addr, name, _, _) in domain_candidates {
                if peers.len() >= limit {
                    break;
                }
                if !seen_addresses.insert(addr.clone()) {
                    continue;
                }
                let display_name = name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| {
                    addr.split_once('@')
                        .map_or(addr.as_str(), |(l, _)| l)
                        .to_owned()
                });
                peers.push(OrganizationPeer {
                    contact_id: None,
                    display_name,
                    address: addr,
                    company: String::new(),
                    title: String::new(),
                    is_saved: false,
                });
            }
        }

        Ok(peers)
    }

    /// Reads up to `limit` newest cached inbound plain-text bodies sent by any
    /// of `addresses`, optionally restricted to `allowed_account_ids` (used for
    /// both offline heuristic signature extraction and AI extraction).
    pub(crate) fn latest_inbound_plain_bodies(
        &self,
        addresses: &[String],
        allowed_account_ids: Option<&[String]>,
        limit: usize,
    ) -> Result<Vec<(String, String, String)>, AppError> {
        if addresses.is_empty() || allowed_account_ids.is_some_and(|ids| ids.is_empty()) {
            return Ok(Vec::new());
        }
        let addrs_json =
            serde_json::to_string(addresses).map_err(|_| AppError::new(ErrorCode::Internal))?;
        let accounts_json = allowed_account_ids
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;

        let visible_rest = VISIBLE_MESSAGES
            .strip_prefix("FROM messages m ")
            .unwrap_or(VISIBLE_MESSAGES);
        let sql = format!(
            "SELECT m.id, m.received_at, mb.plain_text
             FROM messages m JOIN message_bodies mb ON mb.message_id = m.id {visible_rest} AND {OUTSIDE_JUNK}
               AND lower(m.from_address) IN (SELECT value FROM json_each(?1))
               AND (?2 IS NULL OR m.account_id IN (SELECT value FROM json_each(?2)))
               AND mb.plain_text IS NOT NULL
               AND length(trim(mb.plain_text)) > 0
             ORDER BY m.received_at DESC, m.id DESC
             LIMIT ?3",
        );
        let mut stmt = self.db.prepare(&sql)?;
        let rows = stmt
            .query_map(params![addrs_json, accounts_json, limit as i64], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Builds the anchor-email Context Inspector snapshot (#379):
    /// participants (deduped by saved contact), co-recipient discussions
    /// (excluding anchor & its conversation), directional correspondence with
    /// the focused correspondent, shared attachments, and same-organization peers.
    pub(crate) fn email_context_snapshot(
        &self,
        email_id: &str,
        account_ids: Option<&[String]>,
        focus_address: Option<&str>,
    ) -> Result<EmailContextSnapshot, AppError> {
        let anchor = self.read_anchor_headers(email_id)?;
        if let Some(ids) = account_ids
            && !ids.iter().any(|id| id == &anchor.account_id)
        {
            return Err(AppError::new(ErrorCode::NotFound));
        }

        let own_addresses: HashSet<String> = self.own_addresses(account_ids)?.into_iter().collect();
        let contacts = self.list_contacts()?;
        let mut contact_by_addr: HashMap<String, &Contact> = HashMap::new();
        for contact in &contacts {
            for email in &contact.emails {
                contact_by_addr.insert(email.address.clone(), contact);
            }
        }

        // Gather raw participant list from anchor (From -> To -> Cc).
        let mut raw_entries: Vec<(MailAddress, ContextParticipantRole)> = Vec::new();
        raw_entries.push((anchor.from.clone(), ContextParticipantRole::From));
        for addr in &anchor.to {
            raw_entries.push((addr.clone(), ContextParticipantRole::To));
        }
        for addr in &anchor.cc {
            raw_entries.push((addr.clone(), ContextParticipantRole::Cc));
        }

        // Include all saved emails of matched contacts so priority rules configured on
        // a contact's secondary address are reflected too.
        let mut rule_lookup_set: HashSet<String> = HashSet::new();
        for (addr, _) in &raw_entries {
            let norm = addr.address.trim().to_ascii_lowercase();
            if norm.is_empty() {
                continue;
            }
            rule_lookup_set.insert(norm.clone());
            if let Some(saved) = contact_by_addr.get(&norm) {
                for email in &saved.emails {
                    rule_lookup_set.insert(email.address.clone());
                }
            }
        }
        let rule_lookup_addrs: Vec<String> = rule_lookup_set.into_iter().collect();
        let sender_rules = self.sender_rules_for_addresses(&rule_lookup_addrs)?;

        // Consolidate participants by saved contact ID (or normalized email for unsaved).
        let mut participants: Vec<ContextParticipant> = Vec::new();
        let mut participant_idx_by_key: HashMap<String, usize> = HashMap::new();

        for (addr, role) in raw_entries {
            let norm = addr.address.trim().to_ascii_lowercase();
            if norm.is_empty() {
                continue;
            }
            let saved = contact_by_addr.get(&norm).copied();
            let key = match saved {
                Some(c) => format!("contact:{}", c.id),
                None => format!("addr:{norm}"),
            };
            if let Some(&idx) = participant_idx_by_key.get(&key) {
                if !participants[idx].addresses.contains(&norm) {
                    participants[idx].addresses.push(norm);
                }
                continue;
            }
            if participants.len() >= 24 {
                continue;
            }
            let is_self = own_addresses.contains(&norm);
            let is_priority = saved
                .map(|c| {
                    c.emails
                        .iter()
                        .any(|e| sender_rules.get(&e.address).is_some_and(|r| r.is_priority))
                })
                .unwrap_or_else(|| sender_rules.get(&norm).is_some_and(|r| r.is_priority));

            let (
                contact_id,
                display_name,
                primary_address,
                addresses,
                is_starred,
                company,
                title,
                notes,
            ) = match saved {
                Some(c) => {
                    let primary = c
                        .emails
                        .iter()
                        .find(|e| e.is_primary)
                        .or_else(|| c.emails.first())
                        .map(|e| e.address.clone())
                        .unwrap_or_else(|| norm.clone());
                    let addrs: Vec<String> = c.emails.iter().map(|e| e.address.clone()).collect();
                    (
                        Some(c.id.clone()),
                        c.display_name.clone(),
                        primary,
                        addrs,
                        c.is_starred,
                        c.company.clone(),
                        c.title.clone(),
                        c.notes.clone(),
                    )
                }
                None => {
                    let name = addr
                        .name
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&norm)
                        .to_owned();
                    (
                        None,
                        name,
                        norm.clone(),
                        vec![norm.clone()],
                        false,
                        String::new(),
                        String::new(),
                        String::new(),
                    )
                }
            };
            let idx = participants.len();
            participant_idx_by_key.insert(key.clone(), idx);
            participants.push(ContextParticipant {
                key,
                contact_id,
                display_name,
                primary_address,
                addresses,
                role,
                is_self,
                is_starred,
                is_priority,
                company,
                title,
                notes,
            });
        }

        // Resolve focus correspondent: explicit override > anchor From (if not self) > first non-self participant > anchor From.
        let requested_focus = focus_address
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        let focus_participant = requested_focus
            .as_deref()
            .and_then(|req| {
                participants
                    .iter()
                    .find(|p| p.primary_address == req || p.addresses.iter().any(|a| a == req))
            })
            .or_else(|| participants.iter().find(|p| !p.is_self))
            .or_else(|| participants.first());

        let (focus_addr, focus_name, focus_addresses, focus_contact_id, focus_company) =
            match focus_participant {
                Some(p) => (
                    Some(p.primary_address.clone()),
                    Some(p.display_name.clone()),
                    p.addresses.clone(),
                    p.contact_id.clone(),
                    (!p.company.is_empty()).then(|| p.company.clone()),
                ),
                None => match requested_focus {
                    Some(req) => (Some(req.clone()), Some(req.clone()), vec![req], None, None),
                    None => (None, None, Vec::new(), None, None),
                },
            };

        let anchor_conv = anchor.conversation_id.as_deref();
        let anchor_msg_id_hdr = anchor
            .message_id_header
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);

        // Query inbound (`from_correspondent`) and outbound (`to_correspondent`) independently
        // so high-volume traffic in one direction never starves the other.
        let (from_correspondent, to_correspondent) = if focus_addresses.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            let from_list = self.directional_correspondence(
                &anchor.id,
                &anchor.account_id,
                anchor_conv,
                anchor_msg_id_hdr.as_deref(),
                &focus_addresses,
                &own_addresses,
                account_ids,
                true,
                DEFAULT_CONTEXT_EMAIL_LIMIT,
            )?;
            let to_list = self.directional_correspondence(
                &anchor.id,
                &anchor.account_id,
                anchor_conv,
                anchor_msg_id_hdr.as_deref(),
                &focus_addresses,
                &own_addresses,
                account_ids,
                false,
                DEFAULT_CONTEXT_EMAIL_LIMIT,
            )?;
            (from_list, to_list)
        };

        // Co-recipient discussions: other emails sharing >= 2 distinct non-self participant groups.
        let co_recipient_emails = self.co_recipient_discussions(
            &anchor.id,
            &anchor.account_id,
            anchor_conv,
            anchor_msg_id_hdr.as_deref(),
            &participants,
            account_ids,
            DEFAULT_CONTEXT_EMAIL_LIMIT,
        )?;

        // Shared cached attachments for focus correspondent (skip uncached_sql here since snapshot only uses `.items`).
        let shared_attachments = if focus_addresses.is_empty() {
            Vec::new()
        } else {
            self.list_correspondent_attachments_inner(
                &focus_addresses,
                account_ids,
                DEFAULT_CONTEXT_ATTACHMENT_LIMIT,
                false,
            )?
            .items
        };

        // Organization peers for focus correspondent (reuse already-loaded `contacts`).
        let same_org_peers = if focus_addresses.is_empty() {
            Vec::new()
        } else {
            self.list_organization_peers_with_contacts(
                &focus_addresses,
                focus_company.as_deref(),
                account_ids,
                focus_contact_id.as_deref(),
                DEFAULT_ORG_PEER_LIMIT,
                &contacts,
            )?
        };

        Ok(EmailContextSnapshot {
            anchor_email_id: anchor.id,
            focus_address: focus_addr,
            focus_name,
            participants,
            co_recipient_emails,
            from_correspondent,
            to_correspondent,
            shared_attachments,
            same_org_peers,
        })
    }

    /// Reads only the lightweight anchor headers needed for Context Inspector without
    /// touching `message_bodies` or disk blobs (avoiding read-only write-repair `Ok(None)`).
    fn read_anchor_headers(&self, email_id: &str) -> Result<AnchorHeaders, AppError> {
        if email_id.starts_with("local-sent:") {
            let Some(detail) = self.get_email_snapshot(email_id)? else {
                return Err(AppError::new(ErrorCode::NotFound));
            };
            return Ok(AnchorHeaders {
                id: detail.summary.id,
                account_id: detail.summary.account_id,
                conversation_id: None,
                message_id_header: None,
                from: detail.summary.from,
                to: detail.to,
                cc: detail.cc,
            });
        }
        let sql = format!(
            "SELECT m.id, m.account_id, m.conversation_id, m.message_id_header,
                    m.from_name, m.from_address, m.to_addresses, m.cc_addresses
             {VISIBLE_MESSAGES} AND m.id = ?1"
        );
        let row = self
            .db
            .query_row(&sql, [email_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                ))
            })
            .optional()?;
        let Some((
            id,
            account_id,
            conversation_id,
            message_id_header,
            from_name,
            from_address,
            to_json,
            cc_json,
        )) = row
        else {
            return Err(AppError::new(ErrorCode::NotFound));
        };
        let to = serde_json::from_str::<Vec<MailAddress>>(&to_json).unwrap_or_default();
        let cc = serde_json::from_str::<Vec<MailAddress>>(&cc_json).unwrap_or_default();
        Ok(AnchorHeaders {
            id,
            account_id,
            conversation_id,
            message_id_header,
            from: MailAddress {
                name: from_name,
                address: from_address,
            },
            to,
            cc,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn directional_correspondence(
        &self,
        anchor_id: &str,
        anchor_account_id: &str,
        anchor_conv: Option<&str>,
        anchor_msg_id_hdr: Option<&str>,
        focus_addresses: &[String],
        own_addresses: &HashSet<String>,
        account_ids: Option<&[String]>,
        inbound: bool,
        limit: usize,
    ) -> Result<Vec<EmailSummary>, AppError> {
        let focus_json = serde_json::to_string(
            &focus_addresses
                .iter()
                .take(crate::contacts::MAX_CORRESPONDENT_ADDRESSES)
                .collect::<Vec<_>>(),
        )
        .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let own_vec: Vec<&String> = own_addresses.iter().collect();
        let own_json =
            serde_json::to_string(&own_vec).map_err(|_| AppError::new(ErrorCode::Internal))?;
        let accounts_json = account_ids
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let fetch_limit = (limit * 4).max(limit) as i64;

        let mut bound_vals: Vec<rusqlite::types::Value> = vec![
            focus_json.into(),
            own_json.into(),
            anchor_id.to_owned().into(),
            anchor_account_id.to_owned().into(),
            anchor_conv.map(str::to_owned).into(),
            anchor_msg_id_hdr.map(str::to_owned).into(),
            accounts_json.into(),
            fetch_limit.into(),
        ];
        let sql = if inbound {
            format!(
                "SELECT m.id, m.account_id, m.message_id_header
                 FROM messages m INDEXED BY messages_by_sender
                 JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                 JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
                 WHERE m.remote_state = 'present' AND f.selectable = 1
                   AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                   AND {OUTSIDE_JUNK}
                   AND lower(m.from_address) IN (SELECT value FROM json_each(?1))
                   AND m.id <> ?3
                   AND (?5 IS NULL OR m.account_id <> ?4 OR m.conversation_id IS NULL OR m.conversation_id <> ?5)
                   AND (?6 IS NULL OR m.account_id <> ?4 OR lower(trim(COALESCE(m.message_id_header, ''))) <> ?6)
                   AND (?7 IS NULL OR m.account_id IN (SELECT value FROM json_each(?7)))
                 ORDER BY m.received_at DESC, m.id DESC
                 LIMIT ?8"
            )
        } else {
            let mut pre_checks: Vec<String> = Vec::new();
            for addr in focus_addresses
                .iter()
                .take(crate::contacts::MAX_CORRESPONDENT_ADDRESSES)
            {
                let probe = super::messages::json_escaped_address_probe(addr);
                let idx = bound_vals.len() + 1;
                bound_vals.push(probe.into());
                pre_checks.push(format!(
                    "(instr(lower(m.to_addresses), ?{idx}) > 0 OR instr(lower(m.cc_addresses), ?{idx}) > 0)"
                ));
            }
            pre_checks.push(
                "(instr(m.to_addresses, '\\u') > 0 OR instr(m.cc_addresses, '\\u') > 0)".into(),
            );
            let pre_sql = format!("({})", pre_checks.join(" OR "));
            format!(
                "WITH out_ids AS MATERIALIZED (
                    SELECT m.id FROM folders sf
                    CROSS JOIN messages m INDEXED BY messages_by_folder ON m.folder_id = sf.id
                    WHERE sf.role = 'sent' AND m.remote_state = 'present'
                      AND (?7 IS NULL OR m.account_id IN (SELECT value FROM json_each(?7)))
                      AND lower(m.from_address) NOT IN (SELECT value FROM json_each(?1))
                      AND {pre_sql}
                      AND (
                        EXISTS (SELECT 1 FROM json_each(m.to_addresses) j WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each(?1)))
                        OR EXISTS (SELECT 1 FROM json_each(m.cc_addresses) j WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each(?1)))
                      )
                    UNION
                    SELECT m.id FROM messages m INDEXED BY messages_by_sender
                    WHERE m.remote_state = 'present'
                      AND (?7 IS NULL OR m.account_id IN (SELECT value FROM json_each(?7)))
                      AND lower(m.from_address) IN (SELECT value FROM json_each(?2))
                      AND lower(m.from_address) NOT IN (SELECT value FROM json_each(?1))
                      AND {pre_sql}
                      AND (
                        EXISTS (SELECT 1 FROM json_each(m.to_addresses) j WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each(?1)))
                        OR EXISTS (SELECT 1 FROM json_each(m.cc_addresses) j WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each(?1)))
                      )
                )
                SELECT m.id, m.account_id, m.message_id_header
                FROM out_ids oi
                CROSS JOIN messages m ON m.id = oi.id
                JOIN accounts a ON a.id = m.account_id AND a.mailbox_source_id = m.mailbox_source_id
                JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id AND f.mailbox_source_id = m.mailbox_source_id
                WHERE m.remote_state = 'present' AND f.selectable = 1
                  AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
                  AND {OUTSIDE_JUNK}
                  AND m.id <> ?3
                  AND (?5 IS NULL OR m.account_id <> ?4 OR m.conversation_id IS NULL OR m.conversation_id <> ?5)
                  AND (?6 IS NULL OR m.account_id <> ?4 OR lower(trim(COALESCE(m.message_id_header, ''))) <> ?6)
                ORDER BY m.received_at DESC, m.id DESC
                LIMIT ?8"
            )
        };
        let mut stmt = self.db.prepare(&sql)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(bound_vals), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut seen_keys: HashSet<(String, String)> = HashSet::new();
        let mut out: Vec<EmailSummary> = Vec::with_capacity(limit);
        for (msg_id, acc_id, msg_id_hdr) in rows {
            if out.len() >= limit {
                break;
            }
            let dedupe = msg_id_hdr
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_ascii_lowercase)
                .unwrap_or_else(|| msg_id.clone());
            if !seen_keys.insert((acc_id, dedupe)) {
                continue;
            }
            if let Ok(summary) = self.email_summary(&msg_id) {
                out.push(summary);
            }
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn co_recipient_discussions(
        &self,
        anchor_id: &str,
        anchor_account_id: &str,
        anchor_conv: Option<&str>,
        anchor_msg_id_hdr: Option<&str>,
        participants: &[ContextParticipant],
        account_ids: Option<&[String]>,
        limit: usize,
    ) -> Result<Vec<EmailSummary>, AppError> {
        let mut addr_to_group: HashMap<String, usize> = HashMap::new();
        let mut all_addrs: Vec<String> = Vec::new();
        let mut non_self_groups = 0usize;
        for participant in participants {
            if participant.is_self {
                continue;
            }
            let group_id = non_self_groups;
            non_self_groups += 1;
            for addr in &participant.addresses {
                if !addr_to_group.contains_key(addr) {
                    addr_to_group.insert(addr.clone(), group_id);
                    all_addrs.push(addr.clone());
                }
            }
        }
        if non_self_groups < 2 || all_addrs.is_empty() {
            return Ok(Vec::new());
        }

        let addrs_json =
            serde_json::to_string(&all_addrs).map_err(|_| AppError::new(ErrorCode::Internal))?;
        let accounts_json = account_ids
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;

        let fts_ready: bool = self
            .db
            .prepare_cached("SELECT backfill_done FROM search_index_state WHERE id = 1")?
            .query_row([], |r| r.get(0))
            .unwrap_or(false);
        const MAX_FTS_PARTICIPANTS: usize = 32;
        let fts_match_expr: Option<String> = if fts_ready
            && all_addrs.len() <= MAX_FTS_PARTICIPANTS
            && all_addrs
                .iter()
                .all(|a| !a.contains('\0') && a.chars().count() >= 3)
        {
            Some(
                all_addrs
                    .iter()
                    .map(|a| {
                        let folded = super::search_index::fold_width(a);
                        format!("people : \"{}\"", folded.replace('"', "\"\""))
                    })
                    .collect::<Vec<_>>()
                    .join(" OR "),
            )
        } else {
            None
        };
        let visible_rest = VISIBLE_MESSAGES
            .strip_prefix("FROM messages m ")
            .unwrap_or(VISIBLE_MESSAGES);
        let mut bound_vals: Vec<rusqlite::types::Value> = vec![
            addrs_json.into(),
            anchor_id.to_owned().into(),
            anchor_account_id.to_owned().into(),
            anchor_conv.map(str::to_owned).into(),
            anchor_msg_id_hdr.map(str::to_owned).into(),
            accounts_json.into(),
            (MAX_CO_RECIPIENT_SCAN as i64).into(),
        ];
        let (hit_cte, exact_addr_guard) = if let Some(fts_q) = fts_match_expr {
            let fts_idx = bound_vals.len() + 1;
            bound_vals.push(fts_q.into());
            (
                format!(
                    "WITH hit AS MATERIALIZED (
                        SELECT d.email_id AS id FROM search_fts
                        JOIN search_docs d ON d.rowid = search_fts.rowid
                        WHERE search_fts MATCH ?{fts_idx}
                          AND d.email_id NOT LIKE 'local-sent:%'
                    )"
                ),
                // Confirm exact address membership on the narrow FTS candidate set
                // before `ORDER BY ... LIMIT ?7` so trigram substring false positives
                // cannot consume the scan budget.
                " AND (
                    lower(m.from_address) IN (SELECT value FROM json_each(?1))
                    OR EXISTS (SELECT 1 FROM json_each(m.to_addresses) j WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each(?1)))
                    OR EXISTS (SELECT 1 FROM json_each(m.cc_addresses) j WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each(?1)))
                  )",
            )
        } else {
            let mut pre_checks: Vec<String> = Vec::with_capacity(all_addrs.len() + 1);
            for addr in &all_addrs {
                let probe = super::messages::json_escaped_address_probe(addr);
                let idx = bound_vals.len() + 1;
                bound_vals.push(probe.into());
                pre_checks.push(format!(
                    "(instr(lower(m3.to_addresses), ?{idx}) > 0 OR instr(lower(m3.cc_addresses), ?{idx}) > 0)"
                ));
            }
            pre_checks.push(
                "(instr(m3.to_addresses, '\\u') > 0 OR instr(m3.cc_addresses, '\\u') > 0)".into(),
            );
            let pre_sql = format!("({})", pre_checks.join(" OR "));
            (
                format!(
                    "WITH hit AS MATERIALIZED (
                        SELECT m2.id FROM messages m2 INDEXED BY messages_by_sender
                         WHERE m2.remote_state = 'present'
                           AND (?6 IS NULL OR m2.account_id IN (SELECT value FROM json_each(?6)))
                           AND lower(m2.from_address) IN (SELECT value FROM json_each(?1))
                        UNION
                        SELECT m3.id FROM messages m3
                         WHERE m3.remote_state = 'present'
                           AND (?6 IS NULL OR m3.account_id IN (SELECT value FROM json_each(?6)))
                           AND {pre_sql}
                           AND (
                             EXISTS (SELECT 1 FROM json_each(m3.to_addresses) j WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each(?1)))
                             OR EXISTS (SELECT 1 FROM json_each(m3.cc_addresses) j WHERE lower(json_extract(j.value, '$.address')) IN (SELECT value FROM json_each(?1)))
                           )
                    )"
                ),
                "",
            )
        };
        let sql = format!(
            "{hit_cte}
             SELECT m.id, m.account_id, m.conversation_id, m.message_id_header,
                    lower(m.from_address), m.to_addresses, m.cc_addresses
             FROM hit
             CROSS JOIN messages m ON m.id = hit.id
             {visible_rest} AND {OUTSIDE_JUNK}
               AND m.id <> ?2
               AND (?4 IS NULL OR m.account_id <> ?3 OR m.conversation_id IS NULL OR m.conversation_id <> ?4)
               AND (?5 IS NULL OR m.account_id <> ?3 OR lower(trim(COALESCE(m.message_id_header, ''))) <> ?5)
               AND (?6 IS NULL OR m.account_id IN (SELECT value FROM json_each(?6)))
               {exact_addr_guard}
             ORDER BY m.received_at DESC, m.id DESC
             LIMIT ?7"
        );
        let mut stmt = self.db.prepare(&sql)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(bound_vals), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut matched_ids: Vec<String> = Vec::new();
        let mut seen_convs: HashSet<(String, String)> = HashSet::new();
        let mut seen_msg_ids: HashSet<(String, String)> = HashSet::new();
        for (msg_id, acc_id, conv_id, msg_id_hdr, from_addr, to_json, cc_json) in rows {
            let mut groups_hit: HashSet<usize> = HashSet::new();
            if let Some(&g) = addr_to_group.get(&from_addr) {
                groups_hit.insert(g);
            }
            for raw_json in [&to_json, &cc_json] {
                if let Ok(list) = serde_json::from_str::<Vec<MailAddress>>(raw_json) {
                    for addr in list {
                        let lower = addr.address.trim().to_ascii_lowercase();
                        if let Some(&g) = addr_to_group.get(&lower) {
                            groups_hit.insert(g);
                        }
                    }
                }
            }
            if groups_hit.len() >= 2 {
                if let Some(cid) = conv_id
                    && !seen_convs.insert((acc_id.clone(), cid))
                {
                    continue;
                }
                if let Some(hdr) = msg_id_hdr
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    && !seen_msg_ids.insert((acc_id, hdr.to_ascii_lowercase()))
                {
                    continue;
                }
                matched_ids.push(msg_id);
                if matched_ids.len() >= limit {
                    break;
                }
            }
        }

        let mut out = Vec::new();
        for msg_id in matched_ids {
            if out.len() >= limit {
                break;
            }
            if let Ok(summary) = self.email_summary(&msg_id) {
                out.push(summary);
            }
        }
        Ok(out)
    }
}

struct AnchorHeaders {
    id: String,
    account_id: String,
    conversation_id: Option<String>,
    message_id_header: Option<String>,
    from: MailAddress,
    to: Vec<MailAddress>,
    cc: Vec<MailAddress>,
}

fn is_noreply_address(address: &str) -> bool {
    let local = address.split_once('@').map_or(address, |(l, _)| l);
    matches!(
        local,
        "noreply" | "no-reply" | "donotreply" | "do-not-reply" | "mailer-daemon" | "postmaster"
    )
}
