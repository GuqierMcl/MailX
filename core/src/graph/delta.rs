use std::collections::{HashMap, HashSet};

use chrono::{DateTime, SecondsFormat, Utc};
use serde::Deserialize;
use url::Url;

use super::http::{GraphClient, GraphError, encode_path_segment};

/// Note: Microsoft Graph `messages/delta` supports `$select` on standard message
/// metadata. `internetMessageHeaders` is parsed when present (some tenants omit it
/// on delta responses, in which case threading still works via `internetMessageId`
/// and full MIME headers are populated on body load).
const MESSAGE_SELECT: &str = "id,changeKey,subject,bodyPreview,from,sender,toRecipients,ccRecipients,receivedDateTime,sentDateTime,isRead,isDraft,hasAttachments,flag,internetMessageId,conversationId";
const HISTORY_SELECT: &str = "id,changeKey,subject,bodyPreview,from,sender,toRecipients,ccRecipients,receivedDateTime,sentDateTime,isRead,isDraft,hasAttachments,flag,internetMessageId,conversationId,internetMessageHeaders";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GraphRecipient {
    pub name: Option<String>,
    pub address: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GraphMessage {
    pub id: String,
    pub change_key: Option<String>,
    pub subject: String,
    pub body_preview: String,
    pub from: Option<GraphRecipient>,
    pub to: Vec<GraphRecipient>,
    pub cc: Vec<GraphRecipient>,
    pub received_at: Option<DateTime<Utc>>,
    pub sent_at: Option<DateTime<Utc>>,
    pub is_read: Option<bool>,
    pub is_flagged: Option<bool>,
    pub is_draft: Option<bool>,
    pub has_attachments: Option<bool>,
    pub internet_message_id: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub list_unsubscribe: Option<String>,
    pub list_unsubscribe_post: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DeltaOutcome {
    pub upserted: Vec<GraphMessage>,
    pub removed_ids: Vec<String>,
    pub next_link: Option<String>,
    pub delta_link: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GraphMessageFilter {
    Unread,
    Flagged,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FilteredMessages {
    pub messages: Vec<GraphMessage>,
    pub total_count: Option<u32>,
    pub capped: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct HistoryPage {
    pub messages: Vec<GraphMessage>,
    pub next_link: Option<String>,
}

#[derive(Deserialize)]
struct DeltaResponse {
    #[serde(default)]
    value: Vec<RawDeltaEntry>,
    #[serde(rename = "@odata.nextLink")]
    next_link: Option<String>,
    #[serde(rename = "@odata.deltaLink")]
    delta_link: Option<String>,
    #[serde(rename = "@odata.count")]
    odata_count: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDeltaEntry {
    id: String,
    #[serde(rename = "@removed")]
    removed: Option<serde_json::Value>,
    change_key: Option<String>,
    subject: Option<String>,
    body_preview: Option<String>,
    from: Option<RawRecipient>,
    sender: Option<RawRecipient>,
    #[serde(default)]
    to_recipients: Vec<RawRecipient>,
    #[serde(default)]
    cc_recipients: Vec<RawRecipient>,
    received_date_time: Option<String>,
    sent_date_time: Option<String>,
    is_read: Option<bool>,
    is_draft: Option<bool>,
    has_attachments: Option<bool>,
    flag: Option<RawFlag>,
    internet_message_id: Option<String>,
    #[serde(default)]
    internet_message_headers: Vec<RawHeader>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRecipient {
    email_address: Option<RawEmailAddress>,
}

#[derive(Deserialize)]
struct RawEmailAddress {
    name: Option<String>,
    address: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFlag {
    flag_status: Option<String>,
}

#[derive(Deserialize)]
struct RawHeader {
    name: String,
    value: String,
}

fn convert_recipient(raw: RawRecipient) -> Option<GraphRecipient> {
    let email = raw.email_address?;
    let address = email.address?.trim().to_owned();
    if address.is_empty() {
        return None;
    }
    let name = email
        .name
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty());
    Some(GraphRecipient { name, address })
}

fn parse_rfc3339(value: Option<&str>) -> Option<DateTime<Utc>> {
    value
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map(|dt| dt.with_timezone(&Utc))
}

fn convert_entry(raw: RawDeltaEntry) -> GraphMessage {
    let from = raw
        .from
        .and_then(convert_recipient)
        .or_else(|| raw.sender.and_then(convert_recipient));
    let to = raw
        .to_recipients
        .into_iter()
        .filter_map(convert_recipient)
        .collect();
    let cc = raw
        .cc_recipients
        .into_iter()
        .filter_map(convert_recipient)
        .collect();
    let is_flagged = raw
        .flag
        .and_then(|f| f.flag_status)
        .map(|status| status.eq_ignore_ascii_case("flagged"));
    let mut in_reply_to = None;
    let mut references = Vec::new();
    let mut list_unsubscribe: Option<String> = None;
    let mut list_unsubscribe_post: Option<String> = None;
    for header in raw.internet_message_headers {
        let name = header.name.trim();
        let value = header.value.trim();
        if value.is_empty() {
            continue;
        }
        if name.eq_ignore_ascii_case("In-Reply-To") && in_reply_to.is_none() {
            in_reply_to = Some(value.to_owned());
        } else if name.eq_ignore_ascii_case("References") {
            for token in value.split_whitespace() {
                let cleaned = token.trim_matches(|c| c == '<' || c == '>');
                if !cleaned.is_empty() {
                    references.push(cleaned.to_owned());
                }
            }
        } else if name.eq_ignore_ascii_case("List-Unsubscribe") {
            match &mut list_unsubscribe {
                Some(existing) => {
                    existing.push_str(", ");
                    existing.push_str(value);
                }
                None => list_unsubscribe = Some(value.to_owned()),
            }
        } else if name.eq_ignore_ascii_case("List-Unsubscribe-Post") {
            match &mut list_unsubscribe_post {
                Some(existing) => {
                    existing.push_str(", ");
                    existing.push_str(value);
                }
                None => list_unsubscribe_post = Some(value.to_owned()),
            }
        }
    }
    GraphMessage {
        id: raw.id,
        change_key: raw.change_key,
        subject: raw.subject.unwrap_or_default(),
        body_preview: raw.body_preview.unwrap_or_default(),
        from,
        to,
        cc,
        received_at: parse_rfc3339(raw.received_date_time.as_deref()),
        sent_at: parse_rfc3339(raw.sent_date_time.as_deref()),
        is_read: raw.is_read,
        is_flagged,
        is_draft: raw.is_draft,
        has_attachments: raw.has_attachments,
        internet_message_id: raw
            .internet_message_id
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty()),
        in_reply_to,
        references,
        list_unsubscribe,
        list_unsubscribe_post,
    }
}

impl GraphClient {
    /// Fetches up to `max_pages` of a folder's `/messages/delta` stream.
    ///
    /// - When `cursor_link` is `Some(...)`, resumes from that stored `@odata.deltaLink`
    ///   or `@odata.nextLink` (validated against `base_url` origin before sending Bearer).
    /// - When `cursor_link` is `None`, starts a fresh delta query, optionally bounded by
    ///   `since` (`$filter=receivedDateTime ge ...`) for fast windowed initial sync.
    pub(crate) async fn fetch_delta(
        &self,
        folder_id: &str,
        cursor_link: Option<&str>,
        since: Option<DateTime<Utc>>,
        max_pages: usize,
    ) -> Result<DeltaOutcome, GraphError> {
        let initial_url = match cursor_link {
            Some(link) => {
                let parsed = Url::parse(link).map_err(|_| GraphError::Protocol)?;
                self.verify_origin(&parsed)?;
                parsed
            }
            None => {
                let encoded = encode_path_segment(folder_id);
                let mut url =
                    self.endpoint(&format!("/me/mailFolders/{encoded}/messages/delta"))?;
                {
                    let mut pairs = url.query_pairs_mut();
                    pairs.append_pair("$select", MESSAGE_SELECT);
                    pairs.append_pair("$top", "100");
                    if let Some(since) = since {
                        let iso = since.to_rfc3339_opts(SecondsFormat::Secs, true);
                        pairs.append_pair("$filter", &format!("receivedDateTime ge {iso}"));
                    }
                }
                url
            }
        };

        let mut outcome = DeltaOutcome::default();
        let mut upsert_slots: Vec<Option<GraphMessage>> = Vec::new();
        let mut upsert_index: HashMap<String, usize> = HashMap::new();
        let mut removed_set: HashSet<String> = HashSet::new();
        let mut current = Some(initial_url);
        let mut pages = 0usize;
        while let Some(url) = current {
            if pages >= max_pages {
                outcome.next_link = Some(url.to_string());
                break;
            }
            pages += 1;
            let page: DeltaResponse = self.get_delta_json(&url).await?;
            for entry in page.value {
                if entry.removed.is_some() {
                    if let Some(idx) = upsert_index.remove(&entry.id) {
                        upsert_slots[idx] = None;
                    }
                    removed_set.insert(entry.id);
                } else {
                    let msg = convert_entry(entry);
                    removed_set.remove(&msg.id);
                    if let Some(&idx) = upsert_index.get(&msg.id) {
                        if let Some(existing) = upsert_slots[idx].as_mut() {
                            merge_graph_message(existing, msg);
                        }
                    } else {
                        let idx = upsert_slots.len();
                        upsert_index.insert(msg.id.clone(), idx);
                        upsert_slots.push(Some(msg));
                    }
                }
            }
            if let Some(delta_link) = page.delta_link {
                let parsed = Url::parse(&delta_link).map_err(|_| GraphError::Protocol)?;
                self.verify_origin(&parsed)?;
                outcome.delta_link = Some(delta_link);
                outcome.next_link = None;
                break;
            }
            current = match page.next_link {
                Some(next_link) => {
                    let parsed = Url::parse(&next_link).map_err(|_| GraphError::Protocol)?;
                    self.verify_origin(&parsed)?;
                    Some(parsed)
                }
                None => None,
            };
        }
        outcome.upserted = upsert_slots.into_iter().flatten().collect();
        outcome.removed_ids = removed_set.into_iter().collect();
        Ok(outcome)
    }

    /// Lists older messages in a date range `[since, before)` for historical backfill
    /// without resetting the folder's live `@odata.deltaLink`.
    pub(crate) async fn fetch_history_page(
        &self,
        folder_id: &str,
        next_link: Option<&str>,
        since: Option<DateTime<Utc>>,
        before: DateTime<Utc>,
    ) -> Result<HistoryPage, GraphError> {
        let url = match next_link {
            Some(link) => {
                let parsed = Url::parse(link).map_err(|_| GraphError::Protocol)?;
                self.verify_origin(&parsed)?;
                parsed
            }
            None => {
                let encoded = encode_path_segment(folder_id);
                let mut url = self.endpoint(&format!("/me/mailFolders/{encoded}/messages"))?;
                let before_iso = before.to_rfc3339_opts(SecondsFormat::Secs, true);
                let filter = match since {
                    Some(since) => {
                        let since_iso = since.to_rfc3339_opts(SecondsFormat::Secs, true);
                        format!(
                            "receivedDateTime ge {since_iso} and receivedDateTime le {before_iso}"
                        )
                    }
                    None => format!("receivedDateTime le {before_iso}"),
                };
                {
                    let mut pairs = url.query_pairs_mut();
                    pairs.append_pair("$select", HISTORY_SELECT);
                    pairs.append_pair("$filter", &filter);
                    pairs.append_pair("$orderby", "receivedDateTime desc");
                    pairs.append_pair("$top", "100");
                }
                url
            }
        };
        let page: DeltaResponse = self.get_json(&url).await?;
        let next_link = match page.next_link {
            Some(link) => {
                let parsed = Url::parse(&link).map_err(|_| GraphError::Protocol)?;
                self.verify_origin(&parsed)?;
                Some(link)
            }
            None => None,
        };
        let messages = page
            .value
            .into_iter()
            .filter(|entry| entry.removed.is_none())
            .map(convert_entry)
            .collect();
        Ok(HistoryPage {
            messages,
            next_link,
        })
    }

    /// Fetches up to `limit` messages matching `filter` in a folder (newest first
    /// when supported). Falls back to a plain `$filter` without `$orderby`/`$count`
    /// if page 1 returns `400 BadRequest` (`InefficientFilter`), and degrades
    /// gracefully to `Ok(None)` if the server refuses the filter outright.
    pub(crate) async fn fetch_filtered_messages(
        &self,
        folder_id: &str,
        filter: GraphMessageFilter,
        limit: usize,
    ) -> Result<Option<FilteredMessages>, GraphError> {
        const MAX_FILTERED_PAGES: usize = 20;
        if limit == 0 {
            return Ok(Some(FilteredMessages::default()));
        }
        let encoded = encode_path_segment(folder_id);
        let top = limit.min(100).to_string();
        let primary_url = {
            let mut url = self.endpoint(&format!("/me/mailFolders/{encoded}/messages"))?;
            let filter_expr = match filter {
                GraphMessageFilter::Unread => {
                    "receivedDateTime ge 1900-01-01T00:00:00Z and isRead eq false"
                }
                GraphMessageFilter::Flagged => {
                    "receivedDateTime ge 1900-01-01T00:00:00Z and flag/flagStatus eq 'flagged'"
                }
            };
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("$select", HISTORY_SELECT);
                pairs.append_pair("$filter", filter_expr);
                pairs.append_pair("$orderby", "receivedDateTime desc");
                pairs.append_pair("$top", &top);
                pairs.append_pair("$count", "true");
            }
            url
        };

        let first_page: DeltaResponse = match self.get_json(&primary_url).await {
            Ok(page) => page,
            Err(GraphError::BadRequest) => {
                let fallback_url = {
                    let mut url = self.endpoint(&format!("/me/mailFolders/{encoded}/messages"))?;
                    let filter_expr = match filter {
                        GraphMessageFilter::Unread => "isRead eq false",
                        GraphMessageFilter::Flagged => "flag/flagStatus eq 'flagged'",
                    };
                    {
                        let mut pairs = url.query_pairs_mut();
                        pairs.append_pair("$select", HISTORY_SELECT);
                        pairs.append_pair("$filter", filter_expr);
                        pairs.append_pair("$top", &top);
                    }
                    url
                };
                match self.get_json(&fallback_url).await {
                    Ok(page) => page,
                    Err(GraphError::BadRequest | GraphError::Forbidden) => return Ok(None),
                    Err(err) => return Err(err),
                }
            }
            Err(GraphError::Forbidden) => return Ok(None),
            Err(err) => return Err(err),
        };

        let total_count = first_page
            .odata_count
            .and_then(|count| u32::try_from(count).ok());
        let mut messages = Vec::new();
        let mut seen = HashSet::new();
        let mut capped = false;
        let mut pages = 0usize;
        let mut next_page = Some(first_page);

        while let Some(page) = next_page.take() {
            pages += 1;
            for entry in page.value {
                if entry.removed.is_some() {
                    continue;
                }
                let msg = convert_entry(entry);
                if !seen.insert(msg.id.clone()) {
                    continue;
                }
                if messages.len() >= limit {
                    capped = true;
                    break;
                }
                messages.push(msg);
            }
            if capped {
                break;
            }
            if let Some(link) = page.next_link {
                if messages.len() >= limit || pages >= MAX_FILTERED_PAGES {
                    capped = true;
                    break;
                }
                let parsed = Url::parse(&link).map_err(|_| GraphError::Protocol)?;
                self.verify_origin(&parsed)?;
                next_page = Some(self.get_json(&parsed).await?);
            }
        }

        Ok(Some(FilteredMessages {
            messages,
            total_count,
            capped,
        }))
    }
}

/// Coalesces a subsequent delta entry for the same `item.id` within a multi-page
/// delta round, preserving previously seen metadata when the later entry is a
/// partial update (e.g. only `isRead` or `flag`).
fn merge_graph_message(target: &mut GraphMessage, update: GraphMessage) {
    if update.change_key.is_some() {
        target.change_key = update.change_key;
    }
    if !update.subject.is_empty() {
        target.subject = update.subject;
    }
    if !update.body_preview.is_empty() {
        target.body_preview = update.body_preview;
    }
    if update.from.is_some() {
        target.from = update.from;
    }
    if !update.to.is_empty() {
        target.to = update.to;
    }
    if !update.cc.is_empty() {
        target.cc = update.cc;
    }
    if update.received_at.is_some() {
        target.received_at = update.received_at;
    }
    if update.sent_at.is_some() {
        target.sent_at = update.sent_at;
    }
    if update.is_read.is_some() {
        target.is_read = update.is_read;
    }
    if update.is_flagged.is_some() {
        target.is_flagged = update.is_flagged;
    }
    if update.is_draft.is_some() {
        target.is_draft = update.is_draft;
    }
    if update.has_attachments.is_some() {
        target.has_attachments = update.has_attachments;
    }
    if update.internet_message_id.is_some() {
        target.internet_message_id = update.internet_message_id;
    }
    if update.in_reply_to.is_some() {
        target.in_reply_to = update.in_reply_to;
    }
    if !update.references.is_empty() {
        target.references = update.references;
    }
    if update.list_unsubscribe.is_some() {
        target.list_unsubscribe = update.list_unsubscribe;
    }
    if update.list_unsubscribe_post.is_some() {
        target.list_unsubscribe_post = update.list_unsubscribe_post;
    }
}
