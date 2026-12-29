//! Contact aggregation rules and recipient suggestions (see
//! `storage/contacts.rs`).
use std::{cmp::Reverse, collections::HashMap, collections::HashSet};

use super::AccountService;
use crate::{
    AppError,
    contacts::{
        CollectedContact, CollectedContactSort, Contact, ContactEmail, ContactGroup,
        ContactInteractionStats, ContactSource, CorrespondentAttachmentsPage, CsvExportResult,
        CsvImportResult, EmailContextSnapshot, ExtractedContactProfile, LOCAL_DEFAULT_BOOK_ID,
        MAX_CONTACT_DISPLAY_NAME_CHARS, MAX_CONTACT_EMAIL_LABEL_CHARS, MAX_CONTACT_EMAILS,
        MAX_CONTACT_FIELD_CHARS, MAX_CONTACT_GROUP_NAME_CHARS, MAX_CONTACT_NOTES_CHARS,
        MAX_CORRESPONDENT_ADDRESSES, MergeContactsInput, OrganizationPeer, UpsertContactGroupInput,
        UpsertContactInput, VcardExportResult, VcardImportResult, csv, pinyin_match,
        signature_extract, vcard,
    },
    mail::{
        ContactAggregation, ContactSenderPreview, ContactSuggestion, MailAddress,
        SavedContactAggregation, SenderRuleState, SenderRulesSnapshot,
    },
    storage::{
        contacts::{CandidateFilter, ContactStats},
        contacts_book::{ValidatedContactUpsert, ValidatedGroupUpsert, ValidatedMergeContacts},
    },
};

/// Suggestions returned when the caller names no limit.
pub const DEFAULT_CONTACT_SUGGESTIONS: u32 = 8;
/// Most suggestions one query may ask for.
pub const MAX_CONTACT_SUGGESTIONS: u32 = 20;
/// Longest suggestion query, in characters, after trimming.
const MAX_SUGGESTION_QUERY_CHARS: usize = 320;
/// Local parts of addresses nobody writes to.
const NO_REPLY: [&str; 6] = [
    "noreply",
    "no-reply",
    "donotreply",
    "do-not-reply",
    "mailer-daemon",
    "postmaster",
];
/// A message sent to an address weighs this many received ones.
const SENT_WEIGHT: u32 = 3;

/// A sender address as stored and compared: trimmed and ASCII-lowercased.
/// Rejects values that cannot be an address before SQL sees them.
pub(crate) fn normalize_sender_address(value: &str, field: &str) -> Result<String, AppError> {
    let value = value.trim();
    if value.is_empty()
        || value.chars().count() > 320
        || !value.contains('@')
        || value.chars().any(char::is_control)
    {
        return Err(AppError::validation(field));
    }
    Ok(value.to_ascii_lowercase())
}

/// An exact email address as stored and compared in sender rules: trimmed and
/// ASCII-lowercased. Rejects wildcards (`@domain` / `*@domain`), whitespace,
/// and addresses without a domain label before SQL sees them.
pub(crate) fn normalize_exact_sender_address(value: &str, field: &str) -> Result<String, AppError> {
    let value = value.trim();
    if value.is_empty()
        || value.chars().count() > 320
        || value.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(AppError::validation(field));
    }
    let Some((local, domain)) = value.split_once('@') else {
        return Err(AppError::validation(field));
    };
    if local.is_empty()
        || local.contains('*')
        || domain.is_empty()
        || domain.contains('@')
        || domain.contains('*')
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
        || domain.contains("..")
    {
        return Err(AppError::validation(field));
    }
    Ok(value.to_ascii_lowercase())
}

/// Longest custom display name for an aggregated contact, in Unicode scalar values.
const MAX_CUSTOM_AGGREGATION_NAME_CHARS: usize = 120;
/// Relay / notification local-part tokens commonly shared by multiple actors.
const SHARED_RELAY_LOCAL_TOKENS: [&str; 6] = [
    "notification",
    "notifications",
    "notify",
    "bot",
    "mailer",
    "daemon",
];
/// Generic domain labels ignored when checking whether a sender name simply names the domain brand.
const GENERIC_DOMAIN_LABELS: [&str; 12] = [
    "com",
    "org",
    "net",
    "io",
    "app",
    "dev",
    "co",
    "cn",
    "mail",
    "notify",
    "notifications",
    "docs",
];

/// Normalizes an optional sender display name for `(address + senderName)` matching.
/// Trims ASCII whitespace (`' '`, `\t`, `\n`, `\r`) and returns `(trimmed_display, ascii_lowercase_key)`,
/// matching SQLite's `lower(trim(COALESCE(m.from_name, ''), ' ' || char(9, 10, 13)))` bit-for-bit.
pub(crate) fn normalize_optional_sender_name(
    raw: Option<&str>,
    field: &str,
) -> Result<Option<(String, String)>, AppError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let trimmed = value.trim_matches([' ', '\t', '\n', '\r']);
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > 320 || trimmed.chars().any(char::is_control) {
        return Err(AppError::validation(field));
    }
    Ok(Some((trimmed.to_owned(), trimmed.to_ascii_lowercase())))
}

/// Normalizes an optional user-defined custom display name for an aggregation rule.
pub(crate) fn normalize_optional_custom_name(
    raw: Option<&str>,
    field: &str,
) -> Result<Option<String>, AppError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > MAX_CUSTOM_AGGREGATION_NAME_CHARS
        || trimmed.chars().any(char::is_control)
    {
        return Err(AppError::validation(field));
    }
    Ok(Some(trimmed.to_owned()))
}

fn is_relay_local_part(local: &str) -> bool {
    local.contains("noreply")
        || local.contains("no-reply")
        || local.contains("donotreply")
        || local.contains("do-not-reply")
        || local
            .split(['.', '-', '_', '+'])
            .filter(|part| !part.is_empty())
            .any(|part| SHARED_RELAY_LOCAL_TOKENS.contains(&part))
}

fn sender_name_matches_domain_brand(sender_name: &str, domain: &str) -> bool {
    let clean_name: String = sender_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if clean_name.is_empty() {
        return false;
    }
    domain
        .split('.')
        .filter(|label| !label.is_empty() && !GENERIC_DOMAIN_LABELS.contains(label))
        .any(|label| clean_name == label || clean_name == format!("{label}notifications"))
}

fn is_relay_address_with_distinct_name(address: &str, sender_name: Option<&str>) -> bool {
    let Some(name) = sender_name.map(str::trim).filter(|name| !name.is_empty()) else {
        return false;
    };
    let Some((local, domain)) = address.rsplit_once('@') else {
        return false;
    };
    is_relay_local_part(local) && !sender_name_matches_domain_brand(name, domain)
}

impl AccountService {
    pub fn list_contact_aggregations(&self) -> Result<Vec<ContactAggregation>, AppError> {
        self.storage.list_contact_aggregations()
    }

    /// Idempotent address-wide aggregation shortcut; keeps existing call sites concise.
    pub fn set_contact_aggregation(
        &mut self,
        address: &str,
        aggregated: bool,
    ) -> Result<(), AppError> {
        self.set_contact_aggregation_scoped(address, None, aggregated, None)?;
        Ok(())
    }

    /// Adds, updates, or removes an address-wide or `(address + senderName)` aggregation rule.
    pub fn set_contact_aggregation_scoped(
        &mut self,
        address: &str,
        sender_name: Option<&str>,
        aggregated: bool,
        custom_name: Option<&str>,
    ) -> Result<Vec<SavedContactAggregation>, AppError> {
        self.set_contact_aggregation_scoped_with_mode(
            address,
            sender_name,
            aggregated,
            custom_name,
            None,
        )
    }

