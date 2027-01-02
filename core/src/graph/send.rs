use std::collections::HashSet;
use std::future::Future;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use hyper::{Method, header};
use mail_parser::MimeHeaders;
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use super::http::{
    GraphClient, GraphError, check_status, encode_path_segment, map_http_error, retry_after_delay,
};
use crate::{
    accounts::sync_plan::GraphPlan,
    net::http::{HttpRequest, send as http_send},
    smtp::message::SmtpEnvelope,
};

/// Microsoft Graph MIME `sendMail` limit: 4 MiB of Base64 text (~3 MiB raw MIME).
const MAX_MIME_SENDMAIL_B64_BYTES: usize = 4 * 1024 * 1024;
/// Microsoft Graph direct `fileAttachment` ceiling (< 3 MiB raw); larger files use upload sessions.
const MAX_DIRECT_ATTACHMENT_BYTES: usize = 2_500_000;
/// Microsoft Graph upload session chunk size: multiple of 320 KiB (`10 * 320 KiB = 3,276,800`).
const UPLOAD_CHUNK_BYTES: usize = 10 * 320 * 1024;
const SEND_TIMEOUT: Duration = Duration::from_secs(60);
const UPLOAD_CHUNK_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Deserialize)]
struct DraftIdResponse {
    id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadSessionResponse {
    upload_url: Option<String>,
}

struct ParsedAttachment {
    name: String,
    content_type: String,
    bytes: Vec<u8>,
    is_inline: bool,
    content_id: Option<String>,
}

/// Sends an RFC 822 message through Microsoft Graph.
///
/// - Small/standard & OpenPGP messages (Base64 payload `<= 4 MiB`) use
///   `POST /me/sendMail` with `Content-Type: text/plain` (Base64 MIME),
///   injecting `Bcc:` headers from the authoritative [`SmtpEnvelope`] when needed.
/// - Larger messages (`> 4 MiB` Base64) create a draft via `POST /me/messages`,
///   upload attachments via `createUploadSession` + 320 KiB-aligned `PUT` chunks
///   (with NO `Authorization` header on `uploadUrl`), and finalize via
///   `POST /me/messages/{id}/send`. Any failure prior to `/send` best-effort
///   deletes the temporary draft.
///
/// `on_irreversible` is invoked immediately before the irreversible `/sendMail`
/// or `/send` request so the outbox records `DataStarted` durably.
pub(crate) async fn send_mail<F>(
    plan: &GraphPlan,
    envelope: &SmtpEnvelope,
    mime: &[u8],
    on_irreversible: F,
) -> Result<(), GraphError>
where
    F: Future<Output = Result<(), ()>>,
{
    if mime.is_empty() || envelope.recipients.is_empty() {
        return Err(GraphError::BadRequest);
    }
    if !crate::drafts::validate::valid_address(&envelope.from) {
        return Err(GraphError::InvalidRecipient);
    }
    let parsed = mail_parser::MessageParser::default()
        .parse(mime)
        .ok_or(GraphError::Protocol)?;
    // The frozen envelope is authoritative; Bcc is intentionally absent from frozen MIME.
    if parsed.bcc().is_some() {
        return Err(GraphError::Protocol);
    }
    let SplitRecipients {
        to: to_final,
        cc: cc_final,
        bcc: bcc_final,
    } = split_envelope_recipients(&parsed, envelope)?;
    let client = GraphClient::from_plan(plan);

    let mime_for_sendmail = inject_bcc_header(mime, &bcc_final);
    let b64_len = mime_for_sendmail.len().div_ceil(3).saturating_mul(4);
    if b64_len <= MAX_MIME_SENDMAIL_B64_BYTES {
        let encoded_mime = BASE64.encode(&mime_for_sendmail).into_bytes();
        let url = client.endpoint("/me/sendMail")?;
        // Resolve/refresh the OAuth token BEFORE crossing the irreversible send barrier so
        // pre-wire token refresh failures remain cleanly retryable instead of `Unknown`.
        let initial_bearer = client.resolve_bearer().await?;
        on_irreversible
            .await
            .map_err(|()| GraphError::DataMarkFailed)?;
        let content_type = header::HeaderValue::from_static("text/plain");
        let reply = client
            .request_with_initial_bearer(
                Some(initial_bearer),
                Method::POST,
                &url,
                &[(header::CONTENT_TYPE, content_type)],
                Some(encoded_mime),
                SEND_TIMEOUT,
                256 * 1024,
            )
            .await
            .map_err(post_barrier_error)?;
        return check_status(&reply, false).map_err(post_barrier_error);
    }

    // Large message path (> 4 MiB Base64): OpenPGP encrypted/signed messages cannot be
    // decomposed into Graph JSON without breaking cryptographic integrity.
    if is_openpgp_top_level(&parsed) {
        return Err(GraphError::TooLarge);
    }

    send_large_via_draft(
        &client,
        &parsed,
        &envelope.from,
        &to_final,
        &cc_final,
        &bcc_final,
        on_irreversible,
    )
    .await
}

struct SplitRecipients {
    to: Vec<String>,
    cc: Vec<String>,
    bcc: Vec<String>,
}

fn split_envelope_recipients(
    parsed: &mail_parser::Message<'_>,
    envelope: &SmtpEnvelope,
) -> Result<SplitRecipients, GraphError> {
    let visible = |addresses: Option<&mail_parser::Address<'_>>| -> Vec<String> {
        addresses
            .into_iter()
            .flat_map(|value| value.iter())
            .filter_map(|value| value.address())
            .map(str::to_owned)
            .collect()
    };
    let to = visible(parsed.to());
    let cc = visible(parsed.cc());
    let mut unique = HashSet::new();
    let mut to_final = Vec::new();
    let mut cc_final = Vec::new();
    let mut bcc_final = Vec::new();
    for address in &envelope.recipients {
        if !crate::drafts::validate::valid_address(address) {
            return Err(GraphError::InvalidRecipient);
        }
        if !unique.insert(address.to_ascii_lowercase()) {
            continue;
        }
        if to.iter().any(|value| value.eq_ignore_ascii_case(address)) {
            to_final.push(address.to_string());
        } else if cc.iter().any(|value| value.eq_ignore_ascii_case(address)) {
            cc_final.push(address.to_string());
        } else {
            bcc_final.push(address.to_string());
        }
    }
    Ok(SplitRecipients {
        to: to_final,
        cc: cc_final,
        bcc: bcc_final,
    })
}

