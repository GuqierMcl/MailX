use std::time::Duration;

use hyper::{Method, header};
use serde::Deserialize;
use serde_json::json;
use url::Url;

use crate::{
    accounts::sync_plan::GraphPlan,
    auth::{OAuthError, credential::ProtocolCredential},
    net::{
        NetRoute,
        http::{
            HttpError, HttpReply, HttpRequest, KeptConnection, StreamLimits, send as http_send,
            send_streaming_kept, sensitive_header,
        },
    },
};

pub(super) const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_MAX_JSON_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug)]
pub(crate) enum GraphError {
    /// OAuth refresh token permanently revoked or authorization denied — must sign in again.
    SignInRequired,
    /// OAuth 401 persisted after one token refresh on an otherwise usable grant.
    Authentication,
    /// Authenticated but refused (e.g. missing Mail.ReadWrite / Mail.Send or tenant policy).
    Forbidden,
    NotFound,
    /// Creating or renaming a folder collided with an existing sibling (`409` / `ErrorFolderExists`).
    FolderAlreadyExists,
    /// Server rejected a folder mutation (for example deleting a distinguished folder).
    FolderRejected,
    /// Delta token expired or invalidated (`410 Gone`, `syncStateNotFound`, `resyncRequired`).
    SyncStateInvalid,
    RateLimited,
    TooLarge,
    InvalidRecipient,
    BadRequest,
    Server(u16),
    Proxy,
    Timeout,
    Network,
    DataMarkFailed,
    /// Transport/server error occurred after the irreversible send request started;
    /// delivery state is unknown and must not be blindly retried.
    Unknown,
    Protocol,
}