    /// Sets a rule and optionally updates its subject grouping mode.
    pub fn set_contact_aggregation_scoped_with_mode(
        &mut self,
        address: &str,
        sender_name: Option<&str>,
        aggregated: bool,
        custom_name: Option<&str>,
        group_by_subject: Option<bool>,
    ) -> Result<Vec<SavedContactAggregation>, AppError> {
        self.set_contact_aggregation_scoped_with_options(
            address,
            sender_name,
            aggregated,
            custom_name,
            group_by_subject,
            false,
        )
    }

    /// Sets, exempts, or removes a contact aggregation rule.
    pub fn set_contact_aggregation_scoped_with_options(
        &mut self,
        address: &str,
        sender_name: Option<&str>,
        aggregated: bool,
        custom_name: Option<&str>,
        group_by_subject: Option<bool>,
        exempt: bool,
    ) -> Result<Vec<SavedContactAggregation>, AppError> {
        let address = normalize_sender_address(address, "address")?;
        let sender_name = normalize_optional_sender_name(sender_name, "senderName")?;
        let custom_name = if aggregated {
            normalize_optional_custom_name(custom_name, "customName")?
        } else {
            None
        };
        let sender_ref = sender_name
            .as_ref()
            .map(|(display, key)| (display.as_str(), key.as_str()));
        self.storage.set_contact_aggregation(
            &address,
            sender_ref,
            aggregated,
            custom_name.as_deref(),
            group_by_subject,
            exempt,
        )
    }

    /// Renames or clears the local custom display name on an existing aggregation rule.
    pub fn rename_contact_aggregation(
        &mut self,
        address: &str,
        sender_name: Option<&str>,
        custom_name: Option<&str>,
    ) -> Result<ContactAggregation, AppError> {
        let address = normalize_sender_address(address, "address")?;
        let sender_name = normalize_optional_sender_name(sender_name, "senderName")?;
        let custom_name = normalize_optional_custom_name(custom_name, "customName")?;
        let sender_key = sender_name
            .as_ref()
            .map(|(_, key)| key.as_str())
            .unwrap_or("");
        self.storage
            .rename_contact_aggregation(&address, sender_key, custom_name.as_deref())
    }

    /// Inspects distinct sender names and active rules for `address` so the UI
    /// knows whether to ask for single-sender vs full-address scope.
    pub fn inspect_contact_aggregation(
        &self,
        address: &str,
        sender_name: Option<&str>,
    ) -> Result<ContactSenderPreview, AppError> {
        let address = normalize_sender_address(address, "address")?;
        // Malformed incoming header display names (e.g. control chars or >320 chars)
        // must not prevent inspecting or grouping the underlying address.
        let sender_name = normalize_optional_sender_name(sender_name, "senderName")
            .ok()
            .flatten();
        let is_relay = is_relay_address_with_distinct_name(
            &address,
            sender_name.as_ref().map(|(display, _)| display.as_str()),
        );
        self.storage.inspect_contact_aggregation(&address, is_relay)
    }

    pub fn list_sender_rules(&self) -> Result<SenderRulesSnapshot, AppError> {
        let rules = self.storage.list_sender_rules()?;
        let mut own_addresses = self.storage.contact_own_addresses(None)?;
        own_addresses.sort();
        own_addresses.dedup();
        Ok(SenderRulesSnapshot {
            rules,
            own_addresses,
        })
    }

    /// Sets or clears priority/block flags for an exact sender address,
    /// enforcing mutual exclusion and rejecting blocking any of the user's own
    /// addresses. Returns the previous rule state for single-step undo.
    pub fn set_sender_rule(
        &mut self,
        address: &str,
        state: SenderRuleState,
    ) -> Result<SenderRuleState, AppError> {
        self.set_sender_rule_with_options(address, state, false)
    }

    pub fn set_sender_rule_with_options(
        &mut self,
        address: &str,
        state: SenderRuleState,
        clear_message_overrides: bool,
    ) -> Result<SenderRuleState, AppError> {
        if state.is_priority && state.is_blocked {
            return Err(AppError::validation("rule"));
        }
        let address = normalize_exact_sender_address(address, "address")?;
        if state.is_blocked
            && self
                .storage
                .contact_own_addresses(None)?
                .iter()
                .any(|own| own == &address)
        {
            return Err(AppError::validation("address"));
        }
        self.storage
            .set_sender_rule_with_options(&address, state, clear_message_overrides)
    }

    /// Filters blocked senders out of newly arrived inbox mail and tags
    /// priority senders before `CoreEvent::NewMail` leaves the core.
    #[allow(dead_code)]
    pub(crate) fn prepare_new_mail(
        &self,
        account_id: &str,
        account_name: String,
        arrivals: Vec<crate::events::NewMailMessage>,
    ) -> Result<Option<crate::events::NewMail>, AppError> {
        let (_, notify) = self.prepare_inbox_arrivals(
            account_id,
            account_name,
            arrivals,
            &std::collections::HashSet::new(),
        )?;
        Ok(notify)
    }

    /// Prepares newly arrived unread inbox mail into two streams:
    /// 1. `inbox_mail`: all non-blocked unread visible inbox arrivals (used by
    ///    notification-independent host automation such as verification-code
    ///    auto-copy).
    /// 2. `notification_mail`: the notification-eligible subset after applying
    ///    incoming-rule notification mutes and per-category `mute_notifications`.
    pub(crate) fn prepare_inbox_arrivals(
        &self,
        account_id: &str,
        account_name: String,
        arrivals: Vec<crate::events::NewMailMessage>,
        suppressed_notification_ids: &std::collections::HashSet<String>,
    ) -> Result<
        (
            Option<crate::events::NewMail>,
            Option<crate::events::NewMail>,
        ),
        AppError,
    > {
        if arrivals.is_empty() {
            return Ok((None, None));
        }
        let addresses: Vec<String> = arrivals
            .iter()
            .map(|message| message.from.address.clone())
            .collect();
        let rules = self.storage.sender_rules_for_addresses(&addresses)?;
        let code_cutoff = chrono::Utc::now() - chrono::Duration::minutes(15);
        let mut inbox_messages = Vec::with_capacity(arrivals.len());
        for mut message in arrivals {
            let key = message.from.address.trim().to_ascii_lowercase();
            let rule = rules.get(&key).cloned().unwrap_or_default();
            if rule.is_blocked {
                continue;
            }
            if self
                .storage
                .notification_header(&message.email_id)?
                .is_none_or(|(_, _, is_read)| is_read)
            {
                continue;
            }
            let within_code_window = chrono::DateTime::parse_from_rfc3339(&message.received_at)
                .is_ok_and(|dt| dt.with_timezone(&chrono::Utc) >= code_cutoff);
            let is_fresh_code = within_code_window
                && crate::mail::category::classify_message(
                    crate::mail::category::ClassificationInput {
                        from_address: &message.from.address,
                        from_name: message.from.name.as_deref(),
                        subject: &message.subject,
                        ..Default::default()
                    },
                )
                .1;
            let effective_personal = match rule.category_override.as_ref() {
                Some(cat) if cat.is_personal() => true,
                Some(_) => false,
                None => message.in_main_list,
            };
            message.is_priority = rule.is_priority;
            message.in_main_list = self
                .storage
                .try_is_message_in_main_list(&message.email_id)
                .unwrap_or(
                    rule.is_priority
                        || rule.show_in_main_list
                        || is_fresh_code
                        || effective_personal,
                );
            inbox_messages.push(message);
        }
        let unmuted_ids: Vec<String> = inbox_messages
            .iter()
            .filter(|m| !suppressed_notification_ids.contains(&m.email_id))
            .map(|m| m.email_id.clone())
            .collect();
        let category_muted = self.storage.muted_category_message_ids(&unmuted_ids);
        let notification_messages: Vec<crate::events::NewMailMessage> = inbox_messages
            .iter()
            .filter(|m| {
                !suppressed_notification_ids.contains(&m.email_id)
                    && !category_muted.contains(&m.email_id)
            })
            .cloned()
            .collect();
        let build = |messages: Vec<crate::events::NewMailMessage>| {
            (!messages.is_empty()).then(|| crate::events::NewMail {
                account_id: account_id.to_owned(),
                account_name: account_name.clone(),
                count: u32::try_from(messages.len()).unwrap_or(u32::MAX),
                messages,
            })
        };
        Ok((build(inbox_messages), build(notification_messages)))
    }

