//! The two wire protocols: listing models and one non-streaming completion.
//! Provider answers never leave this module as text: only fixed error codes
//! (by status) and parsed fields do, and keys are only ever header values.

use std::{
    fmt,
    time::{Duration, Instant},
};

use hyper::{
    Method,
    header::{self, HeaderName, HeaderValue},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use super::{settings::AiProtocol, validation::clean_model_name};
use crate::{
    ErrorCode,
    net::{
        NetRoute,
        http::{self, HttpError, HttpReply, HttpRequest},
    },
};

pub(crate) const LIST_TIMEOUT: Duration = Duration::from_secs(8);
pub(crate) const CHAT_TIMEOUT: Duration = Duration::from_secs(60);
pub(crate) const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const ANTHROPIC_VERSION: &str = "2023-06-01";
const ANTHROPIC_DEFAULT_MAX_TOKENS: u32 = 1024;
const TEST_PROMPT: &str = "Reply with OK.";
/// Entries kept from one model list; a provider has no use for more.
const MAX_MODELS: usize = 5000;
const MAX_MODEL_ID_BYTES: usize = 512;

/// Where a request goes and what it signs with.
pub(crate) struct Endpoint<'a> {
    pub thinking: Option<&'a super::thinking::RequestedThinking>,
    pub protocol: AiProtocol,
    /// Normalized: no trailing `/`, no query.
    pub base_url: &'a str,
    /// `None` or empty sends no credentials (local servers).
    pub key: Option<&'a str>,
    /// Optional user-configured HTTP headers; values are redacted in Debug.
    pub extra_headers: &'a [(String, String)],
    /// Optional sampling temperature (`None` omits the parameter).
    pub temperature: Option<f64>,
    /// Optional nucleus sampling `top_p` (`None` omits the parameter).
    pub top_p: Option<f64>,
    pub route: &'a NetRoute,
}

/// Applies optional user-configured sampling parameters (`temperature`, `top_p`)
/// to an OpenAI-compatible or Anthropic request body. `None` leaves the field
/// unset so the provider uses its own default. Current Anthropic models reject
/// requests specifying both `temperature` and `top_p`, so `temperature` takes
/// precedence when both are set on Anthropic connections.
pub(super) fn apply_sampling(
    protocol: AiProtocol,
    body: &mut Value,
    temperature: Option<f64>,
    top_p: Option<f64>,
) {
    let normalize = |value: f64, max: f64| {
        let clamped = value.clamp(0.0, max);
        if clamped == 0.0 { 0.0 } else { clamped }
    };
    let temperature = temperature.filter(|v| v.is_finite());
    let top_p = top_p.filter(|v| v.is_finite());
    match protocol {
        AiProtocol::OpenaiCompatible => {
            if let Some(temperature) = temperature {
                body["temperature"] = json!(normalize(temperature, 2.0));
            }
            if let Some(top_p) = top_p {
                body["top_p"] = json!(normalize(top_p, 1.0));
            }
        }
        AiProtocol::Anthropic => {
            if let Some(temperature) = temperature {
                body["temperature"] = json!(normalize(temperature, 1.0));
            } else if let Some(top_p) = top_p {
                body["top_p"] = json!(normalize(top_p, 1.0));
            }
        }
    }
}

