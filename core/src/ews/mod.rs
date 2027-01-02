//! Exchange adapter. Account selection and durable queue policy belong to the
//! application service; this module owns only HTTPS, NTLMv2 and EWS messages.
pub(crate) mod discovery;
mod http;
mod soap;

pub(crate) use http::{EwsEventStream, STREAM_HEARTBEAT_TIMEOUT};
pub(crate) use soap::StreamingEnvelope;

use chrono::{DateTime, Utc};
use url::Url;

use crate::mail::MailAddress;
use crate::net::{NetError, NetRoute};
use crate::secrets::SecretValue;
use crate::smtp::{DataStarted, message::SmtpEnvelope};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Endpoint {
    pub url: Url,
    /// The one certificate the user trusted for this endpoint, if any.
    pub trusted_certificate: Option<crate::net::CertificatePin>,
}

impl Endpoint {
    /// An HTTPS endpoint, as discovery may produce. Never unencrypted.
    pub(crate) fn parse(value: &str) -> Result<Self, EwsError> {
        let endpoint = Self::parse_any(value)?;
        if !endpoint.secure() {
            return Err(EwsError::Protocol);
        }
        Ok(endpoint)
    }

    /// The endpoint saved on an account: HTTPS, optionally with a trusted
    /// certificate, or plain HTTP that the user explicitly confirmed.
    pub(crate) fn configured(
        value: &str,
        trusted_certificate: Option<&str>,
    ) -> Result<Self, EwsError> {
        let mut endpoint = Self::parse_any(value)?;
        if let Some(fingerprint) = trusted_certificate {
            if !endpoint.secure() {
                return Err(EwsError::Protocol);
            }
            endpoint.trusted_certificate =
                Some(crate::net::CertificatePin::parse(fingerprint).ok_or(EwsError::Protocol)?);
        }
        Ok(endpoint)
    }

    fn parse_any(value: &str) -> Result<Self, EwsError> {
        if value.len() > 2048 || value.chars().any(char::is_control) {
            return Err(EwsError::Protocol);
        }
        let url = Url::parse(value.trim()).map_err(|_| EwsError::Protocol)?;
        if !matches!(url.scheme(), "https" | "http")
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.port() == Some(0)
        {
            return Err(EwsError::Protocol);
        }
        Ok(Self {
            url,
            trusted_certificate: None,
        })
    }

    /// Whether the endpoint uses TLS. Plain HTTP is only ever configured.
    pub(crate) fn secure(&self) -> bool {
        self.url.scheme() == "https"
    }

    pub(crate) fn as_str(&self) -> &str {
        self.url.as_str()
    }

    pub(crate) fn host(&self) -> &str {
        self.url.host_str().expect("validated endpoint")
    }

    pub(crate) fn port(&self) -> u16 {
        self.url.port_or_known_default().expect("HTTP(S) endpoint")
    }
}

/// Fixed categories and a small whitelist of EWS response codes, never raw
/// peer text, URLs, challenges or passwords.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EwsError {
    Net(NetError),
    Timeout,
    Authentication,
    /// The peer cannot negotiate NTLMv2, directly or inside SPNEGO. A bare
    /// Negotiate header alone never establishes which mechanisms it accepts.
    AuthUnsupported,
    Protocol,
    TooLarge,
    NotFound,
    Server {
        code: String,
    },
    DataMarkFailed,
    /// A delivery request may have reached Exchange. Never replay automatically.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EwsItemFilter {
    Unread,
    Flagged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EwsFolderRole {
    Inbox,
    Sent,
    Drafts,
    Deleted,
    Junk,
    Archive,
}

#[derive(Clone, Debug)]
pub(crate) struct EwsFolder {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub role: Option<EwsFolderRole>,
    pub total: u32,
    pub unread: u32,
}

/// FindFolder lists descendants, never the traversal root. If the Inbox parent
/// appears in that list, it is nested or cyclic. Check before flattening parents.
pub(crate) fn primary_inbox(folders: &[EwsFolder]) -> Option<(&str, &str)> {
    let inbox = folders
        .iter()
        .find(|f| f.role == Some(EwsFolderRole::Inbox))?;
    let root = inbox.parent_id.as_deref()?;
    if root.is_empty() || folders.iter().any(|folder| folder.id == root) {
        return None;
    }
    Some((&inbox.id, root))
}

#[derive(Clone, Debug)]
pub(crate) struct EwsItem {
    pub id: String,
    pub change_key: Option<String>,
    pub internet_message_id: Option<String>,
    pub subject: String,
    pub from: Option<MailAddress>,
    pub to: Vec<MailAddress>,
    pub cc: Vec<MailAddress>,
    pub reply_to: Vec<MailAddress>,
    pub received_at: Option<DateTime<Utc>>,
    pub sent_at: Option<DateTime<Utc>>,
    pub is_read: bool,
    pub is_flagged: bool,
    pub is_replied: bool,
    pub is_forwarded: bool,
    pub size: u64,
    pub has_attachments: Option<bool>,
    pub preview: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Option<String>,
}