    #[allow(dead_code)]
    pub(crate) fn sender_rules_for_addresses(
        &self,
        addresses: &[String],
    ) -> Result<std::collections::HashMap<String, SenderRuleState>, AppError> {
        self.storage.sender_rules_for_addresses(addresses)
    }

    /// Recipient suggestions for a composer address field (sending.md
    /// section 17.4): matching groups (when enabled), saved contacts, then
    /// auto-collected history ranked by sent-first weighted score.
    pub fn mail_contacts(
        &self,
        query: &str,
        limit: Option<u32>,
    ) -> Result<Vec<ContactSuggestion>, AppError> {
        self.suggest_contacts_with_options(query, limit, false, None)
    }

    pub fn mail_contacts_with_options(
        &self,
        query: &str,
        limit: Option<u32>,
        include_groups: bool,
    ) -> Result<Vec<ContactSuggestion>, AppError> {
        self.suggest_contacts_with_options(query, limit, include_groups, None)
    }

    pub(crate) fn suggest_contacts_scoped(
        &self,
        query: &str,
        limit: Option<u32>,
        account_ids: Option<&[String]>,
    ) -> Result<Vec<ContactSuggestion>, AppError> {
        self.suggest_contacts_with_options(query, limit, false, account_ids)
    }

    pub(crate) fn suggest_contacts_with_options(
        &self,
        query: &str,
        limit: Option<u32>,
        include_groups: bool,
        account_ids: Option<&[String]>,
    ) -> Result<Vec<ContactSuggestion>, AppError> {
        let limit = limit.unwrap_or(DEFAULT_CONTACT_SUGGESTIONS);
        if !(1..=MAX_CONTACT_SUGGESTIONS).contains(&limit) {
            return Err(AppError::validation("limit"));
        }
        let query = query.trim();
        if query.chars().count() > MAX_SUGGESTION_QUERY_CHARS {
            return Err(AppError::validation("query"));
        }
        if query.is_empty() || account_ids.is_some_and(|ids| ids.is_empty()) {
            return Ok(vec![]);
        }
        let wanted = query.to_lowercase();
        let limit_usize = limit as usize;

        let mut results: Vec<ContactSuggestion> = Vec::new();
        let mut emitted_addresses: HashSet<String> = HashSet::new();

        // Load saved contacts once (shared by group expansion, saved matching, and history dedup).
        let saved_contacts = self.storage.list_contacts()?;
        let saved_by_id: HashMap<&str, &Contact> =
            saved_contacts.iter().map(|c| (c.id.as_str(), c)).collect();
        let saved_addresses: HashSet<String> = saved_contacts
            .iter()
            .flat_map(|c| c.emails.iter().map(|e| e.address.clone()))
            .collect();

        // 1. Contact groups (when requested by composer).
        if include_groups && results.len() < limit_usize {
            let groups = self.storage.list_contact_groups()?;
            for group in groups {
                if results.len() >= limit_usize {
                    break;
                }
                if group.member_contact_ids.is_empty() {
                    continue;
                }
                let Some(name_match) = pinyin_match::match_name_span(&wanted, &group.name) else {
                    continue;
                };
                let mut members = Vec::new();
                let mut seen_member_addr = HashSet::new();
                for cid in &group.member_contact_ids {
                    if let Some(contact) = saved_by_id.get(cid.as_str())
                        && let Some(primary) = contact
                            .emails
                            .iter()
                            .find(|e| e.is_primary)
                            .or_else(|| contact.emails.first())
                        && seen_member_addr.insert(primary.address.clone())
                    {
                        members.push(MailAddress {
                            name: Some(contact.display_name.clone()),
                            address: primary.address.clone(),
                        });
                    }
                }
                if !members.is_empty() {
                    results.push(ContactSuggestion {
                        name: Some(group.name),
                        name_match: Some(name_match),
                        address: String::new(),
                        contact_id: None,
                        group_id: Some(group.id),
                        group_members: members,
                        is_saved: true,
                    });
                }
            }
        }

        // 2. Saved contacts matching display_name, company, or any bound email address.
        if results.len() < limit_usize && !saved_contacts.is_empty() {
            let mut matched_saved: Vec<(&Contact, &ContactEmail, Option<[u32; 2]>, u8)> =
                Vec::new();
            for contact in &saved_contacts {
                let display_match = pinyin_match::match_name_span(&wanted, &contact.display_name);
                let company_hit = display_match.is_none()
                    && !contact.company.is_empty()
                    && pinyin_match::matches_name(&wanted, &contact.company);
                let name_matched = display_match.is_some() || company_hit;
                for email in &contact.emails {
                    if name_matched || matches(&wanted, &email.address, None) {
                        let tier = match_tier(&wanted, &email.address, name_matched);
                        matched_saved.push((contact, email, display_match, tier));
                    }
                }
            }
            if !matched_saved.is_empty() {
                let matched_addrs: Vec<String> = matched_saved
                    .iter()
                    .map(|(_, e, _, _)| e.address.clone())
                    .collect();
                let mut stats_by_addr: HashMap<String, Person> = HashMap::new();
                for (addr, st) in self.storage.contact_sent(&matched_addrs, account_ids)? {
                    if st.count > 0 {
                        let p = stats_by_addr.entry(addr).or_default();
                        p.sent_to = true;
                        p.add(st, SENT_WEIGHT);
                    }
                }
                for (addr, st) in self.storage.contact_received(&matched_addrs, account_ids)? {
                    stats_by_addr.entry(addr).or_default().add(st, 1);
                }
                matched_saved.sort_by_cached_key(|(contact, email, _, tier)| {
                    let st = stats_by_addr.get(&email.address);
                    (
                        *tier,
                        !contact.is_starred,
                        !email.is_primary,
                        !st.is_some_and(|p| p.sent_to),
                        Reverse(st.map_or(0, |p| p.score)),
                        contact.display_name.to_lowercase(),
                        email.address.clone(),
                    )
                });
                for (contact, email, display_match, _) in matched_saved {
                    if results.len() >= limit_usize {
                        break;
                    }
                    if emitted_addresses.insert(email.address.clone()) {
                        results.push(ContactSuggestion {
                            name: Some(contact.display_name.clone()),
                            name_match: display_match,
                            address: email.address.clone(),
                            contact_id: Some(contact.id.clone()),
                            group_id: None,
                            group_members: Vec::new(),
                            is_saved: true,
                        });
                    }
                }
            }
        }

        // 3. Auto-collected history candidates (scoped by `account_ids`).
        let remaining = limit_usize.saturating_sub(results.len());
        if remaining == 0 {
            return Ok(results);
        }

        let own: HashSet<String> = self
            .storage
            .contact_own_addresses(account_ids)?
            .into_iter()
            .collect();
        let blocked = self.storage.blocked_sender_addresses()?;
        let suppressed = self.storage.suppressed_suggestion_set()?;
        let candidates: Vec<String> = self
            .storage
            .contact_candidates(&prefilter(query), account_ids)?
            .into_iter()
            .filter(|address| {
                !own.contains(address)
                    && !no_reply(address)
                    && !saved_addresses.contains(address)
                    && !emitted_addresses.contains(address)
                    && !blocked.contains(address)
                    && !suppressed.contains(address)
            })
            .collect();

        // People written to rank first, so the others are counted only when
        // too few of them match.
        let mut written: HashMap<String, Person> = HashMap::new();
        for (address, stats) in self.storage.contact_sent(&candidates, account_ids)? {
            if stats.count > 0 {
                let person = written.entry(address).or_default();
                person.sent_to = true;
                person.add(stats, SENT_WEIGHT);
            }
        }
        let (known, others): (Vec<String>, Vec<String>) = candidates
            .into_iter()
            .partition(|address| written.contains_key(address));
        for (address, stats) in self.storage.contact_received(&known, account_ids)? {
            written.entry(address).or_default().add(stats, 1);
        }
        let matching = |people: HashMap<String, Person>| {
            people.into_iter().filter(|(address, person)| {
                matches(
                    &wanted,
                    address,
                    person.name.as_ref().map(|(_, name)| name.as_str()),
                )
            })
        };
        let mut ranked: Vec<(String, Person)> = matching(written).collect();
        let tier0_count = ranked
            .iter()
            .filter(|(address, person)| {
                let name_hit = person
                    .name
                    .as_ref()
                    .is_some_and(|(_, n)| pinyin_match::matches_name(&wanted, n));
                match_tier(&wanted, address, name_hit) == 0
            })
            .count();
        if tier0_count < remaining {
            let mut received: HashMap<String, Person> = HashMap::new();
            for (address, stats) in self.storage.contact_received(&others, account_ids)? {
                received.entry(address).or_default().add(stats, 1);
            }
            ranked.extend(matching(received));
        }
        ranked.sort_by_cached_key(|(address, person)| {
            let name_hit = person
                .name
                .as_ref()
                .is_some_and(|(_, n)| pinyin_match::matches_name(&wanted, n));
            let tier = match_tier(&wanted, address, name_hit);
            (
                tier,
                !person.sent_to,
                Reverse(person.score),
                Reverse(person.last.clone()),
                address.clone(),
            )
        });
        ranked.truncate(remaining);
        results.extend(ranked.into_iter().map(|(address, person)| {
            let name = person.name.map(|(_, name)| name);
            let name_match = name
                .as_deref()
                .and_then(|value| pinyin_match::match_name_span(&wanted, value));
            ContactSuggestion {
                name,
                name_match,
                address,
                contact_id: None,
                group_id: None,
                group_members: Vec::new(),
                is_saved: false,
            }
        }));
        Ok(results)
    }