fn inject_bcc_header(mime: &[u8], bcc: &[String]) -> Vec<u8> {
    if bcc.is_empty() {
        return mime.to_vec();
    }
    // Fold long Bcc recipient lists to stay within RFC 5322's 998-byte line limit.
    let header_line = format!("Bcc: {}\r\n", bcc.join(",\r\n "));
    let mut combined = Vec::with_capacity(header_line.len() + mime.len());
    combined.extend_from_slice(header_line.as_bytes());
    combined.extend_from_slice(mime);
    combined
}

fn is_openpgp_top_level(parsed: &mail_parser::Message<'_>) -> bool {
    let Some(ct) = parsed.content_type() else {
        return false;
    };
    ct.c_type.eq_ignore_ascii_case("multipart")
        && ct.c_subtype.as_deref().is_some_and(|sub| {
            sub.eq_ignore_ascii_case("encrypted") || sub.eq_ignore_ascii_case("signed")
        })
}

fn recipient_json(addresses: &[String]) -> Vec<Value> {
    addresses
        .iter()
        .map(|addr| json!({ "emailAddress": { "address": addr } }))
        .collect()
}

fn extract_attachments(parsed: &mail_parser::Message<'_>) -> Vec<ParsedAttachment> {
    let mut out = Vec::new();
    for (idx, part) in parsed.attachments().enumerate() {
        let content_type = match part.content_type() {
            Some(ct) => match ct.c_subtype.as_deref() {
                Some(sub) => format!("{}/{sub}", ct.c_type),
                None => ct.c_type.to_string(),
            },
            None => "application/octet-stream".to_owned(),
        };
        let name = part
            .attachment_name()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("attachment-{}", idx + 1));
        let content_id = part
            .content_id()
            .map(|cid| cid.trim().trim_matches(|c| c == '<' || c == '>').to_owned())
            .filter(|cid| !cid.is_empty());
        let is_inline = content_id.is_some()
            || part
                .content_disposition()
                .is_some_and(|d| d.c_type.eq_ignore_ascii_case("inline"));
        out.push(ParsedAttachment {
            name,
            content_type,
            bytes: part.contents().to_vec(),
            is_inline,
            content_id,
        });
    }
    out
}

