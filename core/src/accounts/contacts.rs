//! Contact aggregation rules and recipient suggestions (see
//! `storage/contacts.rs`).
use std::{cmp::Reverse, collections::HashMap, collections::HashSet};

use super::AccountService;
use crate::{
    AppError,
    mail::{
        ContactAggregation, ContactSenderPreview, ContactSuggestion, MailCategory,
        SavedContactAggregation, SenderRuleState, SenderRulesSnapshot,
    },
    storage::contacts::{CandidateFilter, ContactStats},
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
        self.storage.set_sender_rule(&address, state)
    }

    /// Filters blocked senders out of newly arrived inbox mail and tags
    /// priority senders before `CoreEvent::NewMail` leaves the core.
    pub(crate) fn prepare_new_mail(
        &self,
        account_id: &str,
        account_name: String,
        arrivals: Vec<crate::events::NewMailMessage>,
    ) -> Result<Option<crate::events::NewMail>, AppError> {
        if arrivals.is_empty() {
            return Ok(None);
        }
        let addresses: Vec<String> = arrivals
            .iter()
            .map(|message| message.from.address.clone())
            .collect();
        let rules = self.storage.sender_rules_for_addresses(&addresses)?;
        let code_cutoff = chrono::Utc::now() - chrono::Duration::minutes(15);
        let mut messages = Vec::with_capacity(arrivals.len());
        for mut message in arrivals {
            let key = message.from.address.trim().to_ascii_lowercase();
            let rule = rules.get(&key).copied().unwrap_or_default();
            if rule.is_blocked {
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
            let effective_personal = match rule.category_override {
                Some(MailCategory::Personal) => true,
                Some(MailCategory::Notifications | MailCategory::Newsletters) => false,
                None => message.in_main_list,
            };
            message.is_priority = rule.is_priority;
            message.in_main_list =
                rule.is_priority || rule.show_in_main_list || is_fresh_code || effective_personal;
            messages.push(message);
        }
        if messages.is_empty() {
            return Ok(None);
        }
        Ok(Some(crate::events::NewMail {
            account_id: account_id.to_owned(),
            account_name,
            count: u32::try_from(messages.len()).unwrap_or(u32::MAX),
            messages,
        }))
    }

    pub(crate) fn sender_rules_for_addresses(
        &self,
        addresses: &[String],
    ) -> Result<std::collections::HashMap<String, SenderRuleState>, AppError> {
        self.storage.sender_rules_for_addresses(addresses)
    }

    /// Recipient suggestions for a composer address field (sending.md
    /// section 17.4): people written to first, then by weighted count, the
    /// newest exchange and the address. Reads only mail already cached.
    pub fn mail_contacts(
        &self,
        query: &str,
        limit: Option<u32>,
    ) -> Result<Vec<ContactSuggestion>, AppError> {
        self.suggest_contacts_scoped(query, limit, None)
    }

    pub(crate) fn suggest_contacts_scoped(
        &self,
        query: &str,
        limit: Option<u32>,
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
        if query.is_empty() {
            return Ok(vec![]);
        }
        let wanted = query.to_lowercase();
        let own: HashSet<String> = self
            .storage
            .contact_own_addresses(account_ids)?
            .into_iter()
            .collect();
        let candidates: Vec<String> = self
            .storage
            .contact_candidates(&prefilter(query), account_ids)?
            .into_iter()
            .filter(|address| !own.contains(address) && !no_reply(address))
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
        if ranked.len() < limit as usize {
            let mut received: HashMap<String, Person> = HashMap::new();
            for (address, stats) in self.storage.contact_received(&others, account_ids)? {
                received.entry(address).or_default().add(stats, 1);
            }
            ranked.extend(matching(received));
        }
        ranked.sort_by_cached_key(|(address, person)| {
            (
                !person.sent_to,
                Reverse(person.score),
                Reverse(person.last.clone()),
                address.clone(),
            )
        });
        ranked.truncate(limit as usize);
        Ok(ranked
            .into_iter()
            .map(|(address, person)| ContactSuggestion {
                name: person.name.map(|(_, name)| name),
                address,
            })
            .collect())
    }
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
    let caseless = |c: char| {
        c.is_ascii()
            || (c.to_lowercase().eq(std::iter::once(c)) && c.to_uppercase().eq(std::iter::once(c)))
    };
    if query.chars().all(caseless) {
        return CandidateFilter::Prefix(query.to_ascii_lowercase());
    }
    query
        .split(|c: char| !caseless(c))
        .max_by_key(|run| run.chars().count())
        .filter(|run| !run.is_empty())
        .map_or(CandidateFilter::All, |run| {
            CandidateFilter::Contains(run.to_ascii_lowercase())
        })
}

/// Whether the local part names a mailbox nobody reads.
fn no_reply(address: &str) -> bool {
    let local = address.rsplit_once('@').map_or(address, |(local, _)| local);
    let local = local.to_lowercase();
    NO_REPLY.iter().any(|pattern| local.contains(pattern))
}

/// `wanted` is the lowercased query. Matches the start of the address, the
/// start of its domain, or the start of any word of the name (words split at
/// whitespace, `.`, `-` and `_`); a name with CJK text matches anywhere.
pub(crate) fn matches(wanted: &str, address: &str, name: Option<&str>) -> bool {
    let address = address.to_lowercase();
    if address.starts_with(wanted)
        || address
            .rsplit_once('@')
            .is_some_and(|(_, domain)| domain.starts_with(wanted))
    {
        return true;
    }
    let Some(name) = name.map(str::to_lowercase) else {
        return false;
    };
    if name.chars().any(is_cjk) {
        return name.contains(wanted);
    }
    name.match_indices(wanted).any(|(at, _)| {
        name[..at]
            .chars()
            .next_back()
            .is_none_or(|c| c.is_whitespace() || matches!(c, '.' | '-' | '_'))
    })
}

/// Han, kana and Hangul.
fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x11FF
        | 0x2E80..=0x2FDF
        | 0x3040..=0x30FF
        | 0x3130..=0x318F
        | 0x31F0..=0x31FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xAC00..=0xD7AF
        | 0xF900..=0xFAFF
        | 0x20000..=0x3134F)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_covers_address_domain_name_words_and_cjk() {
        let m = |q: &str, address: &str, name: Option<&str>| matches(q, address, name);
        // Address and domain prefixes.
        assert!(m("ali", "alice@example.test", None));
        assert!(m("alice@ex", "alice@example.test", None));
        assert!(m("exa", "alice@example.test", None));
        assert!(!m("lice", "alice@example.test", None));
        assert!(!m("ample", "alice@example.test", None));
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
        assert_eq!(prefilter("Alice L"), Prefix("alice l".into()));
        assert_eq!(prefilter("张三"), Prefix("张三".into()));
        // Cased non-ASCII text is folded only in Rust, so the longest run
        // without it must be contained, or nothing is filtered.
        assert_eq!(prefilter("Özil"), Contains("zil".into()));
        assert_eq!(prefilter("josé"), Contains("jos".into()));
        assert_eq!(prefilter("É"), All);
    }
}