    // ---------------------------------------------------------------------
    // Local-first Contact Book CRUD, Collected Contacts, Suppressions & vCard
    // ---------------------------------------------------------------------

    pub fn list_contacts(&self) -> Result<Vec<Contact>, AppError> {
        self.storage.list_contacts()
    }

    pub fn get_contact(&self, id: &str) -> Result<Option<Contact>, AppError> {
        let id = id.trim();
        if id.is_empty() {
            return Err(AppError::validation("id"));
        }
        self.storage.get_contact(id)
    }

    pub fn upsert_contact(&mut self, input: UpsertContactInput) -> Result<Contact, AppError> {
        let display_name = clean_required_field(
            &input.display_name,
            MAX_CONTACT_DISPLAY_NAME_CHARS,
            "displayName",
        )?;
        let company = clean_optional_field(&input.company, MAX_CONTACT_FIELD_CHARS, "company")?;
        let title = clean_optional_field(&input.title, MAX_CONTACT_FIELD_CHARS, "title")?;
        let phone = clean_optional_field(&input.phone, MAX_CONTACT_FIELD_CHARS, "phone")?;
        let notes = clean_notes_field(&input.notes, MAX_CONTACT_NOTES_CHARS, "notes")?;

        if input.emails.is_empty() || input.emails.len() > MAX_CONTACT_EMAILS {
            return Err(AppError::validation("emails"));
        }
        let mut seen = HashSet::new();
        let mut emails = Vec::with_capacity(input.emails.len());
        for item in input.emails {
            let address = normalize_exact_sender_address(&item.address, "emails")?;
            if !seen.insert(address.clone()) {
                return Err(AppError::validation("emails"));
            }
            let label = clean_optional_field(&item.label, MAX_CONTACT_EMAIL_LABEL_CHARS, "emails")?;
            emails.push(ContactEmail {
                address,
                label,
                is_primary: item.is_primary,
            });
        }
        // Guarantee exactly one primary email.
        if let Some(primary_idx) = emails.iter().position(|e| e.is_primary) {
            for (idx, email) in emails.iter_mut().enumerate() {
                email.is_primary = idx == primary_idx;
            }
        } else if let Some(first) = emails.first_mut() {
            first.is_primary = true;
        }

        let id = input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        self.storage.upsert_contact(ValidatedContactUpsert {
            id,
            book_id: LOCAL_DEFAULT_BOOK_ID.to_owned(),
            display_name,
            emails,
            company,
            title,
            phone,
            notes,
            is_starred: input.is_starred,
            source: ContactSource::Manual,
            group_ids: input.group_ids,
        })
    }

    pub fn delete_contact(&mut self, id: &str) -> Result<bool, AppError> {
        let id = id.trim();
        if id.is_empty() {
            return Err(AppError::validation("id"));
        }
        self.storage.delete_contact(id)
    }

    pub fn list_contact_groups(&self) -> Result<Vec<ContactGroup>, AppError> {
        self.storage.list_contact_groups()
    }

    pub fn upsert_contact_group(
        &mut self,
        input: UpsertContactGroupInput,
    ) -> Result<(ContactGroup, Vec<String>), AppError> {
        let name = clean_required_field(&input.name, MAX_CONTACT_GROUP_NAME_CHARS, "name")?;
        let id = input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        self.storage.upsert_contact_group(ValidatedGroupUpsert {
            id,
            book_id: LOCAL_DEFAULT_BOOK_ID.to_owned(),
            name,
            member_contact_ids: input.member_contact_ids,
        })
    }

    pub fn delete_contact_group(&mut self, id: &str) -> Result<(bool, Vec<String>), AppError> {
        let id = id.trim();
        if id.is_empty() {
            return Err(AppError::validation("id"));
        }
        self.storage.delete_contact_group(id)
    }

    /// Auto-collected correspondents discovered from cached mail & sent outbox,
    /// excluding own addresses, `noreply`, already-saved contacts, blocked
    /// senders, and explicitly suppressed suggestion addresses.
    pub fn list_collected_contacts(
        &self,
        query: Option<&str>,
        limit: Option<u32>,
    ) -> Result<Vec<CollectedContact>, AppError> {
        self.list_collected_contacts_with_options(
            query,
            limit,
            false,
            CollectedContactSort::Frequency,
        )
    }