async fn send_large_via_draft<F>(
    client: &GraphClient,
    parsed: &mail_parser::Message<'_>,
    from_address: &str,
    to_final: &[String],
    cc_final: &[String],
    bcc_final: &[String],
    on_irreversible: F,
) -> Result<(), GraphError>
where
    F: Future<Output = Result<(), ()>>,
{
    let (body_type, body_content) = if let Some(html) = parsed.body_html(0) {
        ("HTML", html.into_owned())
    } else if let Some(text) = parsed.body_text(0) {
        ("Text", text.into_owned())
    } else {
        ("Text", String::new())
    };
    let reply_to: Vec<String> = parsed
        .reply_to()
        .into_iter()
        .flat_map(|addr| addr.iter())
        .filter_map(|addr| addr.address())
        .filter(|addr| crate::drafts::validate::valid_address(addr))
        .map(str::to_owned)
        .collect();
    let from_name = parsed
        .from()
        .and_then(|addr| addr.first())
        .and_then(|addr| addr.name())
        .map(str::trim)
        .filter(|n| !n.is_empty());
    let from_obj = match from_name {
        Some(name) => json!({ "emailAddress": { "name": name, "address": from_address } }),
        None => json!({ "emailAddress": { "address": from_address } }),
    };

    // Note: Graph rejects non-`x-` headers in `internetMessageHeaders` with 400 Bad Request,
    // so only standard top-level Graph properties are populated here.
    let mut draft_payload = serde_json::Map::new();
    draft_payload.insert(
        "subject".to_owned(),
        json!(parsed.subject().unwrap_or_default()),
    );
    draft_payload.insert(
        "body".to_owned(),
        json!({ "contentType": body_type, "content": body_content }),
    );
    draft_payload.insert("from".to_owned(), from_obj);
    if !to_final.is_empty() {
        draft_payload.insert("toRecipients".to_owned(), json!(recipient_json(to_final)));
    }
    if !cc_final.is_empty() {
        draft_payload.insert("ccRecipients".to_owned(), json!(recipient_json(cc_final)));
    }
    if !bcc_final.is_empty() {
        draft_payload.insert("bccRecipients".to_owned(), json!(recipient_json(bcc_final)));
    }
    if !reply_to.is_empty() {
        draft_payload.insert("replyTo".to_owned(), json!(recipient_json(&reply_to)));
    }

    let create_url = client.endpoint("/me/messages")?;
    let draft: DraftIdResponse = client
        .post_json(&create_url, &Value::Object(draft_payload))
        .await?;
    let draft_id = draft
        .id
        .filter(|id| !id.trim().is_empty())
        .ok_or(GraphError::Protocol)?;

    let attachments = extract_attachments(parsed);
    if let Err(error) = upload_all_attachments(client, &draft_id, &attachments).await {
        let _ = client.delete_message(&draft_id).await;
        return Err(error);
    }

    let encoded_id = encode_path_segment(&draft_id);
    let send_url = match client.endpoint(&format!("/me/messages/{encoded_id}/send")) {
        Ok(url) => url,
        Err(error) => {
            let _ = client.delete_message(&draft_id).await;
            return Err(error);
        }
    };
    let initial_bearer = match client.resolve_bearer().await {
        Ok(bearer) => bearer,
        Err(error) => {
            let _ = client.delete_message(&draft_id).await;
            return Err(error);
        }
    };
    if on_irreversible.await.is_err() {
        let _ = client.delete_message(&draft_id).await;
        return Err(GraphError::DataMarkFailed);
    }
    let reply = client
        .request_with_initial_bearer(
            Some(initial_bearer),
            Method::POST,
            &send_url,
            &[],
            None,
            SEND_TIMEOUT,
            256 * 1024,
        )
        .await
        .map_err(post_barrier_error)?;
    match check_status(&reply, false).map_err(post_barrier_error) {
        Ok(()) => Ok(()),
        Err(error) => {
            if !matches!(error, GraphError::Unknown) {
                // Confirmed non-delivery (4xx); clean up the temporary draft best-effort.
                let _ = client.delete_message(&draft_id).await;
            }
            Err(error)
        }
    }
}