impl fmt::Debug for Endpoint<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Endpoint")
            .field("protocol", &self.protocol)
            .field("base_url", &self.base_url)
            .field("key", &self.key.map(|_| "[REDACTED]"))
            .field("extra_headers_count", &self.extra_headers.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderModel {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<super::ThinkingCapabilities>,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owned_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_length: Option<u32>,
}

pub(crate) fn http_error(error: HttpError) -> ErrorCode {
    match error {
        HttpError::Proxy => ErrorCode::AiProxy,
        HttpError::Timeout => ErrorCode::AiTimeout,
        HttpError::TooLarge => ErrorCode::AiInvalidResponse,
        HttpError::Network | HttpError::Invalid => ErrorCode::AiNetwork,
    }
}

/// The fixed code for a status that is not a success. `chat` is true for the
/// test call, where a 404 means the model does not exist.
pub(crate) fn status_error(status: u16, chat: bool) -> ErrorCode {
    match status {
        401 | 403 => ErrorCode::AiKeyRejected,
        402 => ErrorCode::AiQuotaExceeded,
        404 if chat => ErrorCode::AiModelNotFound,
        413 => ErrorCode::AiContextTooLong,
        429 => ErrorCode::AiRateLimited,
        529 => ErrorCode::AiUnavailable,
        300..=499 => ErrorCode::AiRequestRejected,
        500..=599 => ErrorCode::AiUnavailable,
        _ => ErrorCode::AiInvalidResponse,
    }
}

fn lower_field(object: &Value, key: &str) -> String {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

/// Classifies a parsed JSON error payload from an OpenAI-compatible or
/// Anthropic server into a fixed [`ErrorCode`]. Provider text is inspected
/// strictly inside this module and never returned or logged.
pub(crate) fn classify_error_payload(
    status: Option<u16>,
    value: &Value,
    chat: bool,
    sent_tools: bool,
) -> Option<ErrorCode> {
    let error_obj = value
        .get("error")
        .filter(|entry| entry.is_object())
        .unwrap_or(value);
    let code = lower_field(error_obj, "code");
    let kind = lower_field(error_obj, "type");
    let param = lower_field(error_obj, "param");
    let message = match value.get("error") {
        Some(Value::String(text)) => text.to_ascii_lowercase(),
        _ => lower_field(error_obj, "message"),
    };
    let tag_has = |needle: &str| code.contains(needle) || kind.contains(needle);
    let has_any = |needles: &[&str]| needles.iter().any(|needle| message.contains(needle));

    // Quota/billing must come before rate-limit because OpenAI returns HTTP 429
    // with `code: "insufficient_quota"` when credits are exhausted.
    if tag_has("insufficient_quota")
        || tag_has("insufficient_balance")
        || tag_has("arrearage")
        || tag_has("billing_hard_limit")
        || has_any(&[
            "insufficient quota",
            "insufficient balance",
            "credit balance is too low",
            "exceeded your current quota",
            "account balance",
        ])
    {
        return Some(ErrorCode::AiQuotaExceeded);
    }

    // Check rate limits before context-length patterns so TPM limit errors
    // ("tokens per min") are not misclassified as context-window overflows.
    if tag_has("rate_limit")
        || status == Some(429)
        || has_any(&["rate limit", "tokens per min", "requests per min"])
    {
        return Some(ErrorCode::AiRateLimited);
    }

    if tag_has("invalid_api_key") || tag_has("authentication_error") || tag_has("permission_error")
    {
        return Some(ErrorCode::AiKeyRejected);
    }

    if chat
        && (tag_has("model_not_found")
            || kind == "not_found_error"
            || (message.contains("model")
                && (message.contains("does not exist") || message.contains("not found"))))
    {
        return Some(ErrorCode::AiModelNotFound);
    }

    if sent_tools
        && (matches!(param.as_str(), "tools" | "tool_choice" | "functions")
            || (code.contains("tool") && code.contains("unsupported"))
            || has_any(&[
                "does not support tools",
                "doesn't support tools",
                "tool use is not supported",
                "tool_use is not supported",
                "tools is not supported",
                "tools are not supported",
                "function calling is not supported",
                "tool calling is not supported",
                "unsupported parameter: tools",
                "unrecognized request argument: tools",
                "not support function call",
                "not support tool",
            ]))
    {
        return Some(ErrorCode::AiToolsUnsupported);
    }

    if status == Some(413)
        || matches!(
            code.as_str(),
            "context_length_exceeded" | "string_above_max_length" | "prompt_too_long"
        )
        || matches!(kind.as_str(), "context_length_exceeded" | "prompt_too_long")
        || has_any(&[
            "maximum context length",
            "context_length",
            "context length",
            "context window",
            "prompt is too long",
            "input is too long",
            "too many tokens",
            "exceeds the maximum number of tokens",
            "token limit exceeded",
            "reduce the length of the messages",
        ])
    {
        return Some(ErrorCode::AiContextTooLong);
    }

    if tag_has("overloaded") {
        return Some(ErrorCode::AiUnavailable);
    }

    None
}

/// Maps a non-2xx HTTP response status and body to a fixed [`ErrorCode`].
pub(crate) fn response_error(status: u16, body: &[u8], chat: bool, sent_tools: bool) -> ErrorCode {
    if let Ok(value) = serde_json::from_slice::<Value>(body)
        && let Some(classified) = classify_error_payload(Some(status), &value, chat, sent_tools)
    {
        return classified;
    }
    status_error(status, chat)
}

fn auth_headers(endpoint: &Endpoint<'_>) -> Result<Vec<(HeaderName, HeaderValue)>, ErrorCode> {
    let mut headers = Vec::new();
    let key = endpoint.key.filter(|key| !key.is_empty());
    match endpoint.protocol {
        AiProtocol::OpenaiCompatible => {
            if let Some(key) = key {
                let value = http::sensitive_header(&format!("Bearer {key}"))
                    .ok_or(ErrorCode::AiKeyRejected)?;
                headers.push((header::AUTHORIZATION, value));
            }
        }
        AiProtocol::Anthropic => {
            if let Some(key) = key {
                let value = http::sensitive_header(key).ok_or(ErrorCode::AiKeyRejected)?;
                headers.push((HeaderName::from_static("x-api-key"), value));
            }
            headers.push((
                HeaderName::from_static("anthropic-version"),
                HeaderValue::from_static(ANTHROPIC_VERSION),
            ));
        }
    }
    for (name, value) in endpoint.extra_headers {
        let header_name =
            HeaderName::from_bytes(name.as_bytes()).map_err(|_| ErrorCode::AiRequestRejected)?;
        let header_value = http::sensitive_header(value).ok_or(ErrorCode::AiRequestRejected)?;
        headers.push((header_name, header_value));
    }
    Ok(headers)
}

fn url(endpoint: &Endpoint<'_>, suffix: &str) -> Result<Url, ErrorCode> {
    Url::parse(&format!("{}{suffix}", endpoint.base_url)).map_err(|_| ErrorCode::AiNetwork)
}

/// When `base_url` has no path segment (bare origin such as `https://api.example.com`),
/// builds `{base_url}/v1{suffix}` for a single 404 fallback probe.
pub(crate) fn bare_origin_v1_url(base_url: &str, suffix: &str) -> Option<Url> {
    let parsed = Url::parse(base_url).ok()?;
    if parsed.path() != "/" {
        return None;
    }
    Url::parse(&format!("{base_url}/v1{suffix}")).ok()
}

async fn request_url(
    endpoint: &Endpoint<'_>,
    method: Method,
    url: &Url,
    body: Option<&Value>,
    timeout: Duration,
) -> Result<HttpReply, ErrorCode> {
    http::send(HttpRequest {
        method,
        url,
        route: endpoint.route,
        headers: auth_headers(endpoint)?,
        body: body.map(|body| serde_json::to_vec(body).unwrap_or_default()),
        timeout,
        max_response_bytes: MAX_RESPONSE_BYTES,
    })
    .await
    .map_err(http_error)
}

async fn request(
    endpoint: &Endpoint<'_>,
    method: Method,
    suffix: &str,
    body: Option<&Value>,
    timeout: Duration,
) -> Result<HttpReply, ErrorCode> {
    let primary = url(endpoint, suffix)?;
    request_url(endpoint, method, &primary, body, timeout).await
}

/// `Ok(None)` when the provider has no model list (404 or 405).
pub(crate) async fn list_models(
    endpoint: &Endpoint<'_>,
) -> Result<Option<Vec<ProviderModel>>, ErrorCode> {
    let suffix = match endpoint.protocol {
        AiProtocol::OpenaiCompatible => "/models",
        AiProtocol::Anthropic => "/models?limit=1000",
    };
    let mut reply = request(endpoint, Method::GET, suffix, None, LIST_TIMEOUT).await?;
    if reply.status == 404
        && let Some(fallback) = bare_origin_v1_url(endpoint.base_url, suffix)
    {
        reply = request_url(endpoint, Method::GET, &fallback, None, LIST_TIMEOUT).await?;
    }
    match reply.status {
        200 => parse_models(&reply.body).map(Some),
        404 | 405 => Ok(None),
        status => Err(status_error(status, false)),
    }
}

fn text_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// Sorted by id, one entry per id; entries without a usable id are skipped.
fn parse_models(body: &[u8]) -> Result<Vec<ProviderModel>, ErrorCode> {
    let value: Value = serde_json::from_slice(body).map_err(|_| ErrorCode::AiInvalidResponse)?;
    let data = value
        .get("data")
        .and_then(Value::as_array)
        .ok_or(ErrorCode::AiInvalidResponse)?;
    let mut models: Vec<ProviderModel> = Vec::new();
    for entry in data {
        let Some(id) = text_field(entry, "id") else {
            continue;
        };
        if id.len() > MAX_MODEL_ID_BYTES || id.chars().any(char::is_control) {
            continue;
        }
        let name = text_field(entry, "display_name")
            .or_else(|| text_field(entry, "name"))
            .filter(|name| name != &id);
        let owned_by = entry
            .get("owned_by")
            .and_then(Value::as_str)
            .and_then(clean_model_name);
        let context_length = ["context_length", "context_window"].iter().find_map(|key| {
            let tokens = entry.get(*key)?.as_u64()?;
            u32::try_from(tokens).ok().filter(|&n| n > 0)
        });
        models.push(ProviderModel {
            reasoning: super::ThinkingCapabilities::provider(entry),
            id,
            name,
            owned_by,
            context_length,
        });
    }
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models.dedup_by(|later, first| later.id == first.id);
    models.truncate(MAX_MODELS);
    Ok(models)
}

/// One non-streaming request. Returns the answer once its top-level shape is
/// right (`choices` or `content` is an array).
async fn chat(
    endpoint: &Endpoint<'_>,
    model: &str,
    system: Option<&str>,
    user: &str,
    max_output: Option<u32>,
    timeout: Duration,
) -> Result<Value, ErrorCode> {
    let (suffix, mut body) = match endpoint.protocol {
        AiProtocol::OpenaiCompatible => {
            let mut messages = Vec::new();
            if let Some(system) = system {
                messages.push(json!({"role": "system", "content": system}));
            }
            messages.push(json!({"role": "user", "content": user}));
            let mut body = json!({"model": model, "messages": messages, "stream": false});
            if let Some(max) = max_output {
                body["max_tokens"] = json!(max);
            }
            ("/chat/completions", body)
        }
        AiProtocol::Anthropic => {
            let mut body = json!({
                "model": model,
                "max_tokens": max_output.unwrap_or(ANTHROPIC_DEFAULT_MAX_TOKENS),
                "messages": [{"role": "user", "content": user}],
            });
            if let Some(system) = system {
                body["system"] = json!(system);
            }
            ("/messages", body)
        }
    };
    apply_sampling(
        endpoint.protocol,
        &mut body,
        endpoint.temperature,
        endpoint.top_p,
    );
    let proposed = endpoint
        .thinking
        .and_then(|thinking| thinking.body(endpoint.protocol, &body));
    let mut target_url = url(endpoint, suffix)?;
    let mut reply = request_url(
        endpoint,
        Method::POST,
        &target_url,
        Some(proposed.as_ref().unwrap_or(&body)),
        timeout,
    )
    .await?;
    if reply.status == 404
        && let Some(fallback) = bare_origin_v1_url(endpoint.base_url, suffix)
    {
        target_url = fallback;
        reply = request_url(
            endpoint,
            Method::POST,
            &target_url,
            Some(proposed.as_ref().unwrap_or(&body)),
            timeout,
        )
        .await?;
    }
    let mut retry_plain = false;
    if proposed.is_some() && matches!(reply.status, 400 | 422) {
        let first_code = response_error(reply.status, &reply.body, true, false);
        if first_code != ErrorCode::AiRequestRejected {
            return Err(first_code);
        }
        retry_plain = true;
        reply = request_url(endpoint, Method::POST, &target_url, Some(&body), timeout).await?;
    }
    if reply.status != 200 {
        return Err(response_error(reply.status, &reply.body, true, false));
    }
    let value: Value =
        serde_json::from_slice(&reply.body).map_err(|_| ErrorCode::AiInvalidResponse)?;
    let shape = match endpoint.protocol {
        AiProtocol::OpenaiCompatible => "choices",
        AiProtocol::Anthropic => "content",
    };
    if value.get(shape).is_some_and(Value::is_array) {
        if retry_plain && let Some(thinking) = endpoint.thinking {
            thinking.remember_rejection();
        }
        Ok(value)
    } else {
        Err(ErrorCode::AiInvalidResponse)
    }
}

fn text_parts(parts: &[Value]) -> String {
    parts
        .iter()
        .filter(|part| {
            part.get("type")
                .and_then(Value::as_str)
                .is_none_or(|t| t == "text")
        })
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect()
}

/// The reply text of a checked answer.
fn completion_text(protocol: AiProtocol, value: &Value) -> Option<String> {
    match protocol {
        AiProtocol::OpenaiCompatible => {
            let content = value
                .get("choices")?
                .get(0)?
                .get("message")?
                .get("content")?;
            match content {
                Value::String(text) => Some(text.clone()),
                Value::Array(parts) => Some(text_parts(parts)),
                _ => None,
            }
        }
        AiProtocol::Anthropic => Some(text_parts(value.get("content")?.as_array()?)),
    }
}

/// The non-streaming completion primitive: one system prompt (optional), one
/// user message, the reply text. `max_output` caps the reply; OpenAI-compatible
/// servers get no cap when it is `None` (newer OpenAI models reject
/// `max_tokens`), Anthropic needs one and defaults to 1024. `timeout` bounds
/// the whole request.
pub(crate) async fn complete(
    endpoint: &Endpoint<'_>,
    model: &str,
    system: Option<&str>,
    user: &str,
    max_output: Option<u32>,
    timeout: Duration,
) -> Result<String, ErrorCode> {
    let value = chat(endpoint, model, system, user, max_output, timeout).await?;
    completion_text(endpoint.protocol, &value).ok_or(ErrorCode::AiInvalidResponse)
}

/// A fixed English prompt (no mail text). Success is a 200 answer of the
/// expected shape; returns the time it took in milliseconds.
pub(crate) async fn test(endpoint: &Endpoint<'_>, model: &str) -> Result<u32, ErrorCode> {
    let max_output = (endpoint.protocol == AiProtocol::Anthropic).then_some(16);
    let started = Instant::now();
    chat(endpoint, model, None, TEST_PROMPT, max_output, CHAT_TIMEOUT).await?;
    Ok(u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX))
}

/// Streaming chat with tool calls.
pub(crate) mod stream;

#[cfg(test)]
pub(crate) mod tests;