    /// Auto-collected correspondents discovered from cached mail & sent outbox,
    /// with optional inclusion of saved contacts and selectable ranking order.
    pub fn list_collected_contacts_with_options(
        &self,
        query: Option<&str>,
        limit: Option<u32>,
        include_saved: bool,
        sort: CollectedContactSort,
    ) -> Result<Vec<CollectedContact>, AppError> {
        const DEFAULT_COLLECTED_LIMIT: u32 = 200;
        const MAX_COLLECTED_LIMIT: u32 = 500;
        let limit = limit.unwrap_or(DEFAULT_COLLECTED_LIMIT);
        if !(1..=MAX_COLLECTED_LIMIT).contains(&limit) {
            return Err(AppError::validation("limit"));
        }
        let trimmed_query = query.map(str::trim).filter(|q| !q.is_empty());
        if let Some(q) = trimmed_query
            && q.chars().count() > MAX_SUGGESTION_QUERY_CHARS
        {
            return Err(AppError::validation("query"));
        }

        let own: HashSet<String> = self
            .storage
            .contact_own_addresses(None)?
            .into_iter()
            .collect();
        let saved = if include_saved {
            HashSet::new()
        } else {
            self.storage.saved_contact_addresses()?
        };
        let blocked = self.storage.blocked_sender_addresses()?;
        let suppressed = self.storage.suppressed_suggestion_set()?;
        let allowed = |address: &str| {
            !address.is_empty()
                && !own.contains(address)
                && !no_reply(address)
                && (include_saved || !saved.contains(address))
                && !blocked.contains(address)
                && !suppressed.contains(address)
        };

        #[derive(Default)]
        struct Row {
            sent_count: u32,
            received_count: u32,
            last: String,
            last_sent: Option<String>,
            last_received: Option<String>,
            name: Option<(String, String)>,
        }
        let merge_sent = |by_addr: &mut HashMap<String, Row>,
                          address: String,
                          st: crate::storage::contacts::ContactStats| {
            let entry = by_addr.entry(address).or_default();
            entry.sent_count = entry.sent_count.saturating_add(st.count);
            if !st.last.is_empty()
                && entry
                    .last_sent
                    .as_deref()
                    .is_none_or(|cur| cur < st.last.as_str())
            {
                entry.last_sent = Some(st.last.clone());
            }
            if entry.last < st.last {
                entry.last = st.last;
            }
            if let Some(named) = st.name
                && entry.name.as_ref().is_none_or(|cur| cur < &named)
            {
                entry.name = Some(named);
            }
        };
        let merge_received =
            |by_addr: &mut HashMap<String, Row>,
             address: String,
             st: crate::storage::contacts::ContactStats| {
                let entry = by_addr.entry(address).or_default();
                entry.received_count = entry.received_count.saturating_add(st.count);
                if !st.last.is_empty()
                    && entry
                        .last_received
                        .as_deref()
                        .is_none_or(|cur| cur < st.last.as_str())
                {
                    entry.last_received = Some(st.last.clone());
                }
                if entry.last < st.last {
                    entry.last = st.last;
                }
                if let Some(named) = st.name
                    && entry.name.as_ref().is_none_or(|cur| cur < &named)
                {
                    entry.name = Some(named);
                }
            };

        let mut by_addr: HashMap<String, Row> = HashMap::new();
        if let Some(q) = trimmed_query {
            let filter = prefilter(q);
            let candidates: Vec<String> = self
                .storage
                .contact_candidates(&filter, None)?
                .into_iter()
                .filter(|address| allowed(address))
                .collect();
            if candidates.is_empty() {
                return Ok(Vec::new());
            }
            for (address, st) in self.storage.contact_sent(&candidates, None)? {
                merge_sent(&mut by_addr, address, st);
            }
            for (address, st) in self.storage.contact_received(&candidates, None)? {
                merge_received(&mut by_addr, address, st);
            }
        } else {
            // Unfiltered fast path: aggregate Sent recipients directly without
            // scanning every historical sender or passing a massive `json_each`
            // candidate list. Sent correspondents strictly outrank received-only
            // senders, so received-only senders are only queried when fewer than
            // `limit` sent correspondents exist.
            for (address, st) in self.storage.contact_all_sent(None)? {
                if allowed(&address) {
                    merge_sent(&mut by_addr, address, st);
                }
            }
            if by_addr.len() < limit as usize {
                // Fewer than `limit` sent correspondents exist: one pass over
                // `contact_all_received` enriches sent correspondents AND fills
                // the remaining slots with received-only senders.
                for (address, st) in self.storage.contact_all_received(None)? {
                    if allowed(&address) {
                        merge_received(&mut by_addr, address, st);
                    }
                }
            } else if !by_addr.is_empty() {
                if sort == CollectedContactSort::Recent {
                    // In `Recent` mode, when `>= limit` sent correspondents exist,
                    // `last_sent` and `sent_count` alone determine the top `limit`
                    // winners; pre-truncate before calling `contact_received` so we
                    // enrich at most `limit` addresses instead of thousands.
                    let mut sent_entries: Vec<(String, Row)> = by_addr.into_iter().collect();
                    sent_entries.sort_by_cached_key(|(addr, row)| {
                        (
                            Reverse(row.last_sent.clone()),
                            Reverse(row.sent_count),
                            addr.clone(),
                        )
                    });
                    sent_entries.truncate(limit as usize);
                    by_addr = sent_entries.into_iter().collect();
                }
                let sent_addrs: Vec<String> = by_addr.keys().cloned().collect();
                for (address, st) in self.storage.contact_received(&sent_addrs, None)? {
                    merge_received(&mut by_addr, address, st);
                }
            }
        }

        let wanted = trimmed_query.map(str::to_lowercase);
        let mut items: Vec<(String, Row)> = by_addr
            .into_iter()
            .filter(|(addr, row)| {
                if row.sent_count == 0 && row.received_count == 0 {
                    return false;
                }
                match &wanted {
                    Some(w) => matches(w, addr, row.name.as_ref().map(|(_, n)| n.as_str())),
                    None => true,
                }
            })
            .collect();
        match sort {
            CollectedContactSort::Frequency => {
                items.sort_by_cached_key(|(addr, row)| {
                    let score = row
                        .sent_count
                        .saturating_mul(SENT_WEIGHT)
                        .saturating_add(row.received_count);
                    (
                        row.sent_count == 0,
                        Reverse(score),
                        Reverse(row.last.clone()),
                        addr.clone(),
                    )
                });
            }
            CollectedContactSort::Recent => {
                items.sort_by_cached_key(|(addr, row)| {
                    let (primary_at, primary_count) = if row.sent_count > 0 {
                        (row.last_sent.clone(), row.sent_count)
                    } else {
                        (row.last_received.clone(), row.received_count)
                    };
                    (
                        row.sent_count == 0,
                        Reverse(primary_at),
                        Reverse(primary_count),
                        addr.clone(),
                    )
                });
            }
        }
        items.truncate(limit as usize);
        Ok(items
            .into_iter()
            .map(|(address, row)| CollectedContact {
                address,
                name: row.name.map(|(_, n)| n),
                sent_count: row.sent_count,
                received_count: row.received_count,
                last_interaction_at: row.last,
                last_sent_at: row.last_sent,
                last_received_at: row.last_received,
            })
            .collect())
    }

    pub fn list_suppressed_suggestions(&self) -> Result<Vec<String>, AppError> {
        self.storage.list_suppressed_suggestions()
    }

    pub fn set_suggestion_suppression(
        &mut self,
        address: &str,
        suppressed: bool,
    ) -> Result<(), AppError> {
        let address = normalize_exact_sender_address(address, "address")?;
        self.storage
            .set_suggestion_suppression(&address, suppressed)
    }

    pub fn import_contacts_vcard(
        &mut self,
        vcard_text: &str,
    ) -> Result<(VcardImportResult, Vec<String>, Vec<String>), AppError> {
        let parsed = vcard::parse_vcards(vcard_text)?;
        self.storage
            .import_parsed_vcards(parsed.cards, parsed.skipped)
    }