/// Errors after the irreversible send barrier whose transport/5xx state cannot
/// prove whether Microsoft Graph accepted the message become `Unknown` so the
/// outbox never causes duplicate sends. Explicit 4xx refusals prove non-delivery.
fn post_barrier_error(error: GraphError) -> GraphError {
    match error {
        GraphError::SignInRequired
        | GraphError::Authentication
        | GraphError::Forbidden
        | GraphError::TooLarge
        | GraphError::InvalidRecipient
        | GraphError::BadRequest
        | GraphError::NotFound => error,
        _ => GraphError::Unknown,
    }
}

async fn upload_all_attachments(
    client: &GraphClient,
    draft_id: &str,
    attachments: &[ParsedAttachment],
) -> Result<(), GraphError> {
    let encoded_id = encode_path_segment(draft_id);
    let inline_url = client.endpoint(&format!("/me/messages/{encoded_id}/attachments"))?;
    let session_url = client.endpoint(&format!(
        "/me/messages/{encoded_id}/attachments/createUploadSession"
    ))?;
    for attachment in attachments {
        if attachment.bytes.len() <= MAX_DIRECT_ATTACHMENT_BYTES {
            let mut body = serde_json::Map::new();
            body.insert(
                "@odata.type".to_owned(),
                json!("#microsoft.graph.fileAttachment"),
            );
            body.insert("name".to_owned(), json!(attachment.name));
            body.insert("contentType".to_owned(), json!(attachment.content_type));
            body.insert(
                "contentBytes".to_owned(),
                json!(BASE64.encode(&attachment.bytes)),
            );
            if attachment.is_inline {
                body.insert("isInline".to_owned(), json!(true));
            }
            if let Some(cid) = &attachment.content_id {
                body.insert("contentId".to_owned(), json!(cid));
            }
            let _: Value = client.post_json(&inline_url, &Value::Object(body)).await?;
            continue;
        }
        let mut item = serde_json::Map::new();
        item.insert("attachmentType".to_owned(), json!("file"));
        item.insert("name".to_owned(), json!(attachment.name));
        item.insert("size".to_owned(), json!(attachment.bytes.len()));
        item.insert("contentType".to_owned(), json!(attachment.content_type));
        if attachment.is_inline {
            item.insert("isInline".to_owned(), json!(true));
        }
        if let Some(cid) = &attachment.content_id {
            item.insert("contentId".to_owned(), json!(cid));
        }
        let session: UploadSessionResponse = client
            .post_json(
                &session_url,
                &json!({ "AttachmentItem": Value::Object(item) }),
            )
            .await?;
        let upload_url_raw = session
            .upload_url
            .filter(|u| !u.trim().is_empty())
            .ok_or(GraphError::Protocol)?;
        let upload_url = validate_upload_url(&upload_url_raw, client.base_url())?;
        upload_chunks(client, &upload_url, &attachment.bytes).await?;
    }
    Ok(())
}

