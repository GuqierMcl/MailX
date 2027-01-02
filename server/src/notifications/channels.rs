//! External notifications receive only a rendered, count-only notice. The caller
//! owns authorization, transport policy, scheduling and the lifetime of a job.

mod bark;
mod bots;
mod ntfy;
mod telegram;
mod template;
#[cfg(test)]
mod tests;

use http::{HeaderMap, HeaderValue, StatusCode, header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;
use zeroize::Zeroizing;

use crate::auth::{
    AuthError,
    settings::{Secret, SecretEdit},
};

pub(crate) use template::{Notice, Template};

/// Only the encrypted target record stores this representation.
pub(crate) type Destination = ChannelConfig<Secret, Option<Secret>>;
pub(crate) type DestinationEdit = ChannelConfig<SecretEdit, SecretEdit>;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum ChannelConfig<Required, Optional> {
    Webhook {
        url: Required,
        token: Optional,
    },
    Feishu {
        url: Required,
        signing_key: Optional,
    },
    Wecom {
        url: Required,
    },
    Telegram {
        token: Required,
        chat_id: Required,
    },
    Bark {
        url: Required,
        device_key: Required,
    },
    Ntfy {
        url: Required,
        topic: Required,
        token: Optional,
    },
}

pub(crate) struct PreparedRequest {
    pub url: Url,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

pub(crate) struct RateLimit {
    pub key: [u8; 32],
    pub per_second: usize,
    pub per_minute: usize,
}

impl RateLimit {
    /// Hash only stable recipient identifiers. A credential rotation or a second
    /// local target for the same robot still consumes the same service quota.
    pub(super) fn shared(scope: &[&str], per_second: usize, per_minute: usize) -> Self {
        let mut hash = Sha256::new();
        for part in scope {
            hash.update(part.as_bytes());
            hash.update([0]);
        }
        Self {
            key: hash.finalize().into(),
            per_second,
            per_minute,
        }
    }
}

pub(crate) enum ResponseContext {
    WebPush,
    Webhook,
    Feishu,
    Wecom,
    Telegram(telegram::Chat),
    Bark,
    Ntfy(Secret),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Outcome {
    Accepted,
    NotSent,
    RateLimited(Option<u64>),
    Rejected(&'static str),
    Suspend(&'static str),
    Unknown,
    Cancelled,
}

fn required(
    edit: SecretEdit,
    previous: Option<&Secret>,
    field: &'static str,
) -> Result<Secret, AuthError> {
    edit.resolve(previous, field)?
        .ok_or(AuthError::InvalidSetting(field))
}

impl DestinationEdit {
    pub(crate) fn resolve(self, previous: Option<&Destination>) -> Result<Destination, AuthError> {
        let destination = match self {
            Self::Webhook { url, token } => {
                let (old_url, old_token) = match previous {
                    Some(Destination::Webhook { url, token }) => (Some(url), token.as_ref()),
                    _ => (None, None),
                };
                let url = required(url, old_url, "url")?;
                let token = token.resolve(old_token.filter(|_| old_url == Some(&url)), "token")?;
                Destination::Webhook { url, token }
            }
            Self::Feishu { url, signing_key } => {
                let (old_url, old_key) = match previous {
                    Some(Destination::Feishu { url, signing_key }) => {
                        (Some(url), signing_key.as_ref())
                    }
                    _ => (None, None),
                };
                let url = required(url, old_url, "url")?;
                let signing_key =
                    signing_key.resolve(old_key.filter(|_| old_url == Some(&url)), "signingKey")?;
                Destination::Feishu { url, signing_key }
            }
            Self::Wecom { url } => {
                let old_url = match previous {
                    Some(Destination::Wecom { url }) => Some(url),
                    _ => None,
                };
                Destination::Wecom {
                    url: required(url, old_url, "url")?,
                }
            }
            Self::Telegram { token, chat_id } => {
                let (old_chat, old_token) = match previous {
                    Some(Destination::Telegram { chat_id, token }) => (Some(chat_id), Some(token)),
                    _ => (None, None),
                };
                let chat_id = required(chat_id, old_chat, "chatId")?;
                let token = required(
                    token,
                    old_token.filter(|_| old_chat == Some(&chat_id)),
                    "token",
                )?;
                Destination::Telegram { token, chat_id }
            }
            Self::Bark { url, device_key } => {
                let (old_url, old_key) = match previous {
                    Some(Destination::Bark { url, device_key }) => (Some(url), Some(device_key)),
                    _ => (None, None),
                };
                let url = required(url, old_url, "url")?;
                let device_key = required(
                    device_key,
                    old_key.filter(|_| old_url == Some(&url)),
                    "deviceKey",
                )?;
                Destination::Bark { url, device_key }
            }
            Self::Ntfy { url, topic, token } => {
                let (old_url, old_topic, old_token) = match previous {
                    Some(Destination::Ntfy { url, topic, token }) => {
                        (Some(url), Some(topic), token.as_ref())
                    }
                    _ => (None, None, None),
                };
                let url = required(url, old_url, "url")?;
                let same_service = old_url == Some(&url);
                let topic = required(topic, old_topic.filter(|_| same_service), "topic")?;
                let same_target = same_service && old_topic == Some(&topic);
                let token = token.resolve(old_token.filter(|_| same_target), "token")?;
                Destination::Ntfy { url, topic, token }
            }
        };
        destination.endpoint()?;
        Ok(destination)
    }
}

impl Destination {
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Webhook { .. } => "webhook",
            Self::Feishu { .. } => "feishu",
            Self::Wecom { .. } => "wecom",
            Self::Telegram { .. } => "telegram",
            Self::Bark { .. } => "bark",
            Self::Ntfy { .. } => "ntfy",
        }
    }

    fn endpoint(&self) -> Result<Url, AuthError> {
        match self {
            Self::Webhook { url, token } => {
                validate_bearer(token.as_ref())?;
                parse_endpoint(url)
            }
            Self::Feishu { url, .. } => bots::feishu_url(url),
            Self::Wecom { url } => bots::wecom_url(url),
            Self::Telegram { token, chat_id } => telegram::endpoint(token, chat_id),
            Self::Bark { url, device_key } => bark::endpoint(url, device_key),
            Self::Ntfy { url, topic, token } => ntfy::endpoint(url, topic, token.as_ref()),
        }
    }

    pub(crate) fn summary(&self) -> Result<Value, AuthError> {
        let origin = self.endpoint()?.origin().ascii_serialization();
        let mut summary = json!({ "kind": self.kind(), "origin": origin });
        match self {
            Self::Webhook { token, .. } | Self::Ntfy { token, .. } => {
                summary["tokenSet"] = json!(token.is_some())
            }
            Self::Feishu { signing_key, .. } => {
                summary["signingKeySet"] = json!(signing_key.is_some())
            }
            Self::Telegram { .. } => summary["tokenSet"] = json!(true),
            Self::Wecom { .. } | Self::Bark { .. } => {}
        }
        Ok(summary)
    }

    pub(crate) fn is_http(&self) -> bool {
        self.endpoint().is_ok_and(|url| url.scheme() == "http")
    }

    pub(crate) fn validate(&self, template: &Template) -> Result<(), AuthError> {
        // Check the largest automatic rendering and the marked test message
        // against the exact same protocol limits applied at dispatch.
        let sample_id = "00000000-0000-4000-8000-000000000000";
        for notice in [
            template.render(sample_id, super::MAX_MESSAGES, false)?,
            template.render(sample_id, super::MAX_MESSAGES, true)?,
        ] {
            self.prepare(&notice, 9_999_999_999)?;
        }
        Ok(())
    }

    pub(crate) fn limits(&self) -> Vec<RateLimit> {
        match self {
            Self::Webhook { .. } | Self::Bark { .. } | Self::Ntfy { .. } => Vec::new(),
            Self::Feishu { url, .. } | Self::Wecom { url } => {
                // The validated final path component carries the robot key on both platforms.
                let robot = url.as_str().rsplit('/').next().unwrap_or_default();
                let scope = [self.kind(), robot];
                if matches!(self, Self::Feishu { .. }) {
                    vec![RateLimit::shared(&scope, 5, 100)]
                } else {
                    vec![RateLimit::shared(&scope, 0, 20)]
                }
            }
            Self::Telegram { token, chat_id } => {
                let bot = token.as_str().split(':').next().unwrap_or_default();
                let chat = chat_id.as_str();
                let per_minute = if chat.starts_with('-') { 20 } else { 0 };
                vec![
                    RateLimit::shared(&[self.kind(), bot], 30, 0),
                    RateLimit::shared(&[self.kind(), bot, chat], 1, per_minute),
                ]
            }
        }
    }

    pub(crate) fn prepare(
        &self,
        notice: &Notice,
        now: i64,
    ) -> Result<(PreparedRequest, ResponseContext), AuthError> {
        let endpoint = self.endpoint()?;
        match self {
            Self::Webhook { token, .. } => Ok((
                PreparedRequest::json(endpoint, notice, token.as_ref())?,
                ResponseContext::Webhook,
            )),
            Self::Feishu { signing_key, .. } => Ok((
                bots::feishu_request(endpoint, notice, signing_key.as_ref(), now)?,
                ResponseContext::Feishu,
            )),
            Self::Wecom { .. } => Ok((
                bots::wecom_request(endpoint, notice)?,
                ResponseContext::Wecom,
            )),
            Self::Telegram { chat_id, .. } => {
                let chat = telegram::chat(chat_id)?;
                Ok((
                    telegram::request(endpoint, notice, &chat)?,
                    ResponseContext::Telegram(chat),
                ))
            }
            Self::Bark { device_key, .. } => Ok((
                bark::request(endpoint, notice, device_key)?,
                ResponseContext::Bark,
            )),
            Self::Ntfy { topic, token, .. } => Ok((
                ntfy::request(endpoint, notice, topic, token.as_ref())?,
                ResponseContext::Ntfy(topic.clone()),
            )),
        }
    }
}

fn is_identifier(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn service_root(secret: &Secret, public_host: &str) -> Result<Url, AuthError> {
    let url = parse_endpoint(secret)?;
    if url.path() != "/"
        || url.query().is_some()
        || (url.scheme() == "http"
            && url
                .host_str()
                .is_some_and(|host| host.trim_end_matches('.') == public_host))
    {
        return Err(AuthError::InvalidSetting("url"));
    }
    Ok(url)
}

fn parse_endpoint(secret: &Secret) -> Result<Url, AuthError> {
    let raw = secret.as_str();
    // The URL parser normalizes userinfo, backslashes and missing slashes.
    // Require an explicit authority before accepting that normalization.
    let (scheme, rest) = raw
        .split_once("://")
        .ok_or(AuthError::InvalidSetting("url"))?;
    let authority = rest.split(['/', '?', '#']).next();
    if authority.is_none_or(|value| value.is_empty() || value.contains('@'))
        || raw.contains('\\')
        || raw.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(AuthError::InvalidSetting("url"));
    }
    let url = Url::parse(raw).map_err(|_| AuthError::InvalidSetting("url"))?;
    if !matches!(url.scheme(), "https" | "http")
        || !scheme.eq_ignore_ascii_case(url.scheme())
        || !url.has_host()
        || url.port() == Some(0)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(AuthError::InvalidSetting("url"));
    }
    Ok(url)
}

fn validate_bearer(token: Option<&Secret>) -> Result<(), AuthError> {
    if let Some(token) = token {
        let value = token.as_str().trim_end_matches('=');
        if value.is_empty()
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~+/".contains(&b))
        {
            return Err(AuthError::InvalidSetting("token"));
        }
    }
    Ok(())
}

impl PreparedRequest {
    fn json(url: Url, payload: &impl Serialize, token: Option<&Secret>) -> Result<Self, AuthError> {
        let body =
            serde_json::to_vec(payload).map_err(|_| AuthError::InvalidSetting("template"))?;
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        if let Some(token) = token {
            let bearer = Zeroizing::new(format!("Bearer {}", token.as_str()));
            let mut value =
                HeaderValue::from_str(&bearer).map_err(|_| AuthError::InvalidSetting("token"))?;
            value.set_sensitive(true);
            headers.insert(header::AUTHORIZATION, value);
        }
        Ok(Self { url, headers, body })
    }
}

impl ResponseContext {
    pub(super) fn reset_seconds<'a>(&self, headers: &'a HeaderMap) -> Option<&'a HeaderValue> {
        match self {
            Self::Feishu => headers.get("x-ogw-ratelimit-reset"),
            _ => None,
        }
    }

    pub(crate) fn classify(
        self,
        status: StatusCode,
        body: &[u8],
        retry_after: Option<u64>,
    ) -> Outcome {
        if status.is_redirection() {
            return Outcome::Rejected("redirect");
        }
        if status == StatusCode::REQUEST_TIMEOUT
            || !(status.is_success() || status.is_client_error())
        {
            return Outcome::Unknown;
        }
        // Older Feishu gateways may use HTTP 400. Only an explicit rate-limit
        // receipt qualifies, never an arbitrary bad request or a header alone.
        let legacy_limit = matches!(self, Self::Feishu) && status == StatusCode::BAD_REQUEST;
        let receipt = match self {
            Self::WebPush => return super::push_wire::classify(status, retry_after),
            Self::Webhook => status.is_success().then_some(Outcome::Accepted),
            Self::Feishu => bots::feishu_result(body),
            Self::Wecom => bots::wecom_result(body),
            Self::Telegram(chat) => telegram::result(body, chat),
            Self::Bark => bark::result(body),
            Self::Ntfy(topic) => ntfy::result(body, &topic),
        };
        match receipt {
            Some(Outcome::Accepted) if !status.is_success() => Outcome::Unknown,
            Some(Outcome::RateLimited(seconds))
                if status.is_success()
                    || status == StatusCode::TOO_MANY_REQUESTS
                    || legacy_limit =>
            {
                Outcome::RateLimited(seconds.max(retry_after))
            }
            Some(Outcome::RateLimited(_)) => Outcome::Unknown,
            Some(outcome) => outcome,
            None => match status {
                StatusCode::TOO_MANY_REQUESTS => Outcome::RateLimited(retry_after),
                StatusCode::UNAUTHORIZED => Outcome::Suspend("credentials"),
                StatusCode::FORBIDDEN => Outcome::Rejected("forbidden"),
                _ if status.is_client_error() => Outcome::Rejected("rejected"),
                _ => Outcome::Unknown,
            },
        }
    }
}