    pub fn export_contacts_vcard(
        &self,
        contact_ids: Option<&[String]>,
    ) -> Result<VcardExportResult, AppError> {
        let mut contacts = self.storage.list_contacts()?;
        if let Some(ids) = contact_ids {
            let wanted: HashSet<&str> = ids.iter().map(String::as_str).collect();
            contacts.retain(|c| wanted.contains(c.id.as_str()));
        }
        let groups = self.storage.list_contact_groups()?;
        let group_names: HashMap<String, String> =
            groups.into_iter().map(|g| (g.id, g.name)).collect();
        let ids: Vec<String> = contacts.iter().map(|c| c.id.clone()).collect();
        let extras = self.storage.export_contact_vcard_extras(&ids)?;
        let vcard_text = vcard::export_vcards(&contacts, &group_names, &extras);
        let count = u32::try_from(contacts.len()).unwrap_or(u32::MAX);
        Ok(VcardExportResult { vcard_text, count })
    }

    pub fn merge_contacts(
        &mut self,
        input: MergeContactsInput,
    ) -> Result<(Contact, Vec<String>), AppError> {
        let target_id = input.target_id.trim();
        if target_id.is_empty() {
            return Err(AppError::validation("targetId"));
        }
        if input.source_ids.is_empty() || input.source_ids.len() > 32 {
            return Err(AppError::validation("sourceIds"));
        }
        let mut source_ids = Vec::with_capacity(input.source_ids.len());
        let mut seen = HashSet::new();
        for raw in &input.source_ids {
            let sid = raw.trim();
            if sid.is_empty() || sid == target_id || !seen.insert(sid.to_owned()) {
                return Err(AppError::validation("sourceIds"));
            }
            source_ids.push(sid.to_owned());
        }
        let display_name = clean_required_field(
            &input.display_name,
            MAX_CONTACT_DISPLAY_NAME_CHARS,
            "displayName",
        )?;
        let primary_address = match input.primary_address.as_deref().map(str::trim) {
            Some(addr) if !addr.is_empty() => {
                Some(normalize_exact_sender_address(addr, "primaryAddress")?)
            }
            _ => None,
        };
        let company = clean_optional_field(&input.company, MAX_CONTACT_FIELD_CHARS, "company")?;
        let title = clean_optional_field(&input.title, MAX_CONTACT_FIELD_CHARS, "title")?;
        let phone = clean_optional_field(&input.phone, MAX_CONTACT_FIELD_CHARS, "phone")?;
        let notes = clean_notes_field(&input.notes, MAX_CONTACT_NOTES_CHARS, "notes")?;

        self.storage.merge_contacts(ValidatedMergeContacts {
            target_id: target_id.to_owned(),
            source_ids,
            display_name,
            primary_address,
            company,
            title,
            phone,
            notes,
            is_starred: input.is_starred,
        })
    }

    pub fn import_contacts_csv(
        &mut self,
        csv_text: &str,
    ) -> Result<(CsvImportResult, Vec<String>, Vec<String>), AppError> {
        let parsed = csv::parse_csv_contacts(csv_text)?;
        let (res, touched, groups) = self
            .storage
            .import_parsed_vcards(parsed.cards, parsed.skipped)?;
        Ok((
            CsvImportResult {
                imported: res.imported,
                updated: res.updated,
                skipped: res.skipped,
            },
            touched,
            groups,
        ))
    }

    pub fn export_contacts_csv(
        &self,
        contact_ids: Option<&[String]>,
    ) -> Result<CsvExportResult, AppError> {
        let mut contacts = self.storage.list_contacts()?;
        if let Some(ids) = contact_ids {
            let wanted: HashSet<&str> = ids.iter().map(String::as_str).collect();
            contacts.retain(|c| wanted.contains(c.id.as_str()));
        }
        let groups = self.storage.list_contact_groups()?;
        let group_names: HashMap<String, String> =
            groups.into_iter().map(|g| (g.id, g.name)).collect();
        let csv_text = csv::export_csv_contacts(&contacts, &group_names);
        let count = u32::try_from(contacts.len()).unwrap_or(u32::MAX);
        Ok(CsvExportResult { csv_text, count })
    }

    pub fn list_contact_interaction_stats(
        &self,
        account_ids: Option<&[String]>,
    ) -> Result<Vec<ContactInteractionStats>, AppError> {
        self.storage.list_contact_interaction_stats(account_ids)
    }

    pub fn list_correspondent_attachments(
        &self,
        addresses: &[String],
        account_ids: Option<&[String]>,
        limit: Option<u32>,
    ) -> Result<CorrespondentAttachmentsPage, AppError> {
        if addresses.is_empty() || addresses.len() > MAX_CORRESPONDENT_ADDRESSES {
            return Err(AppError::validation("addresses"));
        }
        let limit = limit.unwrap_or(40).clamp(1, 100);
        let mut normalized = Vec::with_capacity(addresses.len());
        for raw in addresses {
            let addr = normalize_exact_sender_address(raw, "addresses")?;
            if !normalized.contains(&addr) {
                normalized.push(addr);
            }
        }
        self.storage
            .list_correspondent_attachments(&normalized, account_ids, limit)
    }

    pub fn list_organization_peers(
        &self,
        addresses: &[String],
        company: Option<&str>,
        account_ids: Option<&[String]>,
        exclude_contact_id: Option<&str>,
        limit: Option<u32>,
    ) -> Result<Vec<OrganizationPeer>, AppError> {
        if addresses.len() > MAX_CORRESPONDENT_ADDRESSES {
            return Err(AppError::validation("addresses"));
        }
        let mut normalized = Vec::with_capacity(addresses.len());
        for raw in addresses {
            if let Ok(addr) = normalize_exact_sender_address(raw, "addresses")
                && !normalized.contains(&addr)
            {
                normalized.push(addr);
            }
        }
        let limit = limit.unwrap_or(8).clamp(1, 32) as usize;
        self.storage.list_organization_peers(
            &normalized,
            company,
            account_ids,
            exclude_contact_id,
            limit,
        )
    }

    pub fn email_context_snapshot(
        &self,
        email_id: &str,
        account_ids: Option<&[String]>,
        focus_address: Option<&str>,
    ) -> Result<EmailContextSnapshot, AppError> {
        let email_id = email_id.trim();
        if email_id.is_empty() {
            return Err(AppError::validation("emailId"));
        }
        let focus = match focus_address.map(str::trim).filter(|s| !s.is_empty()) {
            Some(addr) => Some(normalize_exact_sender_address(addr, "focusAddress")?),
            None => None,
        };
        self.storage
            .email_context_snapshot(email_id, account_ids, focus.as_deref())
    }

    pub fn extract_contact_signature_offline(
        &self,
        addresses: &[String],
    ) -> Result<ExtractedContactProfile, AppError> {
        if addresses.is_empty() || addresses.len() > MAX_CONTACT_EMAILS {
            return Err(AppError::validation("addresses"));
        }
        let mut normalized = Vec::with_capacity(addresses.len());
        for raw in addresses {
            let addr = normalize_exact_sender_address(raw, "addresses")?;
            if !normalized.contains(&addr) {
                normalized.push(addr);
            }
        }
        let bodies = self
            .storage
            .latest_inbound_plain_bodies(&normalized, None, 3)?;
        for (email_id, received_at, plain_text) in bodies {
            let extracted = signature_extract::extract_from_plain_text(
                &plain_text,
                Some(email_id),
                Some(received_at),
            );
            if extracted.phone.is_some() || extracted.company.is_some() || extracted.title.is_some()
            {
                return Ok(extracted);
            }
        }
        Ok(ExtractedContactProfile::default())
    }

    pub(crate) fn latest_inbound_plain_bodies(
        &self,
        addresses: &[String],
        allowed_account_ids: Option<&[String]>,
        limit: usize,
    ) -> Result<Vec<(String, String, String)>, AppError> {
        self.storage
            .latest_inbound_plain_bodies(addresses, allowed_account_ids, limit)
    }