pub(crate) struct EwsPage {
    pub items: Vec<EwsItem>,
    /// Item elements the server returned, including non-mail items that
    /// `items` omits. Paging and empty-page checks use this raw count.
    pub scanned: usize,
    /// None only for a server-confirmed last page. Invalid/stuck cursors fail.
    pub next_offset: Option<usize>,
    pub total_in_view: Option<usize>,
}

pub(crate) struct EwsClient {
    http: http::Connection,
}

impl EwsClient {
    #[cfg(test)]
    pub(crate) async fn test_stream(stream: crate::net::BoxedStream) -> Self {
        let endpoint = Endpoint::parse("https://controlled.example/EWS/Exchange.asmx").unwrap();
        Self {
            http: http::Connection::with_stream(stream, &endpoint)
                .await
                .unwrap(),
        }
    }

    pub(crate) async fn connect(
        route: &NetRoute,
        endpoint: &Endpoint,
        username: &str,
        password: &SecretValue,
    ) -> Result<Self, EwsError> {
        let http = http::Connection::connect(route, endpoint, username, password).await?;
        Ok(Self { http })
    }

    /// `connect` already runs this probe; tests use it as a read-only request.
    #[cfg(test)]
    pub(crate) async fn verify(&mut self) -> Result<(), EwsError> {
        let response = self.http.post("GetFolder", soap::probe()).await?;
        soap::check(&response, "GetFolderResponseMessage")
    }

    /// Lightweight batched `(unread, total)` query for a small set of folders
    /// during fast rounds without running a full deep `FindFolder` traversal.
    pub(crate) async fn folder_counts(
        &mut self,
        ids: &[&str],
    ) -> Result<std::collections::HashMap<String, (u32, u32)>, EwsError> {
        if ids.is_empty() {
            return Ok(std::collections::HashMap::new());
        }
        let mut counts = std::collections::HashMap::with_capacity(ids.len());
        for chunk in ids.chunks(100) {
            let response = self
                .http
                .post("GetFolder", soap::folder_counts(chunk))
                .await?;
            counts.extend(soap::parse_folder_counts(&response, chunk)?);
        }
        Ok(counts)
    }