impl GraphError {
    pub(crate) fn is_unavailable(&self) -> bool {
        matches!(
            self,
            Self::RateLimited
                | Self::Server(_)
                | Self::Proxy
                | Self::Timeout
                | Self::Network
                | Self::Protocol
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MovedGraphItem {
    pub id: String,
    pub change_key: Option<String>,
}

#[derive(Deserialize)]
struct GraphErrorEnvelope {
    error: Option<GraphErrorBody>,
}

#[derive(Deserialize)]
struct GraphErrorBody {
    code: Option<String>,
}

#[derive(Deserialize)]
struct GraphIdResponse {
    id: Option<String>,
    #[serde(rename = "changeKey")]
    change_key: Option<String>,
}

#[derive(Clone)]
pub(crate) struct GraphClient {
    base_url: Url,
    credential: ProtocolCredential,
    route: NetRoute,
}

impl GraphClient {
    pub(crate) fn from_plan(plan: &GraphPlan) -> Self {
        Self {
            base_url: plan.base_url.clone(),
            credential: plan.credential.clone(),
            route: plan.route.clone(),
        }
    }

    pub(crate) fn route(&self) -> &NetRoute {
        &self.route
    }

    /// Joins a Graph API path (starting with `/`) onto `base_url`.
    pub(crate) fn endpoint(&self, suffix: &str) -> Result<Url, GraphError> {
        let trimmed = self.base_url.as_str().trim_end_matches('/');
        let url = Url::parse(&format!("{trimmed}{suffix}")).map_err(|_| GraphError::Protocol)?;
        self.verify_origin(&url)?;
        Ok(url)
    }

    /// Ensures a URL (especially `@odata.nextLink` / `@odata.deltaLink`) shares
    /// the exact `(scheme, host, port)` of `base_url` before sending a Bearer token.
    pub(crate) fn verify_origin(&self, url: &Url) -> Result<(), GraphError> {
        if url.scheme() != self.base_url.scheme()
            || url.host() != self.base_url.host()
            || url.port_or_known_default() != self.base_url.port_or_known_default()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(GraphError::Protocol);
        }
        Ok(())
    }

    /// Resolves a Bearer credential before an irreversible action so pre-wire
    /// OAuth/network refresh errors stay cleanly distinguishable from unknown delivery.
    pub(super) async fn resolve_bearer(&self) -> Result<ProtocolCredential, GraphError> {
        let resolved = self
            .credential
            .resolve(&self.route)
            .await
            .map_err(map_oauth_error)?;
        let _ = resolved.secret().map_err(map_oauth_error)?;
        Ok(resolved)
    }

    /// Executes an authenticated Graph request with strict origin lock and one
    /// automatic token refresh retry on `401 Unauthorized`.
    pub(crate) async fn request(
        &self,
        method: Method,
        url: &Url,
        extra_headers: &[(header::HeaderName, header::HeaderValue)],
        body: Option<Vec<u8>>,
        timeout: Duration,
        max_response_bytes: usize,
    ) -> Result<HttpReply, GraphError> {
        self.request_with_initial_bearer(
            None,
            method,
            url,
            extra_headers,
            body,
            timeout,
            max_response_bytes,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn request_with_initial_bearer(
        &self,
        mut initial_bearer: Option<ProtocolCredential>,
        method: Method,
        url: &Url,
        extra_headers: &[(header::HeaderName, header::HeaderValue)],
        body: Option<Vec<u8>>,
        timeout: Duration,
        max_response_bytes: usize,
    ) -> Result<HttpReply, GraphError> {
        self.verify_origin(url)?;
        for attempt in 0..2 {
            let resolved = match initial_bearer.take() {
                Some(pre_resolved) => pre_resolved,
                None => self
                    .credential
                    .resolve(&self.route)
                    .await
                    .map_err(map_oauth_error)?,
            };
            let bearer = resolved.secret().map_err(map_oauth_error)?;
            let auth = sensitive_header(&format!("Bearer {}", bearer.expose_secret()))
                .ok_or(GraphError::Protocol)?;
            let mut headers = Vec::with_capacity(extra_headers.len() + 1);
            headers.push((header::AUTHORIZATION, auth));
            headers.extend(extra_headers.iter().cloned());
            let reply = http_send(HttpRequest {
                method: method.clone(),
                url,
                route: &self.route,
                headers,
                body: body.clone(),
                timeout,
                max_response_bytes,
            })
            .await
            .map_err(map_http_error)?;
            if reply.status == 401 && attempt == 0 && resolved.reject() {
                continue;
            }
            return Ok(reply);
        }
        Err(GraphError::Authentication)
    }

    pub(crate) async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: &Url,
    ) -> Result<T, GraphError> {
        self.get_json_inner(url, false).await
    }

    pub(crate) async fn get_delta_json<T: serde::de::DeserializeOwned>(
        &self,
        url: &Url,
    ) -> Result<T, GraphError> {
        self.get_json_inner(url, true).await
    }

    async fn get_json_inner<T: serde::de::DeserializeOwned>(
        &self,
        url: &Url,
        is_delta: bool,
    ) -> Result<T, GraphError> {
        for retry in 0..=2usize {
            let reply = self
                .request(
                    Method::GET,
                    url,
                    &[],
                    None,
                    DEFAULT_TIMEOUT,
                    DEFAULT_MAX_JSON_BYTES,
                )
                .await?;
            if matches!(reply.status, 429 | 503) && retry < 2 {
                tokio::time::sleep(retry_after_delay(&reply.headers, retry)).await;
                continue;
            }
            check_status(&reply, is_delta)?;
            return serde_json::from_slice(&reply.body).map_err(|_| GraphError::Protocol);
        }
        Err(GraphError::RateLimited)
    }

    pub(crate) async fn post_json<T: serde::de::DeserializeOwned>(
        &self,
        url: &Url,
        payload: &serde_json::Value,
    ) -> Result<T, GraphError> {
        let reply = self.post_json_reply(url, payload).await?;
        serde_json::from_slice(&reply.body).map_err(|_| GraphError::Protocol)
    }

    async fn post_json_reply(
        &self,
        url: &Url,
        payload: &serde_json::Value,
    ) -> Result<HttpReply, GraphError> {
        let bytes = serde_json::to_vec(payload).map_err(|_| GraphError::Protocol)?;
        let reply = self
            .request(
                Method::POST,
                url,
                &[],
                Some(bytes),
                DEFAULT_TIMEOUT,
                DEFAULT_MAX_JSON_BYTES,
            )
            .await?;
        check_status(&reply, false)?;
        Ok(reply)
    }

    /// Probes `/me/mailFolders/inbox?$select=id` for connection verification.
    pub(crate) async fn verify_inbox(&self) -> Result<(), GraphError> {
        let url = self.endpoint("/me/mailFolders/inbox?$select=id")?;
        let parsed: GraphIdResponse = self.get_json(&url).await?;
        if parsed.id.as_deref().is_some_and(|id| !id.trim().is_empty()) {
            Ok(())
        } else {
            Err(GraphError::Protocol)
        }
    }

    /// Streams raw RFC 822 MIME bytes from `GET /me/messages/{id}/$value`,
    /// stopping immediately if the payload exceeds `max_bytes`. Uses the kept
    /// connection when it can, and leaves one behind for the next read.
    pub(crate) async fn fetch_mime(
        &self,
        item_id: &str,
        max_bytes: usize,
        kept: &mut KeptConnection,
        expected_key: Option<&str>,
        attempt: &mut crate::mail::MimeAttempt,
    ) -> Result<Vec<u8>, GraphError> {
        let encoded = encode_path_segment(item_id);
        let url = self.endpoint(&format!("/me/messages/{encoded}/$value"))?;
        let limits = StreamLimits {
            first_byte: Duration::from_secs(30),
            idle: Duration::from_secs(30),
            total: Duration::from_secs(120),
            max_bytes,
        };
        let resolved = self
            .credential
            .resolve(&self.route)
            .await
            .map_err(map_oauth_error)?;
        let bearer = resolved.secret().map_err(map_oauth_error)?;
        let auth = sensitive_header(&format!("Bearer {}", bearer.expose_secret()))
            .ok_or(GraphError::Protocol)?;
        let mut stream = send_streaming_kept(
            kept,
            HttpRequest {
                method: Method::GET,
                url: &url,
                route: &self.route,
                headers: vec![(header::AUTHORIZATION, auth)],
                body: None,
                timeout: Duration::from_secs(30),
                max_response_bytes: max_bytes,
            },
            limits,
            "application/octet-stream, */*",
        )
        .await
        .map_err(map_http_error)?;
        if stream.status == 401 {
            attempt.refresh_auth = resolved.reject();
            return Err(GraphError::Authentication);
        }
        if matches!(stream.status, 429 | 503) {
            let delay = stream
                .headers
                .get(header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| {
                    if let Ok(n) = v.trim().parse::<u64>() {
                        return Some(Duration::from_secs(n));
                    }
                    let until = chrono::DateTime::parse_from_rfc2822(v).ok()?;
                    (until.to_utc() - chrono::Utc::now()).to_std().ok()
                });
            attempt.retry_after = Some(delay.unwrap_or(Duration::from_secs(1)));
            return Err(GraphError::RateLimited);
        }
        if stream.status == 412 {
            return Err(GraphError::NotFound);
        }
        if stream.status == 200
            && let Some(key) = expected_key
            && let Some(etag) = stream.headers.get(header::ETAG)
        {
            let tag = etag.to_str().map_err(|_| GraphError::Protocol)?;
            let tag = tag.strip_prefix("W/").unwrap_or(tag);
            if tag.strip_prefix('"').and_then(|s| s.strip_suffix('"')) != Some(key) {
                return Err(GraphError::NotFound);
            }
        }
        if stream.status != 200 {
            return Err(classify_status(stream.status, None, false));
        }
        let mut out = Vec::new();
        while let Some(chunk) = stream.next_chunk().await.map_err(map_http_error)? {
            out.extend_from_slice(&chunk);
        }
        kept.connection = stream.into_connection();
        Ok(out)
    }

    pub(crate) async fn set_flags(
        &self,
        item_id: &str,
        read: Option<bool>,
        starred: Option<bool>,
    ) -> Result<(), GraphError> {
        let mut body = serde_json::Map::new();
        if let Some(is_read) = read {
            body.insert("isRead".to_owned(), json!(is_read));
        }
        if let Some(flagged) = starred {
            body.insert(
                "flag".to_owned(),
                json!({
                    "flagStatus": if flagged { "flagged" } else { "notFlagged" }
                }),
            );
        }
        if body.is_empty() {
            return Ok(());
        }
        let encoded = encode_path_segment(item_id);
        let url = self.endpoint(&format!("/me/messages/{encoded}"))?;
        let bytes = serde_json::to_vec(&serde_json::Value::Object(body))
            .map_err(|_| GraphError::Protocol)?;
        let reply = self
            .request(
                Method::PATCH,
                &url,
                &[],
                Some(bytes),
                DEFAULT_TIMEOUT,
                256 * 1024,
            )
            .await?;
        check_status(&reply, false)
    }

    /// Sets MAPI `PidTagIconIndex` (`0x1080`) and `PidTagLastVerbExecuted` (`0x1081`)
    /// via `singleValueExtendedProperties` to reflect replied or forwarded status.
    pub(crate) async fn set_response_flags(
        &self,
        item_id: &str,
        answered: bool,
        forwarded: bool,
    ) -> Result<(), GraphError> {
        let (icon_index, last_verb) = if answered {
            ("261", "102")
        } else if forwarded {
            ("262", "104")
        } else {
            return Ok(());
        };
        let encoded = encode_path_segment(item_id);
        let url = self.endpoint(&format!("/me/messages/{encoded}"))?;
        let body = json!({
            "singleValueExtendedProperties": [
                { "id": "Integer 0x1080", "value": icon_index },
                { "id": "Integer 0x1081", "value": last_verb }
            ]
        });
        let bytes = serde_json::to_vec(&body).map_err(|_| GraphError::Protocol)?;
        let reply = self
            .request(
                Method::PATCH,
                &url,
                &[],
                Some(bytes),
                DEFAULT_TIMEOUT,
                256 * 1024,
            )
            .await?;
        check_status(&reply, false)
    }

    /// Read the location and version for one item. A different id cannot vouch for a source.
    pub(crate) async fn item_parent(
        &self,
        item_id: &str,
    ) -> Result<Option<(String, Option<String>)>, GraphError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Location {
            id: String,
            change_key: Option<String>,
            parent_folder_id: String,
        }
        let encoded = encode_path_segment(item_id);
        let url = self.endpoint(&format!(
            "/me/messages/{encoded}?$select=id,parentFolderId,changeKey"
        ))?;
        match self.get_json::<Location>(&url).await {
            Ok(item) if item.id == item_id && !item.parent_folder_id.trim().is_empty() => {
                Ok(Some((item.parent_folder_id, item.change_key)))
            }
            Ok(_) => Err(GraphError::Protocol),
            Err(GraphError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(crate) async fn move_message(
        &self,
        item_id: &str,
        destination_folder_id: &str,
    ) -> Result<MovedGraphItem, GraphError> {
        self.move_with_receipt(item_id, destination_folder_id)
            .await?
            .ok_or(GraphError::Protocol)
    }

    /// A successful operation can lack a usable mapping. Do not turn a
    /// missing id into a retry of the POST, or trust an asynchronous acceptance.
    pub(crate) async fn move_with_receipt(
        &self,
        item_id: &str,
        destination_folder_id: &str,
    ) -> Result<Option<MovedGraphItem>, GraphError> {
        let encoded = encode_path_segment(item_id);
        let url = self.endpoint(&format!("/me/messages/{encoded}/move"))?;
        let payload = json!({ "destinationId": destination_folder_id });
        let reply = self.post_json_reply(&url, &payload).await?;
        if !matches!(reply.status, 200 | 201 | 204) {
            return Err(GraphError::Unknown);
        }
        if reply.status == 204 || reply.body.is_empty() {
            return Ok(None);
        }
        let parsed: GraphIdResponse =
            serde_json::from_slice(&reply.body).map_err(|_| GraphError::Protocol)?;
        Ok(parsed
            .id
            .filter(|id| !id.trim().is_empty())
            .map(|id| MovedGraphItem {
                id,
                change_key: parsed.change_key,
            }))
    }

    pub(crate) async fn delete_message(&self, item_id: &str) -> Result<(), GraphError> {
        let encoded = encode_path_segment(item_id);
        let url = self.endpoint(&format!("/me/messages/{encoded}"))?;
        let reply = self
            .request(Method::DELETE, &url, &[], None, DEFAULT_TIMEOUT, 64 * 1024)
            .await?;
        check_status(&reply, false)
    }
}

/// RFC 3986 path-segment percent-encoding (encodes everything except unreserved characters).
pub(crate) fn encode_path_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(*byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

pub(super) fn retry_after_delay(headers: &hyper::HeaderMap, attempt: usize) -> Duration {
    if let Some(secs) = headers
        .get(header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
    {
        return Duration::from_secs(secs.min(30));
    }
    #[cfg(test)]
    {
        let _ = attempt;
        Duration::from_millis(20)
    }
    #[cfg(not(test))]
    {
        Duration::from_secs((attempt as u64 + 1).min(5))
    }
}

pub(crate) fn check_status(reply: &HttpReply, is_delta: bool) -> Result<(), GraphError> {
    if (200..300).contains(&reply.status) {
        return Ok(());
    }
    let code = serde_json::from_slice::<GraphErrorEnvelope>(&reply.body)
        .ok()
        .and_then(|env| env.error)
        .and_then(|body| body.code);
    Err(classify_status(reply.status, code.as_deref(), is_delta))
}

pub(super) fn classify_status(status: u16, code: Option<&str>, is_delta: bool) -> GraphError {
    if status == 410
        || (is_delta
            && matches!(
                code,
                Some("syncStateNotFound" | "ErrorSyncStateInvalid" | "resyncRequired")
            ))
    {
        return GraphError::SyncStateInvalid;
    }
    match status {
        401 => GraphError::Authentication,
        403 => GraphError::Forbidden,
        404 => GraphError::NotFound,
        409 => GraphError::FolderAlreadyExists,
        413 => GraphError::TooLarge,
        429 | 503 => GraphError::RateLimited,
        400 => match code {
            Some("ErrorInvalidRecipients" | "ErrorMessageSubmissionBlocked") => {
                GraphError::InvalidRecipient
            }
            Some("ErrorMessageSizeExceeded") => GraphError::TooLarge,
            Some("ErrorFolderExists" | "NameAlreadyExists") => GraphError::FolderAlreadyExists,
            Some(
                "ErrorDeleteDistinguishedFolder"
                | "ErrorCannotDeleteObject"
                | "ErrorInvalidFolderTypeForOperation",
            ) => GraphError::FolderRejected,
            _ => GraphError::BadRequest,
        },
        500..=599 => GraphError::Server(status),
        _ => GraphError::Protocol,
    }
}

pub(crate) fn map_http_error(error: HttpError) -> GraphError {
    match error {
        HttpError::Proxy => GraphError::Proxy,
        HttpError::Timeout => GraphError::Timeout,
        HttpError::TooLarge => GraphError::TooLarge,
        HttpError::Network => GraphError::Network,
        HttpError::Invalid => GraphError::Protocol,
    }
}

fn map_oauth_error(error: OAuthError) -> GraphError {
    match error {
        OAuthError::ReauthenticationRequired | OAuthError::AuthorizationDenied => {
            GraphError::SignInRequired
        }
        OAuthError::Proxy => GraphError::Proxy,
        OAuthError::Timeout => GraphError::Timeout,
        OAuthError::RateLimited => GraphError::RateLimited,
        OAuthError::ServerUnavailable => GraphError::Server(503),
        OAuthError::Network | OAuthError::Tls => GraphError::Network,
        _ => GraphError::Protocol,
    }
}