    /// Saves explicit UI-composed draft recipients into `local-default` when
    /// undo-send finishes and `compose.auto_save_contacts` is enabled.
    /// Returns the created contact IDs for E2EE sync dirty marking.
    pub(crate) fn auto_save_sent_draft_recipients(
        &mut self,
        draft_id: &str,
    ) -> Result<Vec<String>, AppError> {
        let Some((origin, addresses)) = self.storage.draft_recipients_for_auto_save(draft_id)?
        else {
            return Ok(Vec::new());
        };
        if origin != crate::drafts::types::DraftOrigin::User {
            return Ok(Vec::new());
        }
        let own: HashSet<String> = self
            .storage
            .contact_own_addresses(None)?
            .into_iter()
            .collect();
        let mut eligible = Vec::new();
        for addr in addresses {
            let Ok(normalized) = normalize_exact_sender_address(&addr.address, "address") else {
                continue;
            };
            if own.contains(&normalized) || no_reply(&normalized) {
                continue;
            }
            eligible.push((addr.name, normalized));
        }
        self.storage.auto_save_sent_recipients(&eligible)
    }
}

fn clean_required_field(
    raw: &str,
    max_chars: usize,
    field: &'static str,
) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > max_chars
        || trimmed.chars().any(char::is_control)
    {
        return Err(AppError::validation(field));
    }
    Ok(trimmed.to_owned())
}

fn clean_optional_field(
    raw: &str,
    max_chars: usize,
    field: &'static str,
) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.chars().count() > max_chars || trimmed.chars().any(char::is_control) {
        return Err(AppError::validation(field));
    }
    Ok(trimmed.to_owned())
}

fn clean_notes_field(raw: &str, max_chars: usize, field: &'static str) -> Result<String, AppError> {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed = normalized.trim();
    if trimmed.chars().count() > max_chars
        || trimmed
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(AppError::validation(field));
    }
    Ok(trimmed.to_owned())
}

/// One candidate address with both sources merged.
#[derive(Default)]
struct Person {
    sent_to: bool,
    score: u32,
    last: String,
    /// (time, name) of the newest named mention.
    name: Option<(String, String)>,
}

impl Person {
    fn add(&mut self, stats: ContactStats, weight: u32) {
        self.score = self
            .score
            .saturating_add(stats.count.saturating_mul(weight));
        if self.last < stats.last {
            self.last = stats.last;
        }
        if let Some(named) = stats.name
            && self.name.as_ref().is_none_or(|current| current < &named)
        {
            self.name = Some(named);
        }
    }
}

/// The SQL pre-filter for `query`. SQLite's `lower()` folds ASCII only, so
/// a query of ASCII and caseless characters (such as CJK) is matched by
/// position in SQL; otherwise its longest such run must be contained, and
/// without one every address is a candidate.
fn prefilter(query: &str) -> CandidateFilter {
    let pinyin = query.to_lowercase().bytes().any(|b| b.is_ascii_lowercase());
    let caseless = |c: char| {
        c.is_ascii()
            || (c.to_lowercase().eq(std::iter::once(c)) && c.to_uppercase().eq(std::iter::once(c)))
    };
    if query.chars().all(caseless) {
        return CandidateFilter::Prefix {
            text: query.to_ascii_lowercase(),
            pinyin,
        };
    }
    query
        .split(|c: char| !caseless(c))
        .max_by_key(|run| run.chars().count())
        .filter(|run| !run.is_empty())
        .map_or(CandidateFilter::All, |run| CandidateFilter::Contains {
            text: run.to_ascii_lowercase(),
            pinyin,
        })
}

/// Whether the local part names a mailbox nobody reads.
fn no_reply(address: &str) -> bool {
    let local = address.rsplit_once('@').map_or(address, |(local, _)| local);
    let local = local.to_lowercase();
    NO_REPLY.iter().any(|pattern| local.contains(pattern))
}

/// `wanted` is the lowercased query. Matches any substring of the email
/// address, or the start of any word of the name (words split at whitespace,
/// `.`, `-` and `_`); names with CJK text also match substrings and Han Pinyin
/// initials / full or prefix Pinyin.
pub(crate) fn matches(wanted: &str, address: &str, name: Option<&str>) -> bool {
    if address.to_lowercase().contains(wanted) {
        return true;
    }
    name.is_some_and(|value| pinyin_match::matches_name(wanted, value))
}