    pub(crate) async fn folders(&mut self) -> Result<Vec<EwsFolder>, EwsError> {
        let mut folders = Vec::new();
        let mut ids = std::collections::HashSet::new();
        let mut offset = 0;
        let mut pages = 0;
        loop {
            if folders.len() >= 10_000 || pages >= 40 {
                return Err(EwsError::TooLarge);
            }
            pages += 1;
            let response = self.http.post("FindFolder", soap::folders(offset)).await?;
            let (page, next) = soap::parse_folders(&response, offset)?;
            for folder in page {
                if !ids.insert(folder.id.clone()) {
                    return Err(EwsError::Protocol);
                }
                folders.push(folder);
            }
            match next {
                Some(next) => offset = next,
                None => break,
            }
        }
        // Roles are server identities, never names (which are localized).
        // One GetFolder answers all of them, one response message per id.
        const ROLES: [(&str, EwsFolderRole); 5] = [
            ("inbox", EwsFolderRole::Inbox),
            ("sentitems", EwsFolderRole::Sent),
            ("drafts", EwsFolderRole::Drafts),
            ("deleteditems", EwsFolderRole::Deleted),
            ("junkemail", EwsFolderRole::Junk),
        ];
        let names = ROLES.map(|(name, _)| name);
        let response = self
            .http
            .post("GetFolder", soap::distinguished(&names))
            .await?;
        let ids = soap::folder_ids(&response, ROLES.len())?;
        for ((_, role), id) in ROLES.into_iter().zip(ids) {
            match id {
                Ok(id) => {
                    if let Some(folder) = folders.iter_mut().find(|folder| folder.id == id) {
                        folder.role = Some(role);
                    }
                }
                // Optional folders may not exist. Transport and malformed XML
                // must still fail the round, rather than publish partial roles.
                Err(EwsError::NotFound) | Err(EwsError::Server { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        if let Some(id) = self.primary_archive(&folders).await?
            && let Some(folder) = folders
                .iter_mut()
                .find(|folder| folder.id == id && folder.role.is_none())
        {
            folder.role = Some(EwsFolderRole::Archive);
        }
        Ok(folders)
    }

    /// Only an owner's Inbox points to the primary archive. Use its raw parent
    /// to bound the lookup, then verify that parent against msgfolderroot.
    async fn primary_archive(&mut self, folders: &[EwsFolder]) -> Result<Option<String>, EwsError> {
        let Some((inbox, root)) = primary_inbox(folders) else {
            return Ok(None);
        };
        // Include occupied roles when checking uniqueness, but never overwrite one.
        let candidates: Vec<_> = folders
            .iter()
            .filter(|f| f.id != inbox && f.parent_id.as_deref() == Some(root))
            .map(|f| f.id.as_str())
            .collect();
        let mut matched = None;
        let mut pointer = None;
        for chunk in candidates.chunks(100) {
            let response = self
                .http
                .post("GetFolder", soap::archive_properties(chunk))
                .await?;
            let Some(entries) = soap::archive_entries(&response, inbox, root, chunk)? else {
                return Ok(None);
            };
            let (target, ids) = entries.split_first().ok_or(EwsError::Protocol)?;
            if pointer.get_or_insert_with(|| target.clone()) != target {
                return Ok(None);
            }
            for (id, entry) in chunk.iter().zip(ids) {
                if entry == target && matched.replace(*id).is_some() {
                    return Ok(None);
                }
            }
        }
        Ok(matched.map(str::to_owned))
    }

    /// Summary metadata only, newest received first, within the caller's sync
    /// window. Recipients are not part of FindItem's summary shape; callers
    /// load them with [`Self::recipients`] only for items they will store.
    pub(crate) async fn items(
        &mut self,
        folder_id: &str,
        since: DateTime<Utc>,
        offset: usize,
        limit: usize,
    ) -> Result<EwsPage, EwsError> {
        self.items_range(folder_id, Some(since), None, offset, limit)
            .await
    }

    pub(crate) async fn items_range(
        &mut self,
        folder_id: &str,
        since: Option<DateTime<Utc>>,
        before: Option<DateTime<Utc>>,
        offset: usize,
        limit: usize,
    ) -> Result<EwsPage, EwsError> {
        if !(1..=500).contains(&limit) || offset > 1_000_000 {
            return Err(EwsError::Protocol);
        }
        let response = self
            .http
            .post(
                "FindItem",
                soap::items_range(folder_id, since, before, offset, limit),
            )
            .await?;
        soap::parse_items(&response, offset)
    }

    pub(crate) async fn items_filtered(
        &mut self,
        folder_id: &str,
        filter: EwsItemFilter,
        offset: usize,
        limit: usize,
    ) -> Result<EwsPage, EwsError> {
        if !(1..=500).contains(&limit) || offset > 1_000_000 {
            return Err(EwsError::Protocol);
        }
        let response = self
            .http
            .post(
                "FindItem",
                soap::items_filtered(folder_id, filter, offset, limit),
            )
            .await?;
        soap::parse_items(&response, offset)
    }

    /// Fills To/Cc/Reply-To in bounded metadata batches, without body or MIME.
    pub(crate) async fn recipients(&mut self, items: &mut [EwsItem]) -> Result<(), EwsError> {
        for items in items.chunks_mut(50) {
            let ids: Vec<_> = items.iter().map(|item| item.id.as_str()).collect();
            let response = self
                .http
                .post("GetItem", soap::get_recipients(&ids))
                .await?;
            let recipients = soap::parse_recipients(&response, &ids)?;
            for recipients in recipients {
                if let Some(item) = items.iter_mut().find(|item| item.id == recipients.id) {
                    item.to = recipients.to;
                    item.cc = recipients.cc;
                    item.reply_to = recipients.reply_to;
                }
            }
        }
        Ok(())
    }

    pub(crate) async fn mime(
        &mut self,
        id: &str,
        change_key: Option<&str>,
        limit: usize,
        attempt: &mut crate::mail::MimeAttempt,
    ) -> Result<Vec<u8>, EwsError> {
        let response = self
            .http
            .post("GetItem", soap::get_mime(id, change_key))
            .await?;
        soap::parse_mime(&response, limit, id, change_key, attempt)
    }

    /// Text bodies for `items` (id, change key) in one `GetItem`, one result
    /// per item in the same order. `Err` means the whole request failed.
    pub(crate) async fn previews(
        &mut self,
        items: &[(&str, Option<&str>)],
        limit: usize,
    ) -> Result<Vec<Result<Option<String>, EwsError>>, EwsError> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let response = self.http.post("GetItem", soap::get_previews(items)).await?;
        let ids: Vec<&str> = items.iter().map(|(id, _)| *id).collect();
        soap::parse_previews(&response, &ids, limit)
    }

    pub(crate) async fn set_flags(
        &mut self,
        id: &str,
        _change_key: Option<&str>,
        read: Option<bool>,
        flagged: Option<bool>,
    ) -> Result<(), EwsError> {
        if read.is_none() && flagged.is_none() {
            return Ok(());
        }
        // Only the requested scalar fields are overwritten. AutoResolve would
        // require a fresh ChangeKey; using a cached key can starve later writes
        // after an earlier flag update changes that key.
        let response = self
            .http
            .post("UpdateItem", soap::flags(id, read, flagged))
            .await?;
        soap::check(&response, "UpdateItemResponseMessage")
    }

    pub(crate) async fn set_response_flags(
        &mut self,
        id: &str,
        answered: bool,
        forwarded: bool,
    ) -> Result<(), EwsError> {
        if !answered && !forwarded {
            return Ok(());
        }
        let response = self
            .http
            .post("UpdateItem", soap::response_flags(id, answered, forwarded))
            .await?;
        soap::check(&response, "UpdateItemResponseMessage")
    }

    pub(crate) async fn delete(
        &mut self,
        id: &str,
        change_key: Option<&str>,
        permanent: bool,
    ) -> Result<(), EwsError> {
        let response = self
            .http
            .post("DeleteItem", soap::delete(id, change_key, permanent))
            .await?;
        soap::check(&response, "DeleteItemResponseMessage")
    }

    pub(crate) async fn create_folder(
        &mut self,
        parent_id: Option<&str>,
        name: &str,
    ) -> Result<String, EwsError> {
        let response = self
            .http
            .post("CreateFolder", soap::create_folder(parent_id, name))
            .await?;
        soap::parse_created_folder(&response)
    }

    pub(crate) async fn rename_folder(
        &mut self,
        folder_id: &str,
        name: &str,
    ) -> Result<(), EwsError> {
        let response = self
            .http
            .post("UpdateFolder", soap::rename_folder(folder_id, name))
            .await?;
        soap::check(&response, "UpdateFolderResponseMessage")
    }

    pub(crate) async fn delete_folder(
        &mut self,
        folder_id: &str,
        permanent: bool,
    ) -> Result<(), EwsError> {
        let response = self
            .http
            .post("DeleteFolder", soap::delete_folder(folder_id, permanent))
            .await?;
        soap::check(&response, "DeleteFolderResponseMessage")
    }

    pub(crate) async fn empty_folder(&mut self, folder_id: &str) -> Result<(), EwsError> {
        let response = self
            .http
            .post("EmptyFolder", soap::empty_folder(folder_id))
            .await?;
        soap::check(&response, "EmptyFolderResponseMessage")
    }

    pub(crate) async fn item_parent(
        &mut self,
        id: &str,
    ) -> Result<Option<(String, Option<String>)>, EwsError> {
        let response = self.http.post("GetItem", soap::get_parent(id)).await?;
        match soap::parse_parent(&response, id) {
            Ok(parent) => Ok(Some(parent)),
            Err(EwsError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(crate) async fn move_item(
        &mut self,
        item_id: &str,
        destination_folder_id: &str,
    ) -> Result<Option<(String, Option<String>)>, EwsError> {
        let response = self
            .http
            .post("MoveItem", soap::move_item(item_id, destination_folder_id))
            .await?;
        soap::parse_moved_item(&response)
    }

    /// Subscribes to Exchange EWS Streaming Notifications on the mailbox Inbox.
    pub(crate) async fn subscribe_streaming_inbox(&mut self) -> Result<String, EwsError> {
        let response = self
            .http
            .post("Subscribe", soap::subscribe_streaming_inbox())
            .await?;
        soap::parse_subscription_id(&response)
    }

    /// Opens a long-lived `GetStreamingEvents` chunked HTTP/1.1 response stream
    /// on the authenticated connection (preserving CAS affinity cookies).
    pub(crate) async fn open_streaming_events(
        &mut self,
        subscription_id: &str,
        timeout_minutes: u8,
    ) -> Result<EwsEventStream, EwsError> {
        self.http
            .open_stream(
                "GetStreamingEvents",
                soap::get_streaming_events(subscription_id, timeout_minutes),
            )
            .await
    }

    /// Best-effort cleanup of an EWS streaming subscription.
    pub(crate) async fn unsubscribe_streaming(
        &mut self,
        subscription_id: &str,
    ) -> Result<(), EwsError> {
        let response = self
            .http
            .post("Unsubscribe", soap::unsubscribe(subscription_id))
            .await?;
        soap::check(&response, "UnsubscribeResponseMessage")
    }

    pub(crate) async fn send(
        &mut self,
        mime: &[u8],
        envelope: &SmtpEnvelope,
        saved_folder: Option<&str>,
        before_delivery: DataStarted,
    ) -> Result<(), EwsError> {
        let body = soap::send(mime, envelope, saved_folder)?;
        // The callback runs inside post_delivery, after ready() and before the
        // request can reach the socket. Its error aborts without sending.
        let response = self.http.post_delivery(body, before_delivery).await?;
        soap::check(&response, "CreateItemResponseMessage").map_err(|error| match error {
            EwsError::Server { .. } | EwsError::Authentication | EwsError::NotFound => error,
            _ => EwsError::Unknown,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;