/// Validates that a pre-authenticated `uploadUrl` belongs to a trusted Microsoft
/// HTTPS host on port 443 scoped to the active `graph_base_url` cloud environment
/// (or loopback `127.0.0.1` in unit tests). Never cross-trusts between Global
/// Microsoft Graph and China 21Vianet Graph.
pub(crate) fn validate_upload_url(raw: &str, graph_base_url: &Url) -> Result<Url, GraphError> {
    let url = Url::parse(raw).map_err(|_| GraphError::Protocol)?;
    if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return Err(GraphError::Protocol);
    }
    let host = url
        .host_str()
        .ok_or(GraphError::Protocol)?
        .to_ascii_lowercase();
    let base_host = graph_base_url
        .host_str()
        .ok_or(GraphError::Protocol)?
        .to_ascii_lowercase();
    #[cfg(test)]
    if url.scheme() == "http" && (host == "127.0.0.1" || host == "localhost") {
        return Ok(url);
    }
    if url.scheme() != "https" || url.port().is_some_and(|port| port != 443) {
        return Err(GraphError::Protocol);
    }
    const GLOBAL_SUFFIXES: &[&str] = &["microsoft.com", "office.com", "office365.com", "live.com"];
    const CHINA_21VIANET_SUFFIXES: &[&str] = &[
        "chinacloudapi.cn",
        "outlook.cn",
        "partner.microsoftonline.cn",
    ];
    let allowed_suffixes: &[&str] = if base_host == "microsoftgraph.chinacloudapi.cn"
        || base_host.ends_with(".chinacloudapi.cn")
    {
        CHINA_21VIANET_SUFFIXES
    } else if base_host == "graph.microsoft.com" || base_host.ends_with(".microsoft.com") {
        GLOBAL_SUFFIXES
    } else {
        return Err(GraphError::Protocol);
    };
    let trusted_suffix = allowed_suffixes
        .iter()
        .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")));
    if !trusted_suffix {
        return Err(GraphError::Protocol);
    }
    Ok(url)
}

async fn upload_chunks(
    client: &GraphClient,
    upload_url: &Url,
    bytes: &[u8],
) -> Result<(), GraphError> {
    if bytes.is_empty() {
        return Ok(());
    }
    let total = bytes.len();
    let mut offset = 0usize;
    while offset < total {
        let end_exclusive = (offset + UPLOAD_CHUNK_BYTES).min(total);
        let chunk = bytes[offset..end_exclusive].to_vec();
        let range = format!("bytes {offset}-{}/{total}", end_exclusive - 1);
        let range_header =
            header::HeaderValue::from_str(&range).map_err(|_| GraphError::Protocol)?;
        let content_type = header::HeaderValue::from_static("application/octet-stream");
        let mut uploaded = false;
        for retry in 0..=2usize {
            // CRITICAL: Pre-authenticated uploadUrl MUST NOT receive an `Authorization` header.
            let reply = http_send(HttpRequest {
                method: Method::PUT,
                url: upload_url,
                route: client.route(),
                headers: vec![
                    (header::CONTENT_TYPE, content_type.clone()),
                    (header::CONTENT_RANGE, range_header.clone()),
                ],
                body: Some(chunk.clone()),
                timeout: UPLOAD_CHUNK_TIMEOUT,
                max_response_bytes: 512 * 1024,
            })
            .await
            .map_err(map_http_error)?;
            if matches!(reply.status, 429 | 503) && retry < 2 {
                tokio::time::sleep(retry_after_delay(&reply.headers, retry)).await;
                continue;
            }
            check_status(&reply, false)?;
            uploaded = true;
            break;
        }
        if !uploaded {
            return Err(GraphError::RateLimited);
        }
        offset = end_exclusive;
    }
    Ok(())
}