/// Ranks how strongly a lowercased `wanted` query matched `address` / name:
/// - `0`: display/company name match, full-address prefix, domain prefix,
///   `@domain` prefix, or local-part segment prefix (split on `.`, `-`, `_`, `+`).
/// - `1`: local-part interior substring (e.g. `"efg"` in `"abcdefg@qq.com"`).
/// - `2`: domain interior or cross-`@` substring (e.g. `"orp"` or `"stone@"`).
pub(crate) fn match_tier(wanted: &str, address: &str, name_matched: bool) -> u8 {
    if name_matched {
        return 0;
    }
    let addr = address.to_lowercase();
    let (local, domain) = addr.rsplit_once('@').unwrap_or((&addr, ""));
    if addr.starts_with(wanted)
        || domain.starts_with(wanted)
        || (wanted.starts_with('@') && addr[local.len()..].starts_with(wanted))
        || (!wanted.contains('@')
            && local
                .split(['.', '-', '_', '+'])
                .any(|seg| !seg.is_empty() && seg.starts_with(wanted)))
    {
        0
    } else if local.contains(wanted) {
        1
    } else {
        2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_covers_address_domain_name_words_and_cjk() {
        let m = |q: &str, address: &str, name: Option<&str>| matches(q, address, name);
        // Address prefixes, domain prefixes, and address interior substrings.
        assert!(m("ali", "alice@example.test", None));
        assert!(m("alice@ex", "alice@example.test", None));
        assert!(m("exa", "alice@example.test", None));
        assert!(m("lice", "alice@example.test", None));
        assert!(m("ample", "alice@example.test", None));
        assert!(m("abc", "ABCDEFG@qq.com", None));
        assert!(m("efg", "ABCDEFG@qq.com", None));
        assert!(m("5678", "13812345678@163.com", None));
        // Word starts of the name, split at whitespace, `.`, `-`, `_`.
        for name in [
            "Alice Liu",
            "alice.liu",
            "Alice-Liu",
            "alice_liu",
            "Alice\tLiu",
        ] {
            assert!(m("liu", "a@x.test", Some(name)), "{name}");
        }
        assert!(m("alice l", "a@x.test", Some("Alice Liu")));
        assert!(!m("iu", "a@x.test", Some("Alice Liu")));
        assert!(!m("liu", "a@x.test", Some("AliceLiu")));
        // Case-insensitive beyond ASCII.
        assert!(m("öz", "a@x.test", Some("Mesut Özil")));
        // CJK names match anywhere.
        assert!(m("三", "a@x.test", Some("张三")));
        assert!(m("张", "a@x.test", Some("张三")));
        assert!(m("田中", "a@x.test", Some("山田中子")));
        assert!(m("민", "a@x.test", Some("김민수")));
        assert!(!m("李", "a@x.test", Some("张三")));
        assert!(!m("x", "a@y.test", None));
    }

    #[test]
    fn match_tier_distinguishes_prefix_local_interior_and_domain_interior() {
        // Tier 0: name match, full-address prefix, domain prefix, @domain prefix,
        // and local-part segment prefix (split on '.', '-', '_', '+').
        assert_eq!(match_tier("orp", "bob.stone@corp.test", true), 0);
        assert_eq!(match_tier("abc", "ABCDEFG@qq.com", false), 0);
        assert_eq!(match_tier("qq", "ABCDEFG@qq.com", false), 0);
        assert_eq!(match_tier("@qq", "ABCDEFG@qq.com", false), 0);
        assert_eq!(match_tier("stone", "bob.stone@corp.test", false), 0);
        assert_eq!(match_tier("tag", "user+tag@corp.test", false), 0);
        assert_eq!(match_tier("ops", "dev-ops_team@corp.test", false), 0);
        assert_eq!(match_tier("team", "dev-ops_team@corp.test", false), 0);
        assert_eq!(match_tier("1381", "13812345678@163.com", false), 0);

        // Tier 1: local-part interior substring.
        assert_eq!(match_tier("efg", "ABCDEFG@qq.com", false), 1);
        assert_eq!(match_tier("5678", "13812345678@163.com", false), 1);
        assert_eq!(match_tier("lice", "alice@example.test", false), 1);

        // Tier 2: domain interior or cross-'@' substring.
        assert_eq!(match_tier("orp", "bob.stone@corp.test", false), 2);
        assert_eq!(match_tier("stone@", "bob.stone@corp.test", false), 2);
        assert_eq!(match_tier("com", "user@qq.com", false), 2);
    }

    #[test]
    fn no_reply_patterns_are_matched_in_the_local_part_only() {
        for address in [
            "noreply@x.test",
            "NoReply@x.test",
            "billing-no-reply@x.test",
            "donotreply@x.test",
            "do-not-reply@x.test",
            "mailer-daemon@x.test",
            "postmaster@x.test",
        ] {
            assert!(no_reply(address), "{address}");
        }
        for address in ["alice@noreply.test", "reply@x.test", "post@x.test"] {
            assert!(!no_reply(address), "{address}");
        }
    }

    #[test]
    fn the_sql_prefilter_never_loses_a_match() {
        use CandidateFilter::{All, Contains, Prefix};
        assert_eq!(
            prefilter("Alice L"),
            Prefix {
                text: "alice l".into(),
                pinyin: true,
            }
        );
        assert_eq!(
            prefilter("张三"),
            Prefix {
                text: "张三".into(),
                pinyin: false,
            }
        );
        // Cased non-ASCII text is folded only in Rust, so the longest run
        // without it must be contained, or nothing is filtered.
        assert_eq!(
            prefilter("Özil"),
            Contains {
                text: "zil".into(),
                pinyin: true,
            }
        );
        assert_eq!(
            prefilter("josé"),
            Contains {
                text: "jos".into(),
                pinyin: true,
            }
        );
        // Even when the longest caseless run has no ASCII letters, `pinyin` stays true
        // because another segment of the full query contains ASCII letters.
        assert_eq!(
            prefilter("张三Éz"),
            Contains {
                text: "张三".into(),
                pinyin: true,
            }
        );
        assert_eq!(prefilter("É"), All);
    }
    #[test]
    fn auto_save_sent_recipients_only_saves_eligible_user_draft_addresses() {
        use std::sync::Arc;

        use serde_json::json;
        use tempfile::TempDir;
        use uuid::Uuid;

        use crate::accounts::sync_plan::tests::config;
        use crate::drafts::types::DraftOrigin;
        use crate::secrets::test_support::MemorySecrets;

        let dir = TempDir::new().unwrap();
        let mut service =
            AccountService::open(dir.path(), Arc::new(MemorySecrets::default())).unwrap();
        let mut account_config = config(json!({"kind": "direct"}));
        account_config["emailAddress"] = json!("me@example.com");
        service
            .create(
                serde_json::from_value(json!({
                    "requestId": Uuid::new_v4().to_string(),
                    "config": account_config,
                }))
                .unwrap(),
            )
            .unwrap();

        // An already-saved address stays untouched.
        service
            .upsert_contact(UpsertContactInput {
                id: None,
                display_name: "旧联系人".into(),
                emails: vec![crate::contacts::ContactEmailInput {
                    address: "saved@example.org".into(),
                    label: String::new(),
                    is_primary: true,
                }],
                ..Default::default()
            })
            .unwrap();
        // A suppressed address (a past typo) is skipped.
        service
            .set_suggestion_suppression("typo@example.org", true)
            .unwrap();

        let draft = service
            .draft_create(
                serde_json::from_value(json!({
                    "accountId": null,
                    "to": [
                        {"name": "新朋友", "address": "new@example.org"},
                        {"name": "Saved", "address": "saved@example.org"},
                        {"name": "Me", "address": "me@example.com"},
                        {"name": null, "address": "noreply@example.org"},
                        {"name": null, "address": "typo@example.org"}
                    ],
                    "cc": [{"name": null, "address": "cc@example.org"}],
                    "bcc": [{"name": "密送", "address": "bcc@example.org"}],
                    "subject": "Hi",
                    "bodyHtml": "<p>Hi</p>",
                    "clientMutationId": Uuid::new_v4().to_string(),
                }))
                .unwrap(),
                "",
                DraftOrigin::User,
            )
            .unwrap();

        let created = service.auto_save_sent_draft_recipients(&draft.id).unwrap();
        assert_eq!(created.len(), 3);
        let mut by_address: HashMap<String, String> = HashMap::new();
        for contact in service.list_contacts().unwrap() {
            for email in contact.emails {
                by_address.insert(email.address, contact.display_name.clone());
            }
        }
        assert_eq!(
            by_address.get("new@example.org").map(String::as_str),
            Some("新朋友")
        );
        assert_eq!(
            by_address.get("cc@example.org").map(String::as_str),
            Some("cc")
        );
        assert_eq!(
            by_address.get("bcc@example.org").map(String::as_str),
            Some("密送")
        );
        assert!(!by_address.contains_key("me@example.com"));
        assert!(!by_address.contains_key("noreply@example.org"));
        assert!(!by_address.contains_key("typo@example.org"));
        assert_eq!(
            by_address.get("saved@example.org").map(String::as_str),
            Some("旧联系人")
        );

        // A second run is idempotent, and a missing draft is a no-op.
        assert!(
            service
                .auto_save_sent_draft_recipients(&draft.id)
                .unwrap()
                .is_empty()
        );
        assert!(
            service
                .auto_save_sent_draft_recipients("00000000-0000-4000-8000-000000000000")
                .unwrap()
                .is_empty()
        );
        assert_eq!(service.list_contacts().unwrap().len(), 4);
    }

    #[test]
    fn auto_save_ignores_mcp_and_ai_drafts() {
        use std::sync::Arc;

        use serde_json::json;
        use tempfile::TempDir;
        use uuid::Uuid;

        use crate::accounts::sync_plan::tests::config;
        use crate::drafts::types::DraftOrigin;
        use crate::secrets::test_support::MemorySecrets;

        let dir = TempDir::new().unwrap();
        let mut service =
            AccountService::open(dir.path(), Arc::new(MemorySecrets::default())).unwrap();
        let mut account_config = config(json!({"kind": "direct"}));
        account_config["emailAddress"] = json!("me@example.com");
        service
            .create(
                serde_json::from_value(json!({
                    "requestId": Uuid::new_v4().to_string(),
                    "config": account_config,
                }))
                .unwrap(),
            )
            .unwrap();

        for origin in [DraftOrigin::Mcp, DraftOrigin::Ai] {
            let draft = service
                .draft_create(
                    serde_json::from_value(json!({
                        "accountId": null,
                        "to": [{"name": null, "address": "ai-sent@example.org"}],
                        "cc": [],
                        "bcc": [],
                        "subject": "Hi",
                        "bodyHtml": "<p>Hi</p>",
                        "clientMutationId": Uuid::new_v4().to_string(),
                    }))
                    .unwrap(),
                    "",
                    origin,
                )
                .unwrap();
            assert!(
                service
                    .auto_save_sent_draft_recipients(&draft.id)
                    .unwrap()
                    .is_empty(),
                "{origin:?}"
            );
        }
        assert!(service.list_contacts().unwrap().is_empty());
    }
}
